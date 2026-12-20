use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Args;

use crate::i18n::{t, tf};
use serde_json::Value;
use smd_core::ops::download::{DepotConfig, DownloadConfig};
use smd_core::services::events::{EventSink, DOWNLOAD_PROGRESS};
use smd_core::services::history::HistoryEntry;
use smd_core::services::settings as settings_service;
use smd_core::services::AppState;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tokio::sync::Notify;

fn parse_platform_arg(raw: &str) -> Result<String, String> {
    let bad: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty() && smd_core::services::depot_select::parse_platforms(p).is_empty())
        .collect();
    if !bad.is_empty() {
        return Err(format!("unknown platform: {} (use windows, linux, macos)", bad.join(", ")));
    }
    let list = smd_core::services::depot_select::parse_platforms(raw);
    if list.is_empty() {
        return Err("no platform given (use windows, linux, macos)".into());
    }
    Ok(list.join(","))
}

#[derive(Args, Debug)]
pub struct DownloadArgs {
    #[arg(
        help = t("tui.cli.argSource")
    )]
    pub source: String,
    #[arg(
        long,
        value_delimiter = ',',
        help = t("tui.cli.argDepots")
    )]
    pub depots: Vec<String>,
    #[arg(
        long,
        short,
        env = "SMD_OUTPUT_DIR",
        help = t("tui.cli.argOut")
    )]
    pub out: Option<PathBuf>,
    #[arg(
        long,
        env = "SMD_MANIFESTHUB_KEY",
        hide_env_values = true,
        help = t("tui.cli.argMhKey")
    )]
    pub mh_key: Option<String>,
    #[arg(
        long,
        default_value_t = 0,
        help = t("tui.cli.argResult")
    )]
    pub result: usize,
    #[arg(
        long = "manifest",
        value_name = "DEPOT=MANIFEST",
        help = t("tui.cli.argManifest")
    )]
    pub manifests: Vec<String>,
    #[arg(
        long,
        value_name = "GAME_DIR",
        help = t("tui.cli.argUpdate")
    )]
    pub update: Option<PathBuf>,
    #[arg(long, requires = "update", help = t("tui.cli.argRepair"))]
    pub repair: bool,
    #[arg(
        long,
        value_name = "RATE",
        env = "SMD_SPEED_LIMIT",
        help = t("tui.cli.argSpeedLimit")
    )]
    pub speed_limit: Option<String>,
    #[arg(
        long,
        help = t("tui.cli.argShutdown")
    )]
    pub shutdown: bool,
    #[arg(long, help = t("tui.cli.argList"))]
    pub list: bool,
    #[arg(long, help = t("tui.cli.argLatest"))]
    pub latest: bool,
    #[arg(long, help = t("tui.cli.argIgnoreSpace"))]
    pub ignore_space: bool,
    #[arg(long, help = t("tui.cli.argAllDepots"))]
    pub all_depots: bool,
    #[arg(long, help = t("tui.cli.argDlc"))]
    pub dlc: bool,
    #[arg(long, conflicts_with = "all_depots", help = t("tui.cli.argLikeSteam"))]
    pub like_steam: bool,
    #[arg(
        long,
        value_name = "OS[,OS]",
        value_parser = parse_platform_arg,
        help = t("tui.cli.argPlatform")
    )]
    pub platform: Option<String>,
    #[arg(
        long,
        value_name = "STYLE",
        value_parser = ["default", "underscore", "dash"],
        help = t("tui.cli.argFolderStyle")
    )]
    pub folder_style: Option<String>,
    #[arg(
        long,
        value_name = "SERVER",
        help = t("tui.cli.argServer")
    )]
    pub server: Option<String>,
    #[arg(long, value_name = "LANGUAGE", help = t("tui.cli.argLanguage"))]
    pub language: Option<String>,
    #[arg(long, value_name = "NAME", help = t("tui.cli.argBranch"))]
    pub branch: Option<String>,
    #[arg(
        long,
        value_name = "PASSWORD",
        env = "SMD_BRANCH_PASSWORD",
        hide_env_values = true,
        requires = "branch",
        help = t("tui.cli.argBranchPassword")
    )]
    pub branch_password: Option<String>,
    #[arg(long, help = t("tui.cli.argAccount"))]
    pub account: bool,
    #[arg(long, help = t("tui.cli.argSteamKeys"))]
    pub steam_keys: bool,
    #[arg(long, value_name = "FILE", help = t("tui.cli.argKeys"))]
    pub keys: Vec<std::path::PathBuf>,
    #[arg(long, value_name = "APP_ID", help = t("tui.cli.argApp"))]
    pub app: Option<u64>,
    #[arg(
        long,
        help = t("tui.cli.argJson")
    )]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct SearchArgs {
    #[arg(help = t("tui.cli.argQuery"))]
    pub query: String,
    #[arg(long, help = t("tui.cli.argManifests"))]
    pub manifests: Option<usize>,
    #[arg(long, help = t("tui.cli.argSearchJson"))]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct LoginArgs {
    #[arg(long, help = t("tui.cli.argStoreFile"))]
    pub store_file: bool,
}

