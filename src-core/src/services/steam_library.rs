use chrono::Utc;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

const STEAMID_BASE: u64 = 76_561_197_960_265_728;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SteamInstall {
    pub steam_dir: String,
    pub user_id3: String,
    pub user_id64: String,
    pub persona_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortcutAdded {
    pub shortcut_appid: u32,
    pub steam_dir: String,
    pub user_id3: String,
    pub grid_files: Vec<String>,
    #[serde(default)]
    pub steam_restarted: bool,
}

pub const STEAM_RUNNING_ERROR: &str = "STEAM_RUNNING";

pub fn library_event(from_shortcuts: bool, close_requested: bool, result: &Result<ShortcutAdded, String>) -> serde_json::Value {
    let from = if from_shortcuts { "shortcuts" } else { "step" };
    let mut event = match result {
        Ok(added) => serde_json::json!({
            "ok": true, "outcome": "complete", "restarted": added.steam_restarted,
            "grid": !added.grid_files.is_empty(),
        }),
        Err(error) if error == STEAM_RUNNING_ERROR => serde_json::json!({"outcome": "needs_confirmation"}),
        Err(error) => {
            let class = match error.as_str() {
                e if e.starts_with("Could not ask Steam to close:") => "close_failed",
                e if e.starts_with("Steam did not close within") => "close_timeout",
                e if e.starts_with("read shortcuts.vdf:") => "read_failed",
                e if e.starts_with("parse existing shortcuts.vdf:") => "parse_failed",
                e if e.starts_with("backup shortcuts.vdf:") => "backup_failed",
                e if e.starts_with("write shortcuts.vdf:") || e.starts_with("create config dir:") => "write_failed",
                e if e.starts_with("Steam was found in ") => "no_user",
                e if e.starts_with("Folder not found:") || e.starts_with("No Steam installation") || e.starts_with("Steam was not found") => "not_found",
                _ => "unknown",
            };
            serde_json::json!({"ok": false, "outcome": "failed", "fail_class": class})
        }
    };
    event["from"] = from.into();
    event["close_requested"] = close_requested.into();
    event
}

#[derive(Debug, Clone)]
enum VdfNode {
    Object(Vec<(String, VdfNode)>),
    String(String),
    Int32(i32),
}

fn read_cstring(bytes: &[u8], pos: &mut usize) -> Result<String, String> {
    let start = *pos;
    while *pos < bytes.len() && bytes[*pos] != 0 {
        *pos += 1;
    }
    if *pos >= bytes.len() {
        return Err("unexpected eof while reading cstring".into());
    }
    let s = std::str::from_utf8(&bytes[start..*pos])
        .map_err(|e| format!("invalid utf8 in cstring: {}", e))?
        .to_string();
    *pos += 1;
    Ok(s)
}

fn read_object(bytes: &[u8], pos: &mut usize) -> Result<Vec<(String, VdfNode)>, String> {
    let mut entries = Vec::new();
    while *pos < bytes.len() {
        let tag = bytes[*pos];
        *pos += 1;
        match tag {
            0x08 => return Ok(entries),
            0x00 => {
                let key = read_cstring(bytes, pos)?;
                let child = read_object(bytes, pos)?;
                entries.push((key, VdfNode::Object(child)));
            }
            0x01 => {
                let key = read_cstring(bytes, pos)?;
                let value = read_cstring(bytes, pos)?;
                entries.push((key, VdfNode::String(value)));
            }
            0x02 => {
                let key = read_cstring(bytes, pos)?;
                if *pos + 4 > bytes.len() {
                    return Err("eof while reading int32".into());
                }
                let v = i32::from_le_bytes([
                    bytes[*pos],
                    bytes[*pos + 1],
                    bytes[*pos + 2],
                    bytes[*pos + 3],
                ]);
                *pos += 4;
                entries.push((key, VdfNode::Int32(v)));
            }
            other => return Err(format!("unknown vdf tag {:#x} at {}", other, *pos - 1)),
        }
    }
    Err("unexpected eof while reading shortcuts".into())
}

fn write_cstring(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}

fn write_object(out: &mut Vec<u8>, entries: &[(String, VdfNode)]) {
    for (k, v) in entries {
        match v {
            VdfNode::Object(children) => {
                out.push(0x00);
                write_cstring(out, k);
                write_object(out, children);
                out.push(0x08);
            }
            VdfNode::String(s) => {
                out.push(0x01);
                write_cstring(out, k);
                write_cstring(out, s);
            }
            VdfNode::Int32(n) => {
                out.push(0x02);
                write_cstring(out, k);
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
    }
}

fn parse_shortcuts(bytes: &[u8]) -> Result<Vec<(String, VdfNode)>, String> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut pos = 0;
    if bytes[pos] != 0x00 {
        return Err(format!("expected 0x00 at start, got {:#x}", bytes[pos]));
    }
    pos += 1;
    let root_key = read_cstring(bytes, &mut pos)?;
    if root_key != "shortcuts" {
        return Err(format!("expected 'shortcuts' root, got '{}'", root_key));
    }
    read_object(bytes, &mut pos)
}

fn serialize_shortcuts(entries: &[(String, VdfNode)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(0x00);
    write_cstring(&mut out, "shortcuts");
    write_object(&mut out, entries);
    out.push(0x08);
    out.push(0x08);
    out
}

fn parse_text_vdf_loginusers(text: &str) -> Vec<(String, std::collections::HashMap<String, String>)> {
    let mut out = Vec::new();
    let mut current_id: Option<String> = None;
    let mut current_map = std::collections::HashMap::new();
    let mut depth: u32 = 0;
    for raw in text.lines() {
        let line = raw.trim();
        if line == "{" {
            depth += 1;
            continue;
        }
        if line == "}" {
            if depth == 2 {
                if let Some(id) = current_id.take() {
                    out.push((id, std::mem::take(&mut current_map)));
                }
            }
            depth = depth.saturating_sub(1);
            continue;
        }
        if depth == 1 && line.starts_with('"') {
            if let Some(end) = line[1..].find('"') {
                current_id = Some(line[1..=end].to_string());
            }
            continue;
        }
        if depth == 2 && line.starts_with('"') {
            let mut parts = line.splitn(2, "\"\t\t\"");
            if let Some(key_part) = parts.next() {
                if let Some(value_part) = parts.next() {
                    let key = key_part.trim_start_matches('"').to_string();
                    let value = value_part.trim_end_matches('"').to_string();
                    current_map.insert(key, value);
                    continue;
                }
            }
            let mut chunks = line.split('"').filter(|s| !s.trim().is_empty());
            let key = chunks.next().unwrap_or("").to_string();
            let value = chunks.next().unwrap_or("").to_string();
            if !key.is_empty() {
                current_map.insert(key, value);
            }
        }
    }
    out
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

static CUSTOM_DIR: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

pub fn normalize_steam_dir(raw: &str) -> Option<PathBuf> {
    let raw = raw.trim().trim_matches('"');
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    let is_launcher = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.to_ascii_lowercase())
        .is_some_and(|n| matches!(n.as_str(), "steam.exe" | "steam.sh" | "steam"));
    if path.is_file() || is_launcher && !path.is_dir() {
        return path.parent().map(Path::to_path_buf);
    }
    Some(path)
}

pub fn set_custom_dir(raw: &str) {
    if let Ok(mut dir) = CUSTOM_DIR.write() {
        *dir = normalize_steam_dir(raw);
    }
}

fn custom_dir() -> Option<PathBuf> {
    CUSTOM_DIR.read().ok().and_then(|d| d.clone())
}

fn linux_steam_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        out.push(PathBuf::from(data).join("Steam"));
    }
    if let Some(home) = home_dir() {
        out.push(home.join(".steam").join("steam"));
        out.push(home.join(".steam").join("root"));
        out.push(home.join(".local").join("share").join("Steam"));
        out.push(home.join("snap").join("steam").join("common").join(".local").join("share").join("Steam"));
        out.push(
            home.join(".var")
                .join("app")
                .join("com.valvesoftware.Steam")
                .join(".local")
                .join("share")
                .join("Steam"),
        );
    }
    out
}

#[cfg(any(windows, test))]
fn registry_path(value: &str) -> Option<PathBuf> {
    let path = value.trim();
    (!path.is_empty()).then(|| PathBuf::from(path.replace('/', "\\")))
}

#[cfg(windows)]
fn registry_steam_paths() -> Vec<PathBuf> {
    use windows_registry::{CURRENT_USER, LOCAL_MACHINE};

    [
        (CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        (LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
        (LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
    ]
    .into_iter()
    .filter_map(|(root, key, name)| {
        let value = root.open(key).ok()?.get_string(name).ok()?;
        registry_path(&value)
    })
    .collect()
}

#[cfg(target_os = "windows")]
fn windows_steam_candidates() -> Vec<PathBuf> {
    let mut out = registry_steam_paths();
    if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
        out.push(PathBuf::from(pf86).join("Steam"));
    }
    if let Ok(pf) = std::env::var("ProgramFiles") {
        out.push(PathBuf::from(pf).join("Steam"));
    }
    out
}

#[cfg(not(target_os = "windows"))]
fn windows_steam_candidates() -> Vec<PathBuf> {
    Vec::new()
}

pub(crate) fn steam_candidates() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = custom_dir().into_iter().collect();
    out.extend(mac_steam_candidates());
    out.extend(linux_steam_candidates());
    out.extend(windows_steam_candidates());
    out
}

fn mac_steam_candidates() -> Vec<PathBuf> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    home_dir()
        .map(|home| vec![home.join("Library").join("Application Support").join("Steam")])
        .unwrap_or_default()
}

#[derive(Debug, PartialEq, Eq)]
enum Inspect {
    Missing,
    NotSteam,
    NoUser,
}

fn looks_like_steam(dir: &Path) -> bool {
    ["steam.exe", "steam.sh", "steam", "steamapps", "config"]
        .iter()
        .any(|entry| dir.join(entry).exists())
}

fn inspect_dir(dir: &Path) -> Result<SteamInstall, Inspect> {
    let resolved = std::fs::canonicalize(dir).map_err(|_| Inspect::Missing)?;
    if !resolved.is_dir() {
        return Err(Inspect::Missing);
    }
    if !looks_like_steam(&resolved) {
        return Err(Inspect::NotSteam);
    }
    let text = std::fs::read_to_string(resolved.join("config").join("loginusers.vdf"))
        .map_err(|_| Inspect::NoUser)?;
    let users = parse_text_vdf_loginusers(&text);
    let chosen = users
        .iter()
        .find(|(_, m)| m.get("MostRecent").map(|v| v == "1").unwrap_or(false))
        .cloned()
        .or_else(|| users.first().cloned());
    let (id64_str, fields) = chosen.ok_or(Inspect::NoUser)?;
    let id64: u64 = id64_str.parse().map_err(|_| Inspect::NoUser)?;
    let id3 = id64.checked_sub(STEAMID_BASE).ok_or(Inspect::NoUser)?.to_string();
    if !resolved.join("userdata").join(&id3).exists() {
        return Err(Inspect::NoUser);
    }
    Ok(SteamInstall {
        steam_dir: resolved.to_string_lossy().to_string(),
        user_id3: id3,
        user_id64: id64_str,
        persona_name: fields.get("PersonaName").cloned(),
    })
}

fn inspect_error(dir: &Path, problem: Inspect) -> String {
    let shown = dir.to_string_lossy();
    match problem {
        Inspect::Missing => format!("Folder not found: {}", shown),
        Inspect::NotSteam => format!("No Steam installation in this folder: {}", shown),
        Inspect::NoUser => format!(
            "Steam was found in {}, but no user has signed in there yet. Start Steam and sign in once.",
            shown
        ),
    }
}

pub fn check_steam_dir(raw: &str) -> Result<SteamInstall, String> {
    let dir = normalize_steam_dir(raw).ok_or_else(|| "No folder selected".to_string())?;
    inspect_dir(&dir).map_err(|problem| inspect_error(&dir, problem))
}

pub fn detect_steam() -> Result<SteamInstall, String> {
    let custom = custom_dir();
    let mut without_user: Option<PathBuf> = None;
    for candidate in steam_candidates() {
        match inspect_dir(&candidate) {
            Ok(install) => return Ok(install),
            Err(problem) => {
                if custom.as_deref() == Some(candidate.as_path()) {
                    return Err(inspect_error(&candidate, problem));
                }
                if problem == Inspect::NoUser && without_user.is_none() {
                    without_user = Some(candidate);
                }
            }
        }
    }
    match without_user {
        Some(dir) => Err(inspect_error(&dir, Inspect::NoUser)),
        None => Err("Steam was not found. Choose your Steam folder in the settings.".into()),
    }
}

pub fn generate_shortcut_appid(exe: &str, app_name: &str) -> u32 {
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(exe.as_bytes());
    hasher.update(app_name.as_bytes());
    hasher.finalize() | 0x8000_0000
}

fn build_shortcut_node(
    appid: u32,
    app_name: &str,
    exe_quoted: &str,
    start_dir: &str,
    icon: &str,
    launch_options: &str,
) -> VdfNode {
    VdfNode::Object(vec![
        ("appid".into(), VdfNode::Int32(appid as i32)),
        ("AppName".into(), VdfNode::String(app_name.into())),
        ("Exe".into(), VdfNode::String(exe_quoted.into())),
        ("StartDir".into(), VdfNode::String(start_dir.into())),
        ("icon".into(), VdfNode::String(icon.into())),
        ("ShortcutPath".into(), VdfNode::String(String::new())),
        (
            "LaunchOptions".into(),
            VdfNode::String(launch_options.into()),
        ),
        ("IsHidden".into(), VdfNode::Int32(0)),
        ("AllowDesktopConfig".into(), VdfNode::Int32(1)),
        ("AllowOverlay".into(), VdfNode::Int32(1)),
        ("OpenVR".into(), VdfNode::Int32(0)),
        ("Devkit".into(), VdfNode::Int32(0)),
        ("DevkitGameID".into(), VdfNode::String(String::new())),
        ("DevkitOverrideAppID".into(), VdfNode::Int32(0)),
        ("LastPlayTime".into(), VdfNode::Int32(0)),
        ("FlatpakAppID".into(), VdfNode::String(String::new())),
        ("sortas".into(), VdfNode::String(String::new())),
        ("tags".into(), VdfNode::Object(Vec::new())),
    ])
}

fn shortcut_index_entries(entries: &[(String, VdfNode)]) -> usize {
    entries.len()
}

fn shortcut_appid_in_entry(entry: &(String, VdfNode)) -> Option<u32> {
    let VdfNode::Object(fields) = &entry.1 else {
        return None;
    };
    for (k, v) in fields {
        if k.eq_ignore_ascii_case("appid") {
            if let VdfNode::Int32(n) = v {
                return Some(*n as u32);
            }
        }
    }
    None
}

fn shortcut_string_field<'a>(entry: &'a (String, VdfNode), name: &str) -> Option<&'a str> {
    let VdfNode::Object(fields) = &entry.1 else {
        return None;
    };
    fields.iter().find_map(|(k, v)| match v {
        VdfNode::String(s) if k.eq_ignore_ascii_case(name) => Some(s.as_str()),
        _ => None,
    })
}

