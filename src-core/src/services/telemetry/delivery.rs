use super::*;

impl QueuedBatch {
    pub(super) fn from_origin(origin: &Origin, events: Vec<Event>) -> Self {
        Self {
            session_id: origin.session_id.clone(),
            app_version: origin.app_version.clone(),
            channel: Some(origin.channel.clone()),
            frontend: Some(origin.frontend.clone()),
            package: Some(origin.package.clone()),
            events,
        }
    }
}

impl Telemetry {
    async fn build_payload(&self, events: &[Event], replay: Option<&QueuedBatch>) -> serde_json::Value {
        let install_id = ensure_installation_id(&self.app_data_dir).await;
        let inner = self.inner.lock().await;
        let (session_id, app_version) = replay
            .map(|batch| (&batch.session_id, &batch.app_version))
            .unwrap_or((&self.origin.session_id, &self.origin.app_version));
        let mut payload = serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "installation_id": install_id,
            "session_id": session_id,
            "app_version": app_version,
            "channel": replay.and_then(|b| b.channel.as_deref()).unwrap_or(&self.origin.channel),
            "frontend": replay.and_then(|b| b.frontend.as_deref()).unwrap_or(&self.origin.frontend),
            "package": replay.and_then(|b| b.package.as_deref()).unwrap_or(&self.origin.package),
            "locale": inner.locale,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "events": events,
        });
        if replay.is_some() {
            payload["replay"] = serde_json::json!(true);
        }
        payload
    }

    pub(super) async fn send_batch(&self, events: Vec<Event>) -> bool {
        let payload = self.build_payload(&events, None).await;
        if self.send_payload(&payload).await.is_ok() {
            return true;
        }
        let batch = QueuedBatch::from_origin(&self.origin, events);
        let _ = self.queue_payload(batch).await;
        false
    }

    async fn send_payload(&self, payload: &serde_json::Value) -> Result<(), ()> {
        let body = serde_json::to_vec(payload).map_err(|_| ())?;
        let pubkey = PublicKey::from(SERVER_PUBLIC_KEY);
        let sealed = DryocBox::seal_to_vecbox(&body, &pubkey).map_err(|_| ())?;
        let ciphertext = sealed.to_vec();

        let resp = self
            .http
            .post(ENDPOINT_URL)
            .header("Content-Type", "application/octet-stream")
            .body(ciphertext)
            .send()
            .await
            .map_err(|_| ())?;
        if !resp.status().is_success() {
            return Err(());
        }
        Ok(())
    }

    fn queue_path(&self) -> PathBuf {
        self.app_data_dir.join(QUEUE_FILE)
    }

    async fn read_queue(&self) -> Vec<QueuedBatch> {
        let Ok(bytes) = fs::read(self.queue_path()).await else {
            return Vec::new();
        };
        parse_queue(&bytes)
    }

    async fn write_queue(&self, batches: &[QueuedBatch]) -> Result<(), ()> {
        let path = self.queue_path();
        if batches.iter().all(|b| b.events.is_empty()) {
            let _ = fs::remove_file(&path).await;
            return Ok(());
        }
        let serialized = serde_json::to_vec(batches).map_err(|_| ())?;
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent).await;
        }
        tokio::task::spawn_blocking(move || {
            use std::io::Write;
            let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or(())?).map_err(|_| ())?;
            file.write_all(&serialized).map_err(|_| ())?;
            file.persist(path).map_err(|_| ())?;
            Ok(())
        })
        .await
        .map_err(|_| ())?
    }

    pub(super) async fn queue_payload(&self, batch: QueuedBatch) -> Result<(), ()> {
        let mut queued = self.read_queue().await;
        match queued
            .iter_mut()
            .find(|b| b.session_id == batch.session_id && b.app_version == batch.app_version)
        {
            Some(existing) => existing.events.extend(batch.events),
            None => queued.push(batch),
        }
        cap_queue(&mut queued, QUEUE_CAP);
        self.write_queue(&queued).await
    }

    pub(super) async fn retry_queue(&self) {
        let mut queued = self.read_queue().await;
        let terminal = matches!(self.origin.frontend.as_str(), "tui" | "cli");
        queued.retain(|batch| !batch.events.is_empty());
        while let Some(batch) = queued.first_mut() {
            let take = batch.events.len().min(REPLAY_BATCH);
            let payload = self.build_payload(&batch.events[..take], Some(batch)).await;
            if self.send_payload(&payload).await.is_err() {
                return;
            }
            batch.events.drain(..take);
            if batch.events.is_empty() {
                queued.remove(0);
            }
            if self.write_queue(&queued).await.is_err() || terminal {
                return;
            }
        }
    }
}

pub(super) fn parse_queue(bytes: &[u8]) -> Vec<QueuedBatch> {
    if let Ok(batches) = serde_json::from_slice::<Vec<QueuedBatch>>(bytes) {
        return batches;
    }
    match serde_json::from_slice::<Vec<Event>>(bytes) {
        Ok(events) if !events.is_empty() => vec![QueuedBatch {
            session_id: String::new(),
            app_version: String::new(),
            frontend: None,
            channel: None,
            package: None,
            events,
        }],
        _ => Vec::new(),
    }
}

