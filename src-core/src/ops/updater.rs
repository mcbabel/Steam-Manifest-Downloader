const GITHUB_REPO: &str = "MCbabel/Steam-Manifest-Downloader";
const USER_AGENT: &str = "SteamManifestDownloader";

pub fn is_scoop_path(path: &str) -> bool {
    path.to_ascii_lowercase().replace('/', "\\").contains("\\scoop\\apps\\")
}

pub fn detect_install_method() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        match std::env::current_exe() {
            Ok(path) if is_scoop_path(&path.to_string_lossy()) => "scoop",
            _ => "self",
        }
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("FLATPAK_ID").is_some() {
            return "flatpak";
        }
        match std::env::current_exe() {
            Ok(path) => {
                let s = path.to_string_lossy();
                if s.starts_with("/app/") {
                    "flatpak"
                } else if s.starts_with("/snap/") {
                    "snap"
                } else if s.starts_with("/usr/") || s.starts_with("/opt/") {
                    "system"
                } else {
                    "self"
                }
            }
            Err(_) => "self",
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        "self"
    }
}

use crate::services::diag;
use serde_json::{json, Value};

fn check_error(class: &'static str) -> Value {
    let message = match class {
        diag::RATE_LIMITED => "GitHub has limited update checks. Try again later.",
        diag::UNAUTHORIZED => "GitHub denied access to the release. Check your network or proxy settings.",
        diag::TIMEOUT => "The update check timed out. Try again in a moment.",
        diag::DECODE => "GitHub returned invalid release information. Try again later.",
        diag::SERVER_ERROR => "GitHub is temporarily unavailable. Try checking for updates later.",
        diag::CONNECT => "Could not connect to GitHub. Check your internet connection and proxy settings.",
        _ => "The update check failed. Try again later.",
    };
    json!({ "available": false, "error": message, "failClass": class })
}

fn status_failure(status: u16, remaining: Option<&str>, retry_after: bool) -> Value {
    let class = if status == 403 && (remaining == Some("0") || retry_after) {
        diag::RATE_LIMITED
    } else {
        diag::classify_status(status)
    };
    check_error(class)
}

pub fn check_event(info: &Value) -> Value {
    let failed = info["error"].is_string();
    let mut event = json!({ "available": !failed && info["available"] == true, "failed": failed });
    if failed {
        event["fail_class"] = json!(info["failClass"].as_str().unwrap_or(diag::UNKNOWN));
    }
    event
}

pub fn check_result(result: Result<Value, String>) -> Value {
    result.unwrap_or_else(|_| check_error(diag::UNKNOWN))
}

pub async fn check_for_updates(current_version: &str) -> Result<Value, String> {
    let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let response = crate::services::net::client()
        .get(&url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github.v3+json")
        .send()
        .await;
    let response = match response {
        Ok(response) => response,
        Err(e) => return Ok(check_error(diag::classify_transport(&e))),
    };
    if !response.status().is_success() {
        let headers = response.headers();
        return Ok(status_failure(
            response.status().as_u16(),
            headers.get("x-ratelimit-remaining").and_then(|v| v.to_str().ok()),
            headers.contains_key("retry-after"),
        ));
    }
    let release = match response.json::<Value>().await {
        Ok(release) => release,
        Err(e) => return Ok(check_error(diag::classify_transport(&e))),
    };
    Ok(release_info(current_version, &release))
}

fn release_info(current_version: &str, release: &Value) -> Value {
    let tag = release["tag_name"].as_str().unwrap_or("");
    let remote_version = tag.strip_prefix('v').unwrap_or(tag);
    if remote_version.split('.').count() != 3 || !remote_version.split('.').all(|v| v.parse::<u64>().is_ok()) {
        return check_error(diag::DECODE);
    }
    if !is_newer_version(current_version, remote_version) {
        return json!({ "available": false });
    }

    let assets = release["assets"].as_array().cloned().unwrap_or_default();
    let package = crate::services::telemetry::package_kind();
    let (update_kind, asset) = pick_update_asset(package, &assets);

    json!({
        "available": true,
        "version": remote_version,
        "currentVersion": current_version,
        "date": release["published_at"].as_str(),
        "body": release["body"].as_str(),
        "installerUrl": asset.and_then(|a| a["browser_download_url"].as_str()),
        "assetDigest": asset.and_then(|a| a["digest"].as_str()),
        "assetSize": asset.and_then(|a| a["size"].as_u64()),
        "updateKind": update_kind,
        "releaseUrl": release["html_url"].as_str(),
        "installMethod": detect_install_method(),
    })
}

fn appimage_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "aarch64",
        _ => "amd64",
    }
}