fn same_exe(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().trim_matches('"').replace('\\', "/");
    if cfg!(target_os = "windows") {
        norm(a).eq_ignore_ascii_case(&norm(b))
    } else {
        norm(a) == norm(b)
    }
}

pub fn find_shortcut_appid(exe_path: &str) -> Option<u32> {
    let install = detect_steam().ok()?;
    let path = PathBuf::from(&install.steam_dir)
        .join("userdata")
        .join(&install.user_id3)
        .join("config")
        .join("shortcuts.vdf");
    let entries = parse_shortcuts(&std::fs::read(path).ok()?).ok()?;
    entries
        .iter()
        .find(|e| shortcut_string_field(e, "Exe").is_some_and(|exe| same_exe(exe, exe_path)))
        .and_then(shortcut_appid_in_entry)
}

pub fn shortcuts_path() -> Option<PathBuf> {
    let install = detect_steam().ok()?;
    Some(
        PathBuf::from(&install.steam_dir)
            .join("userdata")
            .join(&install.user_id3)
            .join("config")
            .join("shortcuts.vdf"),
    )
}

pub fn retarget_shortcuts_in(path: &Path, from_exe: &str, to_exe: &str) -> Result<usize, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read shortcuts.vdf: {}", e))?;
    let mut entries = parse_shortcuts(&bytes)?;
    let to_dir = Path::new(to_exe).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let mut changed = 0;
    for entry in entries.iter_mut() {
        let matches = shortcut_string_field(entry, "Exe").is_some_and(|exe| same_exe(exe, from_exe));
        if !matches {
            continue;
        }
        let VdfNode::Object(fields) = &mut entry.1 else { continue };
        for (k, v) in fields.iter_mut() {
            if k.eq_ignore_ascii_case("Exe") {
                *v = VdfNode::String(quote_exe(to_exe));
            } else if k.eq_ignore_ascii_case("StartDir") {
                let quoted = matches!(v, VdfNode::String(s) if s.starts_with('"'));
                *v = VdfNode::String(if quoted { quote_exe(&to_dir) } else { to_dir.clone() });
            }
        }
        changed += 1;
    }
    if changed > 0 {
        write_shortcuts(path, &bytes, &serialize_shortcuts(&entries))?;
    }
    Ok(changed)
}