#[derive(Args, Debug)]
pub struct BranchesArgs {
    #[arg(help = t("tui.cli.argAppId"))]
    pub app_id: u32,
    #[arg(long, help = t("tui.cli.argBranchesJson"))]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct AccountArgs {
    #[arg(long, help = t("tui.cli.argAccountCheck"))]
    pub check: bool,
    #[arg(long, help = t("tui.cli.argAccountJson"))]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct HistoryArgs {
    #[arg(long, help = t("tui.cli.argHistoryJson"))]
    pub json: bool,
}

macro_rules! errln {
    ($($arg:tt)*) => {
        crate::term::write_original_stderr(&format!("{}\n", crate::ui::glyphs::text(&format!($($arg)*))))
    };
}

macro_rules! outln {
    () => {
        println!()
    };
    ($($arg:tt)*) => {
        println!("{}", crate::ui::glyphs::text(&format!($($arg)*)))
    };
}

static TELEMETRY: std::sync::OnceLock<smd_core::services::telemetry::Telemetry> =
    std::sync::OnceLock::new();

mod transfer;
mod account;

pub use transfer::download;
pub use account::{account, branches, login, logout};

pub async fn telemetry_start(dir: &std::path::Path, command: &str, props: Value) {
    use smd_core::services::telemetry::{install_crash_hook, Event, Telemetry};
    let _ = tokio::fs::create_dir_all(dir).await;
    install_crash_hook(dir.to_path_buf());
    let channel = option_env!("SMD_BUILD_CHANNEL").unwrap_or("dev-local").to_string();
    let tel = Telemetry::new(dir.to_path_buf(), crate::app::VERSION.to_string(), channel, "cli");
    if tel.is_enabled().await {
        tokio::spawn(tel.clone().run_background_flush());
        tel.emit(Event::new("app_start").with_props(serde_json::json!({ "locale": crate::i18n::language() })))
            .await;
        let mut props = props;
        if let Some(map) = props.as_object_mut() {
            map.insert("command".into(), serde_json::json!(command));
        }
        tel.emit(Event::new("cli_command").with_props(props)).await;
    }
    let _ = TELEMETRY.set(tel);
}

pub async fn cli_emit(kind: &str, props: Value) {
    if let Some(tel) = TELEMETRY.get() {
        tel.emit(smd_core::services::telemetry::Event::new(kind).with_props(props))
            .await;
    }
}

pub async fn telemetry_finish() {
    if let Some(tel) = TELEMETRY.get() {
        let _ = tokio::time::timeout(Duration::from_secs(5), tel.end_session("exit")).await;
    }
}

fn merged(base: &serde_json::Map<String, Value>, extra: Value) -> Value {
    let mut out = base.clone();
    if let Value::Object(map) = extra {
        for (k, v) in map {
            out.insert(k, v);
        }
    }
    Value::Object(out)
}

#[derive(clap::Args, Debug)]
pub struct RemoteSignArgs {
    #[arg(value_parser = ["keygen", "sign", "verify"], help = "keygen, sign or verify")]
    pub action: String,
    #[arg(long, help = "keygen: where to write the secret key. sign: the secret key file")]
    pub key: Option<PathBuf>,
    #[arg(help = "sign and verify: the remote JSON file")]
    pub file: Option<PathBuf>,
}

