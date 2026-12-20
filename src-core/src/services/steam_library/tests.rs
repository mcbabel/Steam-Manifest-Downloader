use super::*;

#[test]
fn library_prompt_is_not_a_failure_and_events_contain_no_paths() {
    let prompt = library_event(true, false, &Err(STEAM_RUNNING_ERROR.into()));
    assert_eq!(prompt["outcome"], "needs_confirmation");
    assert!(prompt.get("ok").is_none());
    for (error, class) in [
        ("Steam did not close within 30 seconds.", "close_timeout"),
        ("parse existing shortcuts.vdf: secret", "parse_failed"),
        ("write shortcuts.vdf: secret", "write_failed"),
        ("unexpected secret", "unknown"),
    ] {
        let event = library_event(true, true, &Err(error.into()));
        assert_eq!(event["fail_class"], class);
        assert_eq!(event["ok"], false);
        assert!(!event.to_string().contains("secret"));
    }
}

#[test]
fn library_write_keeps_previous_entries_and_rejects_bad_files() {
    let root = std::env::temp_dir().join(format!("smd-library-{}", uuid::Uuid::new_v4()));
    let path = root.join("userdata/10/config/shortcuts.vdf");
    let backup = path.with_extension("vdf.bak");
    let add = |name| add_or_replace_shortcut(&root, "10", name, "app.exe", "", "", "");
    add("First").unwrap();
    let first = std::fs::read(&path).unwrap();
    add("Second").unwrap();
    assert_eq!(std::fs::read(&backup).unwrap(), first);
    add("Second").unwrap();
    let good = std::fs::read(&path).unwrap();
    assert_eq!(parse_shortcuts(&good).unwrap().len(), 2);
    std::fs::remove_file(&backup).unwrap();
    std::fs::create_dir(&backup).unwrap();
    assert!(add("Third").unwrap_err().starts_with("backup shortcuts.vdf:"));
    assert_eq!(std::fs::read(&path).unwrap(), good);
    std::fs::remove_dir(&backup).unwrap();
    for bad in [b"invalid".as_slice(), &good[..good.len()-2]] {
        std::fs::write(&path, bad).unwrap();
        assert!(add("Third").unwrap_err().starts_with("parse existing shortcuts.vdf:"));
        assert_eq!(std::fs::read(&path).unwrap(), bad);
    }
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(add("Third").unwrap_err().starts_with("read shortcuts.vdf:"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn registry_paths_preserve_unicode_and_spaces() {
    assert_eq!(
        registry_path("d:/Spiele für Zoë/Steam"),
        Some(PathBuf::from(r"d:\Spiele für Zoë\Steam"))
    );
    let path = r"C:\Program Files (x86)\Steam";
    assert_eq!(registry_path(path), Some(PathBuf::from(path)));
}

#[test]
fn empty_registry_paths_are_ignored() {
    assert_eq!(registry_path("   "), None);
}

#[test]
fn windows_steam_process_requires_an_exact_name() {
    let matches = |s: &str| is_steam_exe(&s.encode_utf16().collect::<Vec<_>>());
    assert!(matches("Steam.EXE\0unused"));
    assert!(!matches("steamwebhelper.exe\0"));
    assert!(!matches("notsteam.exe\0"));
    assert!(!matches("steam.exe.old\0"));
    assert!(!matches("\0"));
}

fn fake_steam(root: &Path, signed_in: bool) {
    std::fs::create_dir_all(root.join("config")).unwrap();
    std::fs::write(root.join("steam.exe"), b"MZ").unwrap();
    if signed_in {
        std::fs::write(
            root.join("config/loginusers.vdf"),
            "\"users\"\n{\n\t\"76561197960287930\"\n\t{\n\t\t\"PersonaName\"\t\"Gabe\"\n\t\t\"MostRecent\"\t\"1\"\n\t}\n}\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("userdata/22202")).unwrap();
    }
}

#[test]
fn checks_a_chosen_steam_folder() {
    let root = std::env::temp_dir().join(format!("smd-steamdir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let steam = root.join("Games/Steam");
    fake_steam(&steam, true);
    let install = check_steam_dir(&steam.to_string_lossy()).unwrap();
    assert_eq!(install.user_id3, "22202");
    assert_eq!(install.persona_name.as_deref(), Some("Gabe"));
    let via_exe = check_steam_dir(&steam.join("steam.exe").to_string_lossy()).unwrap();
    assert_eq!(via_exe.steam_dir, install.steam_dir);
    let fresh = root.join("Fresh/Steam");
    fake_steam(&fresh, false);
    assert!(check_steam_dir(&fresh.to_string_lossy()).unwrap_err().contains("no user has signed in"));
    std::fs::create_dir_all(root.join("Other")).unwrap();
    assert!(check_steam_dir(&root.join("Other").to_string_lossy()).unwrap_err().starts_with("No Steam installation"));
    assert!(check_steam_dir(&root.join("Nope").to_string_lossy()).unwrap_err().starts_with("Folder not found"));
    assert!(check_steam_dir("  ").is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn launcher_paths_point_at_their_folder() {
    assert_eq!(normalize_steam_dir("\"/opt/steam/steam.sh\""), Some(PathBuf::from("/opt/steam")));
    assert_eq!(normalize_steam_dir(""), None);
}
