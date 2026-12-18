use smd_core::ops::{download::DownloadConfig, updater};
use smd_core::services::{download_queue, embedded_tools, history, install_state, settings};
use std::fs;

#[tokio::test]
async fn upgrade_preserves_the_legacy_profile_and_removes_saved_secrets() {
    let dir = std::env::temp_dir().join(format!("smd-upgrade-{}", uuid::Uuid::new_v4()));
    let game = dir.join("Game");
    fs::create_dir_all(&game).unwrap();
    for (destination, bytes) in [
        (
            dir.join("settings.json"),
            include_str!("fixtures/1.5.0/settings.json"),
        ),
        (
            dir.join("history.json"),
            include_str!("fixtures/1.5.0/history.json"),
        ),
        (
            dir.join("download_queue.json"),
            include_str!("fixtures/1.5.0/download_queue.json"),
        ),
        (
            game.join(".smd-depot-481.json"),
            include_str!("fixtures/1.5.0/install.json"),
        ),
        (
            game.join(".smd-depot-481.resume.json"),
            include_str!("fixtures/1.5.0/resume.json"),
        ),
    ] {
        fs::write(destination, bytes).unwrap();
    }

    let mut prefs = settings::seed_defaults_if_needed(&dir).await;
    assert!(updater::is_newer_version("1.5.0", "2.0.0"));
    assert!(updater::should_show_whats_new(
        &prefs.last_seen_version,
        "2.0.0",
        false
    ));
    prefs.last_seen_version = "2.0.0".into();
    prefs.telemetry_consent = settings::TelemetryConsent::Declined;
    settings::save_settings(&dir, &prefs).await.unwrap();
    for version in ["2.0.0", env!("CARGO_PKG_VERSION")] {
        if version != "2.0.0" {
            let mut profile = settings::load_settings(&dir).await;
            assert!(updater::should_show_whats_new(
                &profile.last_seen_version,
                version,
                false
            ));
            profile.last_seen_version = version.into();
            settings::save_settings(&dir, &profile).await.unwrap();
        }
        let prefs = settings::load_settings(&dir).await;
        assert_eq!(prefs.last_seen_version, version);
        assert!(!updater::should_show_whats_new(
            &prefs.last_seen_version,
            version,
            false
        ));
        assert_eq!(
            prefs.telemetry_consent,
            settings::TelemetryConsent::Declined
        );
        assert_eq!(prefs.language, "de");
        assert_eq!(prefs.game_language, "german");
        assert_eq!(prefs.download_location, "Games");
        assert_eq!(prefs.download_speed_limit, "8 MB/s");
        assert_eq!(prefs.depot_sources, ["https://example.invalid/"]);
        assert_eq!(prefs.native_chunk_concurrency, 8);
        assert_eq!(prefs.use_native_downloader, !embedded_tools::AVAILABLE);
        assert!(prefs.cancel_keep_files);
        assert_eq!(
            prefs.telemetry_behavior,
            settings::TelemetryConsent::Pending
        );

        let saved = history::load_history(&dir).await;
        assert_eq!(saved.entries.len(), 2);
        assert_eq!(saved.entries[0].status, "cancelled_resumable");
        assert_eq!(saved.entries[1].status, "complete");
        assert_eq!(saved.entries[1].size_bytes, Some(1234));
        let queue = download_queue::load(&dir).await;
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].id, "next");
        let payload = saved.entries[0].resume_payload.as_ref().unwrap();
        assert_eq!(&queue[0].config, payload);
        let config: DownloadConfig = serde_json::from_value(payload.clone()).unwrap();
        assert_eq!(config.app_id, "480");
        assert_eq!(config.depots[0].depot_id, "481");
        assert_eq!(config.depots[0].manifest_id, "777");
        assert!(!config.uses_account());
        config.validate_manifests(false).unwrap();
        assert!(config.manifest_hub_api_key.is_none());
        let records = install_state::installed(&game);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].files, ["data.bin"]);
        assert_eq!(records[0].manifest_id, "777");
    }
    for name in ["history.json", "download_queue.json"] {
        let bytes = fs::read_to_string(dir.join(name)).unwrap();
        assert!(!bytes.contains("dummy-for-migration"));
    }
    fs::remove_dir_all(dir).unwrap();
}