pub fn remote_sign(args: RemoteSignArgs) -> i32 {
    use smd_core::services::remote;
    let fail = |msg: String| {
        println!("{}", msg);
        1
    };
    match args.action.as_str() {
        "keygen" => {
            let Some(path) = args.key else { return fail("--key is required".into()) };
            if path.exists() {
                return fail(format!("{} already exists", path.display()));
            }
            let (secret, public) = remote::keygen();
            if let Err(e) = std::fs::write(&path, format!("{}\n", secret)) {
                return fail(format!("write {}: {}", path.display(), e));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
            println!("secret key: {}", path.display());
            println!("public key: {}", public);
            0
        }
        "sign" => {
            let (Some(key), Some(file)) = (args.key, args.file) else {
                return fail("sign needs --key and the file".into());
            };
            let secret = match std::fs::read_to_string(&key) {
                Ok(s) => s,
                Err(e) => return fail(format!("read {}: {}", key.display(), e)),
            };
            let body = match std::fs::read(&file) {
                Ok(b) => b,
                Err(e) => return fail(format!("read {}: {}", file.display(), e)),
            };
            if let Err(e) = serde_json::from_slice::<remote::RemoteFile>(&body) {
                return fail(format!("{}: {}", file.display(), e));
            }
            let (sig, public) = match remote::sign(&secret, &body) {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let sig_path = PathBuf::from(format!("{}.sig", file.display()));
            if let Err(e) = std::fs::write(&sig_path, format!("{}\n", sig)) {
                return fail(format!("write {}: {}", sig_path.display(), e));
            }
            println!("signed: {}", sig_path.display());
            if public != remote::PUBLIC_KEY {
                println!("note: this key is not the one built into the app ({})", public);
            }
            0
        }
        _ => {
            let Some(file) = args.file else { return fail("verify needs the file".into()) };
            let body = match std::fs::read(&file) {
                Ok(b) => b,
                Err(e) => return fail(format!("read {}: {}", file.display(), e)),
            };
            let sig_path = PathBuf::from(format!("{}.sig", file.display()));
            let sig = match std::fs::read_to_string(&sig_path) {
                Ok(s) => s,
                Err(e) => return fail(format!("read {}: {}", sig_path.display(), e)),
            };
            match remote::verify(&body, &sig) {
                Ok(f) => {
                    println!("ok: version {}, {} notices", f.version, f.notices.len());
                    0
                }
                Err(e) if e == "invalid signature" => fail("signature does not match".into()),
                Err(e) => fail(e),
            }
        }
    }
}

#[derive(clap::Args, Debug)]
pub struct TelemetryArgs {
    #[arg(value_parser = ["on", "off", "status"], default_value = "status")]
    pub action: String,
}

pub async fn telemetry(dir: PathBuf, args: TelemetryArgs) -> i32 {
    let _ = tokio::fs::create_dir_all(&dir).await;
    match args.action.as_str() {
        "on" | "off" => {
            let accept = args.action == "on";
            if let Err(e) = smd_core::ops::consent::set_telemetry_consent(&dir, accept).await {
                errln!("{}", tf("tui.cli.error", &[("message", &e)]));
                return 1;
            }
            outln!("{}", t(if accept { "tui.cli.telemetryOn" } else { "tui.cli.telemetryOff" }));
            0
        }
        _ => {
            let settings = settings_service::load_settings(&dir).await;
            let saved = settings.telemetry_consent == settings_service::TelemetryConsent::Accepted;
            let env = smd_core::services::telemetry::env_consent();
            let on = env.unwrap_or(saved);
            outln!("{}", t(if on { "tui.cli.telemetryStatusOn" } else { "tui.cli.telemetryStatusOff" }));
            if let Some(v) = env {
                outln!("{}", tf("tui.cli.telemetryEnv", &[("value", &if v { "on" } else { "off" })]));
            }
            if on {
                let behavior = settings.telemetry_behavior == settings_service::TelemetryConsent::Accepted;
                outln!("{}", t(if behavior { "tui.cli.behaviorOn" } else { "tui.cli.behaviorOff" }));
            }
            if on && !settings.installation_id.is_empty() {
                outln!(
                    "{}",
                    tf(
                        "tui.cli.telemetryId",
                        &[("id", &smd_core::services::telemetry::diagnostic_id(&settings.installation_id))]
                    )
                );
            }
            0
        }
    }
}

struct ChannelSink(UnboundedSender<Value>);

impl EventSink for ChannelSink {
    fn emit(&self, channel: &str, payload: Value) {
        if channel == DOWNLOAD_PROGRESS {
            let _ = self.0.send(payload);
        }
    }
}

fn is_numeric(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

type PlannedDepot = (String, Option<String>, Option<String>, Option<u64>);

fn fill_missing_keys(depots: &mut [PlannedDepot], keys: &HashMap<String, String>) -> usize {
    let mut found = 0;
    for (id, _, key, _) in depots {
        if key.as_deref().is_none_or(|value| value.trim().is_empty()) {
            *key = keys.get(id).filter(|k| !k.trim().is_empty()).cloned();
            found += usize::from(key.is_some());
        }
    }
    found
}

struct Plan {
    app_id: String,
    depots: Vec<PlannedDepot>,
    key_vdf: Option<HashMap<String, String>>,
    source_type: Option<String>,
    repo: Option<String>,
    game_name: Option<String>,
    header_image: Option<String>,
    all_app_ids: Vec<String>,
}

fn empty_search_message(app_id: &str, probe: Option<&str>) -> String {
    let issue = smd_core::services::multi_repo_search::SearchIssue::from_probe(probe);
    format!("{}\n{}", tf(issue.title, &[("appId", &app_id)]), t(issue.detail))
}

async fn plan_from_source(
    core: &AppState,
    dir: &std::path::Path,
    args: &DownloadArgs,
) -> Result<Plan, String> {
    if is_numeric(&args.source) {
        let res = smd_core::ops::search::search_repos(core, dir, &args.source).await?;
        if res.repos.is_empty() {
            return Err(empty_search_message(&args.source, res.source_probe.as_deref()));
        }
        let repo = res.repos.get(args.result).cloned().ok_or_else(|| {
            tf(
                "tui.cli.appNotFoundResult",
                &[("app", &args.source), ("n", &args.result)],
            )
        })?;
        let m = smd_core::ops::search::get_repo_manifests(
            core,
            dir,
            &args.source,
            &repo.repo,
            repo.sha.as_deref(),
        )
        .await?;
        let info = smd_core::services::steam_store_api::get_game_info(
            &core.http_client,
            &core.steam_cache,
            &args.source,
        )
        .await
        .ok()
        .flatten();
        Ok(Plan {
            app_id: args.source.clone(),
            depots: m
                .manifests
                .into_iter()
                .map(|x| (x.depot_id, Some(x.manifest_id), x.depot_key, x.size_bytes))
                .collect(),
            key_vdf: Some(m.depot_keys),
            source_type: Some(repo.source_type),
            repo: Some(repo.repo),
            game_name: info.as_ref().and_then(|i| i.name.clone()),
            header_image: info.and_then(|i| i.header_image),
            all_app_ids: Vec::new(),
        })
    } else {
        let path = crate::ui::file_browser::expand_tilde(&args.source);
        let parsed = smd_core::ops::files::parse_source_file_for(&path.to_string_lossy(), args.app).await?;
        let app_id = parsed
            .main_app_id
            .map(|i| i.to_string())
            .ok_or_else(|| t("tui.cli.noMainAppId"))?;
        let all_app_ids = parsed.all_app_ids.iter().map(|i| i.to_string()).collect();
        Ok(Plan {
            app_id,
            depots: parsed
                .depots
                .into_iter()
                .map(|d| {
                    (
                        d.depot_id.to_string(),
                        d.manifest_id,
                        d.depot_key,
                        d.size_bytes,
                    )
                })
                .collect(),
            key_vdf: None,
            source_type: None,
            repo: None,
            game_name: None,
            header_image: None,
            all_app_ids,
        })
    }
}

impl DownloadArgs {
    fn uses_account(&self) -> bool {
        self.account
            || self
                .branch
                .as_deref()
                .is_some_and(|b| !smd_core::services::steam_branches::is_public(b))
    }
}

async fn plan_from_account(
    core: &AppState,
    dir: &std::path::Path,
    args: &DownloadArgs,
) -> Result<(Plan, std::sync::Arc<smd_core::services::steam_session::SteamSession>), String> {
    use smd_core::services::steam_session::SteamSession;
    let app_id: u32 = args.source.parse().map_err(|_| t("tui.cli.accountNeedsAppId"))?;
    let account = core.account.get(dir).await.ok_or_else(|| t("tui.cli.accountNeeded"))?;
    let depots = smd_core::ops::account::app_depots(
        core,
        dir,
        app_id,
        args.branch.as_deref(),
        args.branch_password.as_deref(),
    )
    .await?;
    Ok((
        Plan {
            app_id: args.source.clone(),
            depots: depots
                .into_iter()
                .map(|d| (d.depot_id, Some(d.manifest_id), None, None))
                .collect(),
            key_vdf: None,
            source_type: Some("account".into()),
            repo: None,
            game_name: None,
            header_image: None,
            all_app_ids: Vec::new(),
        },
        std::sync::Arc::new(SteamSession::for_account(account, args.branch.clone())),
    ))
}

fn fmt_bytes(b: u64) -> String {
    crate::ui::widgets::fmt_bytes(b)
}

static STOP: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
static STOP_NOTIFY: Notify = Notify::const_new();

pub fn listen_for_shutdown() {
    tokio::spawn(async {
        if let Some(reason) = shutdown_signal().await {
            let _ = STOP.set(reason);
            STOP_NOTIFY.notify_waiters();
        }
    });
}

async fn shutdown_signal() -> Option<&'static str> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            return tokio::select! {
                Ok(()) = tokio::signal::ctrl_c() => Some("interrupt"),
                Some(()) = term.recv() => Some("terminate"),
                else => None,
            };
        }
    }
    tokio::signal::ctrl_c().await.ok().map(|_| "interrupt")
}