pub fn has_shortcut_for(exe: &str) -> bool {
    shortcuts_path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| parse_shortcuts(&b).ok())
        .is_some_and(|entries| {
            entries
                .iter()
                .any(|e| shortcut_string_field(e, "Exe").is_some_and(|x| same_exe(x, exe)))
        })
}

pub fn run_shortcut(appid: u32) -> Result<(), String> {
    let install = detect_steam()?;
    let game_id = (u64::from(appid) << 32) | 0x0200_0000;
    steam_command(Path::new(&install.steam_dir))
        .arg(format!("steam://rungameid/{}", game_id))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not start Steam: {}", e))
}

pub fn quote_exe(path: &str) -> String {
    format!("\"{}\"", path)
}

pub fn add_or_replace_shortcut(
    steam_dir: &Path,
    user_id3: &str,
    app_name: &str,
    exe_path: &str,
    start_dir: &str,
    icon: &str,
    launch_options: &str,
) -> Result<u32, String> {
    let shortcuts_path = steam_dir
        .join("userdata")
        .join(user_id3)
        .join("config")
        .join("shortcuts.vdf");

    let existing_bytes = match std::fs::read(&shortcuts_path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("read shortcuts.vdf: {}", e)),
    };
    let mut entries = if existing_bytes.is_empty() {
        Vec::new()
    } else {
        parse_shortcuts(&existing_bytes)
            .map_err(|e| format!("parse existing shortcuts.vdf: {}", e))?
    };

    let exe_quoted = quote_exe(exe_path);
    let appid = generate_shortcut_appid(&exe_quoted, app_name);
    let new_node = build_shortcut_node(appid, app_name, &exe_quoted, start_dir, icon, launch_options);

    let mut replaced = false;
    for entry in entries.iter_mut() {
        if shortcut_appid_in_entry(entry) == Some(appid) {
            entry.1 = new_node.clone();
            replaced = true;
            break;
        }
    }
    if !replaced {
        let index = shortcut_index_entries(&entries).to_string();
        entries.push((index, new_node));
    }

    let bytes = serialize_shortcuts(&entries);

    if let Some(parent) = shortcuts_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create config dir: {}", e))?;
    }
    write_shortcuts(&shortcuts_path, &existing_bytes, &bytes)?;
    Ok(appid)
}

