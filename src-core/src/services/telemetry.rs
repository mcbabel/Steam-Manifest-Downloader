mod delivery;
#[cfg(test)]
use delivery::{cap_queue, parse_queue};

use dryoc::dryocbox::{DryocBox, PublicKey};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::fs;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::services::settings::{self as settings_service, TelemetryConsent};

const SERVER_PUBLIC_KEY: [u8; 32] = [
    0x78, 0xc6, 0xed, 0x23, 0xd8, 0x2f, 0x86, 0xab, 0x49, 0xf8, 0x08, 0xe7,
    0x9b, 0x75, 0x5c, 0xf8, 0x55, 0xb2, 0x28, 0x4f, 0x34, 0x4e, 0x62, 0xde,
    0xc8, 0x16, 0xfa, 0x49, 0x41, 0x89, 0x7b, 0x72,
];

const ENDPOINT_URL: &str = "https://analytics-smd.mcbabel.de/v1/events";
const SCHEMA_VERSION: u32 = 3;
const FLUSH_INTERVAL: Duration = Duration::from_secs(300);
const BUFFER_FLUSH_AT: usize = 20;
const QUEUE_FILE: &str = "telemetry_queue.json";
const QUEUE_CAP: usize = 200;
const REPLAY_BATCH: usize = 25;
const CRASH_FILE: &str = "telemetry_crash.json";
const CRASH_CAP: usize = 5;
const ACTIVE_DIR: &str = "telemetry_active";
const HEARTBEAT_EVERY: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub kind: String,
    pub ts: i64,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub props: serde_json::Value,
}

impl Event {
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            ts: chrono::Utc::now().timestamp(),
            props: serde_json::Value::Null,
        }
    }

    pub fn with_props(mut self, props: serde_json::Value) -> Self {
        self.props = props;
        self
    }
}

#[derive(Clone)]
pub struct Telemetry {
    inner: Arc<Mutex<Inner>>,
    http: reqwest::Client,
    delivery: Arc<Mutex<()>>,
    app_data_dir: PathBuf,
}

struct Inner {
    buffer: Vec<Event>,
    session_id: String,
    app_version: String,
    channel: String,
    frontend: &'static str,
    locale: String,
    started: std::time::Instant,
    focused_since: Option<std::time::Instant>,
    focused_total: Duration,
    tracks_focus: bool,
    last_heartbeat: std::time::Instant,
    ended: bool,
}

impl Inner {
    fn session_props(&self, app_data_dir: &Path) -> serde_json::Value {
        let open = self.started.elapsed();
        let active = self.focused_total
            + self.focused_since.map(|t| t.elapsed()).unwrap_or_default();
        let mut props = serde_json::json!({
            "uptime_min": open.as_secs() / 60,
            "downloading": downloads_running(app_data_dir),
        });
        if self.tracks_focus {
            props["active_min"] = serde_json::json!(active.min(open).as_secs() / 60);
        }
        props
    }
}