fn auto_choice_line(choice: &smd_core::services::depot_select::Selection, total: usize) -> String {
    let lang_key = format!("steamLanguages.{}", choice.language);
    let lang = match t(&lang_key) {
        name if name == lang_key => choice.language.clone(),
        name => name,
    };
    let platform = match choice.platform.as_str() {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        other => other,
    };
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    for s in &choice.skipped {
        match counts.iter_mut().find(|(k, _)| *k == s.reason.key()) {
            Some((_, n)) => *n += 1,
            None => counts.push((s.reason.key(), 1)),
        }
    }
    let mut line = format!(
        "{} — {} · {}",
        tf(
            "select.autoSelectTitle",
            &[("count", &choice.selected.len()), ("total", &total)]
        ),
        platform,
        lang
    );
    if !counts.is_empty() {
        let list = counts
            .iter()
            .map(|(k, n)| format!("{}× {}", n, t(&format!("select.skipReason.{}", k))))
            .collect::<Vec<_>>()
            .join(", ");
        line.push_str(&format!(" — {}", tf("select.autoSelectSkipped", &[("list", &list)])));
    }
    line
}

pub async fn stopped() {
    let notified = STOP_NOTIFY.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if STOP.get().is_some() {
        return;
    }
    notified.await;
}

async fn print_notices(core: &AppState, dir: &std::path::Path) {
    let view = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        smd_core::ops::system::remote_refresh(core, dir, crate::app::VERSION, "cli"),
    )
    .await;
    let Ok(view) = view else { return };
    let lang = crate::i18n::language();
    for n in view.notices {
        let Some(text) = n.text.get(lang).or_else(|| n.text.get("en")).or_else(|| n.text.values().next()) else {
            continue;
        };
        errln!("! {}{}", text, if n.url.is_empty() { String::new() } else { format!(" ({})", n.url) });
    }
}

