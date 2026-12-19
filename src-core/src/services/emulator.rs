use bzip2::read::BzDecoder;
use regex::bytes::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tar::Archive;
use walkdir::WalkDir;

const RELEASES_API: &str = "https://api.github.com/repos/Detanup01/gbe_fork/releases/latest";
const USER_AGENT: &str = "SteamManifestDownloader";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Variant {
    Regular,
    Experimental,
}

impl Variant {
    pub fn as_str(self) -> &'static str {
        self.folder()
    }

    fn folder(self) -> &'static str {
        match self {
            Variant::Regular => "regular",
            Variant::Experimental => "experimental",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Windows,
    Linux,
}

impl Platform {
    fn asset_name(self) -> &'static str {
        match self {
            Platform::Windows => "emu-win-release-vs26.7z",
            Platform::Linux => "emu-linux-release.tar.bz2",
        }
    }
    fn asset_match(
        self,
    ) -> (
        &'static str,
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
    ) {
        match self {
            Platform::Windows => ("win", ".7z", &["release"], &["debug"]),
            Platform::Linux => ("linux", ".tar.bz2", &["release"], &["debug"]),
        }
    }
    pub fn cache_subdir(self) -> &'static str {
        match self {
            Platform::Windows => "windows",
            Platform::Linux => "linux",
        }
    }
    fn emu_filename(self, x64: bool) -> &'static str {
        match (self, x64) {
            (Platform::Windows, true) => "steam_api64.dll",
            (Platform::Windows, false) => "steam_api.dll",
            (Platform::Linux, _) => "libsteam_api.so",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub tag: String,
    pub published_at: String,
    pub windows_url: String,
    pub windows_size: u64,
    pub linux_url: String,
    pub linux_size: u64,
    pub windows_cached: bool,
    pub linux_cached: bool,
    pub cache_root: String,
    #[serde(default)]
    pub bundled: bool,
    #[serde(default)]
    pub local_tag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannedFile {
    pub path: String,
    pub platform: Platform,
    pub arch: String,
    pub is_patched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader: Option<String>,
}

pub mod fail {
    pub const EMU_BINARY_MISSING: &str = "emu_binary_missing";
    pub const INTERFACES_FAILED: &str = "interfaces_failed";
    pub const BACKUP_FAILED: &str = "backup_failed";
    pub const COPY_FAILED: &str = "copy_failed";
    pub const SETTINGS_WRITE_FAILED: &str = "settings_write_failed";
    pub const NO_PARENT_DIR: &str = "no_parent_dir";
    pub const FOLDER_MISSING: &str = "folder_missing";
    pub const NO_BACKUP: &str = "no_backup";
    pub const RESTORE_FAILED: &str = "restore_failed";
}

pub type TargetError = (&'static str, String);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplaceResult {
    pub path: String,
    pub backup_path: Option<String>,
    pub success: bool,
    pub error: Option<String>,
    #[serde(default, rename = "failClass")]
    pub fail_class: Option<String>,
    #[serde(default, rename = "dlcCount", skip_serializing_if = "Option::is_none")]
    pub dlc_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    #[serde(default)]
    pub links: usize,
}

impl ReplaceResult {
    pub fn new(path: &str) -> Self {
        ReplaceResult {
            path: path.to_string(),
            backup_path: None,
            success: false,
            error: None,
            fail_class: None,
            dlc_count: None,
            shortcut: None,
            links: 0,
        }
    }
}

pub fn render_app_ini(dlcs: &[(String, String)]) -> String {
    let mut out = String::from(INI_HEADER);
    out.push_str("[app::dlcs]\nunlock_all=0\n");
    for (id, name) in dlcs {
        let name: String = name.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        out.push_str(&format!("{}={}\n", id.trim(), name.trim()));
    }
    out
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EmuSettings {
    pub account_name: Option<String>,
    pub account_steamid: Option<String>,
    pub language: Option<String>,
    pub ip_country: Option<String>,
    pub local_save_path: Option<String>,
    pub saves_folder_name: Option<String>,
    pub offline: Option<bool>,
    pub steam_deck: Option<bool>,
    pub disable_networking: Option<bool>,
    pub disable_lan_only: Option<bool>,
    pub record_playtime: Option<bool>,
    pub achievements_bypass: Option<bool>,
    pub force_steamhttp_success: Option<bool>,
    pub enable_steam_preowned_ids: Option<bool>,
    pub free_weekend: Option<bool>,
    pub disable_steamoverlaygameid_env_var: Option<bool>,
    pub enable_experimental_overlay: Option<bool>,
    pub disable_achievement_notification: Option<bool>,
    pub overlay_always_show_fps: Option<bool>,
    pub overlay_always_show_playtime: Option<bool>,
    pub key_combo: Option<String>,
    pub font_size: Option<f32>,
    pub steam_hardware_type: Option<u32>,
    pub is_under_proton: Option<bool>,
    pub enable_account_avatar: Option<bool>,
    pub new_app_ticket: Option<bool>,
    pub pause_total_when_unfocused: Option<bool>,
    pub pause_session_when_unfocused: Option<bool>,
    pub allow_unknown_stats: Option<bool>,
    pub listen_port: Option<u32>,
    pub disable_lobby_creation: Option<bool>,
    pub share_leaderboards_over_network: Option<bool>,
    pub hook_delay_sec: Option<u32>,
    pub screenshot_combo: Option<String>,
    pub disable_friend_notification: Option<bool>,
    pub disable_achievement_progress: Option<bool>,
    pub disable_warning_any: Option<bool>,
    pub overlay_always_show_frametime: Option<bool>,
    pub overlay_always_show_user_info: Option<bool>,
    pub enable_screenshot: Option<bool>,
    pub notification_duration_achievement: Option<f32>,
    pub controller_type: Option<String>,
    pub font_override: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IniFile {
    User,
    Main,
    Overlay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IniKind {
    Text,
    Bool,
    Int,
    Float,
}

impl IniKind {
    fn render(self, v: &serde_json::Value) -> Option<String> {
        match self {
            IniKind::Text => v.as_str().map(|s| s.replace(['\n', '\r'], " ").trim().to_string()).filter(|s| !s.is_empty()),
            IniKind::Bool => v.as_bool().map(|b| bool_to_ini(b).to_string()),
            IniKind::Int => v.as_u64().map(|n| n.to_string()),
            IniKind::Float => v.as_f64().map(|n| format!("{}", n as f32)),
        }
    }

    fn parse(self, raw: &str) -> Option<serde_json::Value> {
        let raw = raw.trim();
        match self {
            IniKind::Text => Some(serde_json::Value::String(raw.to_string())).filter(|_| !raw.is_empty()),
            IniKind::Bool => ini_from_bool(raw).map(serde_json::Value::Bool),
            IniKind::Int => raw.parse::<u32>().ok().map(|n| serde_json::json!(n)),
            IniKind::Float => raw.parse::<f32>().ok().filter(|n| n.is_finite()).map(|n| serde_json::json!(n)),
        }
    }
}

struct IniField {
    key: &'static str,
    file: IniFile,
    section: &'static str,
    ini: &'static str,
    kind: IniKind,
}

const fn field(key: &'static str, file: IniFile, section: &'static str, ini: &'static str, kind: IniKind) -> IniField {
    IniField { key, file, section, ini, kind }
}

const INI_FIELDS: &[IniField] = &[
    field("account_name", IniFile::User, "user::general", "account_name", IniKind::Text),
    field("account_steamid", IniFile::User, "user::general", "account_steamid", IniKind::Text),
    field("language", IniFile::User, "user::general", "language", IniKind::Text),
    field("ip_country", IniFile::User, "user::general", "ip_country", IniKind::Text),
    field("local_save_path", IniFile::User, "user::saves", "local_save_path", IniKind::Text),
    field("saves_folder_name", IniFile::User, "user::saves", "saves_folder_name", IniKind::Text),
    field("offline", IniFile::Main, "main::general", "offline", IniKind::Bool),
    field("steam_deck", IniFile::Main, "main::general", "steam_deck", IniKind::Bool),
    field("steam_hardware_type", IniFile::Main, "main::general", "steam_hardware_type", IniKind::Int),
    field("is_under_proton", IniFile::Main, "main::general", "is_under_proton", IniKind::Bool),
    field("enable_account_avatar", IniFile::Main, "main::general", "enable_account_avatar", IniKind::Bool),
    field("new_app_ticket", IniFile::Main, "main::general", "new_app_ticket", IniKind::Bool),
    field("disable_networking", IniFile::Main, "main::connectivity", "disable_networking", IniKind::Bool),
    field("disable_lan_only", IniFile::Main, "main::connectivity", "disable_lan_only", IniKind::Bool),
    field("listen_port", IniFile::Main, "main::connectivity", "listen_port", IniKind::Int),
    field("disable_lobby_creation", IniFile::Main, "main::connectivity", "disable_lobby_creation", IniKind::Bool),
    field("share_leaderboards_over_network", IniFile::Main, "main::connectivity", "share_leaderboards_over_network", IniKind::Bool),
    field("record_playtime", IniFile::Main, "main::stats", "record_playtime", IniKind::Bool),
    field("pause_total_when_unfocused", IniFile::Main, "main::stats", "pause_total_when_unfocused", IniKind::Bool),
    field("pause_session_when_unfocused", IniFile::Main, "main::stats", "pause_session_when_unfocused", IniKind::Bool),
    field("allow_unknown_stats", IniFile::Main, "main::stats", "allow_unknown_stats", IniKind::Bool),
    field("achievements_bypass", IniFile::Main, "main::misc", "achievements_bypass", IniKind::Bool),
    field("force_steamhttp_success", IniFile::Main, "main::misc", "force_steamhttp_success", IniKind::Bool),
    field("enable_steam_preowned_ids", IniFile::Main, "main::misc", "enable_steam_preowned_ids", IniKind::Bool),
    field("free_weekend", IniFile::Main, "main::misc", "free_weekend", IniKind::Bool),
    field("disable_steamoverlaygameid_env_var", IniFile::Main, "main::misc", "disable_steamoverlaygameid_env_var", IniKind::Bool),
    field("enable_experimental_overlay", IniFile::Overlay, "overlay::general", "enable_experimental_overlay", IniKind::Bool),
    field("hook_delay_sec", IniFile::Overlay, "overlay::general", "hook_delay_sec", IniKind::Int),
    field("disable_achievement_notification", IniFile::Overlay, "overlay::general", "disable_achievement_notification", IniKind::Bool),
    field("disable_friend_notification", IniFile::Overlay, "overlay::general", "disable_friend_notification", IniKind::Bool),
    field("disable_achievement_progress", IniFile::Overlay, "overlay::general", "disable_achievement_progress", IniKind::Bool),
    field("disable_warning_any", IniFile::Overlay, "overlay::general", "disable_warning_any", IniKind::Bool),
    field("enable_screenshot", IniFile::Overlay, "overlay::general", "enable_screenshot", IniKind::Bool),
    field("overlay_always_show_fps", IniFile::Overlay, "overlay::general", "overlay_always_show_fps", IniKind::Bool),
    field("overlay_always_show_frametime", IniFile::Overlay, "overlay::general", "overlay_always_show_frametime", IniKind::Bool),
    field("overlay_always_show_playtime", IniFile::Overlay, "overlay::general", "overlay_always_show_playtime", IniKind::Bool),
    field("overlay_always_show_user_info", IniFile::Overlay, "overlay::general", "overlay_always_show_user_info", IniKind::Bool),
    field("key_combo", IniFile::Overlay, "overlay::hotkeys", "key_combo", IniKind::Text),
    field("screenshot_combo", IniFile::Overlay, "overlay::hotkeys", "screenshot_combo", IniKind::Text),
    field("font_size", IniFile::Overlay, "overlay::appearance", "Font_Size", IniKind::Float),
    field("notification_duration_achievement", IniFile::Overlay, "overlay::appearance", "Notification_Duration_Achievement", IniKind::Float),
    field("font_override", IniFile::Overlay, "overlay::appearance", "Font_Override", IniKind::Text),
];

pub const CONTROLLER_TYPES: [&str; 6] = ["XBOX360", "XBOXONE", "PS3", "PS4", "PS5", "SWITCH"];
const APP_CONTROLLER_SECTION: &str = "app::controller";

pub fn merge_app_section(existing: &str, section: &str, kvs: &[(String, String)]) -> String {
    let header = format!("[{}]", section);
    let mut kept = String::new();
    let mut skipping = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            skipping = trimmed.eq_ignore_ascii_case(&header);
        }
        if !skipping {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    if kvs.is_empty() {
        return kept;
    }
    let mut out = kept.trim_end().to_string();
    if out.is_empty() {
        out.push_str(INI_HEADER);
    } else {
        out.push_str("\n\n");
    }
    out.push_str(&header);
    out.push('\n');
    for (k, v) in kvs {
        out.push_str(&format!("{}={}\n", k, v));
    }
    out
}

const INI_HEADER: &str = "# Generated by Steam Manifest Downloader.\n# Edit these settings via the in-app emulator step. Any keys not managed\n# here will be overwritten on re-apply.\n\n";

fn bool_to_ini(b: bool) -> &'static str {
    if b { "1" } else { "0" }
}

fn ini_from_bool(s: &str) -> Option<bool> {
    match s.trim() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_ini_sections(text: &str) -> std::collections::HashMap<String, std::collections::HashMap<String, String>> {
    let mut out: std::collections::HashMap<String, std::collections::HashMap<String, String>> =
        std::collections::HashMap::new();
    let mut current: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            current = Some(line[1..line.len() - 1].trim().to_string());
            continue;
        }
        let Some(section) = current.as_ref() else { continue };
        let Some(eq) = line.find('=') else { continue };
        let key = line[..eq].trim().to_string();
        let val = line[eq + 1..].trim().to_string();
        out.entry(section.clone()).or_default().insert(key, val);
    }
    out
}

impl EmuSettings {
    fn value_map(&self) -> serde_json::Map<String, serde_json::Value> {
        match serde_json::to_value(self) {
            Ok(serde_json::Value::Object(m)) => m,
            _ => serde_json::Map::new(),
        }
    }

    fn render_file(&self, file: IniFile) -> String {
        let values = self.value_map();
        let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
        for f in INI_FIELDS.iter().filter(|f| f.file == file) {
            if f.key == "steam_deck" && values.get("steam_hardware_type").is_some_and(|v| !v.is_null()) {
                continue;
            }
            let Some(text) = values.get(f.key).and_then(|v| f.kind.render(v)) else { continue };
            match sections.iter_mut().find(|(name, _)| name == f.section) {
                Some((_, kvs)) => kvs.push((f.ini.to_string(), text)),
                None => sections.push((f.section.to_string(), vec![(f.ini.to_string(), text)])),
            }
        }
        render_sections(&sections)
    }

    pub fn render_user_ini(&self) -> String {
        self.render_file(IniFile::User)
    }

    pub fn render_main_ini(&self) -> String {
        self.render_file(IniFile::Main)
    }

    pub fn render_overlay_ini(&self) -> String {
        self.render_file(IniFile::Overlay)
    }

    pub fn write_to_dir(&self, dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|e| format!("create steam_settings: {}", e))?;
        let write_or_remove = |name: &str, content: String| -> Result<(), String> {
            let path = dir.join(name);
            if content.trim().is_empty() {
                let _ = fs::remove_file(&path);
                return Ok(());
            }
            fs::write(&path, content).map_err(|e| format!("write {}: {}", name, e))
        };
        write_or_remove("configs.user.ini", self.render_user_ini())?;
        write_or_remove("configs.main.ini", self.render_main_ini())?;
        if self.font_override.is_none() {
            let mut kept = self.clone();
            kept.font_override = EmuSettings::read_from_dir(dir).font_override;
            write_or_remove("configs.overlay.ini", kept.render_overlay_ini())?;
        } else {
            write_or_remove("configs.overlay.ini", self.render_overlay_ini())?;
        }
        let app_path = dir.join("configs.app.ini");
        let existing = fs::read_to_string(&app_path).unwrap_or_default();
        let merged = merge_app_section(&existing, APP_CONTROLLER_SECTION, &self.app_controller());
        if merged != existing {
            let only_header = merged.trim().is_empty() || merged.trim() == INI_HEADER.trim();
            if only_header {
                let _ = fs::remove_file(&app_path);
            } else {
                fs::write(&app_path, merged).map_err(|e| format!("write configs.app.ini: {}", e))?;
            }
        }
        Ok(())
    }

    fn app_controller(&self) -> Vec<(String, String)> {
        self.controller_type
            .as_deref()
            .map(|t| t.trim().to_ascii_uppercase())
            .filter(|t| CONTROLLER_TYPES.contains(&t.as_str()))
            .map(|t| vec![("type".to_string(), t)])
            .unwrap_or_default()
    }

    pub fn read_from_dir(dir: &Path) -> EmuSettings {
        let mut values = serde_json::Map::new();
        for (file, name) in [
            (IniFile::User, "configs.user.ini"),
            (IniFile::Main, "configs.main.ini"),
            (IniFile::Overlay, "configs.overlay.ini"),
        ] {
            let Ok(text) = fs::read_to_string(dir.join(name)) else { continue };
            let parsed = parse_ini_sections(&text);
            for f in INI_FIELDS.iter().filter(|f| f.file == file) {
                let raw = parsed
                    .get(f.section)
                    .and_then(|sec| sec.iter().find(|(k, _)| k.eq_ignore_ascii_case(f.ini)).map(|(_, v)| v));
                if let Some(v) = raw.and_then(|r| f.kind.parse(r)) {
                    values.insert(f.key.to_string(), v);
                }
            }
        }
        let mut s: EmuSettings = serde_json::from_value(serde_json::Value::Object(values)).unwrap_or_default();
        if let Ok(text) = fs::read_to_string(dir.join("configs.app.ini")) {
            let parsed = parse_ini_sections(&text);
            s.controller_type = parsed
                .get(APP_CONTROLLER_SECTION)
                .and_then(|sec| sec.get("type"))
                .map(|t| t.trim().to_ascii_uppercase())
                .filter(|t| CONTROLLER_TYPES.contains(&t.as_str()));
        }
        s
    }
}

fn render_sections(sections: &[(String, Vec<(String, String)>)]) -> String {
    if sections.is_empty() {
        return String::new();
    }
    let mut out = String::from(INI_HEADER);
    for (i, (name, kvs)) in sections.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push('[');
        out.push_str(name);
        out.push_str("]\n");
        for (k, v) in kvs {
            out.push_str(k);
            out.push('=');
            out.push_str(v);
            out.push('\n');
        }
    }
    out
}