pub fn pick_update_asset<'a>(package: &str, assets: &'a [serde_json::Value]) -> (&'static str, Option<&'a serde_json::Value>) {
    let find = |pred: &dyn Fn(&str) -> bool| {
        assets.iter().find(|a| {
            pred(a["name"].as_str().unwrap_or(""))
                && expected_sha256(a["digest"].as_str()).is_some()
        })
    };
    match package {
        "installer" | "exe" => match find(&|n| n.ends_with("-setup.exe")) {
            Some(a) => ("installer", Some(a)),
            None => ("page", None),
        },
        "appimage" => {
            let suffix = format!("_{}.AppImage", appimage_arch());
            match find(&|n: &str| n.ends_with(&suffix)) {
                Some(a) => ("appimage", Some(a)),
                None => ("page", None),
            }
        }
        _ => ("page", None),
    }
}

fn expected_sha256(digest: Option<&str>) -> Option<[u8; 32]> {
    let mut expected = [0; 32];
    hex::decode_to_slice(digest?.strip_prefix("sha256:")?, &mut expected).ok()?;
    Some(expected)
}

fn verify_update_hash(digest: Option<&str>, actual: &[u8]) -> Result<(), String> {
    match expected_sha256(digest) {
        Some(expected) if expected == actual => Ok(()),
        _ => Err("The downloaded update is damaged (checksum mismatch)".into()),
    }
}

pub fn verify_installer(bytes: &[u8], digest: Option<&str>) -> Result<(), String> {
    use sha2::Digest;
    verify_update_hash(digest, &sha2::Sha256::digest(bytes))
}

pub fn running_appimage() -> Option<std::path::PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let path = std::path::PathBuf::from(std::env::var_os("APPIMAGE")?);
    path.is_file().then_some(path)
}

pub async fn install_appimage(
    url: &str,
    digest: Option<&str>,
    progress: impl Fn(u64, Option<u64>),
) -> Result<std::path::PathBuf, String> {
    use sha2::Digest;
    use tokio::io::AsyncWriteExt;

    let target = running_appimage().ok_or_else(|| "This build is not running as an AppImage".to_string())?;
    let dir = target
        .parent()
        .ok_or_else(|| "AppImage has no parent folder".to_string())?
        .to_path_buf();
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "app.AppImage".into());
    let tmp = dir.join(format!(".{}.{}.update", name, uuid::Uuid::new_v4()));
    let mut file = tokio::fs::File::create_new(&tmp)
        .await
        .map_err(|e| format!("No write access next to the AppImage in {}: {}", dir.display(), e))?;

    let result: Result<(), String> = async {
        let mut resp = crate::services::net::client()
            .get(url)
            .header("User-Agent", USER_AGENT)
            .send()
            .await
            .map_err(|e| format!("Failed to download update: {}", crate::services::net::describe(&e)))?;
        if !resp.status().is_success() {
            return Err(format!("Download failed with status {}", resp.status()));
        }
        let total = resp.content_length();
        let mut hasher = sha2::Sha256::new();
        let mut done: u64 = 0;
        let mut head: Vec<u8> = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Failed to download update: {}", crate::services::net::describe(&e)))?
        {
            if head.len() < 4 {
                head.extend(chunk.iter().take(4 - head.len()));
            }
            hasher.update(&chunk);
            file.write_all(&chunk)
                .await
                .map_err(|e| format!("Failed to save update: {}", e))?;
            done += chunk.len() as u64;
            progress(done, total);
        }
        file.flush().await.map_err(|e| format!("Failed to save update: {}", e))?;
        if head != b"\x7fELF" {
            return Err("The downloaded update is not an AppImage".into());
        }
        verify_update_hash(digest, &hasher.finalize())
    }
    .await;
    drop(file);
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&target).map(|m| m.permissions().mode()).unwrap_or(0o755) | 0o111;
        if let Err(err) = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode)) {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(format!("Failed to set AppImage permissions: {}", err));
        }
    }
    if let Err(e) = tokio::fs::rename(&tmp, &target).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(format!("Failed to replace the AppImage: {}", e));
    }
    Ok(target)
}