fn downloads_running(app_data_dir: &Path) -> bool {
    std::fs::read_dir(app_data_dir.join(ACTIVE_DIR))
        .map(|mut d| d.next().is_some())
        .unwrap_or(false)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QueuedBatch {
    session_id: String,
    app_version: String,
    #[serde(default)]
    frontend: Option<String>,
    #[serde(default)]
    channel: Option<String>,
    events: Vec<Event>,
}

impl Telemetry {
    pub fn new(
        app_data_dir: PathBuf,
        app_version: String,
        channel: String,
        frontend: &'static str,
    ) -> Self {
        let inner = Inner {
            buffer: Vec::new(),
            session_id: Uuid::new_v4().to_string(),
            app_version,
            channel,
            frontend,
            locale: String::new(),
            started: std::time::Instant::now(),
            focused_since: None,
            focused_total: Duration::ZERO,
            tracks_focus: false,
            last_heartbeat: std::time::Instant::now(),
            ended: false,
        };
        Self {
            inner: Arc::new(Mutex::new(inner)),
            delivery: Arc::new(Mutex::new(())),
            http: crate::services::net::builder()
                .timeout(if matches!(frontend, "tui" | "cli") {
                    Duration::from_millis(1200)
                } else {
                    Duration::from_secs(10)
                })
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            app_data_dir,
        }
    }

    pub async fn set_focused(&self, focused: bool) {
        let mut inner = self.inner.lock().await;
        inner.tracks_focus = true;
        match (focused, inner.focused_since) {
            (true, None) => inner.focused_since = Some(std::time::Instant::now()),
            (false, Some(since)) => {
                inner.focused_total += since.elapsed();
                inner.focused_since = None;
            }
            _ => {}
        }
    }

    pub async fn end_session(&self, reason: &str) {
        let props = {
            let mut inner = self.inner.lock().await;
            if inner.ended {
                None
            } else {
                inner.ended = true;
                let mut p = inner.session_props(&self.app_data_dir);
                p["reason"] = serde_json::json!(safe_label(reason));
                Some(p)
            }
        };
        if let Some(p) = props {
            self.emit(Event::new("session_end").with_props(p)).await;
        }
        self.flush().await;
    }

    async fn heartbeat_if_due(&self) {
        let props = {
            let mut inner = self.inner.lock().await;
            if inner.ended || inner.last_heartbeat.elapsed() < HEARTBEAT_EVERY {
                return;
            }
            inner.last_heartbeat = std::time::Instant::now();
            inner.session_props(&self.app_data_dir)
        };
        self.emit(Event::new("heartbeat").with_props(props)).await;
    }

    pub async fn set_locale(&self, locale: &str) {
        let clean: String = locale
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(8)
            .collect();
        self.inner.lock().await.locale = clean.to_ascii_lowercase();
    }

    pub async fn emit(&self, mut event: Event) {
        let settings = settings_service::load_settings(&self.app_data_dir).await;
        if !consented(&settings) {
            return;
        }
        if BEHAVIOR_EVENT_KINDS.contains(&event.kind.as_str())
            && settings.telemetry_behavior != TelemetryConsent::Accepted
        {
            return;
        }
        let mut extra: Vec<Event> = Vec::new();
        if event.kind == "app_start" {
            let mut props = match std::mem::take(&mut event.props) {
                serde_json::Value::Object(map) => map,
                _ => serde_json::Map::new(),
            };
            if let Some(locale) = props.remove("locale") {
                self.set_locale(locale.as_str().unwrap_or("")).await;
            }
            props.insert("settings".to_string(), settings_snapshot(&settings));
            event.props = serde_json::Value::Object(props);
            extra.extend(
                take_crashes(&self.app_data_dir)
                    .into_iter()
                    .map(|c| Event::new("crash").with_props(c)),
            );
            extra.extend(
                take_interrupted(&self.app_data_dir)
                    .into_iter()
                    .map(|p| Event::new("download_interrupted").with_props(p)),
            );
        }
        let mut inner = self.inner.lock().await;
        inner.buffer.push(event);
        inner.buffer.extend(extra);
        if inner.buffer.len() >= BUFFER_FLUSH_AT {
            drop(inner);
            self.flush().await;
        }
    }

    pub async fn run_background_flush(self) {
        let mut interval = tokio::time::interval(FLUSH_INTERVAL);
        interval.tick().await;
        loop {
            interval.tick().await;
            self.heartbeat_if_due().await;
            self.flush().await;
        }
    }

    pub async fn flush(&self) {
        let _guard = self.delivery.lock().await;
        if !self.is_enabled().await {
            return;
        }
        let drained: Vec<Event> = {
            let mut inner = self.inner.lock().await;
            inner.buffer.drain(..).collect()
        };
        if !drained.is_empty() && !self.send_batch(drained).await {
            return;
        }
        self.retry_queue().await;
    }

    pub async fn is_enabled(&self) -> bool {
        consented(&settings_service::load_settings(&self.app_data_dir).await)
    }

}

const ALLOWED_EVENT_KINDS: &[&str] = &[
    "app_start",
    "settings_opened",
    "theme_toggled",
    "search_performed",
    "lua_parsed",
    "download_started",
    "download_completed",
    "download_abandoned",
    "patch_applied",
    "patch_reverted",
    "patch_settings_saved",
    "shortcut_created",
    "update_checked",
    "update_installed",
    "update_dismissed",
    "consent_accepted",
    "crash",
    "error_shown",
    "download_interrupted",
    "library_added",
    "game_launched",
    "proxy_tested",
    "diagnostics_copied",
    "bug_report_opened",
    "download_paused",
    "shutdown_after",
    "followup",
    "queue_action",
    "steamless_used",
    "api_bypass",
    "history_action",
    "updates_found",
    "manifest_tool",
    "dlc_merged",
    "shortcut_key",
    "settings_saved",
    "language_switched",
    "cli_command",
    "heartbeat",
    "session_end",
    "game_data_written",
    "emu_section_viewed",
    "emu_settings_view",
    "welcome_shown",
    "remote_notice",
    "offline_notice",
    "welcome_choice",
    "advice_shown",
    "advice_action",
    "whats_new_shown",
    "feedback_prompt",
    "account_login",
    "account_logout",
    "account_depots",
    "playtest_opened",
    "steam_keys_used",
    "key_file_used",
    "controller_applied",
    "emu_gbe_updated",
    "drm_restored",
    "emu_saves",
    "emu_achievements",
    "emu_profile",
    "emu_network",
    "emu_mod",
    "coldclient_used",
    "denuvo_notice",
    "behavior_consent",
    "ui_screen",
];

const BEHAVIOR_EVENT_KINDS: &[&str] = &["ui_screen"];

pub fn env_consent() -> Option<bool> {
    let value = std::env::var("SMD_TELEMETRY").ok()?;
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn consented(settings: &settings_service::Settings) -> bool {
    env_consent().unwrap_or(settings.telemetry_consent == TelemetryConsent::Accepted)
}

pub fn is_safe_kind(kind: &str) -> bool {
    ALLOWED_EVENT_KINDS.contains(&kind)
}

pub fn sanitize_props(kind: &str, props: serde_json::Value) -> serde_json::Value {
    let serde_json::Value::Object(mut map) = props else {
        return props;
    };
    if let Some(serde_json::Value::String(key)) = map.get("err_key") {
        let clean = safe_label(key);
        map.insert("err_key".to_string(), serde_json::Value::String(clean));
    }
    match kind {
        "crash" => {
            for field in ["message", "location"] {
                if let Some(serde_json::Value::String(text)) = map.get(field) {
                    let clean = if field == "message" {
                        sanitize_message(text)
                    } else {
                        sanitize_location(text)
                    };
                    map.insert(field.to_string(), serde_json::Value::String(clean));
                }
            }
        }
        "error_shown" => {
            for field in ["key", "area"] {
                let clean = map
                    .get(field)
                    .and_then(|v| v.as_str())
                    .map(safe_label)
                    .unwrap_or_else(|| "unknown".to_string());
                map.insert(field.to_string(), serde_json::Value::String(clean));
            }
        }
        "settings_saved" => {
            let keys: Vec<serde_json::Value> = map
                .get("keys")
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|k| k.as_str())
                        .map(safe_label)
                        .filter(|k| k != "unmatched")
                        .take(32)
                        .map(serde_json::Value::String)
                        .collect()
                })
                .unwrap_or_default();
            map.insert("keys".to_string(), serde_json::Value::Array(keys));
        }
        "language_switched" => {
            for field in ["from", "to"] {
                let clean = map
                    .get(field)
                    .and_then(|v| v.as_str())
                    .map(safe_label)
                    .unwrap_or_else(|| "unknown".to_string());
                map.insert(field.to_string(), serde_json::Value::String(clean));
            }
        }
        "ui_screen" => sanitize_screen(&mut map),
        "proxy_tested" => {
            if let Some(serde_json::Value::String(key)) = map.get("key") {
                let clean = safe_label(key);
                map.insert("key".to_string(), serde_json::Value::String(clean));
            }
        }
        _ => {}
    }
    serde_json::Value::Object(map)
}

