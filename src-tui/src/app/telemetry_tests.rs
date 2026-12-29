use super::*;
use serde_json::json;

#[tokio::test]
async fn closing_while_starting_records_one_matching_end_and_preserves_order() {
    let dir = std::env::temp_dir().join(format!("smd-tui-{}", uuid::Uuid::new_v4()));
    let (mut app, _) = App::new(dir.clone()).await;
    let (tx, mut rx) = unbounded_channel();
    app.telemetry_events = Some(tx);
    app.emit("download_started", Some(json!({"mode":"repair"})));
    app.shutdown().await;
    let start = rx.recv().await.unwrap();
    let end = rx.recv().await.unwrap();
    assert_eq!(start.kind, "download_started");
    assert_eq!(end.kind, "download_abandoned");
    assert_eq!(end.props["last_stage"], "starting");
    assert_eq!(end.props["mode"], "repair");
    assert!(start.props["job"].is_string());
    assert_eq!(start.props["job"], end.props["job"]);
    assert!(rx.try_recv().is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn manual_update_failure_is_not_an_up_to_date_notification() {
    let dir = std::env::temp_dir().join(format!("smd-updates-{}", uuid::Uuid::new_v4()));
    let (mut app, _) = App::new(dir.clone()).await;
    let (tx, mut rx) = unbounded_channel();
    app.telemetry_events = Some(tx);
    app.on_update_checked(
        Ok(json!({"available":false,"error":"private","failClass":"timeout"})),
        true,
    );
    assert!(matches!(app.toast, Some((Tone::Error, _, _))));
    let event = rx.recv().await.unwrap();
    assert_eq!(
        event.props,
        json!({"available":false,"failed":true,"fail_class":"timeout"})
    );
    assert_eq!(rx.recv().await.unwrap().props["area"], "update_check");
    app.on_update_checked(Ok(json!({"available":false})), true);
    assert!(matches!(app.toast, Some((Tone::Success, _, _))));
    app.on_update_checked(Err("raw backend error".into()), true);
    assert!(matches!(app.toast, Some((Tone::Error, _, _))));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn terminal_cancellation_keeps_the_original_job_and_optional_reason() {
    let dir = std::env::temp_dir().join(format!("smd-cancel-{}", uuid::Uuid::new_v4()));
    let (mut app, _) = App::new(dir.clone()).await;
    let (tx, mut rx) = unbounded_channel();
    app.telemetry_events = Some(tx);
    app.emit("download_started", Some(json!({"mode":"new","engine":"native"})));
    let start = rx.recv().await.unwrap();
    let mut progress = state::ProgressState::new(&[], true);
    progress.cancel_reason = Some("slow");
    app.wiz.progress = Some(progress);
    app.wiz.job_id = Some("fixture".into());
    app.on_download_event(json!({"type":"cancelled","jobId":"fixture","step":"cancelled_kept",
        "diag":{"outcome":"cancelled","keep_files":true,"network_stalls":"1","chunk_retries":"2"}}));
    let end = rx.recv().await.unwrap();
    assert_eq!(end.kind, "download_completed");
    assert_eq!(end.props["job"], start.props["job"]);
    assert_eq!(end.props["cancel_reason"], "slow");
    assert_eq!(end.props["network_stalls"], "1");
    assert_eq!(end.props["chunk_retries"], "2");
    assert_eq!(end.props["keep_files"], true);
    std::fs::remove_dir_all(dir).unwrap();
}
