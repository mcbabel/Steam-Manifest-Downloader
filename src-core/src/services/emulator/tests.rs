use super::release::{bundled_release_info, is_antivirus_block, pick_asset, prune_platform_dir};
use super::*;

mod bundled_tests {
    use super::*;

    #[test]
    fn bundled_release_is_used_without_network() {
        let tmp = std::env::temp_dir().join(format!("smd-bundled-{}", std::process::id()));
        let gbe = tmp.join("gbe_fork");
        fs::create_dir_all(&gbe).unwrap();
        fs::write(gbe.join("emu-win-release.7z"), b"win").unwrap();
        fs::write(gbe.join("emu-linux-release.tar.bz2"), b"linux!").unwrap();
        fs::write(
            gbe.join("release.json"),
            br#"{"tag":"release-test","windows":"emu-win-release.7z","linux":"emu-linux-release.tar.bz2"}"#,
        )
        .unwrap();
        std::env::set_var(crate::paths::BUNDLED_DIR_ENV, &tmp);
        let info = bundled_release_info(&tmp.join("data"));
        std::env::remove_var(crate::paths::BUNDLED_DIR_ENV);
        let info = info.expect("bundled release");
        assert!(info.bundled);
        assert_eq!(info.tag, "release-test");
        assert_eq!(info.windows_size, 3);
        assert_eq!(info.linux_size, 6);
        assert!(info.windows_url.ends_with("emu-win-release.7z"));
        assert!(!info.windows_cached);
        let _ = fs::remove_dir_all(&tmp);
    }
}

mod interfaces_source_tests {
    use super::*;