fn safe_label(text: &str) -> String {
    let ok = !text.is_empty()
        && text.len() <= 64
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
    if ok {
        text.to_string()
    } else {
        "unmatched".to_string()
    }
}

const SCREEN_MAPS: &[&str] = &["clicks", "dead", "rage", "hovers", "keys"];
const SCREEN_LABELS: &[&str] = &["screen", "next", "via"];
const SCREEN_NUMBERS: &[&str] = &["dwell_s", "first_action_s", "longest_pause_s", "visit", "back"];

fn ui_label(text: &str) -> String {
    let mut out = String::new();
    let mut run = String::new();
    for c in text.chars().map(Some).chain(std::iter::once(None)) {
        if let Some(d) = c.filter(char::is_ascii_digit) {
            run.push(d);
            continue;
        }
        out.push_str(if run.len() >= 3 { "n" } else { &run });
        run.clear();
        out.extend(c);
    }
    safe_label(&out)
}

fn sanitize_screen(map: &mut serde_json::Map<String, serde_json::Value>) {
    map.retain(|k, _| {
        SCREEN_MAPS.contains(&k.as_str())
            || SCREEN_LABELS.contains(&k.as_str())
            || SCREEN_NUMBERS.contains(&k.as_str())
    });
    for key in SCREEN_LABELS {
        if let Some(serde_json::Value::String(v)) = map.get(*key) {
            let clean = ui_label(v);
            map.insert((*key).to_string(), serde_json::Value::String(clean));
        }
    }
    for key in SCREEN_NUMBERS {
        match map.get(*key).and_then(|v| v.as_u64()) {
            Some(n) => {
                map.insert((*key).to_string(), serde_json::json!(n.min(86_400)));
            }
            None => {
                map.remove(*key);
            }
        }
    }
    for key in SCREEN_MAPS {
        if let Some(serde_json::Value::Object(counts)) = map.get(*key) {
            let clean: serde_json::Map<String, serde_json::Value> = counts
                .iter()
                .filter_map(|(name, n)| Some((ui_label(name), serde_json::json!(n.as_u64()?.min(999)))))
                .filter(|(name, _)| name != "unmatched")
                .take(40)
                .collect();
            map.insert((*key).to_string(), serde_json::Value::Object(clean));
        }
    }
}

