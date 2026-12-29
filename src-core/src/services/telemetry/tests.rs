use super::*;

#[test]
fn keeps_only_known_screen_fields() {
    let mut props = serde_json::json!({
        "screen": "select",
        "next": "depot-1234",
        "dwell_s": 999999,
        "clicks": { "select.btnDownload": 2, "Spielname mit Leerzeichen": 1 },
        "dead": { "depot-221-name": 3 },
        "text": "should go",
    });
    if let serde_json::Value::Object(map) = &mut props {
        sanitize_screen(map);
    }
    assert_eq!(props["screen"], "select");
    assert_eq!(props["next"], "depot-n");
    assert_eq!(props["dwell_s"], 86_400);
    assert_eq!(props["clicks"], serde_json::json!({ "select.btnDownload": 2 }));
    assert_eq!(props["dead"], serde_json::json!({ "depot-n-name": 3 }));
    assert!(props.get("text").is_none());
}

#[test]
fn crash_messages_lose_paths_quotes_and_numbers() {
    let msg = sanitize_message(
        "called `Result::unwrap()` on an `Err` value: Os { code: 2, message: \"No such file\" } at C:\\Users\\bob\\x.txt\nsecond line",
    );
    assert!(!msg.contains("bob"));
    assert!(!msg.contains("No such file"));
    assert!(!msg.contains("second"));
    assert!(msg.contains("code: N,"));
}

#[test]
fn crash_locations_keep_only_the_project_path() {
    assert_eq!(
        sanitize_location("/home/bob/build/src-core/src/ops/download.rs:812"),
        "src-core/src/ops/download.rs:812"
    );
    assert_eq!(sanitize_location("D:\\a\\smd\\smd\\src-gui\\src\\app\\logic\\select.rs:40:9"), "src-gui/src/app/logic/select.rs:40");
    assert_eq!(
        sanitize_location("C:\\Users\\bob\\.cargo\\registry\\src\\index.crates.io-6f17d22bba15001f\\tokio-1.40.0\\src\\rt.rs:55"),
        "tokio-1.40.0/src/rt.rs:55"
    );
    assert_eq!(
        sanitize_location("/rustc/1a2b3c4d/library/core/src/option.rs:1234:5"),
        "option.rs:1234"
    );
}

#[test]
fn error_keys_are_plain_labels() {
    let props = sanitize_props(
        "error_shown",
        serde_json::json!({ "key": "backend.noSources", "area": "C:/Users/bob" }),
    );
    assert_eq!(props["key"], "backend.noSources");
    assert_eq!(props["area"], "unmatched");
}

#[test]
fn language_switches_only_carry_language_codes() {
    assert!(is_safe_kind("language_switched"));
    let props = sanitize_props("language_switched", serde_json::json!({ "from": "de", "to": "C:/Users/bob" }));
    assert_eq!(props["from"], "de");
    assert_eq!(props["to"], "unmatched");
}

#[test]
fn old_queues_are_still_read_and_the_cap_drops_the_oldest() {
    let legacy = serde_json::to_vec(&vec![Event::new("app_start"), Event::new("search_performed")]).unwrap();
    let mut batches = parse_queue(&legacy);
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].events.len(), 2);
    batches.push(QueuedBatch {
        session_id: "b".into(),
        app_version: "1".into(),
        frontend: None,
        channel: None,
        package: None,
        events: vec![Event::new("download_started")],
    });
    cap_queue(&mut batches, 2);
    assert_eq!(batches.iter().map(|b| b.events.len()).sum::<usize>(), 2);
    assert_eq!(batches[0].events[0].kind, "search_performed");
}

#[test]
fn only_abandoned_markers_are_consumed_and_invalid_job_ids_stay_local() {
    let dir = std::env::temp_dir().join(format!("smd-marker-{}", Uuid::new_v4()));
    let live = ActiveDownload::start(&dir, "live", serde_json::json!({"step":"keys"}));
    let mut abandoned = ActiveDownload::start(&dir, "abandoned", serde_json::json!({
        "step":"download", "job":"0123456789abcdef", "path":"private-dir",
    }));
    drop(abandoned.file.take());
    drop(abandoned);
    let mut old = ActiveDownload::start(&dir, "old", serde_json::json!({"step":"keys","job":"private-dir"}));
    drop(old.file.take());
    drop(old);
    let mut found = take_interrupted(&dir);
    found.sort_by_key(|event| event["step"].as_str().unwrap().to_string());
    assert_eq!(found, vec![
        serde_json::json!({"step":"download","job":"0123456789abcdef"}),
        serde_json::json!({"step":"keys"}),
    ]);
    assert!(marker_path(&dir, "live").exists());
    assert!(take_interrupted(&dir).is_empty());
    drop(live);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn interrupted_downloads_are_reported_once() {
    let dir = std::env::temp_dir().join(format!("smd-tel-active-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut marker = ActiveDownload::start(&dir, "job1", serde_json::json!({ "engine": "native" }));
    marker.step("download");
    assert!(take_interrupted(&dir).is_empty());
    drop(marker.file.take());
    drop(marker);
    let found = take_interrupted(&dir);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["step"], "download");
    assert!(take_interrupted(&dir).is_empty());
    {
        let _done = ActiveDownload::start(&dir, "job2", serde_json::json!({}));
    }
    assert!(take_interrupted(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sessions_report_open_and_focused_minutes() {
    let dir = std::env::temp_dir().join(format!("smd-tel-session-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let tel = Telemetry::new(dir.clone(), "1.0.0".into(), "dev-local".into(), "gui");
    {
        let mut inner = tel.inner.lock().await;
        inner.started -= Duration::from_secs(30 * 60);
    }
    tel.set_focused(true).await;
    {
        let mut inner = tel.inner.lock().await;
        inner.focused_since = inner.focused_since.map(|t| t - Duration::from_secs(10 * 60));
    }
    tel.set_focused(false).await;
    let props = tel.inner.lock().await.session_props(&dir);
    assert_eq!(props["uptime_min"], 30);
    assert_eq!(props["active_min"], 10);
    assert_eq!(props["downloading"], false);
    let cli = Telemetry::new(dir.clone(), "1.0.0".into(), "dev-local".into(), "cli");
    assert!(cli.inner.lock().await.session_props(&dir).get("active_min").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn diagnostic_id_is_short_and_upper_case() {
    assert_eq!(diagnostic_id("3f2a9c1e-77aa-4b4b-9c3d-000000000000"), "3F2A9C1E");
}

#[test]
fn cancel_feedback_only_accepts_a_known_reason_for_a_cancelled_job() {
    for reason in ["slow", "stalled", "selection", "later", "other", "", "/home/name/file"] {
        for outcome in ["cancelled", "complete", "failed"] {
            let props = sanitize_props("download_completed", serde_json::json!({
                "cancel_reason":reason, "outcome":outcome
            }));
            assert_eq!(props.get("cancel_reason").is_some(),
                outcome == "cancelled" && !reason.is_empty() && !reason.contains('/'));
        }
    }
}