fn write_shortcuts(shortcuts_path: &Path, existing_bytes: &[u8], bytes: &[u8]) -> Result<(), String> {
    if !existing_bytes.is_empty() {
        std::fs::write(shortcuts_path.with_extension("vdf.bak"), existing_bytes)
            .map_err(|e| format!("backup shortcuts.vdf: {}", e))?;
    }
    let tmp = shortcuts_path.with_extension(format!("vdf.{}.tmp", uuid::Uuid::new_v4()));
    if let Err(e) = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, shortcuts_path)) {
        let _ = std::fs::remove_file(tmp);
        return Err(format!("write shortcuts.vdf: {}", e));
    }
    Ok(())
}

fn image_ext(url: &str) -> Option<&'static str> {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    if path.ends_with(".png") {
        Some("png")
    } else if path.ends_with(".jpg") || path.ends_with(".jpeg") {
        Some("jpg")
    } else {
        None
    }
}

async fn download_to(client: &Client, url: &str, dest: &Path) -> bool {
    let resp = match client
        .get(url)
        .timeout(Duration::from_secs(15))
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => return false,
    };
    let is_image = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|v| v.starts_with("image/"));
    if !resp.status().is_success() || !is_image {
        return false;
    }
    let bytes = match resp.bytes().await {
        Ok(b) => b,
        Err(_) => return false,
    };
    std::fs::write(dest, &bytes).is_ok()
}