pub fn sanitize_message(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    let mut out = String::new();
    let mut in_quotes = false;
    for c in line.chars() {
        if c == '"' || c == '\'' || c == '`' {
            if !in_quotes {
                out.push(c);
                out.push('_');
            } else {
                out.push(c);
            }
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes {
            out.push(c);
        }
    }
    let words: Vec<String> = out
        .split_whitespace()
        .map(|w| {
            if w.contains('/') || w.contains('\\') || w.contains(":\\") || w.contains('@') {
                "<path>".to_string()
            } else if w.chars().any(|c| c.is_ascii_digit()) {
                let mut s = String::new();
                let mut last_digit = false;
                for c in w.chars() {
                    if c.is_ascii_digit() {
                        if !last_digit {
                            s.push('N');
                        }
                        last_digit = true;
                    } else {
                        s.push(c);
                        last_digit = false;
                    }
                }
                s
            } else {
                w.to_string()
            }
        })
        .collect();
    words.join(" ").chars().take(160).collect()
}

pub fn sanitize_location(text: &str) -> String {
    let normalized = text.replace('\\', "/");
    let mut path = normalized.as_str();
    let mut numbers: Vec<&str> = Vec::new();
    while numbers.len() < 2 {
        match path.rsplit_once(':') {
            Some((p, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
                numbers.push(n);
                path = p;
            }
            _ => break,
        }
    }
    let line = numbers.last().map(|n| n.to_string());
    let short = ["src-core/", "src-gui/", "src-tui/"]
        .iter()
        .find_map(|root| path.find(root).map(|i| path[i..].to_string()))
        .or_else(|| {
            path.find("/registry/src/").and_then(|i| {
                let rest = &path[i + "/registry/src/".len()..];
                rest.split_once('/').map(|(_, crate_path)| crate_path.to_string())
            })
        })
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or("").to_string());
    let short: String = short
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '.' | '-'))
        .take(96)
        .collect();
    match line {
        Some(l) => format!("{}:{}", short, l),
        None => short,
    }
}