pub(super) fn cap_queue(batches: &mut Vec<QueuedBatch>, cap: usize) {
    let mut total: usize = batches.iter().map(|b| b.events.len()).sum();
    while total > cap {
        let Some(first) = batches.first_mut() else {
            break;
        };
        let drop = first.events.len().min(total - cap);
        first.events.drain(..drop);
        total -= drop;
        if first.events.is_empty() {
            batches.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn replay_preserves_the_original_client_and_job_pair() {
        let root = tempfile::tempdir().unwrap();
        let settings = settings_service::Settings {
            installation_id: "fixture".into(),
            ..Default::default()
        };
        std::fs::write(
            root.path().join("settings.json"),
            serde_json::to_vec(&settings).unwrap(),
        )
        .unwrap();
        let tel = Telemetry::new(root.path().into(), "2.0.2".into(), "dev".into(), "gui");
        for kind in ["download_started", "download_completed"] {
            tel.queue_payload(QueuedBatch {
                session_id: "one".into(),
                app_version: "2.0.1".into(),
                frontend: Some("cli".into()),
                channel: Some("stable".into()),
                package: Some("binary".into()),
                events: vec![Event::new(kind).with_props(serde_json::json!({"job":"0123456789abcdef"}))],
            })
            .await
            .unwrap();
        }
        let queued = tel.read_queue().await;
        assert_eq!(queued.len(), 1);
        let batch = &queued[0];
        let payload = tel.build_payload(&batch.events, Some(batch)).await;
        assert_eq!(payload["frontend"], "cli");
        assert_eq!(payload["channel"], "stable");
        assert_eq!(payload["session_id"], "one");
        assert_eq!(payload["app_version"], "2.0.1");
        assert_eq!(payload["events"][0]["kind"], "download_started");
        assert_eq!(payload["events"][1]["kind"], "download_completed");
        assert_eq!(
            payload["events"][0]["props"]["job"],
            payload["events"][1]["props"]["job"]
        );
    }

    #[tokio::test]
    async fn panic_replay_uses_the_original_session_and_does_not_duplicate_reports() {
        let root = tempfile::tempdir().unwrap();
        let tel = Telemetry::new(root.path().into(), "2.0.3".into(), "dev".into(), "gui");
        let settings = settings_service::Settings {
            installation_id: "fixture".into(),
            ..Default::default()
        };
        std::fs::write(root.path().join("settings.json"), serde_json::to_vec(&settings).unwrap()).unwrap();
        let origin = serde_json::json!({
            "session_id":"previous", "app_version":"2.0.2", "channel":"stable",
            "frontend":"tui", "package":"binary"
        });
        let path = root.path().join(CRASH_FILE);
        let reports = serde_json::json!([
            {"origin":origin, "thread":"main", "location":"buffer.rs:251", "message":"invalid index", "ts":1234567890},
            {"origin":origin, "thread":"worker", "location":"worker.rs:50", "message":"task failed", "ts":1234567880},
            {"source":"panic", "thread":"main", "location":"old.rs:1", "message":"legacy"}
        ]);
        std::fs::write(&path, serde_json::to_vec(&reports).unwrap()).unwrap();
        if env_consent() != Some(true) {
            tel.emit(Event::new("app_start")).await;
            assert!(path.exists());
            assert!(tel.read_queue().await.is_empty());
        }
        tel.stage_crashes().await;
        tel.stage_crashes().await;
        assert!(!path.exists());
        let queued = tel.read_queue().await;
        assert_eq!(queued.len(), 2);
        let batch = queued.iter().find(|b| b.session_id == "previous").unwrap();
        let payload = tel.build_payload(&batch.events, Some(batch)).await;
        assert_eq!(payload["installation_id"], "fixture");
        assert_eq!(payload["session_id"], "previous");
        assert_eq!(payload["app_version"], "2.0.2");
        assert_eq!(payload["channel"], "stable");
        assert_eq!(payload["frontend"], "tui");
        assert_eq!(payload["package"], "binary");
        assert_eq!(payload["replay"], true);
        assert_eq!(batch.events.len(), 2);
        let crash = batch.events.iter().find(|e| e.kind == "crash").unwrap();
        assert_eq!(crash.ts, 1234567890);
        assert_eq!(crash.props["location"], "buffer.rs:251");
        assert!(batch.events.iter().any(|e| e.kind == "worker_panic"));
        let legacy = queued.iter().find(|b| b.session_id == tel.origin.session_id).unwrap();
        assert_eq!(legacy.events.len(), 1);
        assert_eq!(legacy.events[0].kind, "legacy_panic");
    }

    #[test]
    fn reads_batches_from_before_client_metadata_was_added() {
        let batches =
            parse_queue(br#"[{"session_id":"one","app_version":"2.0.1","events":[{"kind":"app_start","ts":1}]}]"#);
        assert_eq!(batches.len(), 1);
        assert!(batches[0].frontend.is_none() && batches[0].channel.is_none());
    }
}
