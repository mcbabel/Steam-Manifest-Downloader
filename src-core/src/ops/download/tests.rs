use super::native::{manifest_can_help, prepare_native_depot, retryable_depot_error};
use super::*;

mod native_depot_prepare_tests {
    use super::*;

    fn run(id: &str, manifest: &str) -> DepotRunConfig {
        DepotRunConfig {
            depot_id: id.to_string(),
            manifest_id: manifest.to_string(),
            display_name: None,
        }
    }

    fn info(id: u64, key: Option<&str>) -> DepotInfo {
        DepotInfo {
            depot_id: id,
            depot_key: key.map(str::to_string),
            manifest_id: None,
            size_bytes: None,
        }
    }

    #[test]
    fn retries_keep_the_original_failure_instead_of_asking_for_an_api_key() {
        for error in [
            "GetServersForSteamPipe failed: no response",
            "Steam CDN server discovery timed out",
            "no CDN servers returned by Steam",
            "Manifest not found: 481_77.manifest (HTTP 503 Service Unavailable)",
            "manifest CDN request failed: connection reset",
        ] {
            assert!(retryable_depot_error(error), "{error}");
            assert!(!manifest_can_help(error), "{error}");
        }
        for error in [
            "chunk decode failed: corrupt data",
            "GetCDNAuthToken failed: AccessDenied",
            "GetCDNAuthToken failed: FileNotFound",
            "GetCDNAuthToken failed: NoMatchingURL",
            "GetCDNAuthToken failed: RateLimitExceeded",
            "write failed: disk full",
            "depot 481 has no key",
            "ManifestHub API error for depot 481: 429",
            "cancelled",
        ] {
            assert!(!retryable_depot_error(error), "{error}");
            assert!(!manifest_can_help(error), "{error}");
        }
        assert!(manifest_can_help("Manifest not found: 481_77.manifest (HTTP 404 Not Found)"));
    }

    #[test]
    fn only_count_depots_without_a_supplied_key() {
        let cfg: DownloadConfig = serde_json::from_value(serde_json::json!({
            "mainAppId":"10","selectedDepots":[
                {"depotId":"11","manifestId":"1","depotKey":"a"},
                {"depotId":"12","manifestId":"2","depotKey":"  "},
                {"depotId":"13","manifestId":"3"},
                {"depotId":"14","manifestId":"4"}
            ],
            "keyVdfKeys":{"12":"b","13":" "}
        })).unwrap();
        assert_eq!(cfg.keyless_bucket(), "2");
        assert_eq!(cfg.depots[1].input_key(cfg.key_vdf_keys.as_ref()), Some("b"));
        assert_eq!(depot_list_preview(&["1","2","3","4","5","6"]), "1, 2, 3, 4, 5, …");
    }

    #[test]
    fn validate_the_effective_manifest_before_starting_a_job() {
        let mut cfg: DownloadConfig = serde_json::from_value(serde_json::json!({
            "mainAppId":"10","selectedDepots":[{"depotId":"11","manifestId":"N/A"}]
        })).unwrap();
        let err = validate_download_ids(&cfg).unwrap_err();
        assert_eq!(diag::start_failure(&err)["fail_class"], "invalid_manifest_id");
        cfg.use_account = true;
        assert!(validate_download_ids(&cfg).is_ok());
        assert!(cfg.validate_manifests(false).is_err());
        cfg.depots[0].uploaded_manifest_path = Some("local.manifest".into());
        assert!(validate_download_ids(&cfg).is_err());
        cfg.depots[0].custom_manifest_id = Some(u64::MAX.to_string());
        assert!(validate_download_ids(&cfg).is_ok());
        cfg.use_account = false;
        assert!(validate_download_ids(&cfg).is_ok());
        cfg.depots[0].manifest_id = "123".into();
        for bad in ["0", "", "N/A", "18446744073709551616", "+12", "12/34"] {
            cfg.depots[0].custom_manifest_id = Some(bad.into());
            assert!(validate_download_ids(&cfg).is_err());
        }
    }

    #[test]
    fn reject_invalid_ids_before_filesystem_or_network_work() {
        for (app, depot) in [("0", "1"), ("1", "0"), ("1", "4294967296"), ("wrong", "1")] {
            let config: DownloadConfig = serde_json::from_value(serde_json::json!({
                "mainAppId":app, "selectedDepots":[{"depotId":depot,"manifestId":"1"}]
            })).unwrap();
            assert!(validate_download_ids(&config).is_err());
        }
        let config: DownloadConfig = serde_json::from_value(serde_json::json!({
            "mainAppId":"1", "selectedDepots":[], "telemetryJob":"0123456789abcdef"
        })).unwrap();
        assert!(validate_download_ids(&config).is_err());
        assert!(serde_json::to_value(config).unwrap().get("telemetryJob").is_none());
    }

    #[test]
    fn a_depot_without_key_is_an_error_for_that_depot_only() {
        let infos = vec![info(481, Some(&"ab".repeat(32))), info(482, None)];
        assert!(prepare_native_depot(&run("481", "1"), &infos).is_ok());
        let err = prepare_native_depot(&run("482", "2"), &infos).unwrap_err();
        assert!(err.contains("482"));
        assert!(prepare_native_depot(&run("483", "3"), &infos).is_err());
        assert!(prepare_native_depot(&run("481", "N/A"), &infos).is_err());
    }
}