pub fn proxy_kind(proxy: &str) -> &'static str {
    let p = proxy.trim().to_ascii_lowercase();
    if p.is_empty() {
        "none"
    } else if p.starts_with("socks") {
        "socks"
    } else if p.starts_with("https") {
        "https"
    } else {
        "http"
    }
}

pub fn package_kind() -> &'static str {
    if std::env::var_os("SMD_OUTPUT_DIR").is_some() || Path::new("/.dockerenv").exists() {
        return "docker";
    }
    if cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some() {
        return "appimage";
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    if cfg!(target_os = "windows") {
        return match exe_dir {
            Some(dir) if dir.join("third-party").is_dir() => "portable",
            Some(dir) if dir.join("uninstall.exe").is_file() => "installer",
            _ => "exe",
        };
    }
    if cfg!(target_os = "macos") {
        return match exe_dir {
            Some(dir) if dir.ends_with("Contents/MacOS") => "app",
            _ => "binary",
        };
    }
    match crate::ops::updater::detect_install_method() {
        "flatpak" => "flatpak",
        "snap" => "snap",
        "system" => "system",
        _ => "binary",
    }
}

pub fn install_crash_hook(app_data_dir: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        let thread = if std::thread::current().name() == Some("main") {
            "main"
        } else {
            "worker"
        };
        record_crash(
            &app_data_dir,
            serde_json::json!({
                "source": "panic",
                "location": sanitize_location(&location),
                "message": sanitize_message(&message),
                "thread": thread,
            }),
        );
        previous(info);
    }));
}

fn record_crash(app_data_dir: &Path, record: serde_json::Value) {
    let path = app_data_dir.join(CRASH_FILE);
    let mut list: Vec<serde_json::Value> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    if list.len() >= CRASH_CAP {
        return;
    }
    list.push(record);
    if let Ok(bytes) = serde_json::to_vec(&list) {
        let _ = std::fs::write(&path, bytes);
    }
}

fn take_crashes(app_data_dir: &Path) -> Vec<serde_json::Value> {
    let path = app_data_dir.join(CRASH_FILE);
    let list: Vec<serde_json::Value> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    list
}

pub struct ActiveDownload {
    path: PathBuf,
    file: Option<std::fs::File>,
    props: serde_json::Value,
}

fn marker_path(app_data_dir: &Path, job_id: &str) -> PathBuf {
    let name: String = job_id.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(64)
        .collect();
    app_data_dir.join(ACTIVE_DIR).join(format!("{name}.json"))
}

impl ActiveDownload {
    pub fn start(app_data_dir: &Path, job_id: &str, props: serde_json::Value) -> Self {
        let _ = std::fs::create_dir_all(app_data_dir.join(ACTIVE_DIR));
        let path = marker_path(app_data_dir, job_id);
        let file = std::fs::File::create_new(&path).ok().filter(|f| f.try_lock().is_ok());
        let mut marker = Self { path, file, props };
        marker.write();
        marker
    }

    pub fn step(&mut self, step: &str) {
        self.props["step"] = serde_json::json!(step);
        self.write();
    }

    fn write(&mut self) {
        use std::io::{Seek, Write};
        let Some(file) = &mut self.file else { return };
        if let Ok(bytes) = serde_json::to_vec(&self.props) {
            let _ = file.rewind()
                .and_then(|_| file.write_all(&bytes))
                .and_then(|_| file.set_len(bytes.len() as u64));
        }
    }
}

