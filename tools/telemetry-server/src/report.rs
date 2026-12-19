use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub struct Options {
    pub data_dir: PathBuf,
    pub out: PathBuf,
    pub days: i64,
    pub all_channels: bool,
}

impl Options {
    pub fn from_args(args: &[String]) -> Result<Self> {
        let mut opts = Options {
            data_dir: std::env::var("TELEMETRY_DATA_DIR")
                .unwrap_or_else(|_| "./data".into())
                .into(),
            out: "report.html".into(),
            days: 90,
            all_channels: false,
        };
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--data" => opts.data_dir = it.next().context("--data needs a folder")?.into(),
                "--out" => opts.out = it.next().context("--out needs a file")?.into(),
                "--days" => {
                    opts.days = it
                        .next()
                        .context("--days needs a number")?
                        .parse()
                        .context("--days is not a number")?
                }
                "--all-channels" => opts.all_channels = true,
                other => anyhow::bail!("unknown option {}", other),
            }
        }
        Ok(opts)
    }
}

#[derive(Debug, Clone)]
pub struct Ev {
    pub day: NaiveDate,
    pub ts: i64,
    pub replay: bool,
    pub install: String,
    pub session: String,
    pub version: String,
    pub os: String,
    pub frontend: String,
    pub package: String,
    pub locale: String,
    pub kind: String,
    pub props: Value,
}

pub fn run(args: &[String]) -> Result<()> {
    let opts = Options::from_args(args)?;
    let events = load(&opts.data_dir, opts.days, opts.all_channels)?;
    let html = render(&events, Utc::now().date_naive(), opts.days);
    std::fs::write(&opts.out, html)
        .with_context(|| format!("failed to write {}", opts.out.display()))?;
    eprintln!("{} events -> {}", events.len(), opts.out.display());
    Ok(())
}

pub fn load(dir: &Path, days: i64, all_channels: bool) -> Result<Vec<Ev>> {
    let since = Utc::now().date_naive() - Duration::days(days);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("cannot read {}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("events-") && n.ends_with(".jsonl"))
        })
        .collect();
    files.sort();
    let mut out = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file)?;
        for line in text.lines() {
            if let Ok(record) = serde_json::from_str::<Value>(line) {
                out.extend(parse_record(&record, since, all_channels));
            }
        }
    }
    Ok(out)
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

pub fn parse_record(record: &Value, since: NaiveDate, all_channels: bool) -> Vec<Ev> {
    let payload = &record["payload"];
    let channel = text(payload, "channel");
    if !all_channels && channel != "stable" {
        return Vec::new();
    }
    let received = record["received_at"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc));
    let Some(received) = received else {
        return Vec::new();
    };
    let base = Ev {
        day: received.date_naive(),
        ts: received.timestamp(),
        replay: payload["replay"].as_bool().unwrap_or(false),
        install: text(payload, "installation_id"),
        session: text(payload, "session_id"),
        version: text(payload, "app_version"),
        os: text(payload, "os"),
        frontend: non_empty(text(payload, "frontend"), "gui"),
        package: non_empty(text(payload, "package"), "unknown"),
        locale: non_empty(text(payload, "locale"), "unknown"),
        kind: String::new(),
        props: Value::Null,
    };
    let Some(events) = payload["events"].as_array() else {
        return Vec::new();
    };
    events
        .iter()
        .filter_map(|e| {
            let ts = e["ts"].as_i64().unwrap_or(received.timestamp()).min(received.timestamp());
            let day = DateTime::<Utc>::from_timestamp(ts, 0)
                .map(|d| d.date_naive())
                .unwrap_or(base.day);
            if day < since {
                return None;
            }
            Some(Ev {
                day,
                ts,
                kind: text(e, "kind"),
                props: e.get("props").cloned().unwrap_or(Value::Null),
                ..base.clone()
            })
        })
        .collect()
}

fn non_empty(s: String, fallback: &str) -> String {
    if s.is_empty() {
        fallback.to_string()
    } else {
        s
    }
}

fn prop(e: &Ev, key: &str) -> String {
    match e.props.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Null) | None => "-".to_string(),
        Some(other) => other.to_string(),
    }
}

fn outcome(e: &Ev) -> String {
    match e.props.get("outcome").and_then(|o| o.as_str()) {
        Some(o) => o.to_string(),
        None => match e.props.get("success").and_then(|v| v.as_bool()) {
            Some(true) => "complete".to_string(),
            _ => "failed".to_string(),
        },
    }
}

fn version_key(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

#[derive(Default)]
pub struct Activity {
    pub dau: f64,
    pub wau: f64,
    pub months: Vec<(String, usize)>,
    pub installs: usize,
    pub sessions: usize,
}

pub fn activity(events: &[Ev], today: NaiveDate) -> Activity {
    let mut by_day: HashMap<NaiveDate, HashSet<&str>> = HashMap::new();
    let mut by_month: BTreeMap<String, HashSet<&str>> = BTreeMap::new();
    for e in events {
        by_day.entry(e.day).or_default().insert(&e.install);
        by_month
            .entry(format!("{}-{:02}", e.day.year(), e.day.month()))
            .or_default()
            .insert(&e.install);
    }
    let window: Vec<NaiveDate> = (1..=30).map(|i| today - Duration::days(i)).collect();
    let dau = window
        .iter()
        .map(|d| by_day.get(d).map_or(0, |s| s.len()))
        .sum::<usize>() as f64
        / window.len() as f64;
    let wau = window
        .iter()
        .map(|d| {
            let mut set: HashSet<&str> = HashSet::new();
            for i in 0..7 {
                if let Some(s) = by_day.get(&(*d - Duration::days(i))) {
                    set.extend(s.iter().copied());
                }
            }
            set.len()
        })
        .sum::<usize>() as f64
        / window.len() as f64;
    Activity {
        dau,
        wau,
        months: by_month.into_iter().map(|(m, s)| (m, s.len())).collect(),
        installs: events.iter().map(|e| e.install.as_str()).collect::<HashSet<_>>().len(),
        sessions: events.iter().map(|e| e.session.as_str()).collect::<HashSet<_>>().len(),
    }
}

#[derive(Default, Debug, Clone)]
pub struct VersionStats {
    pub installs: usize,
    pub started: usize,
    pub complete: usize,
    pub partial: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub lost: usize,
    pub interrupted: usize,
    pub crashes: usize,
}

impl VersionStats {
    pub fn success_rate(&self) -> Option<f64> {
        let finished = self.complete + self.partial + self.failed;
        (finished > 0).then(|| self.complete as f64 / finished as f64)
    }
}

pub fn versions(events: &[Ev]) -> Vec<(String, VersionStats)> {
    let mut map: HashMap<String, VersionStats> = HashMap::new();
    let mut installs: HashMap<String, HashSet<&str>> = HashMap::new();
    let mut started_jobs: HashMap<(String, String), String> = HashMap::new();
    let mut ended_jobs: HashSet<(String, String)> = HashSet::new();
    for e in events {
        installs.entry(e.version.clone()).or_default().insert(&e.install);
        let stats = map.entry(e.version.clone()).or_default();
        let job = e.props.get("job").and_then(|j| j.as_str()).map(String::from);
        match e.kind.as_str() {
            "download_started" => {
                stats.started += 1;
                if let Some(job) = job {
                    started_jobs.insert((e.install.clone(), job), e.version.clone());
                }
            }
            "download_completed" => {
                match outcome(e).as_str() {
                    "complete" => stats.complete += 1,
                    "partial" => stats.partial += 1,
                    "cancelled" => stats.cancelled += 1,
                    _ => stats.failed += 1,
                }
                if let Some(job) = job {
                    ended_jobs.insert((e.install.clone(), job));
                }
            }
            "download_abandoned" | "download_interrupted" => {
                if e.kind == "download_interrupted" {
                    stats.interrupted += 1;
                }
                if let Some(job) = job {
                    ended_jobs.insert((e.install.clone(), job));
                }
            }
            "crash" => stats.crashes += 1,
            _ => {}
        }
    }
    for (key, version) in &started_jobs {
        if !ended_jobs.contains(key) {
            map.entry(version.clone()).or_default().lost += 1;
        }
    }
    for (version, set) in installs {
        map.entry(version).or_default().installs = set.len();
    }
    let mut list: Vec<(String, VersionStats)> = map.into_iter().collect();
    list.sort_by(|a, b| version_key(&b.0).cmp(&version_key(&a.0)));
    list
}

pub struct Group {
    pub key: Vec<String>,
    pub count: usize,
    pub installs: usize,
    pub versions: Vec<String>,
}

pub fn group(events: &[Ev], kind: &str, filter: impl Fn(&Ev) -> bool, keys: &[&str]) -> Vec<Group> {
    let mut map: HashMap<Vec<String>, (usize, HashSet<&str>, HashSet<&str>)> = HashMap::new();
    for e in events.iter().filter(|e| e.kind == kind && filter(e)) {
        let key: Vec<String> = keys.iter().map(|k| match *k {
            "$os" => e.os.clone(),
            "$frontend" => e.frontend.clone(),
            "$library_outcome" => match (e.props["outcome"].as_str(), e.props["ok"].as_bool()) {
                (Some(value), _) => value.to_string(),
                (_, Some(true)) => "complete".into(),
                (_, Some(false)) => "failed".into(),
                _ => "-".into(),
            },
            _ => prop(e, k),
        }).collect();
        let entry = map.entry(key).or_default();
        entry.0 += 1;
        entry.1.insert(&e.install);
        entry.2.insert(&e.version);
    }
    let mut list: Vec<Group> = map
        .into_iter()
        .map(|(key, (count, installs, versions))| {
            let mut versions: Vec<String> = versions.into_iter().map(String::from).collect();
            versions.sort_by(|a, b| version_key(b).cmp(&version_key(a)));
            Group {
                key,
                count,
                installs: installs.len(),
                versions,
            }
        })
        .collect();
    list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.key.cmp(&b.key)));
    list
}