pub fn cache_root(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("gbe_fork_cache")
}

fn vs_number(name: &str) -> Option<u32> {
    let lower = name.to_lowercase();
    let mut best: Option<u32> = None;
    let mut search = lower.as_str();
    while let Some(pos) = search.find("vs") {
        let rest = &search[pos + 2..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u32>() {
            best = Some(best.map_or(n, |b| b.max(n)));
        }
        search = rest;
    }
    best
}

fn pick_asset<'a>(
    assets: &'a [serde_json::Value],
    name: &str,
    keyword: &str,
    extension: &str,
    required: &[&str],
    excluded: &[&str],
) -> Result<&'a serde_json::Value, String> {
    let mut candidates: Vec<&serde_json::Value> = assets
        .iter()
        .filter(|a| {
            a.get("name").and_then(|v| v.as_str()).is_some_and(|n| {
                let lower = n.to_lowercase();
                lower.contains(keyword)
                    && lower.ends_with(extension)
                    && required.iter().all(|r| lower.contains(r))
                    && !excluded.iter().any(|x| lower.contains(x))
            })
        })
        .collect();
    candidates.sort_by_key(|a| {
        let n = a.get("name").and_then(|v| v.as_str()).and_then(vs_number);
        (n.is_none(), n.map(std::cmp::Reverse))
    });
    if let Some(a) = candidates.iter().find(|a| {
        a.get("name")
            .and_then(|v| v.as_str())
            .and_then(vs_number)
            .is_some()
    }) {
        return Ok(a);
    }
    if let Some(a) = assets
        .iter()
        .find(|a| a.get("name").and_then(|v| v.as_str()) == Some(name))
    {
        return Ok(a);
    }
    if let Some(a) = candidates.into_iter().next() {
        return Ok(a);
    }
    let available: Vec<String> = assets
        .iter()
        .filter_map(|a| {
            a.get("name")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .collect();
    Err(format!(
        "Asset {} not present in release (available: {})",
        name,
        if available.is_empty() {
            "none".to_string()
        } else {
            available.join(", ")
        }
    ))
}

#[derive(Debug, Deserialize)]
struct BundledRelease {
    tag: String,
    #[serde(default)]
    published_at: String,
    windows: String,
    linux: String,
}

fn bundled_release_info(app_data_dir: &Path) -> Option<ReleaseInfo> {
    let manifest = crate::paths::bundled_file(&["gbe_fork", "release.json"])?;
    let dir = manifest.parent()?.to_path_buf();
    let release: BundledRelease = serde_json::from_slice(&fs::read(&manifest).ok()?).ok()?;
    let windows = dir.join(&release.windows);
    let linux = dir.join(&release.linux);
    let windows_size = fs::metadata(&windows).ok().filter(|m| m.is_file())?.len();
    let linux_size = fs::metadata(&linux).ok().filter(|m| m.is_file())?.len();
    let root = cache_root(app_data_dir).join(&release.tag);
    Some(ReleaseInfo {
        windows_cached: root
            .join(Platform::Windows.cache_subdir())
            .join(".extracted")
            .exists(),
        linux_cached: root
            .join(Platform::Linux.cache_subdir())
            .join(".extracted")
            .exists(),
        tag: release.tag,
        published_at: release.published_at,
        windows_url: windows.to_string_lossy().to_string(),
        windows_size,
        linux_url: linux.to_string_lossy().to_string(),
        linux_size,
        cache_root: root.to_string_lossy().to_string(),
        bundled: true,
        local_tag: None,
    })
}

pub async fn fetch_release_info(client: &Client, app_data_dir: &Path) -> Result<ReleaseInfo, String> {
    if let Some(info) = bundled_release_info(app_data_dir) {
        return Ok(info);
    }
    match fetch_release_online(client, app_data_dir).await {
        Ok(info) => Ok(info),
        Err(e) => match offline_release_info(app_data_dir) {
            Some(info) => {
                crate::dlog!("emu", "release info unavailable ({}), using cached {}", e, info.tag);
                Ok(info)
            }
            None => Err(e),
        },
    }
}

pub fn offline_release_info(app_data_dir: &Path) -> Option<ReleaseInfo> {
    let (tag, root) = local_release(app_data_dir, "")?;
    Some(ReleaseInfo {
        tag,
        published_at: String::new(),
        windows_url: String::new(),
        windows_size: 0,
        linux_url: String::new(),
        linux_size: 0,
        windows_cached: root.join(Platform::Windows.cache_subdir()).join(".extracted").exists(),
        linux_cached: root.join(Platform::Linux.cache_subdir()).join(".extracted").exists(),
        cache_root: root.to_string_lossy().to_string(),
        bundled: false,
        local_tag: None,
    })
}

async fn fetch_release_online(client: &Client, app_data_dir: &Path) -> Result<ReleaseInfo, String> {
    let resp = client
        .get(RELEASES_API)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("GitHub fetch failed: {}", crate::services::net::describe(&e)))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub returned HTTP {}", resp.status()));
    }

    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("GitHub JSON parse failed: {}", e))?;

    let tag = body
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or("Missing tag_name in release info")?
        .to_string();
    let published_at = body
        .get("published_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let assets = body
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or("Missing assets array")?;

    let pick = |platform: Platform| -> Result<(String, u64), String> {
        let name = platform.asset_name();
        let (keyword, extension, required, excluded) = platform.asset_match();
        let a = pick_asset(assets, name, keyword, extension, required, excluded)?;
        let url = a
            .get("browser_download_url")
            .and_then(|v| v.as_str())
            .ok_or("Asset has no browser_download_url")?
            .to_string();
        let size = a.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        Ok((url, size))
    };

    let (windows_url, windows_size) = pick(Platform::Windows)?;
    let (linux_url, linux_size) = pick(Platform::Linux)?;

    let root = cache_root(app_data_dir).join(&tag);
    let windows_cached = root.join(Platform::Windows.cache_subdir()).join(".extracted").exists();
    let linux_cached = root.join(Platform::Linux.cache_subdir()).join(".extracted").exists();

    Ok(ReleaseInfo {
        tag,
        published_at,
        windows_url,
        windows_size,
        linux_url,
        linux_size,
        windows_cached,
        linux_cached,
        cache_root: root.to_string_lossy().to_string(),
        bundled: false,
        local_tag: None,
    })
    .map(|mut info: ReleaseInfo| {
        if !info.windows_cached && !info.linux_cached {
            info.local_tag = local_release(app_data_dir, &info.tag).map(|(t, _)| t);
        }
        info
    })
}

