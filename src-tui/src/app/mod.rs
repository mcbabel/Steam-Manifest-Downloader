mod input;
#[cfg(test)]
mod telemetry_tests;

mod account;
pub mod action;
mod emu_extras;
mod emulator;
mod history;
mod journey;
mod modal;
mod post;
mod prefs;
mod progress;
mod queue;
mod select;
mod settings;
mod source;
pub mod state;

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{
    Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use futures::StreamExt;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use smd_core::services::events::{EventSink, Sink, DOWNLOAD_PROGRESS, EMU_DOWNLOAD_PROGRESS};
use smd_core::services::settings::{self as settings_service, Settings};
use smd_core::services::steam_library::SteamInstall;
use smd_core::services::telemetry::{Event as TelemetryEvent, Telemetry};
use smd_core::services::AppState;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::i18n::{self, t};
use crate::term::Tui;
use crate::theme;
use crate::ui::input::{InputOutcome, TextInput};
use crate::ui::widgets::{self, Tone};
use crate::ui::{Ctx, Fid, Kind};
use action::{Action, InputId, ListId, Page, ScrollTarget, Step};
pub use modal::Modal;
use prefs::Prefs;
use state::{EmuState, HistoryState, SettingsPage, Wizard};

pub const VERSION: &str = env!("SMD_APP_VERSION");
const MIN_WIDTH: u16 = 70;
const MIN_HEIGHT: u16 = 20;
const TICK: Duration = Duration::from_millis(100);

pub type Apply = Box<dyn FnOnce(&mut App) + Send>;

pub fn apply(f: impl FnOnce(&mut App) + Send + 'static) -> Apply {
    Box::new(f)
}

pub enum Msg {
    Event(String, serde_json::Value),
    Apply(Apply),
}

struct ChannelSink(UnboundedSender<Msg>);

impl EventSink for ChannelSink {
    fn emit(&self, channel: &str, payload: serde_json::Value) {
        let _ = self.0.send(Msg::Event(channel.to_string(), payload));
    }
}

pub struct App {
    pub core: Arc<AppState>,
    pub data_dir: PathBuf,
    pub sink: Sink,
    tx: UnboundedSender<Msg>,
    pub settings: Settings,
    pub prefs: Prefs,
    pub telemetry: Option<Telemetry>,
    telemetry_events: Option<UnboundedSender<TelemetryEvent>>,
    telemetry_worker: Option<tokio::task::JoinHandle<()>>,

    pub page: Page,
    journey: journey::Journey,
    pub wiz: Wizard,
    pub emu: Option<EmuState>,
    pub hist: HistoryState,
    pub set: SettingsPage,
    pub modal: Option<Modal>,
    modal_scroll: u16,
    modal_queue: std::collections::VecDeque<Modal>,

    pub focus: Option<Fid>,
    pub hover: Option<Position>,
    ctx: Ctx,
    last_click: Option<(Position, Instant)>,
    manual_scroll: bool,
    pub tick: u64,
    pub quit: bool,
    pub toast: Option<(Tone, String, Instant)>,
    pub reported_errors: std::collections::HashSet<String>,
    pub dl_context: std::sync::Mutex<Option<serde_json::Map<String, serde_json::Value>>>,

    pub shortcut_supported: bool,
    pub steam_install: Option<SteamInstall>,
    pub steam_error: Option<String>,
    pub emulator_available: bool,
    pub shutdown_after: bool,
    pub shutdown_deadline: Option<Instant>,
    pub followup: Option<smd_core::services::followup::PendingFollowup>,
    pub queue: Vec<smd_core::services::download_queue::QueuedDownload>,
    pub queue_running: bool,
    pub queue_next_at: Option<Instant>,
    pub acct: account::AccountUi,
}

impl App {
    pub async fn new(data_dir: PathBuf) -> (Self, UnboundedReceiver<Msg>) {
        let (tx, rx) = unbounded_channel();
        let _ = tokio::fs::create_dir_all(&data_dir).await;
        let settings = settings_service::seed_defaults_if_needed(&data_dir).await;
        let prefs = Prefs::load(&data_dir).await;

        let lang = if settings.language.is_empty() {
            i18n::detect_system_language()
        } else {
            i18n::normalize(&settings.language).unwrap_or(i18n::FALLBACK)
        };
        i18n::set_language(lang);
        theme::apply(prefs.theme);

        let channel = option_env!("SMD_BUILD_CHANNEL")
            .unwrap_or("dev-local")
            .to_string();
        let telemetry = Telemetry::new(data_dir.clone(), VERSION.to_string(), channel, "tui");
        telemetry.install_crash_hook();
        telemetry.set_focused(true).await;
        tokio::spawn(telemetry.clone().run_background_flush());
        let (telemetry_events, mut pending) = unbounded_channel();
        let receiver = telemetry.clone();
        let telemetry_worker = tokio::spawn(async move {
            while let Some(event) = pending.recv().await {
                receiver.emit(event).await;
            }
        });

        let mut core = AppState::new();
        core.telemetry = Some(telemetry.clone());

        let wiz = Wizard::new(&settings, &prefs.mh_api_key);
        let set = SettingsPage::new(&settings, &prefs.mh_api_key);
        let app = App {
            core: Arc::new(core),
            data_dir,
            sink: Arc::new(ChannelSink(tx.clone())),
            tx,
            settings,
            prefs,
            telemetry: Some(telemetry),
            telemetry_events: Some(telemetry_events),
            telemetry_worker: Some(telemetry_worker),
            page: Page::Wizard,
            journey: Default::default(),
            wiz,
            emu: None,
            hist: HistoryState::new(),
            set,
            modal: None,
            modal_scroll: 0,
            modal_queue: Default::default(),
            focus: None,
            hover: None,
            ctx: Ctx::default(),
            last_click: None,
            manual_scroll: false,
            tick: 0,
            quit: false,
            toast: None,
            reported_errors: std::collections::HashSet::new(),
            dl_context: std::sync::Mutex::new(None),
            shortcut_supported: smd_core::ops::shortcuts::is_shortcut_supported(),
            steam_install: None,
            steam_error: None,
            emulator_available: false,
            shutdown_after: false,
            shutdown_deadline: None,
            followup: None,
            queue: Vec::new(),
            queue_running: false,
            queue_next_at: None,
            acct: account::AccountUi::default(),
        };
        (app, rx)
    }

    pub fn spawn<F>(&self, fut: F)
    where
        F: Future<Output = Apply> + Send + 'static,
    {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let done = fut.await;
            let _ = tx.send(Msg::Apply(done));
        });
    }

    pub fn emit(&self, kind: &str, props: Option<serde_json::Value>) {
        if let (Some(_), Some(events)) = (&self.telemetry, &self.telemetry_events) {
            let props = self.with_download_context(kind, props);
            let mut event = TelemetryEvent::new(kind);
            if let Some(p) = props {
                event = event.with_props(p);
            }
            let _ = events.send(event);
        }
    }

    fn with_download_context(&self, kind: &str, props: Option<serde_json::Value>) -> Option<serde_json::Value> {
        const KEYS: &[&str] = &["mode", "selection", "source", "queue", "dlc", "custom_manifest", "resume_mode", "source_count", "had_mh_key", "engine", "account", "branch", "keyless"];
        let Ok(mut ctx) = self.dl_context.lock() else {
            return props;
        };
        match kind {
            "download_started" => {
                let mut map = match props {
                    Some(serde_json::Value::Object(m)) => m,
                    _ => serde_json::Map::new(),
                };
                let job: String = uuid::Uuid::new_v4().simple().to_string().chars().take(16).collect();
                map.insert("job".into(), serde_json::json!(job));
                let mut keep: serde_json::Map<String, serde_json::Value> = map
                    .iter()
                    .filter(|(k, _)| KEYS.contains(&k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                keep.insert("job".into(), serde_json::json!(job));
                *ctx = Some(keep);
                Some(serde_json::Value::Object(map))
            }
            "download_completed" | "download_abandoned" => {
                let Some(saved) = ctx.take() else {
                    return props;
                };
                let mut map = match props {
                    Some(serde_json::Value::Object(m)) => m,
                    _ => serde_json::Map::new(),
                };
                for (k, v) in saved {
                    map.entry(k).or_insert(v);
                }
                Some(serde_json::Value::Object(map))
            }
            _ => props,
        }
    }

    fn report_error(&mut self, area: &str, msg: &str) {
        let key = i18n::error_key(msg).unwrap_or_else(|| "unmatched".to_string());
        if self.reported_errors.len() < 40 && self.reported_errors.insert(format!("{area}:{key}")) {
            self.emit("error_shown", Some(serde_json::json!({ "area": area, "key": key })));
        }
    }

    pub fn toast(&mut self, tone: Tone, msg: impl Into<String>) {
        let msg = msg.into();
        let msg = if matches!(tone, Tone::Error) {
            self.report_error("tui", &msg);
            crate::i18n::localize_error(&msg)
        } else {
            msg
        };
        self.toast = Some((tone, msg, Instant::now()));
    }

    pub fn reload_settings(&mut self) {
        let dir = self.data_dir.clone();
        self.spawn(async move {
            let s = settings_service::load_settings(&dir).await;
            apply(move |app| app.settings = s)
        });
    }

    fn startup(&mut self) {
        self.account_refresh();
        let dir = self.data_dir.clone();
        let first_start = self.settings.language.is_empty();
        self.spawn(async move {
            let status = smd_core::ops::consent::telemetry_status(&dir).await;
            apply(move |app| {
                match status["consent"].as_str() {
                    Some("pending") => app.queue_modal(Modal::telemetry()),
                    Some("accepted") => {
                        app.emit("app_start", Some(serde_json::json!({ "locale": i18n::language() })));
                        if status["behavior"].as_str() == Some("pending") {
                            app.queue_modal(Modal::Behavior);
                        }
                    }
                    _ => {}
                }
                if first_start {
                    app.emit("welcome_shown", None);
                    app.queue_modal(Modal::Welcome);
                }
            })
        });
        if self.settings.language.is_empty() {
            self.queue_modal(Modal::language(i18n::language()));
        }
        self.redetect_steam();
        let dir = self.data_dir.clone();
        self.spawn(async move {
            let followup = smd_core::services::followup::load(&dir).await;
            let queue = smd_core::services::download_queue::load(&dir).await;
            apply(move |app| {
                app.queue = queue;
                if let Some(f) = followup {
                    app.offer_followup(f);
                }
            })
        });
        let dir = self.data_dir.clone();
        self.spawn(async move {
            let info = smd_core::ops::updater::whats_new(&dir, VERSION, first_start).await;
            apply(move |app| {
                app.settings.last_seen_version = VERSION.to_string();
                app.set.draft.last_seen_version = VERSION.to_string();
                if let Some(info) = info {
                    app.emit("whats_new_shown", None);
                    app.queue_modal(Modal::whats_new(&info));
                }
            })
        });
        if self.settings.auto_update {
            self.check_updates(false);
        }
        self.load_remote();
    }

    pub(super) fn report_denuvo(&mut self, place: &str, app_id: &str) {
        if self.reported_errors.len() < 200 && self.reported_errors.insert(format!("denuvo:{}:{}", place, app_id)) {
            self.emit("denuvo_notice", Some(serde_json::json!({ "where": place })));
        }
    }

    fn load_remote(&mut self) {
        let core = self.core.clone();
        let dir = self.data_dir.clone();
        self.spawn(async move {
            let online = smd_core::ops::system::connectivity_check(&core).await;
            let view = if online {
                Some(smd_core::ops::system::remote_refresh(&core, &dir, VERSION, "tui").await)
            } else {
                None
            };
            apply(move |app| {
                let Some(view) = view else {
                    app.emit("offline_notice", None);
                    app.toast(Tone::Warning, i18n::t("remote.offline"));
                    return;
                };
                let lang = i18n::language();
                for n in view.notices {
                    if app.prefs.dismissed_notices.contains(&n.id) {
                        continue;
                    }
                    let Some(text) = n.text.get(lang).or_else(|| n.text.get("en")).or_else(|| n.text.values().next()).cloned() else {
                        continue;
                    };
                    let level = if n.level == "warning" { "warning" } else { "info" };
                    app.emit("remote_notice", Some(serde_json::json!({ "action": "shown", "id": n.id, "level": level })));
                    let body = if n.url.is_empty() { text } else { format!("{}\n\n{}", text, n.url) };
                    let title = if level == "warning" { i18n::t("tui.remote.warning") } else { i18n::t("tui.remote.info") };
                    let mut m = Modal::confirm(
                        title,
                        body,
                        i18n::t("remote.dismiss"),
                        i18n::t("common.close"),
                        false,
                        Action::RemoteNoticeDismiss(n.id.clone(), level.to_string()),
                    );
                    if let Modal::Confirm(c) = &mut m {
                        c.on_no = Some(Action::CloseModal);
                    }
                    app.queue_modal(m);
                }
            })
        });
    }

    pub fn check_updates(&mut self, manual: bool) {
        self.spawn(async move {
            let result = smd_core::ops::updater::check_for_updates(VERSION).await;
            apply(move |app| app.on_update_checked(result, manual))
        });
    }

    fn on_update_checked(&mut self, result: Result<serde_json::Value, String>, manual: bool) {
        let info = smd_core::ops::updater::check_result(result);
        self.emit("update_checked", Some(smd_core::ops::updater::check_event(&info)));
        if let Some(error) = info["error"].as_str() {
            if manual {
                self.report_error("update_check", error);
                self.toast = Some((Tone::Error, i18n::localize_error(error), Instant::now()));
            }
            return;
        }
        if info["available"] != true {
            if manual {
                self.toast(Tone::Success, t("tui.update.upToDate"));
            }
            return;
        }
        if !manual && self.prefs.skipped_update.as_deref() == info["version"].as_str() {
            return;
        }
        self.queue_modal(Modal::update(&info));
    }

    pub fn queue_modal(&mut self, m: Modal) {
        if self.modal.is_none() {
            self.modal_scroll = 0;
            self.modal = Some(m);
            self.focus = None;
        } else {
            self.modal_queue.push_back(m);
        }
    }

    pub fn show_modal(&mut self, m: Modal) {
        if let Some(open) = self.modal.take() {
            self.modal_queue.push_front(open);
        }
        self.modal_scroll = 0;
        self.modal = Some(m);
        self.focus = None;
    }

    pub fn close_modal(&mut self) {
        self.modal_scroll = 0;
        self.modal = self.modal_queue.pop_front();
        self.focus = None;
    }

    pub fn download_active(&self) -> bool {
        self.wiz.job_id.is_some()
            && self
                .wiz
                .progress
                .as_ref()
                .map(|p| p.finished.is_none())
                .unwrap_or(false)
    }

    pub fn request_quit(&mut self) {
        if self.download_active() {
            self.queue_modal(Modal::confirm(
                t("modals.close.title"),
                t("modals.close.body"),
                t("modals.close.yes"),
                t("modals.close.no"),
                true,
                Action::ForceQuit,
            ));
        } else {
            self.quit = true;
        }
    }

    pub async fn run(
        mut self,
        terminal: &mut Tui,
        mut rx: UnboundedReceiver<Msg>,
    ) -> std::io::Result<()> {
        let result = self.run_loop(terminal, &mut rx).await;
        self.shutdown().await;
        result
    }

    async fn run_loop(&mut self, terminal: &mut Tui, rx: &mut UnboundedReceiver<Msg>) -> std::io::Result<()> {
        self.startup();
        let mut events = EventStream::new();
        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        self.draw(terminal)?;
        while !self.quit {
            tokio::select! {
                ev = events.next() => match ev {
                    Some(Ok(ev)) => self.on_event(ev),
                    Some(Err(_)) | None => break,
                },
                msg = rx.recv() => {
                    if let Some(m) = msg {
                        self.on_msg(m);
                        let mut n = 0;
                        while let Ok(m) = rx.try_recv() {
                            self.on_msg(m);
                            n += 1;
                            if n > 2000 {
                                break;
                            }
                        }
                    }
                }
                _ = ticker.tick() => self.on_tick(),
            }
            self.journey_check();
            self.draw(terminal)?;
        }
        Ok(())
    }

    async fn shutdown(&mut self) {
        if let Some(props) = self.journey_final() {
            self.emit("ui_screen", Some(props));
        }
        let pending = self.dl_context.lock().is_ok_and(|context| context.is_some());
        if pending {
            let elapsed = self.wiz.progress.as_ref().map(|p| p.started.elapsed().as_secs()).unwrap_or_default();
            self.emit("download_abandoned", Some(serde_json::json!({
                "outcome": "abandoned", "via": "quit",
                "last_stage": if self.wiz.job_id.is_some() { "running_downloader" } else { "starting" },
                "duration_bucket": smd_core::services::diag::duration_bucket(elapsed),
            })));
        }
        self.telemetry_events.take();
        if self.download_active() {
            if let Some(job) = self.wiz.job_id.clone() {
                if self.quit {
                    let _ = smd_core::ops::download::cancel_before_exit(&self.sink, &self.core, &self.data_dir, job).await;
                } else {
                    let _ = smd_core::ops::download::interrupt_download(&self.sink, &self.core, &self.data_dir, job).await;
                }
            }
        }
        if let Some(worker) = self.telemetry_worker.take() {
            let _ = tokio::time::timeout(Duration::from_secs(3), worker).await;
        }
        if let Some(tel) = self.telemetry.clone() {
            let _ = tokio::time::timeout(Duration::from_secs(3), tel.end_session("quit")).await;
        }
    }

    fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Apply(f) => f(self),
            Msg::Event(channel, payload) => {
                if channel == DOWNLOAD_PROGRESS {
                    self.on_download_event(payload);
                } else if channel == EMU_DOWNLOAD_PROGRESS {
                    self.on_emu_download_event(payload);
                }
            }
        }
    }

    pub(super) fn redetect_steam(&mut self) {
        self.spawn(async {
            let result = tokio::task::spawn_blocking(smd_core::services::steam_library::detect_steam)
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            apply(move |app| match result {
                Ok(install) => {
                    app.steam_install = Some(install);
                    app.steam_error = None;
                }
                Err(e) => {
                    app.steam_install = None;
                    app.steam_error = Some(e);
                }
            })
        });
    }

    fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        if let Some((_, _, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(5) {
                self.toast = None;
            }
        }
        if let Some((_, _, at)) = &self.hist.banner {
            if at.elapsed() > Duration::from_secs(6) {
                self.hist.banner = None;
            }
        }
        self.autocomplete_tick();
        self.progress_tick();
        self.shutdown_tick();
        self.queue_tick();
        self.auto_start_tick();
        self.emu_search_tick();
    }

    fn draw(&mut self, terminal: &mut Tui) -> std::io::Result<()> {
        for _ in 0..2 {
            let mut cursor = None;
            terminal.draw(|f| {
                let area = f.area();
                let mut ctx = Ctx::new(self.focus, self.hover);
                ctx.follow_focus = !self.manual_scroll;
                self.render(f.buffer_mut(), area, &mut ctx);
                crate::ui::glyphs::apply(f.buffer_mut());
                cursor = ctx.cursor;
                self.ctx = ctx;
                if let Some(c) = cursor {
                    f.set_cursor_position(c);
                }
            })?;
            let valid = self
                .focus
                .map(|f| self.ctx.find(f).is_some())
                .unwrap_or(false);
            if valid {
                break;
            }
            let next = self
                .ctx
                .preferred_focus
                .filter(|f| self.ctx.find(*f).is_some())
                .or_else(|| self.ctx.focusables.first().map(|f| f.fid));
            if next == self.focus {
                break;
            }
            self.focus = next;
        }
        Ok(())
    }

    fn render(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        widgets::fill(buf, area, theme::base());
        if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
            let msg = i18n::tf(
                "tui.tooSmall",
                &[
                    ("w", &MIN_WIDTH),
                    ("h", &MIN_HEIGHT),
                    ("cw", &area.width),
                    ("ch", &area.height),
                ],
            );
            widgets::paragraph(buf, crate::ui::inset_h(area, 1), &msg, theme::warning());
            return;
        }
        let mut rest = area;
        let header = crate::ui::take_top(&mut rest, 3);
        let footer = crate::ui::take_bottom(&mut rest, 1);
        self.render_header(buf, header, ctx);
        let content = crate::ui::inset_h(
            Rect::new(
                rest.x,
                rest.y + 1,
                rest.width,
                rest.height.saturating_sub(1),
            ),
            2,
        );

        match self.page {
            Page::Wizard => match self.wiz.step {
                Step::Source => self.render_source(buf, content, ctx),
                Step::Select => self.render_select(buf, content, ctx),
                Step::Progress => self.render_progress(buf, content, ctx),
                Step::Shortcut => self.render_shortcut(buf, content, ctx),
                Step::SteamLibrary => self.render_steam_library(buf, content, ctx),
                Step::Emulator => self.render_emulator(buf, content, ctx),
            },
            Page::History => self.render_history(buf, content, ctx),
            Page::Settings => self.render_settings(buf, content, ctx),
        }

        self.render_footer(buf, footer, ctx);

        if self.modal.is_some() {
            ctx.begin_modal();
            self.render_modal(buf, area, ctx);
        }
        self.render_toast(buf, area);
    }

    fn render_header(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let th = theme::get();
        if th.truecolor {
            widgets::fill(
                buf,
                Rect::new(area.x, area.y, area.width, 2),
                Style::default().bg(th.surface),
            );
        }
        let title = "◆ Steam Manifest Downloader";
        let n = title.chars().count().max(2) as f32;
        let mut x = area.x + 2;
        for (i, ch) in title.chars().enumerate() {
            let style = Style::default()
                .fg(theme::gradient(i as f32 / (n - 1.0)))
                .add_modifier(Modifier::BOLD);
            buf.set_string(x, area.y, ch.to_string(), style);
            x += 1;
        }
        buf.set_string(x + 1, area.y, format!("v{}", VERSION), theme::muted());

        let tabs = [
            (Page::Wizard, t_key("tui.nav.download"), "F2"),
            (Page::History, t_key("tui.nav.history"), "F3"),
            (Page::Settings, t_key("tui.nav.settings"), "F4"),
        ];
        let mut items: Vec<(Option<Page>, String, &str)> =
            tabs.into_iter().map(|(p, l, k)| (Some(p), l, k)).collect();
        items.push((None, t("tui.nav.help"), "F1"));
        let widths: Vec<u16> = items
            .iter()
            .map(|(_, l, k)| widgets::width(l) + widgets::width(k) + 3)
            .collect();
        let total: u16 = widths.iter().sum::<u16>() + items.len() as u16;
        let mut nx = (area.x + area.width).saturating_sub(total + 1);
        for (i, (page, label, key)) in items.iter().enumerate() {
            let w = widths[i];
            let rect = Rect::new(nx, area.y, w, 1);
            let active = *page == Some(self.page);
            let hovered = ctx.is_hovered(rect);
            let style = if active {
                if th.truecolor {
                    Style::default()
                        .bg(th.accent)
                        .fg(th.on_accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(th.accent)
                        .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                }
            } else if hovered {
                theme::accent_bold()
            } else {
                theme::dim()
            };
            let key_style = if active { style } else { theme::muted() };
            buf.set_string(nx, area.y, " ", style);
            buf.set_string(nx + 1, area.y, key, key_style);
            buf.set_string(
                nx + 1 + widgets::width(key),
                area.y,
                format!(" {} ", label),
                style,
            );
            let action = match page {
                Some(p) => Action::Nav(*p),
                None => Action::Help,
            };
            ctx.click(rect, action);
            nx += w + 1;
        }

        let row = Rect::new(area.x + 2, area.y + 1, area.width.saturating_sub(4), 1);
        if self.page == Page::Wizard {
            self.render_steps(buf, row);
        } else {
            let label = match self.page {
                Page::History => t("modals.history.title"),
                _ => t("settings.title"),
            };
            buf.set_string(
                row.x,
                row.y,
                label,
                theme::text().add_modifier(Modifier::BOLD),
            );
        }
        let rule = Rect::new(area.x, area.y + 2, area.width, 1);
        buf.set_string(
            rule.x,
            rule.y,
            "─".repeat(rule.width as usize),
            theme::border(false),
        );
    }

    fn visible_steps(&self) -> Vec<(Step, String)> {
        let mut steps = vec![
            (Step::Source, t("steps.upload")),
            (Step::Select, t("steps.select")),
            (Step::Progress, t("steps.download")),
        ];
        if self.shortcut_supported {
            steps.push((Step::Shortcut, t("steps.shortcut")));
        }
        if self.steam_install.is_some() && (!self.shortcut_supported || self.wiz.step == Step::SteamLibrary || self.wiz.steam_done) {
            steps.push((Step::SteamLibrary, t("steps.steamLibrary")));
        }
        steps.push((Step::Emulator, t("steps.emulator")));
        steps
    }

    fn render_steps(&self, buf: &mut Buffer, row: Rect) {
        let steps = self.visible_steps();
        let current = steps.iter().position(|(s, _)| *s == self.wiz.step);
        let skipped = self
            .emu
            .as_ref()
            .is_some_and(|e| e.standalone || e.edit_mode);
        let mut spans: Vec<Span> = Vec::new();
        for (i, (_, label)) in steps.iter().enumerate() {
            let done = !skipped && current.is_some_and(|c| i < c);
            let active = current == Some(i);
            let (mark, style) = if active {
                (
                    format!(" {} ", i + 1),
                    theme::accent_bold().add_modifier(Modifier::REVERSED),
                )
            } else if done {
                (" ✓ ".to_string(), theme::success())
            } else {
                (format!(" {} ", i + 1), theme::muted())
            };
            spans.push(Span::styled(mark, style));
            let label_style = if active {
                theme::accent_bold()
            } else if done {
                theme::text()
            } else {
                theme::muted()
            };
            spans.push(Span::styled(format!(" {}", label), label_style));
            if i + 1 < steps.len() {
                spans.push(Span::styled(" ── ", theme::border(false)));
            }
        }
        widgets::line(buf, row, Line::from(spans));
    }

    fn footer_hints(&self) -> Vec<(&'static str, String)> {
        let mut hints = vec![("Tab", t("tui.keys.next")), ("Enter", t("tui.keys.select"))];
        if self.modal.is_some() {
            hints.push(("Esc", t("common.close")));
            return hints;
        }
        hints.push(("Esc", t("common.back")));
        match (self.page, self.wiz.step) {
            (Page::Wizard, Step::Select) => {
                hints.push(("Space", t("tui.keys.toggle")));
                hints.push(("a/n", t("tui.keys.allNone")));
                hints.push(("/", t("tui.keys.filter")));
            }
            (Page::Wizard, Step::Progress) if self.download_active() => {
                hints.push(("p", t("progress.pause")));
                hints.push(("c", t("common.cancel")));
            }
            (Page::History, _) => {
                hints.push(("r/d/o/e/x", t("tui.keys.historyActions")));
            }
            _ => {}
        }
        hints.push(("F1", t("tui.nav.help")));
        hints.push(("^Q", t("tui.keys.quit")));
        hints
    }

    fn render_footer(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let t = theme::get();
        if t.truecolor {
            widgets::fill(buf, area, Style::default().bg(t.surface));
        }
        let mut x = area.x + 1;
        let end = area.x + area.width;
        for (key, label) in self.footer_hints() {
            let kw = widgets::width(key) + 2;
            let lw = widgets::width(&label) + 1;
            if x + kw + lw + 2 > end {
                break;
            }
            let key_style = if t.truecolor {
                Style::default()
                    .bg(t.surface_hi)
                    .fg(t.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                theme::accent_bold()
            };
            buf.set_string(x, area.y, format!(" {} ", key), key_style);
            buf.set_string(x + kw, area.y, format!(" {}", label), theme::dim());
            let rect = Rect::new(x, area.y, kw + lw, 1);
            match key {
                "F1" => ctx.click(rect, Action::Help),
                "^Q" => ctx.click(rect, Action::Quit),
                "Esc" => ctx.click(rect, Action::CloseModal),
                _ => {}
            }
            x += kw + lw + 2;
        }
    }

    fn render_toast(&self, buf: &mut Buffer, area: Rect) {
        let Some((tone, msg, _)) = &self.toast else {
            return;
        };
        let width = (widgets::width(msg) + 6)
            .min(area.width.saturating_sub(4))
            .max(20);
        let lines = widgets::wrap(msg, width.saturating_sub(6));
        let h = (lines.len() as u16 + 2).min(6);
        let rect = Rect::new(
            area.x + area.width - width - 2,
            area.y + area.height - h - 2,
            width,
            h,
        );
        widgets::fill(buf, rect, theme::surface());
        let inner = widgets::card(buf, rect, None, true);
        let t = theme::get();
        if t.truecolor {
            widgets::fill(buf, inner, theme::surface());
        }
        widgets::status(
            buf,
            Rect::new(
                inner.x + 1,
                inner.y,
                inner.width.saturating_sub(2),
                inner.height,
            ),
            *tone,
            msg,
            self.tick,
        );
    }
}

fn t_key(key: &str) -> String {
    t(key)
}

pub fn hint(buf: &mut Buffer, area: Rect, text: &str) -> u16 {
    widgets::paragraph(buf, area, text, theme::muted())
}