fn latest_per_install(events: &[Ev]) -> HashMap<&str, &Ev> {
    let mut map: HashMap<&str, &Ev> = HashMap::new();
    for e in events {
        match map.get(e.install.as_str()) {
            Some(prev) if prev.day > e.day => {}
            _ => {
                map.insert(&e.install, e);
            }
        }
    }
    map
}

fn share(events: &[Ev], field: impl Fn(&Ev) -> String) -> Vec<(String, usize)> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for e in latest_per_install(events).values() {
        *counts.entry(field(e)).or_default() += 1;
    }
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}

fn desktop_starts(events: &[Ev]) -> Vec<Ev> {
    events.iter().filter(|e| e.kind == "app_start" && e.frontend == "gui").cloned().collect()
}

fn settings_share(events: &[Ev]) -> Vec<(String, usize, usize)> {
    let starts: Vec<Ev> = events
        .iter()
        .filter(|e| e.kind == "app_start" && e.props.get("settings").is_some())
        .cloned()
        .collect();
    let latest = latest_per_install(&starts);
    let total = latest.len();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for e in latest.values() {
        if let Some(Value::Object(map)) = e.props.get("settings") {
            for (k, v) in map {
                let label = match v {
                    Value::Bool(true) => k.clone(),
                    Value::Bool(false) => continue,
                    Value::String(s) => format!("{} = {}", k, s),
                    other => format!("{} = {}", k, other),
                };
                *counts.entry(label).or_default() += 1;
            }
        }
    }
    counts.into_iter().map(|(k, n)| (k, n, total)).collect()
}

pub struct FrontendRow {
    pub name: String,
    pub installs: usize,
    pub active_7d: usize,
    pub active_30d: usize,
    pub sessions: usize,
    pub downloads: usize,
}

pub fn frontends(events: &[Ev], today: NaiveDate) -> Vec<FrontendRow> {
    let mut rows = Vec::new();
    let groups: [(&str, Box<dyn Fn(&Ev) -> bool>); 4] = [
        ("GUI", Box::new(|e: &Ev| e.frontend == "gui")),
        ("TUI", Box::new(|e: &Ev| e.frontend == "tui")),
        ("CLI", Box::new(|e: &Ev| e.frontend == "cli")),
        ("Docker (any frontend)", Box::new(|e: &Ev| e.package == "docker")),
    ];
    for (name, keep) in groups {
        let mine: Vec<&Ev> = events.iter().filter(|e| keep(e)).collect();
        let installs_since = |days: i64| {
            mine.iter()
                .filter(|e| e.day > today - Duration::days(days))
                .map(|e| e.install.as_str())
                .collect::<HashSet<_>>()
                .len()
        };
        rows.push(FrontendRow {
            name: name.to_string(),
            installs: mine.iter().map(|e| e.install.as_str()).collect::<HashSet<_>>().len(),
            active_7d: installs_since(7),
            active_30d: installs_since(30),
            sessions: mine.iter().map(|e| e.session.as_str()).collect::<HashSet<_>>().len(),
            downloads: mine.iter().filter(|e| e.kind == "download_started").count(),
        });
    }
    rows
}