pub fn local_release(app_data_dir: &Path, except: &str) -> Option<(String, PathBuf)> {
    let root = cache_root(app_data_dir);
    let mut tags: Vec<(std::time::SystemTime, String)> = fs::read_dir(&root)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|tag| tag != except)
        .filter(|tag| {
            [Platform::Windows, Platform::Linux]
                .iter()
                .any(|p| root.join(tag).join(p.cache_subdir()).join(".extracted").exists())
        })
        .map(|tag| {
            let t = fs::metadata(root.join(&tag)).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
            (t, tag)
        })
        .collect();
    tags.sort();
    let (_, tag) = tags.pop()?;
    let path = root.join(&tag);
    Some((tag, path))
}

pub fn local_info(app_data_dir: &Path, base: &ReleaseInfo) -> Option<ReleaseInfo> {
    let (tag, root) = local_release(app_data_dir, &base.tag)?;
    Some(ReleaseInfo {
        tag,
        windows_cached: root.join(Platform::Windows.cache_subdir()).join(".extracted").exists(),
        linux_cached: root.join(Platform::Linux.cache_subdir()).join(".extracted").exists(),
        cache_root: root.to_string_lossy().to_string(),
        local_tag: None,
        ..base.clone()
    })
}

pub fn platform_cached(info: &ReleaseInfo, platform: Platform) -> bool {
    PathBuf::from(&info.cache_root)
        .join(platform.cache_subdir())
        .join(".extracted")
        .exists()
}