pub async fn download_grid_art(
    client: &Client,
    steam_dir: &Path,
    user_id3: &str,
    shortcut_appid: u32,
    steam_app_id: &str,
) -> (Vec<String>, Option<String>) {
    let grid_dir = steam_dir
        .join("userdata")
        .join(user_id3)
        .join("config")
        .join("grid");
    if std::fs::create_dir_all(&grid_dir).is_err() {
        return (Vec::new(), None);
    }

    let resolved = crate::services::steam_assets::game_assets(client, steam_app_id).await;
    let legacy = crate::services::steam_assets::legacy(steam_app_id);
    let targets: [(&str, [Option<String>; 2], &str); 4] = [
        ("", [resolved.header.clone(), legacy.header.clone()], "jpg"),
        ("p", [resolved.capsule.clone(), legacy.capsule.clone()], "jpg"),
        ("_hero", [resolved.hero.clone(), legacy.hero.clone()], "jpg"),
        ("_logo", [resolved.logo.clone(), legacy.logo.clone()], "png"),
    ];

    let mut written = Vec::new();
    for (suffix, candidates, default_ext) in targets.iter() {
        for url in candidates.iter().flatten() {
            let ext = image_ext(url).unwrap_or(default_ext);
            let dest = grid_dir.join(format!("{}{}.{}", shortcut_appid, suffix, ext));
            if download_to(client, url, &dest).await {
                written.push(dest.to_string_lossy().to_string());
                break;
            }
        }
    }

    let icon_path = match resolved.icon {
        Some(url) => {
            let dest = grid_dir.join(format!("{}_icon.jpg", shortcut_appid));
            if download_to(client, &url, &dest).await {
                let p = dest.to_string_lossy().to_string();
                written.push(p.clone());
                Some(p)
            } else {
                None
            }
        }
        None => None,
    };

    (written, icon_path)
}