#[derive(Default, Debug, Clone)]
pub struct SessionStats {
    pub frontend: String,
    pub sessions: usize,
    pub measured: usize,
    pub avg_min: f64,
    pub median_min: f64,
    pub p90_min: f64,
    pub avg_active_min: Option<f64>,
    pub background_share: Option<f64>,
    pub downloading_share: f64,
    pub buckets: Vec<(&'static str, usize)>,
}

const SESSION_BUCKETS: &[(&str, f64)] = &[
    ("<1m", 1.0),
    ("1-5m", 5.0),
    ("5-15m", 15.0),
    ("15-60m", 60.0),
    ("1-3h", 180.0),
    ("3-8h", 480.0),
    (">8h", f64::INFINITY),
];

pub fn sessions(events: &[Ev]) -> Vec<SessionStats> {
    struct S {
        frontend: String,
        first: i64,
        last: i64,
        uptime: Option<f64>,
        active: Option<f64>,
        downloading: bool,
    }
    let mut map: HashMap<&str, S> = HashMap::new();
    for e in events.iter().filter(|e| !e.replay) {
        let s = map.entry(&e.session).or_insert_with(|| S {
            frontend: e.frontend.clone(),
            first: e.ts,
            last: e.ts,
            uptime: None,
            active: None,
            downloading: false,
        });
        s.first = s.first.min(e.ts);
        s.last = s.last.max(e.ts);
        if matches!(e.kind.as_str(), "heartbeat" | "session_end") {
            if let Some(m) = e.props["uptime_min"].as_f64() {
                s.uptime = Some(s.uptime.map_or(m, |u: f64| u.max(m)));
            }
            if let Some(m) = e.props["active_min"].as_f64() {
                s.active = Some(s.active.map_or(m, |u: f64| u.max(m)));
            }
            if e.props["downloading"].as_bool() == Some(true) {
                s.downloading = true;
            }
        }
        if e.kind == "download_started" {
            s.downloading = true;
        }
    }
    let mut by_front: BTreeMap<String, Vec<&S>> = BTreeMap::new();
    for s in map.values() {
        by_front.entry("All".into()).or_default().push(s);
        by_front.entry(s.frontend.to_uppercase()).or_default().push(s);
    }
    by_front
        .into_iter()
        .map(|(frontend, list)| {
            let mut mins: Vec<f64> = list
                .iter()
                .map(|s| s.uptime.unwrap_or((((s.last - s.first).max(0) as f64) / 60.0).min(24.0 * 60.0)))
                .collect();
            mins.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let n = mins.len();
            let pick = |q: f64| if n == 0 { 0.0 } else { mins[((n - 1) as f64 * q).round() as usize] };
            let with_active: Vec<&&S> = list.iter().filter(|s| s.active.is_some() && s.uptime.is_some()).collect();
            let open: f64 = with_active.iter().map(|s| s.uptime.unwrap_or(0.0)).sum();
            let active: f64 = with_active.iter().map(|s| s.active.unwrap_or(0.0)).sum();
            SessionStats {
                frontend,
                sessions: n,
                measured: list.iter().filter(|s| s.uptime.is_some()).count(),
                avg_min: if n == 0 { 0.0 } else { mins.iter().sum::<f64>() / n as f64 },
                median_min: pick(0.5),
                p90_min: pick(0.9),
                avg_active_min: (!with_active.is_empty()).then(|| active / with_active.len() as f64),
                background_share: (open > 0.0).then(|| (1.0 - active / open).max(0.0)),
                downloading_share: if n == 0 { 0.0 } else { list.iter().filter(|s| s.downloading).count() as f64 / n as f64 },
                buckets: SESSION_BUCKETS
                    .iter()
                    .enumerate()
                    .map(|(i, (label, upper))| {
                        let lower = if i == 0 { f64::NEG_INFINITY } else { SESSION_BUCKETS[i - 1].1 };
                        (*label, mins.iter().filter(|m| **m >= lower && **m < *upper).count())
                    })
                    .collect(),
            }
        })
        .collect()
}

const FEATURES: &[(&str, &str, &str)] = &[
    ("Downloads", "download_started", "mode"),
    ("Depot selection", "download_started", "selection"),
    ("Download source", "download_started", "source"),
    ("Download queue", "queue_action", "action"),
    ("Pause and resume", "download_paused", "paused"),
    ("Shut down after download", "shutdown_after", "action"),
    ("Steps after shutdown", "followup", "action"),
    ("History", "history_action", "action"),
    ("Updates found in history", "updates_found", "count"),
    ("Play from history", "game_launched", "method"),
    ("Add to Steam library", "library_added", "from"),
    ("Desktop shortcuts", "shortcut_created", ""),
    ("Emulator patch", "patch_applied", "entry"),
    ("Emulator revert", "patch_reverted", "entry"),
    ("Emulator settings saved", "patch_settings_saved", ""),
    ("Steamless", "steamless_used", "outcome"),
    ("Steam DRM restored", "drm_restored", "where"),
    ("Denuvo warning shown", "denuvo_notice", "where"),
    ("gbe_fork updated in place", "emu_gbe_updated", "from"),
    ("Emulator saves", "emu_saves", "action"),
    ("Emulator achievements", "emu_achievements", "action"),
    ("Emulator profile and overlay", "emu_profile", "asset"),
    ("Emulator profile: font source", "emu_profile", "source"),
    ("Emulator multiplayer", "emu_network", "action"),
    ("Emulator multiplayer: addresses", "emu_network", "count"),
    ("Workshop mods", "emu_mod", "action"),
    ("Workshop mods for another game", "emu_mod", "other_app"),
    ("ColdClientLoader", "coldclient_used", "action"),
    ("ColdClientLoader: Steam entry", "coldclient_used", "shortcut"),
    ("ColdClientLoader: shortcuts changed", "coldclient_used", "links"),
    ("Steam API check bypass", "api_bypass", "action"),
    ("Merge DLC depots", "dlc_merged", "ok"),
    ("Game data for gbe_fork", "game_data_written", "source"),
    ("Game data: achievement languages", "game_data_written", "achievement_languages"),
    ("Game data: branches", "game_data_written", "branches"),
    ("Game data: leaderboards", "game_data_written", "leaderboards"),
    ("Game data: inventory items", "game_data_written", "items"),
    ("Game data: cloud save folders", "game_data_written", "cloud_dirs"),
    ("Game data: Achievement Watcher", "game_data_written", "watcher"),
    ("Game data: media", "game_data_written", "media"),
    ("Game data: problems", "game_data_written", "notes"),
    ("Controller layout", "controller_applied", "source"),
    ("Controller: action sets", "controller_applied", "sets"),
    ("Controller: button icons", "controller_applied", "glyphs"),
    ("Controller: gbe_fork build", "controller_applied", "variant"),
    ("Controller: Steam Input through Steam", "controller_applied", "steam_input"),
    ("Controller: problems", "controller_applied", "notes"),
    ("Emulator step sections", "emu_section_viewed", "section"),
    ("Download server of finished downloads", "download_completed", "server"),
    ("Chosen download server fell back to Steam's", "download_completed", "server_fallback"),
    ("Notes from the remote file", "remote_notice", "action"),
    ("Notes from the remote file: level", "remote_notice", "level"),
    ("Offline notice", "offline_notice", ""),
    ("Emulator settings: search and filter", "emu_settings_view", "action"),
    ("Emulator settings: search results", "emu_settings_view", "results"),
    ("Manifest tools", "manifest_tool", "action"),
    ("Newest manifests: started from", "manifest_tool", "origin"),
    ("Manifest lookup sources", "manifest_tool", "source"),
    ("Manifest lookup errors", "manifest_tool", "key"),
    ("Depot coverage in bulk lookups", "manifest_tool", "coverage"),
    ("Newest manifests: depots changed", "manifest_tool", "changed"),
    ("Search", "search_performed", "found"),
    ("Lua upload", "lua_parsed", ""),
    ("Upload file format", "lua_parsed", "format"),
    ("Proxy test", "proxy_tested", "ok"),
    ("Settings opened", "settings_opened", ""),
    ("Settings changed", "settings_saved", "keys"),
    ("Language switched to", "language_switched", "to"),
    ("Theme", "theme_toggled", "to"),
    ("Keyboard shortcuts", "shortcut_key", "key"),
    ("Bug report", "bug_report_opened", "source"),
    ("Diagnostic info copied", "diagnostics_copied", ""),
    ("Welcome shown", "welcome_shown", ""),
    ("Welcome choice", "welcome_choice", "choice"),
    ("Next-step hint shown", "advice_shown", "advice"),
    ("Next-step hint used", "advice_action", "action"),
    ("What's new shown", "whats_new_shown", ""),
    ("Star prompt", "feedback_prompt", "action"),
    ("Steam account sign-in", "account_login", "step"),
    ("Steam account sign-in storage", "account_login", "storage"),
    ("Steam account sign-out", "account_logout", ""),
    ("Loaded from own account", "account_depots", "count"),
    ("Playtest opened from its game", "playtest_opened", ""),
    ("Depot keys from installed Steam", "steam_keys_used", "found"),
    ("Depot keys from a key file", "key_file_used", "found"),
    ("Usage behaviour consent", "behavior_consent", "accept"),
    ("Downloads with own account", "download_started", "account"),
    ("Download branch", "download_started", "branch"),
    ("App update check", "update_checked", "available"),
    ("App update installed", "update_installed", "via"),
    ("Update dialog answer", "update_dismissed", "action"),
    ("CLI command", "cli_command", "command"),
];

pub struct FeatureRow {
    pub feature: &'static str,
    pub detail: String,
    pub count: usize,
    pub installs: usize,
    pub by_frontend: [usize; 3],
}

pub fn feature_usage(events: &[Ev]) -> Vec<FeatureRow> {
    let mut out = Vec::new();
    for (feature, kind, key) in FEATURES {
        let mut groups: BTreeMap<String, (usize, HashSet<&str>, [HashSet<&str>; 3])> = BTreeMap::new();
        for e in events.iter().filter(|e| e.kind == *kind) {
            let details: Vec<String> = if key.is_empty() {
                vec!["-".into()]
            } else if let Some(list) = e.props[*key].as_array() {
                list.iter().map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).collect()
            } else {
                vec![prop(e, key)]
            };
            for d in details {
                let g = groups.entry(d).or_default();
                g.0 += 1;
                g.1.insert(&e.install);
                let idx = match e.frontend.as_str() {
                    "tui" => 1,
                    "cli" => 2,
                    _ => 0,
                };
                g.2[idx].insert(&e.install);
            }
        }
        let mut rows: Vec<FeatureRow> = groups
            .into_iter()
            .map(|(detail, (count, installs, fronts))| FeatureRow {
                feature,
                detail,
                count,
                installs: installs.len(),
                by_frontend: [fronts[0].len(), fronts[1].len(), fronts[2].len()],
            })
            .collect();
        rows.sort_by(|a, b| b.count.cmp(&a.count));
        if rows.is_empty() {
            rows.push(FeatureRow { feature, detail: "-".into(), count: 0, installs: 0, by_frontend: [0; 3] });
        }
        out.extend(rows.into_iter().take(12));
    }
    out
}