fn prune_keep(rel: &Path) -> bool {
    let lower = rel.to_string_lossy().replace('\\', "/").to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    name == ".extracted"
        || name.ends_with(".dll")
        || name.ends_with(".so")
        || name.contains(".so.")
        || (lower.contains("tools/lobby_connect/") && name.starts_with("lobby_connect"))
        || (lower.contains("steamclient_experimental/")
            && (name.starts_with("steamclient_loader") || name == "coldclientloader.ini"))
        || (lower.contains("controller.example/glyphs/") && name.ends_with(".png"))
}

pub fn tools_present(platform_dir: &Path, platform: Platform) -> bool {
    let has = |name: &str| {
        WalkDir::new(platform_dir)
            .max_depth(6)
            .into_iter()
            .flatten()
            .any(|e| e.file_type().is_file() && e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
    };
    match platform {
        Platform::Windows => has("lobby_connect_x64.exe") && has("steamclient_loader_x64.exe"),
        Platform::Linux => has("lobby_connect_x64"),
    }
}

pub fn forget_extracted(info: &ReleaseInfo, platform: Platform) {
    let _ = fs::remove_file(PathBuf::from(&info.cache_root).join(platform.cache_subdir()).join(".extracted"));
}

fn prune_platform_dir(dir: &Path) {
    for entry in WalkDir::new(dir)
        .min_depth(1)
        .contents_first(true)
        .into_iter()
        .flatten()
    {
        let path = entry.path();
        if path.is_file() {
            let keep = path.strip_prefix(dir).is_ok_and(prune_keep);
            if !keep {
                let _ = fs::remove_file(path);
            }
        } else if path != dir {
            let _ = fs::remove_dir(path);
        }
    }
}

pub async fn ensure_cached(
    client: &Client,
    info: &ReleaseInfo,
    platform: Platform,
    on_progress: impl Fn(u64, u64) + Send + Sync,
) -> Result<PathBuf, String> {
    let platform_dir = PathBuf::from(&info.cache_root).join(platform.cache_subdir());
    let extracted_marker = platform_dir.join(".extracted");
    if extracted_marker.exists() {
        prune_platform_dir(&platform_dir);
        return Ok(platform_dir);
    }

    fs::create_dir_all(&platform_dir).map_err(|e| format!("create cache dir: {}", e))?;
    let asset_name = platform.asset_name();
    let asset_url = match platform {
        Platform::Windows => &info.windows_url,
        Platform::Linux => &info.linux_url,
    };
    let archive_path = platform_dir.join(asset_name);

    if !archive_path.exists() && info.bundled {
        fs::copy(asset_url, &archive_path)
            .map_err(|e| format!("copy bundled archive {}: {}", asset_url, e))?;
        let size = fs::metadata(&archive_path).map(|m| m.len()).unwrap_or(0);
        on_progress(size, size);
    }
    if !archive_path.exists() && asset_url.is_empty() {
        return Err(format!(
            "GitHub is not reachable and gbe_fork {} has no {} files on this PC yet",
            info.tag,
            platform.cache_subdir()
        ));
    }
    if !archive_path.exists() {
        let mut resp = client
            .get(asset_url)
            .header("User-Agent", USER_AGENT)
            .timeout(Duration::from_secs(600))
            .send()
            .await
            .map_err(|e| format!("download failed: {}", crate::services::net::describe(&e)))?;
        if !resp.status().is_success() {
            return Err(format!("download returned HTTP {}", resp.status()));
        }
        let total = match platform {
            Platform::Windows => info.windows_size,
            Platform::Linux => info.linux_size,
        };
        let tmp_path = platform_dir.join(format!("{}.part", asset_name));
        {
            let mut file =
                BufWriter::new(File::create(&tmp_path).map_err(|e| format!("create archive: {}", e))?);
            let mut downloaded: u64 = 0;
            let mut next_emit_at: u64 = 1024 * 1024;
            while let Some(chunk) = resp.chunk().await.map_err(|e| format!("chunk: {}", e))? {
                file.write_all(&chunk).map_err(|e| format!("write archive: {}", e))?;
                downloaded += chunk.len() as u64;
                if downloaded >= next_emit_at {
                    next_emit_at += 1024 * 1024;
                    on_progress(downloaded, total);
                }
            }
            file.flush().map_err(|e| format!("flush archive: {}", e))?;
            on_progress(downloaded, total);
        }
        fs::rename(&tmp_path, &archive_path).map_err(|e| format!("finalize archive: {}", e))?;
    }

    if let Err(e) = extract_archive(&archive_path, &platform_dir, platform) {
        if e.starts_with("AV_BLOCKED") {
            let _ = fs::remove_file(&archive_path);
        }
        return Err(e);
    }
    let _ = fs::remove_file(&archive_path);
    prune_platform_dir(&platform_dir);
    fs::write(&extracted_marker, info.tag.as_bytes())
        .map_err(|e| format!("write extracted marker: {}", e))?;

    Ok(platform_dir)
}

fn extract_archive(archive: &Path, dst: &Path, platform: Platform) -> Result<(), String> {
    match platform {
        Platform::Linux => extract_tar_bz2(archive, dst),
        Platform::Windows => extract_7z(archive, dst),
    }
}

fn extract_tar_bz2(archive: &Path, dst: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|e| format!("open archive: {}", e))?;
    let mut decoder = BzDecoder::new(BufReader::new(file));
    let mut tmp = Vec::with_capacity(64 * 1024 * 1024);
    decoder
        .read_to_end(&mut tmp)
        .map_err(|e| format!("bzip2 decompress: {}", e))?;
    let mut tar = Archive::new(io::Cursor::new(tmp));
    tar.unpack(dst).map_err(|e| format!("tar unpack: {}", e))?;
    Ok(())
}

