use super::*;
use std::io::Write;

#[derive(Serialize, Deserialize)]
struct Record {
    #[serde(default)]
    origin: Option<Origin>,
    #[serde(default)]
    ts: Option<i64>,
    thread: String,
    location: String,
    message: String,
    #[serde(default)]
    recovered: bool,
}

impl Record {
    fn into_batch(self, reporter: &Origin) -> QueuedBatch {
        let kind = if self.origin.is_none() {
            "legacy_panic"
        } else if self.recovered {
            "renderer_recovered"
        } else if self.thread == "main" {
            "crash"
        } else {
            "worker_panic"
        };
        let mut event = Event::new(kind).with_props(serde_json::json!({
            "source": "panic",
            "thread": self.thread,
            "location": self.location,
            "message": self.message,
        }));
        if let Some(ts) = self.ts {
            event.ts = ts;
        }
        QueuedBatch::from_origin(self.origin.as_ref().unwrap_or(reporter), vec![event])
    }
}

fn lock(dir: &Path) -> Option<std::fs::File> {
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(dir.join("telemetry_crash.lock"))
        .ok()?;
    file.try_lock().ok()?;
    Some(file)
}

fn read(dir: &Path) -> Vec<Record> {
    std::fs::read(dir.join(CRASH_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(dir: &Path, records: &[Record]) -> std::io::Result<()> {
    if records.is_empty() {
        return std::fs::remove_file(dir.join(CRASH_FILE));
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&serde_json::to_vec(records)?)?;
    tmp.persist(dir.join(CRASH_FILE))?;
    Ok(())
}

impl Telemetry {
    pub fn install_crash_hook(&self) {
        let dir = self.app_data_dir.clone();
        let origin = self.origin.clone();
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Some(_guard) = lock(&dir) {
                let mut records = read(&dir);
                if records.len() < CRASH_CAP {
                    let message = info
                        .payload()
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                        .unwrap_or_default();
                    let location = info
                        .location()
                        .map(|l| format!("{}:{}", l.file(), l.line()))
                        .unwrap_or_default();
                    records.push(Record {
                        origin: Some((*origin).clone()),
                        ts: Some(chrono::Utc::now().timestamp()),
                        thread: if std::thread::current().name() == Some("main") {
                            "main"
                        } else {
                            "worker"
                        }
                        .into(),
                        location: sanitize_location(&location),
                        message: sanitize_message(message),
                        recovered: false,
                    });
                    let _ = save(&dir, &records);
                }
            }
            previous(info);
        }));
    }

    pub fn mark_renderer_recovered(&self) {
        let Some(_guard) = lock(&self.app_data_dir) else { return };
        let mut records = read(&self.app_data_dir);
        if let Some(record) = records.iter_mut().rev().find(|r| {
            r.origin
                .as_ref()
                .is_some_and(|o| o.session_id == self.origin.session_id)
                && r.thread == "main"
                && r.message.starts_with("Failed to create staging buffer for ")
        }) {
            record.recovered = true;
            let _ = save(&self.app_data_dir, &records);
        }
    }

    pub(super) async fn stage_crashes(&self) {
        if !self.app_data_dir.join(CRASH_FILE).is_file() {
            return;
        }
        let _delivery = self.delivery.lock().await;
        let Some(_guard) = lock(&self.app_data_dir) else { return };
        let mut records = read(&self.app_data_dir);
        while let Some(record) = records.pop() {
            if self.queue_payload(record.into_batch(&self.origin)).await.is_err() {
                break;
            }
            if save(&self.app_data_dir, &records).is_err() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn renderer_recovery_only_marks_the_matching_session() {
        let root = tempfile::tempdir().unwrap();
        let tel = Telemetry::new(root.path().into(), "2.0.3".into(), "stable".into(), "gui");
        let other = Telemetry::new(root.path().into(), "2.0.3".into(), "stable".into(), "gui");
        let report = |origin: &Origin| Record {
            origin: Some(origin.clone()),
            thread: "main".into(),
            location: "renderer.rs:1095".into(),
            message: "Failed to create staging buffer for index data.".into(),
            ts: Some(1234567890),
            recovered: false,
        };
        save(root.path(), &[report(&tel.origin), report(&other.origin)]).unwrap();
        tel.mark_renderer_recovered();
        let kinds: Vec<_> = read(root.path())
            .into_iter()
            .map(|r| r.into_batch(&other.origin).events.remove(0).kind)
            .collect();
        assert_eq!(kinds, ["renderer_recovered", "crash"]);
    }
}