pub async fn search(dir: PathBuf, args: SearchArgs) -> i32 {
    let _ = tokio::fs::create_dir_all(&dir).await;
    settings_service::seed_defaults_if_needed(&dir).await;
    let core = AppState::new();
    if !args.json {
        print_notices(&core, &dir).await;
    }
    if !is_numeric(&args.query) {
        return match smd_core::ops::search::search_steam_games(&core.http_client, &args.query).await
        {
            Ok(hits) => {
                cli_emit("search_performed", serde_json::json!({ "found": !hits.is_empty(), "by": "name", "repo_count": 0 })).await;
                if args.json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&hits).unwrap_or_default()
                    );
                } else if hits.is_empty() {
                    outln!("{}", t("tui.cli.noGames"));
                } else {
                    for h in hits {
                        outln!("{:>10}  {}", h.app_id, h.name);
                    }
                }
                0
            }
            Err(e) => {
                errln!("{}", tf("tui.cli.error", &[("message", &e)]));
                1
            }
        };
    }
    let res = match smd_core::ops::search::search_repos(&core, &dir, &args.query).await {
        Ok(r) => {
            let mut probe = r.source_probe.as_deref().unwrap_or_default().split(':');
            cli_emit("search_performed", serde_json::json!({
                "found": !r.repos.is_empty(), "by": "app_id", "repo_count": r.repos.len(),
                "source_probe": probe.next().filter(|s| !s.is_empty()), "probe_class": probe.next(),
            })).await;
            r
        }
        Err(e) => {
            cli_emit("search_performed", serde_json::json!({ "found": false, "by": "app_id", "repo_count": 0, "probe_class": "error" })).await;
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            return 1;
        }
    };
    if args.json && args.manifests.is_none() {
        println!("{}", serde_json::to_string_pretty(&res).unwrap_or_default());
        return 0;
    }
    if !args.json {
        if let Ok(id) = args.query.parse::<u32>() {
            for p in smd_core::ops::search::find_playtests(&core, id).await {
                outln!("{}", tf("search.playtestFound", &[("name", &p.name), ("appId", &p.app_id)]));
            }
        }
        if res.repos.is_empty() {
            outln!("{}", empty_search_message(&args.query, res.source_probe.as_deref()));
            return 1;
        }
        for (i, r) in res.repos.iter().enumerate() {
            outln!(
                "#{}  {}  [{}]  {}",
                i,
                r.repo,
                r.source_type,
                r.date.clone().unwrap_or_default()
            );
        }
    }
    if let Some(idx) = args.manifests {
        let Some(repo) = res.repos.get(idx) else {
            errln!(
                "{}",
                tf(
                    "tui.cli.error",
                    &[("message", &tf("tui.cli.noResult", &[("n", &idx)]))]
                )
            );
            return 1;
        };
        match smd_core::ops::search::get_repo_manifests(
            &core,
            &dir,
            &args.query,
            &repo.repo,
            repo.sha.as_deref(),
        )
        .await
        {
            Ok(m) => {
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&m).unwrap_or_default());
                } else {
                    for d in m.manifests {
                        outln!(
                            "  {:>10}  {} {}{}{}",
                            d.depot_id,
                            t("tui.cli.manifest"),
                            d.manifest_id,
                            d.size_bytes
                                .map(|s| format!("  {}", fmt_bytes(s)))
                                .unwrap_or_default(),
                            if d.depot_key.is_some() || m.depot_keys.contains_key(&d.depot_id) {
                                String::new()
                            } else {
                                format!("  {}", t("tui.cli.noKey"))
                            }
                        );
                    }
                }
            }
            Err(e) => {
                errln!("{}", tf("tui.cli.error", &[("message", &e)]));
                return 1;
            }
        }
    }
    0
}