fn extract_7z(archive: &Path, dst: &Path) -> Result<(), String> {
    sevenz_rust2::decompress_file(archive, dst).map_err(|e| {
        let msg = e.to_string();
        if is_antivirus_block(&e) {
            format!("AV_BLOCKED: {}", msg)
        } else {
            format!("7z decompress: {}", msg)
        }
    })
}

pub fn patch_error_class(error: &str) -> &'static str {
    if error.starts_with("AV_BLOCKED:") {
        "av_blocked"
    } else if error.starts_with("7z decompress:") || error.starts_with("tar unpack:") || error.starts_with("bzip2 decompress:") {
        "archive_extract"
    } else if ["create cache dir:", "create archive:", "write archive:", "flush archive:", "finalize archive:", "write extracted marker:"].iter().any(|prefix| error.starts_with(prefix)) {
        "cache_write_failed"
    } else if error.starts_with("copy bundled archive ") {
        "bundled_copy_failed"
    } else if error.contains("GitHub") {
        "release_fetch_failed"
    } else if error.starts_with("download failed:") || error.starts_with("chunk:") || error.contains("download returned HTTP") {
        "emu_download_failed"
    } else {
        "unknown"
    }
}

fn is_antivirus_block(error: &sevenz_rust2::Error) -> bool {
    match error {
        sevenz_rust2::Error::Io(err, _) | sevenz_rust2::Error::FileOpen(err, _) => {
            matches!(err.raw_os_error(), Some(225 | 226))
        }
        _ => false,
    }
}