impl Drop for ActiveDownload {
    fn drop(&mut self) {
        if self.file.is_some() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub fn clear_active_download(app_data_dir: &Path, job_id: &str) {
    let _ = std::fs::remove_file(marker_path(app_data_dir, job_id));
}

fn take_interrupted(app_data_dir: &Path) -> Vec<serde_json::Value> {
    use std::io::Read;
    let Ok(entries) = std::fs::read_dir(app_data_dir.join(ACTIVE_DIR)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json")
            || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let Ok(mut file) = std::fs::OpenOptions::new().read(true).write(true).open(&path) else { continue };
        if file.try_lock().is_err() {
            continue;
        }
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            continue;
        }
        if let Ok(serde_json::Value::Object(mut props)) = serde_json::from_slice(&bytes) {
            props.retain(|key, _| matches!(key.as_str(),
                "engine" | "depot_bucket" | "mode" | "resumed" | "merged" | "account" | "branch" | "step" | "job"));
            if !props.get("job").and_then(|id| id.as_str()).is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())) {
                props.remove("job");
            }
            out.push(serde_json::Value::Object(props));
        }
        let _ = std::fs::remove_file(&path);
    }
    out.truncate(CRASH_CAP);
    out
}

pub async fn ensure_installation_id(app_data_dir: &std::path::Path) -> String {
    let mut settings = settings_service::load_settings(app_data_dir).await;
    if settings.installation_id.is_empty() {
        settings.installation_id = Uuid::new_v4().to_string();
        let _ = settings_service::save_settings(app_data_dir, &settings).await;
    }
    settings.installation_id
}

fn settings_snapshot(s: &settings_service::Settings) -> serde_json::Value {
    let limit = s.download_speed_limit.trim();
    serde_json::json!({
        "engine": if s.use_native_downloader { "native" } else { "ddm" },
        "like_steam": s.auto_select_depots,
        "auto_start": s.auto_start_download,
        "folder_style": match s.folder_style.as_str() { "underscore" | "dash" => s.folder_style.as_str(), _ => "default" },
        "include_dlc": s.include_dlc,
        "latest_manifests": s.latest_manifests,
        "remote_updates": s.remote_updates,
        "proxy": proxy_kind(&s.proxy),
        "speed_limit": !limit.is_empty() && limit != "0",
        "sources": crate::services::diag::count_bucket(s.depot_sources.len()),
        "custom_sources": s.depot_sources != s.pristine_default_sources,
        "hubcap_key": !s.hubcap_api_key.trim().is_empty(),
        "ryuu_key": !s.ryuu_api_key.trim().is_empty(),
        "steam_web_api_key": !s.steam_web_api_key.trim().is_empty(),
        "game_data_media": if s.game_data_media.is_empty() { "off" } else { s.game_data_media.as_str() },
        "auto_update": s.auto_update,
        "steam_path_set": !s.steam_path.trim().is_empty(),
        "max_retries": s.max_retries.min(20),
        "chunk_concurrency": s.native_chunk_concurrency.min(64),
        "download_server": crate::services::cdn_servers::ServerChoice::from_settings(s.download_region, &s.download_server).kind(),
        "download_region": s.download_region,
        "keep_files_on_cancel": s.cancel_keep_files,
        "game_language": game_language_label(&s.game_language),
        "target_platform": crate::services::depot_select::platform_label(&crate::services::depot_select::parse_platforms(&s.target_platform)),
    })
}

fn game_language_label(value: &str) -> &'static str {
    let v = value.trim();
    if v.is_empty() {
        return "auto";
    }
    crate::services::depot_select::STEAM_LANGUAGES
        .iter()
        .find(|l| **l == v)
        .copied()
        .unwrap_or("other")
}

pub fn diagnostic_id(installation_id: &str) -> String {
    installation_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(8)
        .collect::<String>()
        .to_ascii_uppercase()
}

#[cfg(test)]
mod tests;
