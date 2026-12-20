use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::Path;

pub(super) fn explain(error: io::Error) -> String {
    #[cfg(windows)]
    let kind = match error.raw_os_error() {
        Some(15 | 21 | 53 | 67) => ErrorKind::NotFound,
        Some(19) => ErrorKind::ReadOnlyFilesystem,
        Some(32 | 33) => ErrorKind::ResourceBusy,
        Some(123 | 206) => ErrorKind::InvalidInput,
        _ => error.kind(),
    };
    #[cfg(not(windows))]
    let kind = error.kind();

    match kind {
        ErrorKind::PermissionDenied => "Download folder access denied. Check that you can open the folder and create files in it.",
        ErrorKind::ReadOnlyFilesystem => "Download folder is on a read-only drive. Enable write access and try again.",
        ErrorKind::StorageFull => "Download folder is on a full drive. Free up space and try again.",
        ErrorKind::QuotaExceeded => "Download folder storage quota reached. Free up space or check your storage quota.",
        ErrorKind::NotADirectory | ErrorKind::AlreadyExists | ErrorKind::IsADirectory => "Download folder path is blocked by a file or a broken link. Check each part of the path.",
        ErrorKind::InvalidInput | ErrorKind::InvalidFilename => "Download folder path is invalid. Check the names and length of the path.",
        ErrorKind::NotFound | ErrorKind::NotConnected | ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable | ErrorKind::TimedOut => "Download folder is unavailable. Check that the drive is connected and mounted or the network share is reachable.",
        ErrorKind::ResourceBusy => "Download folder is in use. Close any program locking the folder and try again.",
        _ => return format!("Download folder write check failed. The system reported {error}"),
    }.into()
}

fn check_write(path: &Path) -> io::Result<()> {
    let mut probe = tempfile::Builder::new().prefix(".smd-").tempfile_in(path)?;
    probe.write_all(&[0])?;
    probe.close()
}

pub(super) fn prepare(path: &Path, update: bool) -> Result<bool, String> {
    let created = match fs::metadata(path) {
        Ok(info) if info.is_dir() => false,
        Ok(_) => return Err(explain(ErrorKind::NotADirectory.into())),
        Err(e) if e.kind() == ErrorKind::NotFound && update => {
            return Err(format!("Folder to update not found: {}", path.display()));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => match fs::create_dir(path) {
            Ok(()) => true,
            Err(e) if e.kind() == ErrorKind::AlreadyExists && path.is_dir() => false,
            Err(e) => return Err(explain(e)),
        },
        Err(e) => return Err(explain(e)),
    };
    if let Err(e) = check_write(path) {
        if created {
            let _ = fs::remove_dir(path);
        }
        if e.kind() == ErrorKind::PermissionDenied {
            return Err("Download folder is not writable. Check the write permissions for your account.".into());
        }
        return Err(explain(e));
    }
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::download::{base_download_dir, start_download, DownloadConfig};
    use crate::services::{diag, events::NullSink, AppState};
    use std::sync::Arc;

    #[test]
    fn explains_io_errors_without_recommending_a_different_folder() {
        for (kind, phrase) in [
            (ErrorKind::PermissionDenied, "access denied"),
            (ErrorKind::ReadOnlyFilesystem, "read-only"),
            (ErrorKind::StorageFull, "full drive"),
            (ErrorKind::QuotaExceeded, "quota"),
            (ErrorKind::NotADirectory, "blocked by a file"),
            (ErrorKind::InvalidInput, "invalid"),
            (ErrorKind::TimedOut, "unavailable"),
            (ErrorKind::ResourceBusy, "in use"),
        ] {
            let text = explain(kind.into());
            assert!(text.contains(phrase), "{text}");
            let diagnostic = diag::start_failure(&text);
            assert_eq!(diagnostic["fail_stage"], "disk");
            assert!(diag::advice_for_diag(&diagnostic).is_none());
        }
        let text = explain(io::Error::other("private example"));
        assert!(text.contains("private example"));
        assert!(!diag::start_failure(&text).to_string().contains("private example"));
        assert!(diag::advice("disk", diag::IO).actions.is_empty());
    }

    #[test]
    fn probe_leaves_new_and_existing_game_folders_clean() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Spiel 1");
        assert!(prepare(&path, false).unwrap());
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
        let saved = path.join(".smd-existing");
        fs::write(&saved, b"keep").unwrap();
        assert!(!prepare(&path, true).unwrap());
        assert!(!prepare(&path, false).unwrap());
        assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
        assert_eq!(fs::read(saved).unwrap(), b"keep");
    }

    #[tokio::test]
    async fn rejects_invalid_destinations_before_registering_a_job() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("downloads");
        let game = base.join("10 - Game");
        let missing = root.path().join("missing");
        let state = AppState::new();
        let mut config: DownloadConfig = serde_json::from_value(serde_json::json!({
            "mainAppId":"10", "gameName":"Game", "folderStyle":"",
            "selectedDepots":[{"depotId":"11","manifestId":"1"}],
            "downloadDir": base, "updateDir": missing
        }))
        .unwrap();
        let start = |config| start_download(Arc::new(NullSink), &state, root.path(), config);
        assert!(start(config.clone())
            .await
            .unwrap_err()
            .contains("Folder to update not found"));
        assert!(!base.exists() && !missing.exists());

        config.update_dir = None;
        fs::write(&base, b"file").unwrap();
        assert!(start(config.clone()).await.unwrap_err().contains("blocked by a file"));
        fs::remove_file(&base).unwrap();
        fs::create_dir(&base).unwrap();
        fs::write(&game, b"file").unwrap();
        assert!(start(config.clone()).await.unwrap_err().contains("blocked by a file"));
        assert_eq!(fs::read(&game).unwrap(), b"file");

        config.download_location = Some("relative".into());
        assert_eq!(
            base_download_dir(config.download_location.as_deref()),
            Path::new("relative")
        );
        assert!(start(config).await.unwrap_err().contains("relative"));
        assert!(state.active_jobs.lock().await.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn detects_missing_write_permission_on_existing_game_folder() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        if root.path().metadata().unwrap().uid() == 0 {
            return;
        }
        let path = root.path().join("game");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).unwrap();
        let result = prepare(&path, false);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(result.unwrap_err().contains("not writable"));
        assert_eq!(fs::read_dir(path).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn distinguishes_windows_drive_errors() {
        for (code, phrase) in [
            (5, "access denied"),
            (19, "read-only"),
            (21, "unavailable"),
            (32, "in use"),
            (53, "unavailable"),
            (206, "invalid"),
        ] {
            assert!(explain(io::Error::from_raw_os_error(code)).contains(phrase));
        }
    }
}