fn arch_dirs(x64: bool) -> &'static [&'static str] {
    if x64 {
        &["x64"]
    } else {
        &["x86", "x32"]
    }
}

fn build_trees() -> &'static [&'static str] {
    &["release", "debug"]
}

pub fn dll_source(
    platform_cache: &Path,
    variant: Variant,
    x64: bool,
    platform: Platform,
) -> Result<PathBuf, String> {
    let filename = platform.emu_filename(x64);
    let mut tried = Vec::new();
    for tree in build_trees() {
        let root = platform_cache.join(tree).join(variant.folder());
        for dir in arch_dirs(x64) {
            let p = root.join(dir).join(filename);
            if p.exists() {
                return Ok(p);
            }
            tried.push(p.display().to_string());
        }
    }
    Err(format!("emulator binary not found, tried: {}", tried.join(", ")))
}

pub fn scan_game_dir(game_dir: &Path) -> Vec<ScannedFile> {
    let mut out = Vec::new();
    if !game_dir.exists() {
        return out;
    }
    for entry in WalkDir::new(game_dir).follow_links(false).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let (platform, arch) = if name == "steam_api64.dll" {
            (Platform::Windows, "x64")
        } else if name == "steam_api.dll" {
            (Platform::Windows, "x32")
        } else if name == "libsteam_api.so" {
            (Platform::Linux, detect_so_arch(entry.path()))
        } else {
            continue;
        };
        let is_patched = backup_path_for(entry.path()).exists();
        out.push(ScannedFile {
            path: entry.path().to_string_lossy().to_string(),
            platform,
            arch: arch.to_string(),
            is_patched,
            loader: None,
        });
    }
    for cold in crate::services::coldclient::installs_in(game_dir) {
        let x64 = cold.loader.to_ascii_lowercase().ends_with("_x64.exe");
        out.push(ScannedFile {
            path: cold.loader,
            platform: Platform::Windows,
            arch: if x64 { "x64" } else { "x32" }.to_string(),
            is_patched: true,
            loader: Some(cold.exe),
        });
    }
    out
}

fn detect_so_arch(path: &Path) -> &'static str {
    let Ok(mut file) = File::open(path) else {
        return "x64";
    };
    let mut header = [0u8; 5];
    if file.read_exact(&mut header).is_err() {
        return "x64";
    }
    if &header[..4] != b"\x7fELF" {
        return "x64";
    }
    match header[4] {
        1 => "x32",
        2 => "x64",
        _ => "x64",
    }
}