#[cfg(any(windows, test))]
fn is_steam_exe(name: &[u16]) -> bool {
    let name = name.split(|&c| c == 0).next().unwrap_or_default();
    name.len() == "steam.exe".len()
        && String::from_utf16_lossy(name).eq_ignore_ascii_case("steam.exe")
}

pub fn is_steam_running() -> bool {
    #[cfg(windows)]
    {
        use windows::core::Owned;
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        };

        let Ok(handle) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return false;
        };
        let snapshot = unsafe { Owned::new(handle) };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut result = unsafe { Process32FirstW(*snapshot, &mut entry) };
        while result.is_ok() {
            if is_steam_exe(&entry.szExeFile) {
                return true;
            }
            result = unsafe { Process32NextW(*snapshot, &mut entry) };
        }
        false
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc")
            .map(|entries| {
                entries.flatten().any(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .chars()
                        .all(|c| c.is_ascii_digit())
                        && std::fs::read_to_string(e.path().join("comm"))
                            .map(|c| c.trim() == "steam")
                            .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("pgrep")
            .args(["-x", "steam_osx"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        false
    }
}

fn steam_command(steam_dir: &Path) -> std::process::Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new(steam_dir.join("steam.exe"));
        cmd.creation_flags(0x08000000);
        cmd
    }
    #[cfg(target_os = "macos")]
    {
        let _ = steam_dir;
        let binary = home_dir()
            .map(|h| h.join("Applications"))
            .into_iter()
            .chain(std::iter::once(PathBuf::from("/Applications")))
            .map(|apps| apps.join("Steam.app").join("Contents").join("MacOS").join("steam_osx"))
            .find(|p| p.exists());
        match binary {
            Some(path) => std::process::Command::new(path),
            None => {
                let mut cmd = std::process::Command::new("open");
                cmd.args(["-a", "Steam", "--args"]);
                cmd
            }
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let script = steam_dir.join("steam.sh");
        if script.exists() {
            std::process::Command::new(script)
        } else {
            std::process::Command::new("steam")
        }
    }
}

pub async fn shutdown_steam(steam_dir: &Path) -> Result<(), String> {
    steam_command(steam_dir)
        .arg("-shutdown")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not ask Steam to close: {}", e))?;
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if !is_steam_running() {
            tokio::time::sleep(Duration::from_secs(1)).await;
            return Ok(());
        }
    }
    Err("Steam did not close within 30 seconds. Please close Steam yourself and try again.".into())
}

pub fn start_steam(steam_dir: &Path) -> Result<(), String> {
    steam_command(steam_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not start Steam: {}", e))
}

pub async fn add_to_steam_library(
    client: &Client,
    steam_app_id: &str,
    app_name: &str,
    exe_path: &str,
    start_dir: &str,
    launch_options: &str,
    close_steam: bool,
) -> Result<ShortcutAdded, String> {
    let install = detect_steam()?;
    let steam_dir = PathBuf::from(&install.steam_dir);

    let running = is_steam_running();
    if running && !close_steam {
        return Err(STEAM_RUNNING_ERROR.to_string());
    }

    let exe_quoted_for_id = quote_exe(exe_path);
    let appid = generate_shortcut_appid(&exe_quoted_for_id, app_name);

    let (grid_files, icon_path) =
        download_grid_art(client, &steam_dir, &install.user_id3, appid, steam_app_id).await;

    let icon = icon_path.unwrap_or_default();

    if running {
        shutdown_steam(&steam_dir).await?;
    }

    if is_steam_running() {
        return Err(STEAM_RUNNING_ERROR.to_string());
    }
    let written = add_or_replace_shortcut(
        &steam_dir,
        &install.user_id3,
        app_name,
        exe_path,
        start_dir,
        &icon,
        launch_options,
    );

    let steam_restarted = running && start_steam(&steam_dir).is_ok();
    written?;

    let _ = Utc::now();
    Ok(ShortcutAdded {
        shortcut_appid: appid,
        steam_dir: install.steam_dir,
        user_id3: install.user_id3,
        grid_files,
        steam_restarted,
    })
}

#[cfg(test)]
mod tests {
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
}


#[cfg(test)]
mod retarget_tests {
    use super::*;

    #[test]
    fn a_steam_entry_points_at_the_loader_and_back() {
        let dir = std::env::temp_dir().join(format!("smd-shortcuts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shortcuts.vdf");
        let exe = "C:\\Games\\Game\\Game.exe";
        let loader = "C:\\Games\\Game\\steamclient_loader_x64.exe";
        let node = build_shortcut_node(7, "Game", &quote_exe(exe), "\"C:\\Games\\Game\"", "", "");
        std::fs::write(&path, serialize_shortcuts(&[("0".into(), node)])).unwrap();
        assert_eq!(retarget_shortcuts_in(&path, exe, loader).unwrap(), 1);
        let entries = parse_shortcuts(&std::fs::read(&path).unwrap()).unwrap();
        assert!(same_exe(shortcut_string_field(&entries[0], "Exe").unwrap(), loader));
        assert_eq!(shortcut_appid_in_entry(&entries[0]), Some(7));
        assert_eq!(retarget_shortcuts_in(&path, exe, loader).unwrap(), 0);
        assert_eq!(retarget_shortcuts_in(&path, loader, exe).unwrap(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
