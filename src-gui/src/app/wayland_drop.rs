use std::io::Read;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use calloop::{channel, EventLoop};
use calloop_wayland_source::WaylandSource;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::Backend;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_data_device::{self, WlDataDevice},
    wl_data_device_manager::{DndAction, WlDataDeviceManager},
    wl_data_offer::{self, WlDataOffer},
    wl_registry,
    wl_seat::WlSeat,
};
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, Proxy, QueueHandle};

use super::{logic::steps, tasks::Tasks};

const URI_LIST: &str = "text/uri-list";

pub(super) struct Listener {
    stop: channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    pub fn start(cc: &eframe::CreationContext<'_>, tasks: Tasks) -> Option<Self> {
        let RawDisplayHandle::Wayland(display) = cc.display_handle().ok()?.as_raw() else {
            return None;
        };
        let RawWindowHandle::Wayland(window) = cc.window_handle().ok()?.as_raw() else {
            return None;
        };
        let surface = window.surface.as_ptr() as usize;
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let (stop, rx) = channel::channel();
        let thread = std::thread::Builder::new()
            .name("smd-file-drop".into())
            .spawn(move || {
                let Ok((globals, queue)) = registry_queue_init::<Target>(&conn) else {
                    return;
                };
                let qh = queue.handle();
                let Ok(manager) = globals.bind::<WlDataDeviceManager, _, _>(&qh, 1..=3, ()) else {
                    return;
                };
                let Ok(seat) = globals.bind::<WlSeat, _, _>(&qh, 1..=5, ()) else {
                    return;
                };
                let device = manager.get_data_device(&seat, &qh, ());
                let Ok(mut events) = EventLoop::try_new() else { return };
                let signal = events.get_signal();
                if events.handle().insert_source(rx, move |_, _, _| signal.stop()).is_err() {
                    return;
                }
                if WaylandSource::new(conn.clone(), queue).insert(events.handle()).is_err() {
                    return;
                }
                let mut state = Target {
                    tasks,
                    surface,
                    active: None,
                };
                let _ = events.run(None, &mut state, |_| {});
                state.leave();
                if device.version() >= 2 {
                    device.release();
                }
                if seat.version() >= 5 {
                    seat.release();
                }
                let _ = conn.flush();
            })
            .ok()?;
        Some(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

struct Target {
    tasks: Tasks,
    surface: usize,
    active: Option<WlDataOffer>,
}

impl Target {
    fn leave(&mut self) {
        if let Some(offer) = self.active.take() {
            offer.destroy();
            self.tasks.post(|app| app.file_hover = false);
        }
    }
}

delegate_noop!(Target: ignore WlSeat);
delegate_noop!(Target: WlDataDeviceManager);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Target {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataOffer, AtomicBool> for Target {
    fn event(
        _: &mut Self,
        _: &WlDataOffer,
        event: wl_data_offer::Event,
        has_uri: &AtomicBool,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_data_offer::Event::Offer { mime_type } if mime_type == URI_LIST) {
            has_uri.store(true, Ordering::Relaxed);
        }
    }
}

impl Dispatch<WlDataDevice, ()> for Target {
    event_created_child!(Target, WlDataDevice, [0 => (WlDataOffer, AtomicBool::new(false))]);

    fn event(
        state: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        conn: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_device::Event;
        match event {
            Event::Enter {
                serial,
                surface,
                id: Some(offer),
                ..
            } => {
                state.leave();
                if surface.id().as_ptr() as usize != state.surface
                    || !offer.data::<AtomicBool>().is_some_and(|v| v.load(Ordering::Relaxed))
                {
                    offer.destroy();
                    return;
                }
                offer.accept(serial, Some(URI_LIST.into()));
                if offer.version() >= 3 {
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                }
                state.active = Some(offer);
                state.tasks.post(|app| app.file_hover = true);
            }
            Event::Drop => {
                if let Some(offer) = &state.active {
                    if let Some(path) = receive_path(conn, offer) {
                        if offer.version() >= 3 {
                            offer.finish();
                        }
                        state.tasks.post(move |app| steps::import_drop(app, path));
                    }
                }
                state.leave();
            }
            Event::Leave => state.leave(),
            Event::Selection { id: Some(offer) } => offer.destroy(),
            _ => {}
        }
    }
}

fn receive_path(conn: &Connection, offer: &WlDataOffer) -> Option<String> {
    let (mut reader, writer) = UnixStream::pair().ok()?;
    offer.receive(URI_LIST.into(), writer.as_fd());
    drop(writer);
    conn.flush().ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut list = Vec::new();
    let mut buf = [0; 4096];
    while list.len() < 65536 {
        reader
            .set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let n = reader.read(&mut buf).ok()?;
        if n == 0 {
            return local_path(&list);
        }
        list.extend_from_slice(&buf[..n]);
    }
    None
}

fn local_path(list: &[u8]) -> Option<String> {
    std::str::from_utf8(list)
        .ok()?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .find_map(|line| {
            if !line.starts_with("file:/") {
                return None;
            }
            let url = url::Url::parse(line).ok()?;
            if url.scheme() != "file" || url.host_str().is_some() || url.query().is_some() || url.fragment().is_some() {
                return None;
            }
            let path = url.to_file_path().ok()?.into_os_string().into_string().ok()?;
            (!path.contains('\0')).then_some(path)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_uri_lists_keep_spaces_unicode_and_escaped_characters() {
        let data = b"# comment\r\n\r\nfile:///tmp/%C3%84%20%231%2B2.lua\r\nfile:///tmp/other.st\r\n";
        assert_eq!(local_path(data).as_deref(), Some("/tmp/Ä #1+2.lua"));
        assert_eq!(
            local_path(b"file://localhost/tmp/Game.ST\n").as_deref(),
            Some("/tmp/Game.ST")
        );
    }

    #[test]
    fn drops_never_fetch_remote_files_or_use_malformed_paths() {
        for input in [
            "",
            "relative.lua",
            "file:relative.lua",
            "https://example.org/foo.lua",
            "file://example.org/foo.lua",
            "file:///tmp/a%00.lua",
            "file:///tmp/a.lua?x",
            "file:///tmp/a.lua#x",
        ] {
            assert!(local_path(input.as_bytes()).is_none(), "{input}");
        }
        assert!(local_path(b"file:///tmp/%ff.lua").is_none());
    }
}