const INTERFACE_PATTERNS: &[&str] = &[
    r"STEAMAPPS_INTERFACE_VERSION\d+",
    r"SteamApps\d+",
    r"STEAMAPPLIST_INTERFACE_VERSION\d+",
    r"STEAMAPPTICKET_INTERFACE_VERSION\d+",
    r"SteamClient\d+",
    r"STEAMCONTROLLER_INTERFACE_VERSION",
    r"SteamController\d+",
    r"SteamFriends\d+",
    r"SteamGameServerStats\d+",
    r"SteamGameCoordinator\d+",
    r"SteamGameServer\d+",
    r"STEAMHTMLSURFACE_INTERFACE_VERSION_\d+",
    r"STEAMHTTP_INTERFACE_VERSION\d+",
    r"SteamInput\d+",
    r"STEAMINVENTORY_INTERFACE_V\d+",
    r"SteamMatchMakingServers\d+",
    r"SteamMatchMaking\d+",
    r"SteamMatchGameSearch\d+",
    r"SteamParties\d+",
    r"STEAMMUSIC_INTERFACE_VERSION\d+",
    r"STEAMMUSICREMOTE_INTERFACE_VERSION\d+",
    r"SteamNetworkingMessages\d+",
    r"SteamNetworkingSockets\d+",
    r"SteamNetworkingUtils\d+",
    r"SteamNetworking\d+",
    r"STEAMPARENTALSETTINGS_INTERFACE_VERSION\d+",
    r"STEAMREMOTEPLAY_INTERFACE_VERSION\d+",
    r"STEAMREMOTESTORAGE_INTERFACE_VERSION\d+",
    r"STEAMSCREENSHOTS_INTERFACE_VERSION\d+",
    r"STEAMTIMELINE_INTERFACE_V\d+",
    r"STEAMUGC_INTERFACE_VERSION\d+",
    r"SteamUser\d+",
    r"STEAMUSERSTATS_INTERFACE_VERSION\d+",
    r"SteamUtils\d+",
    r"STEAMVIDEO_INTERFACE_V\d+",
    r"STEAMUNIFIEDMESSAGES_INTERFACE_VERSION\d+",
    r"SteamMasterServerUpdater\d+",
];

pub fn generate_interfaces(dll_bytes: &[u8]) -> Result<String, String> {
    let mut out = String::new();
    let mut total: usize = 0;
    for patt in INTERFACE_PATTERNS {
        let re = Regex::new(patt).map_err(|e| format!("bad pattern '{}': {}", patt, e))?;
        let mut matches: Vec<Vec<u8>> = re
            .find_iter(dll_bytes)
            .map(|m| m.as_bytes().to_vec())
            .collect();

        if *patt == r"SteamClient\d+" && matches.len() > 1 {
            let has_017 = matches.iter().any(|m| m == b"SteamClient017");
            if has_017 {
                matches.retain(|m| m == b"SteamClient017");
            }
        }

        for m in matches {
            if let Ok(s) = std::str::from_utf8(&m) {
                out.push_str(s);
                out.push('\n');
                total += 1;
            }
        }
    }
    if total == 0 {
        return Err("No Steam interfaces found in the binary".into());
    }
    Ok(out)
}

pub fn apply_replacement(
    target: &Path,
    platform_cache: &Path,
    variant: Variant,
    platform: Platform,
    x64: bool,
    app_id: &str,
    installed_app_ids: &[String],
    emu_settings: Option<&EmuSettings>,
    dlcs: Option<&[(String, String)]>,
) -> ReplaceResult {
    let mut result = ReplaceResult::new(&target.to_string_lossy());
    crate::dlog!(
        "emu",
        "apply start target={} platform={:?} arch={} variant={:?}",
        target.display(),
        platform,
        if x64 { "x64" } else { "x32" },
        variant
    );
    match apply_to_target(
        target,
        platform_cache,
        variant,
        platform,
        x64,
        app_id,
        installed_app_ids,
        emu_settings,
        dlcs,
        &mut result,
    ) {
        Ok(()) => {
            result.success = true;
            crate::dlog!("emu", "apply ok target={}", target.display());
        }
        Err((class, e)) => {
            crate::dlog!(
                "emu",
                "apply FAILED target={} class={} reason={}",
                target.display(),
                class,
                e
            );
            result.fail_class = Some(class.to_string());
            result.error = Some(e);
        }
    }
    result
}

fn apply_to_target(
    target: &Path,
    platform_cache: &Path,
    variant: Variant,
    platform: Platform,
    x64: bool,
    app_id: &str,
    installed_app_ids: &[String],
    emu_settings: Option<&EmuSettings>,
    dlcs: Option<&[(String, String)]>,
    result: &mut ReplaceResult,
) -> Result<(), TargetError> {
    let emu_dll = dll_source(platform_cache, variant, x64, platform)
        .map_err(|e| (fail::EMU_BINARY_MISSING, e))?;
    crate::dlog!("emu", "emulator binary resolved: {}", emu_dll.display());

    let interfaces = resolve_interfaces(target)?;

    let backup = backup_path_for(target);
    if backup.exists() {
        crate::dlog!("emu", "backup already present: {}", backup.display());
    } else {
        fs::copy(target, &backup)
            .map_err(|e| (fail::BACKUP_FAILED, format!("backup original: {}", e)))?;
        crate::dlog!("emu", "backup created: {}", backup.display());
    }
    result.backup_path = Some(backup.to_string_lossy().to_string());

    fs::copy(&emu_dll, target)
        .map_err(|e| (fail::COPY_FAILED, format!("copy emulator binary: {}", e)))?;

    let parent = target
        .parent()
        .ok_or((fail::NO_PARENT_DIR, "target has no parent dir".to_string()))?;
    let settings_dir = parent.join("steam_settings");
    fs::create_dir_all(&settings_dir)
        .map_err(|e| (fail::SETTINGS_WRITE_FAILED, format!("create steam_settings: {}", e)))?;

    if let Some(interfaces) = interfaces {
        fs::write(settings_dir.join("steam_interfaces.txt"), interfaces).map_err(|e| {
            (fail::SETTINGS_WRITE_FAILED, format!("write steam_interfaces.txt: {}", e))
        })?;
    }
    write_settings_dir(&settings_dir, app_id, installed_app_ids, emu_settings, dlcs).map(|n| {
        if n.is_some() {
            result.dlc_count = n;
        }
    })
}