pub fn relaunch_appimage(path: &std::path::Path) -> Result<(), String> {
    let appdir = std::env::var("APPDIR").unwrap_or_default();
    let mut cmd = std::process::Command::new(path);
    for (key, value) in std::env::vars_os() {
        let k = key.to_string_lossy();
        if matches!(k.as_ref(), "APPIMAGE" | "APPDIR" | "ARGV0" | "OWD") {
            cmd.env_remove(&key);
            continue;
        }
        match clean_env_value(&value.to_string_lossy(), &appdir) {
            Some(Some(clean)) => {
                cmd.env(&key, clean);
            }
            Some(None) => {
                cmd.env_remove(&key);
            }
            None => {}
        }
    }
    if let Some(owd) = std::env::var_os("OWD") {
        cmd.current_dir(owd);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to start the updated AppImage: {}", e))
}

fn clean_env_value(value: &str, appdir: &str) -> Option<Option<String>> {
    if appdir.is_empty() || !value.contains(appdir) {
        return None;
    }
    let kept: Vec<&str> = value
        .split(':')
        .filter(|part| !part.is_empty() && !part.starts_with(appdir))
        .collect();
    Some((!kept.is_empty()).then(|| kept.join(":")))
}

pub fn should_show_whats_new(last_seen: &str, current: &str, first_start: bool) -> bool {
    if first_start || last_seen == current {
        return false;
    }
    last_seen.is_empty() || is_newer_version(last_seen, current)
}

pub async fn release_notes(version: &str) -> Result<serde_json::Value, String> {
    let url = format!(
        "https://api.github.com/repos/{}/releases/tags/v{}",
        GITHUB_REPO,
        version.trim_start_matches('v')
    );
    let response = crate::services::net::client()
        .get(&url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github.v3+json")
        .send()
        .await
        .map_err(|e| format!("Failed to load release notes: {}", crate::services::net::describe(&e)))?;
    if !response.status().is_success() {
        return Err(format!("GitHub API returned {}", response.status()));
    }
    let release: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse release notes: {}", e))?;
    Ok(serde_json::json!({
        "version": version.trim_start_matches('v'),
        "date": release["published_at"].as_str(),
        "body": release["body"].as_str(),
        "releaseUrl": release["html_url"].as_str(),
    }))
}

pub async fn whats_new(
    app_data_dir: &std::path::Path,
    current_version: &str,
    first_start: bool,
) -> Option<serde_json::Value> {
    let mut settings = crate::services::settings::load_settings(app_data_dir).await;
    let last_seen = settings.last_seen_version.clone();
    if last_seen == current_version {
        return None;
    }
    settings.last_seen_version = current_version.to_string();
    let _ = crate::services::settings::save_settings(app_data_dir, &settings).await;
    if !should_show_whats_new(&last_seen, current_version, first_start) {
        return None;
    }
    let notes = release_notes(current_version).await.ok()?;
    notes["body"].as_str().filter(|b| !b.trim().is_empty())?;
    Some(notes)
}

pub fn is_newer_version(current: &str, remote: &str) -> bool {
    let parse = |v: &str| -> (u64, u64, u64) {
        let parts: Vec<u64> = v.split('.').filter_map(|p| p.parse().ok()).collect();
        (
            parts.first().copied().unwrap_or(0),
            parts.get(1).copied().unwrap_or(0),
            parts.get(2).copied().unwrap_or(0),
        )
    };
    let c = parse(current);
    let r = parse(remote);
    r > c
}

#[cfg(test)]
mod tests {
    #[test]
    fn update_failures_never_look_like_a_current_version() {
        for (error, class) in [
            (status_failure(403, Some("0"), false), "rate_limited"),
            (status_failure(403, None, true), "rate_limited"),
            (status_failure(403, None, false), "unauthorized"),
            (status_failure(429, None, false), "rate_limited"),
            (status_failure(503, None, false), "http_5xx"),
            (check_error(diag::TIMEOUT), "timeout"),
            (release_info("2.0.1", &json!({})), "decode"),
            (release_info("2.0.1", &json!({"tag_name":"v2.bad.2"})), "decode"),
            (check_result(Err("private URL".into())), "unknown"),
        ] {
            assert_eq!(check_event(&error), json!({"available": false, "failed":true, "fail_class":class}));
            assert!(!error.to_string().contains("private URL"));
        }
        for (tag, available) in [("v2.0.1", false), ("v2.0.2", true)] {
            let info = release_info("2.0.1", &json!({"tag_name":tag}));
            assert_eq!(check_event(&info), json!({"available":available,"failed":false}));
        }
    }

    use super::*;

    #[test]
    fn detects_scoop_installs() {
        assert!(is_scoop_path(r"C:\Users\sam\scoop\apps\steam-manifest-downloader\current\Steam Manifest Downloader.exe"));
        assert!(is_scoop_path("D:/Tools/Scoop/apps/steam-manifest-downloader/1.6.0/x.exe"));
        assert!(!is_scoop_path(r"C:\Users\sam\AppData\Local\Steam Manifest Downloader\x.exe"));
    }

    #[test]
    fn whats_new_only_after_an_update() {
        assert!(!should_show_whats_new("", "1.6.0", true));
        assert!(should_show_whats_new("", "1.6.0", false));
        assert!(should_show_whats_new("1.5.0", "1.6.0", false));
        assert!(!should_show_whats_new("1.6.0", "1.6.0", false));
        assert!(!should_show_whats_new("1.7.0", "1.6.0", false));
    }

    #[test]
    fn strips_appimage_paths_from_the_environment() {
        let appdir = "/tmp/.mount_SteamAb12";
        assert_eq!(clean_env_value("/usr/bin:/bin", appdir), None);
        assert_eq!(
            clean_env_value("/tmp/.mount_SteamAb12/usr/bin:/usr/bin:/bin", appdir),
            Some(Some("/usr/bin:/bin".to_string()))
        );
        assert_eq!(clean_env_value("/tmp/.mount_SteamAb12/usr/lib", appdir), Some(None));
        assert_eq!(clean_env_value("/usr/bin", ""), None);
    }

    #[test]
    fn installer_requires_a_matching_sha256_digest() {
        let digest = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify_installer(b"abc", Some(digest)).is_ok());
        assert!(verify_installer(b"changed", Some(digest)).is_err());
        assert!(verify_installer(b"abc", None).is_err());
        assert!(verify_installer(b"abc", Some("sha256:ab")).is_err());
    }

    #[test]
    fn unverified_assets_fall_back_to_the_release_page() {
        let assets = [
            serde_json::json!({"name":"smd-setup.exe","browser_download_url":"https://example.org/file"}),
            serde_json::json!({"name":"smd_amd64.AppImage","digest":"sha256:ab"}),
        ];
        assert_eq!(pick_update_asset("installer", &assets), ("page", None));
        assert_eq!(pick_update_asset("appimage", &assets), ("page", None));
    }

    #[test]
    fn picks_the_asset_for_the_package() {
        let digest = format!("sha256:{}", "ab".repeat(32));
        let assets = vec![
            serde_json::json!({ "name": "Steam.Manifest.Downloader_1.6.0_x64-setup.exe", "browser_download_url": "https://x/setup.exe", "digest": digest }),
            serde_json::json!({ "name": "Steam.Manifest.Downloader_1.6.0_amd64.AppImage", "browser_download_url": "https://x/app.AppImage", "digest": digest }),
            serde_json::json!({ "name": "Steam-Manifest-Downloader_1.6.0_windows-standalone.zip" }),
        ];
        let (kind, asset) = pick_update_asset("installer", &assets);
        assert_eq!((kind, asset.unwrap()["browser_download_url"].as_str()), ("installer", Some("https://x/setup.exe")));
        if appimage_arch() == "amd64" {
            let (kind, asset) = pick_update_asset("appimage", &assets);
            assert_eq!((kind, asset.unwrap()["digest"].as_str()), ("appimage", Some(digest.as_str())));
        }
        assert_eq!(pick_update_asset("portable", &assets).0, "page");
        assert_eq!(pick_update_asset("binary", &assets).0, "page");
        assert_eq!(pick_update_asset("installer", &[]).0, "page");
        assert!(is_newer_version("1.5.0", "1.6.0"));
        assert!(!is_newer_version("1.6.0", "1.5.9"));
    }
}