    fn fresh(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("smd-iface-{}", name));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("steam_api64.dll");
        (dir, target)
    }

    #[test]
    fn a_first_patch_reads_the_library_itself() {
        let (dir, target) = fresh("first");
        fs::write(&target, b"..SteamUser021..").unwrap();

        assert_eq!(resolve_interfaces(&target).unwrap().as_deref(), Some("SteamUser021\n"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_repeat_patch_reads_the_backup_not_the_emulator() {
        let (dir, target) = fresh("repeat");
        fs::write(&target, b"..SteamUser023..").unwrap();
        fs::write(backup_path_for(&target), b"..SteamUser019..").unwrap();

        assert_eq!(resolve_interfaces(&target).unwrap().as_deref(), Some("SteamUser019\n"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_library_patched_by_another_tool_uses_its_original_copy() {
        let (dir, target) = fresh("other-tool");
        fs::write(&target, b"cracked").unwrap();
        fs::write(dir.join("steam_api64_o.dll"), b"..SteamUser020..").unwrap();

        assert_eq!(resolve_interfaces(&target).unwrap().as_deref(), Some("SteamUser020\n"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_interfaces_anywhere_still_patches() {
        let (dir, target) = fresh("none");
        fs::write(&target, b"cracked").unwrap();

        assert_eq!(resolve_interfaces(&target).unwrap(), None);
        let _ = fs::remove_dir_all(&dir);
    }
}

mod dll_source_tests {
    use super::*;

    fn cache_with(name: &str, arch: &str, file: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("smd-dllsrc-{}", name));
        let _ = fs::remove_dir_all(&dir);
        let leaf = dir.join("release").join("regular").join(arch);
        fs::create_dir_all(&leaf).unwrap();
        fs::write(leaf.join(file), b"emu").unwrap();
        dir
    }

    #[test]
    fn resolves_x86_layout_used_by_current_gbe_fork() {
        let cache = cache_with("x86", "x86", "steam_api.dll");
        let got = dll_source(&cache, Variant::Regular, false, Platform::Windows).unwrap();
        assert_eq!(got, cache.join("release/regular/x86/steam_api.dll"));
        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn still_resolves_legacy_x32_layout() {
        let cache = cache_with("x32", "x32", "steam_api.dll");
        let got = dll_source(&cache, Variant::Regular, false, Platform::Windows).unwrap();
        assert_eq!(got, cache.join("release/regular/x32/steam_api.dll"));
        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn resolves_linux_x86_layout() {
        let cache = cache_with("linux", "x86", "libsteam_api.so");
        let got = dll_source(&cache, Variant::Regular, false, Platform::Linux).unwrap();
        assert_eq!(got, cache.join("release/regular/x86/libsteam_api.so"));
        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn sixty_four_bit_is_unaffected() {
        let cache = cache_with("x64", "x64", "steam_api64.dll");
        let got = dll_source(&cache, Variant::Regular, true, Platform::Windows).unwrap();
        assert_eq!(got, cache.join("release/regular/x64/steam_api64.dll"));
        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_missing_emulator_binary_is_classified_not_guessed() {
        let dir = std::env::temp_dir().join("smd-failclass-binary");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("steam_api.dll");
        fs::write(&target, b"original").unwrap();

        let r = apply_replacement(
            &target,
            &dir,
            Variant::Regular,
            Platform::Windows,
            false,
            "480",
            &[],
            None,
            None,
        );
        assert!(!r.success);
        assert_eq!(r.fail_class.as_deref(), Some(fail::EMU_BINARY_MISSING));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reverting_without_a_backup_is_classified_no_backup() {
        let dir = std::env::temp_dir().join("smd-failclass-revert");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("steam_api64.dll");
        fs::write(&target, b"patched").unwrap();

        let err = revert_replacement(&target).unwrap_err();
        assert_eq!(err.0, fail::NO_BACKUP);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_fail_class_is_a_lowercase_label_without_paths() {
        for class in [
            fail::EMU_BINARY_MISSING,
            fail::INTERFACES_FAILED,
            fail::BACKUP_FAILED,
            fail::COPY_FAILED,
            fail::SETTINGS_WRITE_FAILED,
            fail::NO_PARENT_DIR,
            fail::FOLDER_MISSING,
            fail::NO_BACKUP,
            fail::RESTORE_FAILED,
        ] {
            assert!(
                class.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{} is not a plain label",
                class
            );
        }
    }

    #[test]
    fn missing_binary_names_every_path_tried() {
        let cache = cache_with("missing", "x64", "steam_api64.dll");
        let err = dll_source(&cache, Variant::Regular, false, Platform::Windows).unwrap_err();
        assert!(err.contains("x86"), "{}", err);
        assert!(err.contains("x32"), "{}", err);
        let _ = fs::remove_dir_all(&cache);
    }

    fn cache_with_tree(name: &str, tree: &str, arch: &str, file: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("smd-dllsrc-{}", name));
        let _ = fs::remove_dir_all(&dir);
        let leaf = dir.join(tree).join("regular").join(arch);
        fs::create_dir_all(&leaf).unwrap();
        fs::write(leaf.join(file), b"emu").unwrap();
        dir
    }

    #[test]
    fn resolves_debug_tree_when_release_tree_is_absent() {
        let cache = cache_with_tree("debugonly", "debug", "x64", "steam_api64.dll");
        let got = dll_source(&cache, Variant::Regular, true, Platform::Windows).unwrap();
        assert_eq!(got, cache.join("debug/regular/x64/steam_api64.dll"));
        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn release_tree_wins_over_debug_tree() {
        let dir = std::env::temp_dir().join("smd-dllsrc-bothtrees");
        let _ = fs::remove_dir_all(&dir);
        for tree in ["release", "debug"] {
            let leaf = dir.join(tree).join("regular").join("x64");
            fs::create_dir_all(&leaf).unwrap();
            fs::write(leaf.join("steam_api64.dll"), b"emu").unwrap();
        }
        let got = dll_source(&dir, Variant::Regular, true, Platform::Windows).unwrap();
        assert_eq!(got, dir.join("release/regular/x64/steam_api64.dll"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_binary_names_paths_from_both_trees() {
        let cache = cache_with("missingboth", "x64", "unrelated.dll");
        let err = dll_source(&cache, Variant::Regular, true, Platform::Windows).unwrap_err();
        let norm = err.replace('\\', "/");
        assert!(norm.contains("release/regular/x64"), "{}", err);
        assert!(norm.contains("debug/regular/x64"), "{}", err);
        let _ = fs::remove_dir_all(&cache);
    }
}

mod prune_tests {
    use super::*;

    #[test]
    fn only_runtime_files_survive() {
        let dir = std::env::temp_dir().join("smd-prune");
        let _ = fs::remove_dir_all(&dir);
        let dll_dir = dir.join("release").join("regular").join("x64");
        fs::create_dir_all(&dll_dir).unwrap();
        fs::write(dll_dir.join("steam_api64.dll"), b"emu").unwrap();
        fs::write(dll_dir.join("steam_api64.pdb"), b"debug").unwrap();
        fs::write(dir.join("emu-win-release-vs26.7z"), b"archive").unwrap();
        fs::write(dir.join(".extracted"), b"tag").unwrap();
        let tools = dir.join("tools");
        fs::create_dir_all(&tools).unwrap();
        fs::write(tools.join("generate_interfaces_x64.exe"), b"tool").unwrap();
        fs::write(dir.join("README.md"), b"docs").unwrap();
        let lobby = dir.join("release").join("tools").join("lobby_connect");
        fs::create_dir_all(&lobby).unwrap();
        fs::write(lobby.join("lobby_connect_x64.exe"), b"tool").unwrap();
        fs::write(lobby.join("README.lobby_connect.md"), b"docs").unwrap();
        let cold = dir.join("release").join("steamclient_experimental");
        fs::create_dir_all(&cold).unwrap();
        fs::write(cold.join("steamclient_loader_x64.exe"), b"loader").unwrap();
        fs::write(cold.join("ColdClientLoader.ini"), b"ini").unwrap();

        prune_platform_dir(&dir);

        assert!(lobby.join("lobby_connect_x64.exe").exists());
        assert!(!lobby.join("README.lobby_connect.md").exists());
        assert!(cold.join("steamclient_loader_x64.exe").exists() && cold.join("ColdClientLoader.ini").exists());

        assert!(dll_dir.join("steam_api64.dll").exists());
        assert!(dir.join(".extracted").exists());
        assert!(!dll_dir.join("steam_api64.pdb").exists());
        assert!(!dir.join("emu-win-release-vs26.7z").exists());
        assert!(!tools.join("generate_interfaces_x64.exe").exists());
        assert!(!dir.join("README.md").exists());
        assert!(!tools.exists());
        assert!(!tools_present(&dir, Platform::Linux));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn linux_libraries_survive() {
        let dir = std::env::temp_dir().join("smd-prune-linux");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("libsteam_api.so"), b"emu").unwrap();
        fs::write(dir.join("notes.txt"), b"docs").unwrap();

        prune_platform_dir(&dir);

        assert!(dir.join("libsteam_api.so").exists());
        assert!(!dir.join("notes.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}

mod asset_pick_tests {
    use super::*;

    fn release_assets(names: &[&str]) -> Vec<serde_json::Value> {
        names
            .iter()
            .map(|n| {
                serde_json::json!({
                    "name": n,
                    "browser_download_url": format!("https://example.invalid/{}", n),
                    "size": 42,
                })
            })
            .collect()
    }

    #[test]
    fn an_exact_asset_name_wins_over_pattern_candidates() {
        let assets = release_assets(&["emu-win-release-x64.7z", "emu-win-release.7z"]);
        let got = pick_asset(
            &assets,
            "emu-win-release.7z",
            "win",
            ".7z",
            &["release"],
            &["debug"],
        )
        .unwrap();
        assert_eq!(
            got.get("name").and_then(|v| v.as_str()),
            Some("emu-win-release.7z")
        );
    }

    #[test]
    fn a_release_asset_wins_over_debug_candidates() {
        let assets = release_assets(&[
            "emu-win-debug-vs22.7z",
            "emu-win-debug-vs26.7z",
            "emu-win-release-vs22.7z",
            "emu-win-release-vs26.7z",
            "migrate_gse-win-vs22.7z",
            "migrate_gse-win.7z",
        ]);
        let got = pick_asset(
            &assets,
            "emu-win-release-vs26.7z",
            "win",
            ".7z",
            &["release"],
            &["debug"],
        )
        .unwrap();
        assert_eq!(
            got.get("name").and_then(|v| v.as_str()),
            Some("emu-win-release-vs26.7z")
        );
    }

    #[test]
    fn the_newer_toolchain_wins_over_the_older_one() {
        let assets = release_assets(&["emu-win-release-vs22.7z", "emu-win-release-vs26.7z"]);
        let got = pick_asset(
            &assets,
            "emu-win-release-vs26.7z",
            "win",
            ".7z",
            &["release"],
            &["debug"],
        )
        .unwrap();
        assert_eq!(
            got.get("name").and_then(|v| v.as_str()),
            Some("emu-win-release-vs26.7z")
        );
    }

    #[test]
    fn a_future_toolchain_wins_without_code_changes() {
        let assets = release_assets(&["emu-win-release-vs22.7z", "emu-win-release-vs26.7z", "emu-win-release-vs28.7z"]);
        let got = pick_asset(
            &assets,
            "emu-win-release-vs26.7z",
            "win",
            ".7z",
            &["release"],
            &["debug"],
        )
        .unwrap();
        assert_eq!(
            got.get("name").and_then(|v| v.as_str()),
            Some("emu-win-release-vs28.7z")
        );
    }

    #[test]
    fn the_older_toolchain_is_used_when_the_newer_one_is_missing() {
        let assets = release_assets(&["emu-win-debug-vs26.7z", "emu-win-release-vs22.7z"]);
        let got = pick_asset(
            &assets,
            "emu-win-release-vs26.7z",
            "win",
            ".7z",
            &["release"],
            &["debug"],
        )
        .unwrap();
        assert_eq!(
            got.get("name").and_then(|v| v.as_str()),
            Some("emu-win-release-vs22.7z")
        );
    }

    #[test]
    fn a_linux_release_asset_is_found() {
        let assets = release_assets(&["emu-linux-debug.tar.bz2", "emu-linux-release.tar.bz2"]);
        let got = pick_asset(
            &assets,
            "emu-linux-release.tar.bz2",
            "linux",
            ".tar.bz2",
            &["release"],
            &["debug"],
        )
        .unwrap();
        assert_eq!(
            got.get("name").and_then(|v| v.as_str()),
            Some("emu-linux-release.tar.bz2")
        );
    }

    #[test]
    fn matching_is_case_insensitive() {
        let assets = release_assets(&["EMU-WIN-RELEASE-VS26.7Z"]);
        let got = pick_asset(
            &assets,
            "emu-win-release-vs26.7z",
            "win",
            ".7z",
            &["release"],
            &["debug"],
        )
        .unwrap();
        assert_eq!(
            got.get("name").and_then(|v| v.as_str()),
            Some("EMU-WIN-RELEASE-VS26.7Z")
        );
    }

    #[test]
    fn a_wrong_extension_is_never_matched() {
        let assets = release_assets(&["emu-win-release-vs26.zip"]);
        let err = pick_asset(
            &assets,
            "emu-win-release-vs26.7z",
            "win",
            ".7z",
            &["release"],
            &["debug"],
        )
        .unwrap_err();
        assert!(err.contains("emu-win-release-vs26.zip"), "{}", err);
    }

    #[test]
    fn a_debug_only_release_is_reported_as_missing() {
        let assets = release_assets(&["emu-win-debug-vs26.7z", "emu-linux-release.tar.bz2"]);
        let err = pick_asset(
            &assets,
            "emu-win-release-vs26.7z",
            "win",
            ".7z",
            &["release"],
            &["debug"],
        )
        .unwrap_err();
        assert!(err.contains("emu-win-release-vs26.7z"), "{}", err);
        assert!(err.contains("emu-win-debug-vs26.7z"), "{}", err);
    }

    #[test]
    fn a_missing_asset_names_everything_the_release_has() {
        let assets = release_assets(&["README.md", "emu-linux-release.tar.bz2"]);
        let err = pick_asset(
            &assets,
            "emu-win-release-vs26.7z",
            "win",
            ".7z",
            &["release"],
            &["debug"],
        )
        .unwrap_err();
        assert!(err.contains("emu-win-release-vs26.7z"), "{}", err);
        assert!(err.contains("README.md"), "{}", err);
        assert!(err.contains("emu-linux-release.tar.bz2"), "{}", err);
    }

    #[test]
    fn an_empty_release_reports_that_nothing_is_available() {
        let err = pick_asset(
            &[],
            "emu-win-release-vs26.7z",
            "win",
            ".7z",
            &["release"],
            &["debug"],
        )
        .unwrap_err();
        assert!(err.contains("available: none"), "{}", err);
    }
}

mod controller_settings_tests {
    use super::*;

    #[test]
    fn the_controller_type_joins_the_app_ini_without_touching_dlcs() {
        let dir = std::env::temp_dir().join(format!("smd-ctrl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("configs.app.ini"), render_app_ini(&[("10".into(), "Soundtrack".into())])).unwrap();
        let settings = EmuSettings {
            controller_type: Some("ps5".into()),
            disable_steamoverlaygameid_env_var: Some(true),
            ..Default::default()
        };
        settings.write_to_dir(&dir).unwrap();
        let app = fs::read_to_string(dir.join("configs.app.ini")).unwrap();
        assert!(app.contains("10=Soundtrack"));
        assert!(app.contains("[app::controller]\ntype=PS5\n"));
        let back = EmuSettings::read_from_dir(&dir);
        assert_eq!(back.controller_type.as_deref(), Some("PS5"));
        assert_eq!(back.disable_steamoverlaygameid_env_var, Some(true));
        EmuSettings::default().write_to_dir(&dir).unwrap();
        let app = fs::read_to_string(dir.join("configs.app.ini")).unwrap();
        assert!(app.contains("10=Soundtrack"));
        assert!(!app.contains("app::controller"));
        let _ = fs::remove_dir_all(&dir);
    }
}

mod ini_field_tests {
    use super::*;

    #[test]
    fn every_setting_survives_a_write_and_read() {
        let dir = std::env::temp_dir().join(format!("smd-inifields-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut values = serde_json::Map::new();
        for f in INI_FIELDS.iter().filter(|f| f.key != "steam_deck") {
            let v = match f.kind {
                IniKind::Text => serde_json::json!("x y"),
                IniKind::Bool => serde_json::json!(f.key.len() % 2 == 0),
                IniKind::Int => serde_json::json!(7),
                IniKind::Float => serde_json::json!(2.5),
            };
            values.insert(f.key.to_string(), v);
        }
        let settings: EmuSettings = serde_json::from_value(serde_json::Value::Object(values.clone())).unwrap();
        settings.write_to_dir(&dir).unwrap();
        let back = EmuSettings::read_from_dir(&dir).value_map();
        for (k, v) in &values {
            assert_eq!(back.get(k), Some(v), "{}", k);
        }
        let main = fs::read_to_string(dir.join("configs.main.ini")).unwrap();
        assert!(main.contains("[main::general]") && !main.contains("steam_deck="));
        let overlay = fs::read_to_string(dir.join("configs.overlay.ini")).unwrap();
        assert!(overlay.contains("Notification_Duration_Achievement=2.5"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_old_steam_deck_flag_is_still_read() {
        let dir = std::env::temp_dir().join(format!("smd-deck-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("configs.main.ini"), "[main::general]\nsteam_deck=1\n").unwrap();
        assert_eq!(EmuSettings::read_from_dir(&dir).steam_deck, Some(true));
        let _ = fs::remove_dir_all(&dir);
    }
}

mod patch_info_tests {
    use super::*;

    #[test]
    fn remembers_the_release_and_build_of_a_patch() {
        let dir = std::env::temp_dir().join(format!("smd-patchinfo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("steam_settings")).unwrap();
        let target = dir.join("steam_api64.dll");
        assert_eq!(read_patch_info(&target), PatchInfo::default());
        write_patch_info(&target, "release-2026_10_01", Variant::Experimental);
        let info = read_patch_info(&target);
        assert_eq!(info.tag.as_deref(), Some("release-2026_10_01"));
        assert_eq!(info.variant.as_deref(), Some("experimental"));
        let _ = fs::remove_dir_all(&dir);
    }
}

mod offline_release_tests {
    use super::*;

    #[test]
    fn falls_back_to_the_cached_release_when_github_is_unreachable() {
        let dir = std::env::temp_dir().join(format!("smd-offline-release-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(offline_release_info(&dir).is_none());
        let win = cache_root(&dir).join("release-2026_10_01").join(Platform::Windows.cache_subdir());
        fs::create_dir_all(&win).unwrap();
        assert!(offline_release_info(&dir).is_none());
        fs::write(win.join(".extracted"), b"").unwrap();
        let info = offline_release_info(&dir).unwrap();
        assert_eq!(info.tag, "release-2026_10_01");
        assert!(info.windows_cached && !info.linux_cached);
        assert!(info.windows_url.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}

mod archive_error_tests {
    use super::*;

    #[test]
    fn archive_paths_and_permission_failures_are_not_security_detections() {
        for code in [225, 226] {
            let error = sevenz_rust2::Error::from(std::io::Error::from_raw_os_error(code));
            assert!(is_antivirus_block(&error));
        }
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let error = sevenz_rust2::Error::FileOpen(denied, "antivirus/log.txt".into());
        assert!(!is_antivirus_block(&error));
        assert!(!is_antivirus_block(&sevenz_rust2::Error::ChecksumVerificationFailed));
        assert_eq!(patch_error_class("7z decompress: antivirus/AV_BLOCKED.zip"), "archive_extract");
        assert_eq!(patch_error_class("AV_BLOCKED: security event"), "av_blocked");
        assert_eq!(patch_error_class("write archive: disk full"), "cache_write_failed");
        assert_eq!(patch_error_class("copy bundled archive /private/GitHub: denied"), "bundled_copy_failed");
        assert_eq!(patch_error_class("chunk: timeout"), "emu_download_failed");
    }
}