mod update_install_tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("smd-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("depots/481/sub")).unwrap();
        dir
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn update_removes_files_dropped_by_the_new_version() {
        let work = tmp("update");
        let depot = work.join("depots/481");
        for f in ["game.exe", "sub/old.pak", "save.dat"] {
            std::fs::write(depot.join(f), b"x").unwrap();
        }
        std::fs::write(work.join("481_100.manifest"), b"old").unwrap();
        let old = install_state::DepotInstall {
            depot_id: "481".into(),
            manifest_id: "100".into(),
            files: s(&["game.exe", "sub/old.pak", "gone.bin"]),
        };
        let removed = finish_depot_install(
            &work,
            &depot,
            "481",
            "200",
            &[0u8; 32],
            Some(&old),
            &s(&["game.exe", "new.pak"]),
            true,
            false,
        );
        assert_eq!(removed, 1);
        assert!(depot.join("game.exe").exists());
        assert!(depot.join("save.dat").exists());
        assert!(!depot.join("sub").exists());
        assert!(!work.join("481_100.manifest").exists());
        let rec = install_state::load(&work, "481").unwrap();
        assert_eq!(rec.manifest_id, "200");
        assert_eq!(rec.files, s(&["game.exe", "new.pak"]));
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn a_normal_download_never_deletes_files() {
        let work = tmp("normal");
        let depot = work.join("depots/481");
        std::fs::write(depot.join("extra.txt"), b"x").unwrap();
        let old = install_state::DepotInstall {
            depot_id: "481".into(),
            manifest_id: "100".into(),
            files: s(&["extra.txt"]),
        };
        let removed = finish_depot_install(
            &work,
            &depot,
            "481",
            "200",
            &[0u8; 32],
            Some(&old),
            &s(&["game.exe"]),
            false,
            false,
        );
        assert_eq!(removed, 0);
        assert!(depot.join("extra.txt").exists());
        assert_eq!(install_state::load(&work, "481").unwrap().manifest_id, "200");
        let _ = std::fs::remove_dir_all(&work);
    }
    #[test]
    fn a_merged_update_keeps_files_another_depot_still_ships() {
        let work = tmp("merged");
        for f in ["content.pak", "shared.dat", "old.pak"] {
            std::fs::write(work.join(f), b"x").unwrap();
        }
        install_state::save(
            &work,
            &install_state::DepotInstall {
                depot_id: "482".into(),
                manifest_id: "1".into(),
                files: s(&["Shared.dat"]),
            },
        )
        .unwrap();
        let old = install_state::DepotInstall {
            depot_id: "481".into(),
            manifest_id: "100".into(),
            files: s(&["content.pak", "shared.dat", "old.pak"]),
        };
        let removed = finish_depot_install(
            &work,
            &work,
            "481",
            "200",
            &[0u8; 32],
            Some(&old),
            &s(&["content.pak"]),
            true,
            true,
        );
        assert_eq!(removed, 1);
        assert!(work.join("shared.dat").exists());
        assert!(!work.join("old.pak").exists());
        assert!(work.join("content.pak").exists());
        let _ = std::fs::remove_dir_all(&work);
    }
}

#[tokio::test]
async fn terminal_exit_waits_for_requested_cleanup_and_preserves_updates() {
    #[derive(Default)]
    struct Capture(std::sync::Mutex<Vec<serde_json::Value>>);
    impl crate::services::events::EventSink for Capture {
        fn emit(&self, _: &str, payload: serde_json::Value) {
            self.0.lock().unwrap().push(payload);
        }
    }
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let capture = Arc::new(Capture::default());
    let sink: Sink = capture.clone();
    for (name, update, keep) in [("new", false, false), ("update", true, false), ("kept", false, true), ("interrupt", false, false)] {
        let path = root.path().join("games").join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("partial"), b"fixture").unwrap();
        let settings = settings_service::Settings { cancel_keep_files: keep, ..Default::default() };
        std::fs::write(root.path().join("settings.json"), serde_json::to_vec(&settings).unwrap()).unwrap();
        state.active_jobs.lock().await.insert(name.to_string(), JobInfo {
            status: "running".into(),
            child_pid: None,
            depot_dirs: vec![],
            cancel_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            transfer: Default::default(),
            pause_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            config_snapshot: Some(serde_json::json!({"mainAppId":"10","updateDir":update.then_some(&path)})),
            started_at: None,
            game_name: None,
            header_image: None,
            work_dir: Some(path.display().to_string()),
            created_work_dir: true,
            history_written: false,
            #[cfg(target_os = "windows")]
            job_object: None,
        });
        let stats = state.active_jobs.lock().await[name].transfer.clone();
        stats.begin(38);
        stats.retry();
        if name == "interrupt" {
            interrupt_download(&sink, &state, root.path(), name.to_string()).await.unwrap();
            let entries = history::load_history(root.path()).await.entries;
            assert_eq!(entries[0].status, "cancelled_resumable");
            assert!(entries[0].resume_payload.is_some());
        } else {
            cancel_before_exit(&sink, &state, root.path(), name.to_string()).await.unwrap();
        }
        let event = capture.0.lock().unwrap().pop().unwrap();
        assert_eq!(event["diag"]["chunk_retries"], "1");
        assert_eq!(event["diag"]["depot_progress"], "25-49");
        assert_eq!(event["diag"]["keep_files"], update || keep || name == "interrupt");
        assert_eq!(path.join("partial").exists(), update || keep || name == "interrupt");
    }
}