pub fn write_settings_dir(
    settings_dir: &Path,
    app_id: &str,
    installed_app_ids: &[String],
    emu_settings: Option<&EmuSettings>,
    dlcs: Option<&[(String, String)]>,
) -> Result<Option<usize>, TargetError> {
    fs::create_dir_all(settings_dir)
        .map_err(|e| (fail::SETTINGS_WRITE_FAILED, format!("create steam_settings: {}", e)))?;
    let mut dlc_count = None;
    fs::write(settings_dir.join("steam_appid.txt"), app_id.trim()).map_err(|e| {
        (fail::SETTINGS_WRITE_FAILED, format!("write steam_appid.txt: {}", e))
    })?;
    if !installed_app_ids.is_empty() {
        let joined = installed_app_ids
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(settings_dir.join("installed_app_ids.txt"), joined).map_err(|e| {
            (fail::SETTINGS_WRITE_FAILED, format!("write installed_app_ids.txt: {}", e))
        })?;
    }

    if let Some(list) = dlcs {
        fs::write(settings_dir.join("configs.app.ini"), render_app_ini(list)).map_err(|e| {
            (fail::SETTINGS_WRITE_FAILED, format!("write configs.app.ini: {}", e))
        })?;
        dlc_count = Some(list.len());
    }

    if let Some(s) = emu_settings {
        s.write_to_dir(settings_dir)
            .map_err(|e| (fail::SETTINGS_WRITE_FAILED, format!("write emu settings: {}", e)))?;
    }
    Ok(dlc_count)
}

const PATCH_INFO_FILE: &str = ".smd-emulator.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PatchInfo {
    pub tag: Option<String>,
    pub variant: Option<String>,
}

fn patch_info_path(target: &Path) -> Option<PathBuf> {
    target.parent().map(|p| p.join("steam_settings").join(PATCH_INFO_FILE))
}

pub fn write_patch_info(target: &Path, tag: &str, variant: Variant) {
    let Some(path) = patch_info_path(target) else { return };
    let info = PatchInfo {
        tag: Some(tag.to_string()).filter(|t| !t.is_empty()),
        variant: Some(variant.as_str().to_string()),
    };
    if let Ok(json) = serde_json::to_string_pretty(&info) {
        let _ = fs::write(path, json);
    }
}

pub fn read_patch_info(target: &Path) -> PatchInfo {
    patch_info_path(target)
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn read_emu_settings_for_target(target: &Path) -> Result<EmuSettings, String> {
    let parent = target
        .parent()
        .ok_or_else(|| "target has no parent dir".to_string())?;
    let settings_dir = parent.join("steam_settings");
    Ok(EmuSettings::read_from_dir(&settings_dir))
}

pub fn write_emu_settings_for_target(target: &Path, settings: &EmuSettings) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "target has no parent dir".to_string())?;
    if !parent.exists() {
        return Err(format!("game folder not found: {}", parent.display()));
    }
    let settings_dir = parent.join("steam_settings");
    fs::create_dir_all(&settings_dir).map_err(|e| format!("create steam_settings: {}", e))?;
    settings.write_to_dir(&settings_dir)
}

pub fn revert_replacement(target: &Path) -> Result<(), TargetError> {
    if let Some(parent) = target.parent() {
        if !parent.exists() {
            return Err((
                fail::FOLDER_MISSING,
                format!("game folder not found: {}", parent.display()),
            ));
        }
    }
    let backup = backup_path_for(target);
    if !backup.exists() {
        return Err((
            fail::NO_BACKUP,
            format!("no backup found at {}", backup.display()),
        ));
    }
    fs::copy(&backup, target)
        .map_err(|e| (fail::RESTORE_FAILED, format!("restore from backup: {}", e)))?;
    let _ = fs::remove_file(&backup);
    if let Some(parent) = target.parent() {
        let settings_dir = parent.join("steam_settings");
        let _ = fs::remove_file(settings_dir.join("steam_interfaces.txt"));
        let _ = fs::remove_file(settings_dir.join("steam_appid.txt"));
        let _ = fs::remove_file(settings_dir.join("installed_app_ids.txt"));
        let _ = fs::remove_file(settings_dir.join("configs.app.ini"));
        let _ = fs::remove_file(settings_dir.join(PATCH_INFO_FILE));
        let _ = fs::remove_dir(&settings_dir);
    }
    Ok(())
}

fn interfaces_candidates(target: &Path) -> Vec<PathBuf> {
    let mut list = vec![backup_path_for(target)];
    if let (Some(parent), Some(stem), Some(name)) = (
        target.parent(),
        target.file_stem().and_then(|s| s.to_str()),
        target.file_name().and_then(|s| s.to_str()),
    ) {
        let ext = target.extension().and_then(|s| s.to_str()).unwrap_or("");
        let dot_ext = if ext.is_empty() { String::new() } else { format!(".{}", ext) };
        list.push(parent.join(format!("{}_o{}", stem, dot_ext)));
        for suffix in ["bak", "orig", "original", "backup"] {
            list.push(parent.join(format!("{}.{}", name, suffix)));
        }
    }
    list.push(target.to_path_buf());
    list
}

fn resolve_interfaces(target: &Path) -> Result<Option<String>, TargetError> {
    let mut read_error: Option<String> = None;
    for source in interfaces_candidates(target) {
        if !source.is_file() {
            continue;
        }
        match fs::read(&source) {
            Ok(bytes) => {
                if let Ok(found) = generate_interfaces(&bytes) {
                    crate::dlog!("emu", "interfaces read from {}", source.display());
                    return Ok(Some(found));
                }
            }
            Err(e) if source == target => read_error = Some(format!("read {}: {}", source.display(), e)),
            Err(_) => {}
        }
    }
    if let Some(e) = read_error {
        return Err((fail::INTERFACES_FAILED, format!("generate_interfaces failed: {}", e)));
    }
    let existing = target
        .parent()
        .map(|p| p.join("steam_settings").join("steam_interfaces.txt"))
        .and_then(|p| fs::read_to_string(p).ok())
        .filter(|s| !s.trim().is_empty());
    crate::dlog!(
        "emu",
        "no Steam interfaces in {}, keeping existing list: {}",
        target.display(),
        existing.is_some()
    );
    Ok(existing)
}

fn backup_path_for(target: &Path) -> PathBuf {
    let mut p = target.as_os_str().to_owned();
    p.push(".steam.bak");
    PathBuf::from(p)
}

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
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