fn minutes(m: f64) -> String {
    if m >= 60.0 {
        format!("{:.1} h", m / 60.0)
    } else {
        format!("{:.0} min", m)
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn pct(part: usize, total: usize) -> String {
    if total == 0 {
        "-".into()
    } else {
        format!("{:.0}%", part as f64 * 100.0 / total as f64)
    }
}

fn bar(part: usize, max: usize) -> String {
    let width = if max == 0 { 0 } else { part * 100 / max };
    format!("<span class=\"bar\"><span style=\"width:{}%\"></span></span>", width)
}

fn table(out: &mut String, head: &[&str], rows: &[Vec<String>]) {
    out.push_str("<table><thead><tr>");
    for h in head {
        let _ = write!(out, "<th>{}</th>", esc(h));
    }
    out.push_str("</tr></thead><tbody>");
    if rows.is_empty() {
        let _ = write!(out, "<tr><td colspan=\"{}\" class=\"muted\">no data</td></tr>", head.len());
    }
    for row in rows {
        out.push_str("<tr>");
        for cell in row {
            let _ = write!(out, "<td>{}</td>", cell);
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table>");
}

fn group_rows(groups: &[Group], limit: usize) -> Vec<Vec<String>> {
    let max = groups.first().map_or(0, |g| g.count);
    groups
        .iter()
        .take(limit)
        .map(|g| {
            let mut row: Vec<String> = g.key.iter().map(|k| format!("<code>{}</code>", esc(k))).collect();
            row.push(format!("{} {}", g.count, bar(g.count, max)));
            row.push(g.installs.to_string());
            row.push(esc(&g.versions.join(", ")));
            row
        })
        .collect()
}

pub struct ScreenRow {
    pub screen: String,
    pub frontend: String,
    pub visits: usize,
    pub installs: usize,
    pub median_dwell: u64,
    pub median_first_action: Option<u64>,
    pub no_action: usize,
    pub long_pause: usize,
    pub back: usize,
}

pub struct Counted {
    pub key: Vec<String>,
    pub count: u64,
    pub installs: usize,
}

pub struct Behaviour {
    pub screens: Vec<ScreenRow>,
    pub paths: Vec<Counted>,
    pub dead: Vec<Counted>,
    pub rage: Vec<Counted>,
    pub keys: Vec<Counted>,
    pub hovers: Vec<Counted>,
    pub clicks: Vec<Counted>,
    pub funnel: Vec<(&'static str, usize)>,
}

const LONG_PAUSE_S: u64 = 30;
const FUNNEL: &[(&str, &[&str])] = &[
    ("Opened a source", &["source"]),
    ("Picked depots", &["select"]),
    ("Started a download", &["download"]),
    ("Went on after the download", &["shortcut", "library", "emulator"]),
];

fn median(values: &mut [u64]) -> u64 {
    values.sort_unstable();
    values.get(values.len() / 2).copied().unwrap_or(0)
}

fn counted(map: HashMap<Vec<String>, (u64, HashSet<String>)>, limit: usize) -> Vec<Counted> {
    let mut list: Vec<Counted> = map
        .into_iter()
        .map(|(key, (count, installs))| Counted { key, count, installs: installs.len() })
        .collect();
    list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.key.cmp(&b.key)));
    list.truncate(limit);
    list
}

pub fn behaviour(events: &[Ev]) -> Behaviour {
    struct Acc {
        visits: usize,
        installs: HashSet<String>,
        dwell: Vec<u64>,
        first: Vec<u64>,
        no_action: usize,
        long_pause: usize,
        back: usize,
    }
    let mut screens: BTreeMap<(String, String), Acc> = BTreeMap::new();
    let mut maps: [HashMap<Vec<String>, (u64, HashSet<String>)>; 6] = Default::default();
    let mut reached: HashMap<&str, HashSet<String>> = HashMap::new();
    for e in events.iter().filter(|e| e.kind == "ui_screen") {
        let screen = prop(e, "screen");
        let next = prop(e, "next");
        let acc = screens.entry((screen.clone(), e.frontend.clone())).or_insert_with(|| Acc {
            visits: 0,
            installs: HashSet::new(),
            dwell: Vec::new(),
            first: Vec::new(),
            no_action: 0,
            long_pause: 0,
            back: 0,
        });
        acc.visits += 1;
        acc.installs.insert(e.install.clone());
        acc.dwell.push(e.props["dwell_s"].as_u64().unwrap_or(0));
        match e.props["first_action_s"].as_u64() {
            Some(f) => acc.first.push(f),
            None => acc.no_action += 1,
        }
        if e.props["longest_pause_s"].as_u64().unwrap_or(0) >= LONG_PAUSE_S {
            acc.long_pause += 1;
        }
        if e.props["back"].as_u64() == Some(1) {
            acc.back += 1;
        }
        let path = maps[0].entry(vec![screen.clone(), next]).or_default();
        path.0 += 1;
        path.1.insert(e.install.clone());
        for (i, field) in ["dead", "rage", "keys", "hovers", "clicks"].iter().enumerate() {
            if let Some(obj) = e.props[*field].as_object() {
                for (name, n) in obj {
                    let entry = maps[i + 1].entry(vec![screen.clone(), name.clone()]).or_default();
                    entry.0 += n.as_u64().unwrap_or(0);
                    entry.1.insert(e.install.clone());
                }
            }
        }
        reached.entry(&e.session).or_default().insert(screen.split('.').next().unwrap_or("").to_string());
    }
    let funnel = FUNNEL
        .iter()
        .map(|(label, stages)| {
            let n = reached.values().filter(|seen| stages.iter().any(|s| seen.contains(*s))).count();
            (*label, n)
        })
        .collect();
    let mut rows: Vec<ScreenRow> = screens
        .into_iter()
        .map(|((screen, frontend), mut a)| ScreenRow {
            screen,
            frontend,
            visits: a.visits,
            installs: a.installs.len(),
            median_dwell: median(&mut a.dwell),
            median_first_action: (!a.first.is_empty()).then(|| median(&mut a.first)),
            no_action: a.no_action,
            long_pause: a.long_pause,
            back: a.back,
        })
        .collect();
    rows.sort_by(|a, b| b.visits.cmp(&a.visits).then_with(|| a.screen.cmp(&b.screen)));
    let [paths, dead, rage, keys, hovers, clicks] = maps;
    Behaviour {
        screens: rows,
        paths: counted(paths, 40),
        dead: counted(dead, 40),
        rage: counted(rage, 30),
        keys: counted(keys, 30),
        hovers: counted(hovers, 30),
        clicks: counted(clicks, 60),
        funnel,
    }
}

fn counted_rows(list: &[Counted]) -> Vec<Vec<String>> {
    let max = list.first().map_or(0, |c| c.count as usize);
    list.iter()
        .map(|c| {
            let mut row: Vec<String> = c.key.iter().map(|k| format!("<code>{}</code>", esc(k))).collect();
            row.push(format!("{} {}", c.count, bar(c.count as usize, max)));
            row.push(c.installs.to_string());
            row
        })
        .collect()
}

fn render_behaviour(out: &mut String, events: &[Ev]) {
    let b = behaviour(events);
    out.push_str("<h2>Usage behaviour</h2><p class=\"muted\">From installs that allowed usage behaviour. One record per visited screen: time spent, time to the first action, the longest pause, and what was clicked there. Controls appear by their internal id or class.</p>");
    if b.screens.is_empty() {
        out.push_str("<p class=\"muted\">No usage behaviour in this period.</p>");
        return;
    }
    out.push_str("<h3>Funnel per session</h3>");
    let top = b.funnel.first().map_or(0, |f| f.1);
    let rows: Vec<Vec<String>> = b
        .funnel
        .iter()
        .map(|(label, n)| vec![esc(label), format!("{} {}", n, bar(*n, top)), pct(*n, top)])
        .collect();
    table(out, &["Stage", "Sessions", "Of first stage"], &rows);

    out.push_str("<h3>Screens</h3><p class=\"muted\">Left without acting: visits with no click or key at all. Long pause: at least 30 seconds without input, a hint that something is unclear. Back: the next screen was an earlier step.</p>");
    let rows: Vec<Vec<String>> = b
        .screens
        .iter()
        .map(|r| {
            vec![
                format!("<code>{}</code>", esc(&r.screen)),
                esc(&r.frontend),
                r.visits.to_string(),
                r.installs.to_string(),
                format!("{} s", r.median_dwell),
                r.median_first_action.map_or("-".into(), |f| format!("{} s", f)),
                format!("{} ({})", r.no_action, pct(r.no_action, r.visits)),
                format!("{} ({})", r.long_pause, pct(r.long_pause, r.visits)),
                format!("{} ({})", r.back, pct(r.back, r.visits)),
            ]
        })
        .collect();
    table(out, &["Screen", "Frontend", "Visits", "Installs", "Median time", "First action", "Left without acting", "Long pause", "Back"], &rows);

    for (title, hint, head, list) in [
        ("Clicks on things that are not clickable", "Often a sign that something looks clickable or that people look for help there.", "Area", &b.dead),
        ("Rapid repeated clicks", "Three or more clicks on the same thing within a moment, usually because nothing seemed to happen.", "Target", &b.rage),
        ("Keys without a function", "Terminal interface: keys pressed on a screen where they do nothing.", "Key", &b.keys),
        ("Hovered hints", "Tooltips people stopped on for a moment.", "Element", &b.hovers),
        ("Paths", "Which screen people went to next.", "Next", &b.paths),
        ("Most used controls", "Clicked controls and terminal actions per screen.", "Control", &b.clicks),
    ] {
        let _ = write!(out, "<h3>{}</h3><p class=\"muted\">{}</p>", esc(title), esc(hint));
        table(out, &["Screen", head, "Count", "Installs"], &counted_rows(list));
    }
}

pub fn render(events: &[Ev], today: NaiveDate, days: i64) -> String {
    let act = activity(events, today);
    let vers = versions(events);
    let mut out = String::new();
    let _ = write!(
        out,
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>SMD telemetry report</title><style>{}</style></head><body><main>",
        CSS
    );
    let _ = write!(
        out,
        "<h1>SMD telemetry report</h1><p class=\"muted\">Last {} days up to {} · {} events · {} installs · {} sessions</p>",
        days,
        today,
        events.len(),
        act.installs,
        act.sessions
    );

    out.push_str("<section class=\"cards\">");
    for (label, value) in [
        ("Daily active (30 day avg)", format!("{:.1}", act.dau)),
        ("Weekly active (30 day avg)", format!("{:.1}", act.wau)),
        (
            "Monthly active (latest)",
            act.months.last().map_or("-".into(), |m| m.1.to_string()),
        ),
    ] {
        let _ = write!(out, "<div class=\"card\"><b>{}</b><span>{}</span></div>", esc(&value), esc(label));
    }
    out.push_str("</section>");

    out.push_str("<h2>Monthly active installs</h2>");
    let max = act.months.iter().map(|m| m.1).max().unwrap_or(0);
    let rows: Vec<Vec<String>> = act
        .months
        .iter()
        .map(|(m, n)| vec![esc(m), format!("{} {}", n, bar(*n, max))])
        .collect();
    table(&mut out, &["Month", "Installs"], &rows);

    out.push_str("<h2>Frontends</h2><p class=\"muted\">Installs per frontend in the period, and how many were active in the last 7 and 30 days. The CLI only reports when statistics were switched on with <code>smd telemetry on</code> or <code>SMD_TELEMETRY=on</code>.</p>");
    let rows: Vec<Vec<String>> = frontends(events, today)
        .into_iter()
        .map(|f| vec![esc(&f.name), f.installs.to_string(), f.active_7d.to_string(), f.active_30d.to_string(), f.sessions.to_string(), f.downloads.to_string()])
        .collect();
    table(&mut out, &["Frontend", "Installs", "Active 7d", "Active 30d", "Sessions", "Downloads"], &rows);

    out.push_str("<h2>Time in the app</h2><p class=\"muted\">Session length comes from heartbeats and session ends where the app sends them, otherwise from the first and last event of the session, which undercounts. Background is the share of open time while the window was not in front. Sessions with a download count a download that ran during the session.</p>");
    let stats = sessions(events);
    let rows: Vec<Vec<String>> = stats
        .iter()
        .map(|s| {
            vec![
                esc(&s.frontend),
                s.sessions.to_string(),
                format!("{} ({})", s.measured, pct(s.measured, s.sessions)),
                minutes(s.avg_min),
                minutes(s.median_min),
                minutes(s.p90_min),
                s.avg_active_min.map_or("-".into(), minutes),
                s.background_share.map_or("-".into(), |b| format!("{:.0}%", b * 100.0)),
                format!("{:.0}%", s.downloading_share * 100.0),
            ]
        })
        .collect();
    table(&mut out, &["Frontend", "Sessions", "Measured", "Average", "Median", "90th pct", "Avg in front", "Background", "With download"], &rows);
    if let Some(all) = stats.iter().find(|s| s.frontend == "All") {
        let max = all.buckets.iter().map(|b| b.1).max().unwrap_or(0);
        let rows: Vec<Vec<String>> = all
            .buckets
            .iter()
            .map(|(label, n)| vec![esc(label), format!("{} {}", n, bar(*n, max)), pct(*n, all.sessions)])
            .collect();
        out.push_str("<h3>Session length, all frontends</h3>");
        table(&mut out, &["Length", "Sessions", "Share"], &rows);
    }

    out.push_str("<h2>Versions</h2><p class=\"muted\">Success counts complete downloads against complete, partial and failed ones. Lost counts starts without a matching result, abandonment or interruption. Interrupted counts unfinished downloads detected at a later launch. Older markers lack a job reference and may overlap with lost starts.</p>");
    let rows: Vec<Vec<String>> = vers
        .iter()
        .map(|(v, s)| {
            vec![
                esc(v),
                s.installs.to_string(),
                s.started.to_string(),
                s.complete.to_string(),
                s.partial.to_string(),
                s.failed.to_string(),
                s.cancelled.to_string(),
                s.success_rate().map_or("-".into(), |r| format!("{:.0}%", r * 100.0)),
                s.lost.to_string(),
                s.interrupted.to_string(),
                s.crashes.to_string(),
            ]
        })
        .collect();
    table(
        &mut out,
        &["Version", "Installs", "Started", "Complete", "Partial", "Failed", "Cancelled", "Success", "Lost", "Interrupted", "Crashes"],
        &rows,
    );

    out.push_str("<h2>Native download throughput</h2>");
    out.push_str("<p class=\"muted\">Newly downloaded, uncompressed MiB per second over the entire pipeline, including verification and pauses. Only successful jobs of at least 16 MiB and two seconds with no speed limit at start or finish qualify. Cached bytes are excluded.</p>");
    let rates = group(events, "download_completed", |e| e.props["write_mib_s"].is_string(),
        &["$os", "$frontend", "mode", "write_mib_s"]);
    table(&mut out, &["OS", "Client", "Mode", "MiB/s", "Count", "Installs", "Versions"], &group_rows(&rates, 50));

    out.push_str("<h2>Download failures</h2>");
    let failures = group(
        events,
        "download_completed",
        |e| matches!(outcome(e).as_str(), "failed" | "partial"),
        &["fail_stage", "fail_class"],
    );
    table(&mut out, &["Stage", "Class", "Count", "Installs", "Versions"], &group_rows(&failures, 25));

    out.push_str("<h3>Failure context</h3>");
    let context = group(
        events,
        "download_completed",
        |e| matches!(outcome(e).as_str(), "failed" | "partial"),
        &["$os", "$frontend", "engine", "source", "duration_bucket", "fail_stage", "fail_class"],
    );
    table(&mut out, &["OS", "Client", "Engine", "Source", "Duration", "Stage", "Class", "Count", "Installs", "Versions"], &group_rows(&context, 40));

    out.push_str("<h3>Source checks for searches without results</h3>");
    let empty = group(
        events, "search_performed",
        |e| e.props["found"] == false && e.props["by"] != "name",
        &["source_probe", "probe_class"],
    );
    table(&mut out, &["Source check", "Reason", "Count", "Installs", "Versions"], &group_rows(&empty, 25));

    out.push_str("<h3>Error keys of failed downloads</h3>");
    let keys = group(
        events,
        "download_completed",
        |e| e.props.get("err_key").is_some(),
        &["err_key", "fail_stage"],
    );
    table(&mut out, &["Error key", "Stage", "Count", "Installs", "Versions"], &group_rows(&keys, 25));

    out.push_str("<h2>Crashes</h2>");
    let crashes = group(events, "crash", |_| true, &["source", "location", "message"]);
    table(&mut out, &["Source", "Location", "Message", "Count", "Installs", "Versions"], &group_rows(&crashes, 40));

    out.push_str("<h2>Errors shown</h2>");
    let shown = group(events, "error_shown", |_| true, &["area", "key"]);
    table(&mut out, &["Area", "Key", "Count", "Installs", "Versions"], &group_rows(&shown, 40));

    out.push_str("<h2>Interrupted downloads</h2>");
    let interrupted = group(events, "download_interrupted", |_| true, &["step", "engine", "mode"]);
    table(&mut out, &["Step", "Engine", "Mode", "Count", "Installs", "Versions"], &group_rows(&interrupted, 20));

    out.push_str("<h2>Steam library</h2><p class=\"muted\">A request to close Steam is a prompt. Only a completed or failed attempt has a final result.</p>");
    let library = group(events, "library_added", |_| true, &["$os", "$frontend", "from", "$library_outcome", "fail_class", "close_requested"]);
    table(&mut out, &["OS", "Client", "From", "Outcome", "Failure", "Close requested", "Count", "Installs", "Versions"], &group_rows(&library, 40));

    out.push_str("<h2>Depot keys at download start</h2><p class=\"muted\">Counts refer to the initial selection. Steam or a configured source can still supply a key during the download.</p>");
    let keys = group(events, "download_completed", |e| e.props["keyless"].is_string(), &["$frontend", "mode", "keyless", "account", "outcome", "fail_stage"]);
    table(&mut out, &["Client", "Mode", "Missing keys", "Account", "Outcome", "Failure stage", "Count", "Installs", "Versions"], &group_rows(&keys, 40));

    out.push_str("<h2>Emulator patching</h2>");
    let patches = group(events, "patch_applied", |_| true, &["$os", "$frontend", "entry", "outcome", "fail_stage", "fail_class"]);
    table(&mut out, &["OS", "Client", "Entry", "Outcome", "Failure stage", "Failure class", "Count", "Installs", "Versions"], &group_rows(&patches, 40));

    out.push_str("<h2>How downloads are started</h2>");
    let starts = group(events, "download_started", |_| true, &["mode", "selection", "source", "engine"]);
    table(&mut out, &["Mode", "Selection", "Source", "Engine", "Count", "Installs", "Versions"], &group_rows(&starts, 25));

    out.push_str("<h2>Feature usage</h2><p class=\"muted\">Every feature that reports an event, with the installs that used it, split by frontend. A count of 0 means nobody used it in the period, or the feature is newer than the installs.</p>");
    let usage = feature_usage(events);
    let max = usage.iter().map(|r| r.installs).max().unwrap_or(0);
    let rows: Vec<Vec<String>> = usage
        .iter()
        .map(|r| {
            vec![
                esc(r.feature),
                format!("<code>{}</code>", esc(&r.detail)),
                r.count.to_string(),
                format!("{} {}", r.installs, bar(r.installs, max)),
                pct(r.installs, act.installs),
                r.by_frontend[0].to_string(),
                r.by_frontend[1].to_string(),
                r.by_frontend[2].to_string(),
            ]
        })
        .collect();
    table(&mut out, &["Feature", "Detail", "Uses", "Installs", "Share", "GUI", "TUI", "CLI"], &rows);

    render_behaviour(&mut out, events);

    out.push_str("<h2>Settings in use</h2><p class=\"muted\">From the newest app_start of each install that sends schema 3.</p>");
    let rows: Vec<Vec<String>> = settings_share(events)
        .into_iter()
        .map(|(k, n, total)| vec![format!("<code>{}</code>", esc(&k)), n.to_string(), pct(n, total)])
        .collect();
    table(&mut out, &["Setting", "Installs", "Share"], &rows);

    out.push_str("<h2>Languages</h2><p class=\"muted\">The language the app is shown in, from installs that send schema 3, and the game language picked for Like Steam downloads.</p><div class=\"grid\">");
    let with_locale: Vec<Ev> = events.iter().filter(|e| e.locale != "unknown").cloned().collect();
    let starts: Vec<Ev> = events
        .iter()
        .filter(|e| e.kind == "app_start" && e.props["settings"]["game_language"].is_string())
        .cloned()
        .collect();
    for (title, list) in [
        ("App language", share(&with_locale, |e| e.locale.clone())),
        ("Game language", share(&starts, |e| e.props["settings"]["game_language"].as_str().unwrap_or("-").to_string())),
    ] {
        render_share(&mut out, title, &list);
    }
    out.push_str("</div>");

    out.push_str("<h2>Platforms</h2><div class=\"grid\">");
    for (title, list) in [
        ("Version", share(events, |e| e.version.clone())),
        ("OS", share(events, |e| e.os.clone())),
        ("Frontend", share(events, |e| e.frontend.clone())),
        ("Desktop interface", share(&desktop_starts(events), |e| e.props["ui"].as_str().unwrap_or("web view").to_string())),
        ("Package", share(events, |e| e.package.clone())),
    ] {
        render_share(&mut out, title, &list);
    }
    out.push_str("</div></main></body></html>");
    out
}

fn render_share(out: &mut String, title: &str, list: &[(String, usize)]) {
    let total: usize = list.iter().map(|x| x.1).sum();
    let max = list.first().map_or(0, |x| x.1);
    let rows: Vec<Vec<String>> = list
        .iter()
        .take(12)
        .map(|(k, n)| vec![esc(k), format!("{} {}", n, bar(*n, max)), pct(*n, total)])
        .collect();
    out.push_str("<div>");
    let _ = write!(out, "<h3>{}</h3>", esc(title));
    table(out, &[title, "Installs", "Share"], &rows);
    out.push_str("</div>");
}

const CSS: &str = ":root{--bg:#f6f7f9;--fg:#1d2330;--muted:#667085;--card:#fff;--line:#e4e7ec;--accent:#3b82f6}@media (prefers-color-scheme:dark){:root{--bg:#0f1117;--fg:#e6e8ee;--muted:#98a2b3;--card:#171a22;--line:#262b36;--accent:#60a5fa}}*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:14px/1.5 system-ui,sans-serif}main{max-width:1100px;margin:0 auto;padding:24px 16px}h1{margin:0 0 4px}h2{margin:32px 0 8px}h3{margin:16px 0 6px;font-size:15px}.muted{color:var(--muted)}.cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:12px;margin-top:16px}.card{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:14px}.card b{display:block;font-size:26px}.card span{color:var(--muted)}table{width:100%;border-collapse:collapse;background:var(--card);border:1px solid var(--line);border-radius:10px;overflow:hidden;display:block;overflow-x:auto}th,td{padding:6px 10px;border-bottom:1px solid var(--line);text-align:left;vertical-align:top;white-space:nowrap}th{color:var(--muted);font-weight:600}code{font-size:12px}.bar{display:inline-block;width:80px;height:6px;background:var(--line);border-radius:3px;margin-left:6px;vertical-align:middle}.bar span{display:block;height:100%;background:var(--accent);border-radius:3px}.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(260px,1fr));gap:12px}";

#[cfg(test)]
mod tests {
    use super::*;

    fn record(day: &str, install: &str, version: &str, events: Value) -> Value {
        serde_json::json!({
            "received_at": format!("{}T12:00:00Z", day),
            "payload": {
                "channel": "stable",
                "installation_id": install,
                "session_id": format!("{}-s", install),
                "app_version": version,
                "os": "windows",
                "events": events,
            }
        })
    }

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn ts(s: &str) -> i64 {
        day(s).and_hms_opt(11, 0, 0).unwrap().and_utc().timestamp()
    }

    #[test]
    fn summarises_usage_behaviour() {
        let since = day("2026-01-01");
        let screen = |screen: &str, next: &str, first: Value, pause: u64, dead: Value| {
            serde_json::json!({ "kind": "ui_screen", "ts": ts("2026-03-02"), "props": {
                "screen": screen, "next": next, "dwell_s": 10, "first_action_s": first,
                "longest_pause_s": pause, "back": 0, "clicks": { "btn-search": 1 }, "dead": dead,
            } })
        };
        let events = parse_record(
            &record(
                "2026-03-02",
                "a",
                "1.5.0",
                serde_json::json!([
                    screen("source.search", "select", serde_json::json!(2), 5, serde_json::json!({ "header__subtitle": 2 })),
                    screen("select", "exit", Value::Null, 45, serde_json::json!({})),
                ]),
            ),
            since,
            true,
        );
        let b = behaviour(&events);
        assert_eq!(b.funnel[0], ("Opened a source", 1));
        assert_eq!(b.funnel[1], ("Picked depots", 1));
        assert_eq!(b.funnel[2], ("Started a download", 0));
        let select = b.screens.iter().find(|r| r.screen == "select").unwrap();
        assert_eq!((select.no_action, select.long_pause), (1, 1));
        assert_eq!(b.dead[0].key, vec!["source.search".to_string(), "header__subtitle".to_string()]);
        assert_eq!(b.dead[0].count, 2);
        assert!(render(&events, day("2026-03-03"), 90).contains("Usage behaviour"));
    }

    #[test]
    fn interrupted_jobs_are_matched_only_within_the_same_installation() {
        let since = day("2026-01-01");
        let mut events = Vec::new();
        for install in ["first", "second"] {
            events.extend(parse_record(&record("2026-03-02", install, "2.0.0", serde_json::json!([
                {"kind":"download_started", "props":{"job":"abc"}}
            ])), since, false));
        }
        events.extend(parse_record(&record("2026-03-03", "first", "2.0.1", serde_json::json!([
            {"kind":"download_interrupted", "props":{"job":"abc","step":"download"}}
        ])), since, false));
        let stats = versions(&events);
        assert_eq!(stats.iter().map(|(_, v)| v.interrupted).sum::<usize>(), 1);
        assert_eq!(stats.iter().map(|(_, v)| v.lost).sum::<usize>(), 1);
        assert_eq!(stats.iter().map(|(_, v)| v.failed).sum::<usize>(), 0);
    }

    #[test]
    fn counts_outcomes_and_lost_downloads_per_version() {
        let since = day("2026-01-01");
        let mut events = parse_record(
            &record(
                "2026-03-02",
                "a",
                "1.5.0",
                serde_json::json!([
                    { "kind": "download_started", "ts": ts("2026-03-02"), "props": { "job": "1" } },
                    { "kind": "download_completed", "ts": ts("2026-03-02"), "props": { "job": "1", "outcome": "complete" } },
                    { "kind": "download_started", "ts": ts("2026-03-02"), "props": { "job": "2" } },
                ]),
            ),
            since,
            false,
        );
        events.extend(parse_record(
            &record(
                "2026-03-03",
                "b",
                "1.5.0",
                serde_json::json!([
                    { "kind": "download_completed", "ts": ts("2026-03-03"), "props": { "outcome": "failed", "fail_stage": "depot_key" } },
                    { "kind": "download_completed", "ts": ts("2026-03-03"), "props": { "success": true } }
                ]),
            ),
            since,
            false,
        ));
        let list = versions(&events);
        let (v, s) = &list[0];
        assert_eq!(v, "1.5.0");
        assert_eq!((s.started, s.complete, s.failed, s.lost, s.installs), (2, 2, 1, 1, 2));
        assert_eq!(s.success_rate(), Some(2.0 / 3.0));
    }

    #[test]
    fn dev_builds_are_left_out_unless_asked() {
        let mut r = record("2026-03-02", "a", "1.5.0", serde_json::json!([{ "kind": "app_start", "ts": ts("2026-03-02") }]));
        r["payload"]["channel"] = serde_json::json!("dev-local");
        assert!(parse_record(&r, day("2026-01-01"), false).is_empty());
        assert_eq!(parse_record(&r, day("2026-01-01"), true).len(), 1);
    }

    #[test]
    fn daily_active_is_an_average_over_thirty_days() {
        let events: Vec<Ev> = (1..=30)
            .flat_map(|i| {
                let d = day("2026-04-01") - Duration::days(i);
                parse_record(
                    &record(&d.to_string(), if i % 2 == 0 { "a" } else { "b" }, "1.5.0", serde_json::json!([{ "kind": "app_start", "ts": d.and_hms_opt(1, 0, 0).unwrap().and_utc().timestamp() }])),
                    day("2026-01-01"),
                    false,
                )
            })
            .collect();
        let act = activity(&events, day("2026-04-01"));
        assert!((act.dau - 1.0).abs() < 1e-9);
        assert!((act.wau - 2.0).abs() < 0.3);
    }

    #[test]
    fn languages_count_the_newest_locale_per_install() {
        let mut a = record("2026-03-02", "a", "1.5.1", serde_json::json!([{ "kind": "app_start", "ts": ts("2026-03-02"), "props": { "settings": { "game_language": "german" } } }]));
        a["payload"]["locale"] = serde_json::json!("de");
        let mut b = record("2026-03-03", "b", "1.5.1", serde_json::json!([{ "kind": "app_start", "ts": ts("2026-03-03") }]));
        b["payload"]["locale"] = serde_json::json!("en");
        let old = record("2026-03-01", "c", "1.4.3", serde_json::json!([{ "kind": "app_start", "ts": ts("2026-03-01") }]));
        let mut events = parse_record(&a, day("2026-01-01"), false);
        events.extend(parse_record(&b, day("2026-01-01"), false));
        events.extend(parse_record(&old, day("2026-01-01"), false));
        let html = render(&events, day("2026-03-10"), 30);
        let section = &html[html.find("<h2>Languages").unwrap()..html.find("<h2>Platforms").unwrap()];
        assert!(section.contains("<td>de</td>"));
        assert!(section.contains("<td>en</td>"));
        assert!(section.contains("<td>german</td>"));
        assert!(!section.contains("<td>unknown</td>"));
    }

    #[test]
    fn sessions_use_heartbeats_and_fall_back_to_event_span() {
        let start = ts("2026-03-02");
        let mut tui = record("2026-03-02", "a", "1.5.1", serde_json::json!([
            { "kind": "app_start", "ts": start },
            { "kind": "heartbeat", "ts": start + 900, "props": { "uptime_min": 15, "active_min": 5, "downloading": true } },
            { "kind": "session_end", "ts": start + 1800, "props": { "uptime_min": 30, "active_min": 10 } },
        ]));
        tui["payload"]["frontend"] = serde_json::json!("tui");
        let old = record("2026-03-02", "b", "1.4.3", serde_json::json!([
            { "kind": "app_start", "ts": start },
            { "kind": "search_performed", "ts": start + 600 },
        ]));
        let mut events = parse_record(&tui, day("2026-01-01"), false);
        events.extend(parse_record(&old, day("2026-01-01"), false));
        let stats = sessions(&events);
        let tui = stats.iter().find(|s| s.frontend == "TUI").unwrap();
        assert_eq!(tui.avg_min, 30.0);
        assert_eq!(tui.avg_active_min, Some(10.0));
        assert!((tui.background_share.unwrap() - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(tui.downloading_share, 1.0);
        let gui = stats.iter().find(|s| s.frontend == "GUI").unwrap();
        assert_eq!((gui.measured, gui.avg_min), (0, 10.0));
        let all = stats.iter().find(|s| s.frontend == "All").unwrap();
        assert_eq!(all.sessions, 2);
    }

    #[test]
    fn feature_usage_splits_by_frontend_and_lists_unused_features() {
        let mut cli = record("2026-03-02", "a", "1.5.1", serde_json::json!([
            { "kind": "cli_command", "ts": ts("2026-03-02"), "props": { "command": "download" } },
            { "kind": "settings_saved", "ts": ts("2026-03-02"), "props": { "keys": ["proxy", "max_retries"] } },
            { "kind": "game_data_written", "ts": ts("2026-03-02"), "props": { "source": "keyless", "media": "images", "notes": ["needsKey", "leaderboardsFailed"] } },
            { "kind": "controller_applied", "ts": ts("2026-03-02"), "props": { "source": "steam", "sets": "2-5", "glyphs": true, "variant": "experimental", "steam_input": false, "notes": ["none"] } },
        ]));
        cli["payload"]["frontend"] = serde_json::json!("cli");
        cli["payload"]["package"] = serde_json::json!("docker");
        let events = parse_record(&cli, day("2026-01-01"), false);
        let usage = feature_usage(&events);
        let row = usage.iter().find(|r| r.feature == "CLI command").unwrap();
        assert_eq!((row.detail.as_str(), row.count, row.by_frontend), ("download", 1, [0, 0, 1]));
        assert!(usage.iter().any(|r| r.feature == "Settings changed" && r.detail == "proxy"));
        assert!(usage.iter().any(|r| r.feature == "Steamless" && r.count == 0));
        assert!(usage.iter().any(|r| r.feature == "Controller layout" && r.detail == "steam"));
        assert!(usage.iter().any(|r| r.feature == "Controller: button icons" && r.detail == "true"));
        assert!(usage.iter().any(|r| r.feature == "Game data: media" && r.detail == "images"));
        let problems: Vec<&str> = usage.iter().filter(|r| r.feature == "Game data: problems").map(|r| r.detail.as_str()).collect();
        assert_eq!(problems.len(), 2);
        assert!(problems.contains(&"needsKey") && problems.contains(&"leaderboardsFailed"));
        let fronts = frontends(&events, day("2026-03-05"));
        assert_eq!(fronts.iter().find(|f| f.name.starts_with("Docker")).unwrap().installs, 1);
    }

    #[test]
    fn report_keeps_legacy_results_and_separates_confirmation_requests() {
        let events = parse_record(&record("2026-03-02", "a", "2.0.1", serde_json::json!([
            {"kind":"library_added","props":{"ok":false}},
            {"kind":"library_added","props":{"ok":true}},
            {"kind":"library_added","props":{"outcome":"needs_confirmation"}},
            {"kind":"patch_applied","props":{"fail_stage":"command","fail_class":"cache_write_failed"}},
            {"kind":"download_completed","props":{"outcome":"partial","keyless":"3-4","fail_stage":"depot_key"}}
        ])), day("2026-01-01"), false);
        let results = group(&events, "library_added", |_| true, &["$library_outcome"]);
        assert_eq!(results.len(), 3);
        assert!(results.iter().all(|row| row.count == 1));
        let html = render(&events, day("2026-03-10"), 30);
        for label in ["needs_confirmation", "cache_write_failed", "3-4", "depot_key"] {
            assert!(html.contains(label), "{label}");
        }
    }

    #[test]
    fn render_escapes_reported_text() {
        let events = parse_record(
            &record(
                "2026-03-02",
                "a",
                "1.5.0",
                serde_json::json!([{ "kind": "crash", "ts": ts("2026-03-02"), "props": { "source": "js", "location": "app.js:1", "message": "<script>" } }]),
            ),
            day("2026-01-01"),
            false,
        );
        let html = render(&events, day("2026-03-10"), 30);
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script>"));
    }
}