pub async fn history(dir: PathBuf, args: HistoryArgs) -> i32 {
    let h = smd_core::services::history::load_history(&dir).await;
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&h.entries).unwrap_or_default()
        );
        return 0;
    }
    if h.entries.is_empty() {
        outln!("{}", t("tui.cli.noDownloads"));
    }
    for e in h.entries {
        outln!(
            "{:<20} {:>10}  {:<20} {}/{}  {}",
            e.completed_at
                .as_deref()
                .unwrap_or(&e.started_at)
                .chars()
                .take(19)
                .collect::<String>()
                .replace('T', " "),
            e.app_id,
            status_label(&e),
            e.depots_downloaded,
            e.depot_count,
            e.game_name.unwrap_or_default()
        );
        outln!("{:>32} {}", "", e.download_dir);
    }
    0
}

fn status_label(e: &HistoryEntry) -> String {
    match e.status.as_str() {
        "complete" => t("history.statusComplete"),
        "partial" => t("history.statusPartial"),
        "cancelled_resumable" if e.resume_payload.is_some() => t("history.statusResumable"),
        "cancelled" | "cancelled_resumable" => t("history.statusCancelled"),
        _ => t("history.statusFailed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supplied_keys_take_precedence_over_source_fallbacks() {
        let mut chosen = vec![
            ("11".into(), None, Some("import".into()), None),
            ("12".into(), None, None, None),
            ("13".into(), None, Some(" ".into()), None),
        ];
        let file = [("11".into(), "file".into()), ("12".into(), "file".into())].into();
        let fallback = [("12".into(), "source".into()), ("13".into(), "source".into())].into();
        assert_eq!(fill_missing_keys(&mut chosen, &file), 1);
        assert_eq!(fill_missing_keys(&mut chosen, &fallback), 1);
        assert_eq!(chosen[0].2.as_deref(), Some("import"));
        assert_eq!(chosen[1].2.as_deref(), Some("file"));
        assert_eq!(chosen[2].2.as_deref(), Some("source"));
    }
}
