use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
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

static STOP: AtomicBool = AtomicBool::new(false);
static STOP_NOTIFY: Notify = Notify::const_new();

pub fn listen_for_shutdown() {
    tokio::spawn(async {
        shutdown_signal().await;
        STOP.store(true, Ordering::SeqCst);
        STOP_NOTIFY.notify_waiters();
    });
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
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
    if STOP.load(Ordering::SeqCst) {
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

pub async fn download(dir: PathBuf, args: DownloadArgs) -> i32 {
    let _ = tokio::fs::create_dir_all(&dir).await;
    let settings = settings_service::seed_defaults_if_needed(&dir).await;
    let core = AppState::new();
    if !args.json {
        print_notices(&core, &dir).await;
    }
    let from_account = args.uses_account() && is_numeric(&args.source);
    let planned = tokio::select! {
        r = async {
            if from_account {
                plan_from_account(&core, &dir, &args).await.map(|(p, s)| (p, Some(s)))
            } else {
                plan_from_source(&core, &dir, &args).await.map(|p| (p, None))
            }
        } => r,
        _ = stopped() => return 130,
    };
    let (mut plan, account_session) = match planned {
        Ok(p) => p,
        Err(e) => {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            return 1;
        }
    };
    let meta_session = account_session.unwrap_or_else(|| core.steam_session.clone());
    if !args.json {
        let info = smd_core::services::steam_store_api::get_game_info(&core.http_client, &core.steam_cache, &plan.app_id)
            .await
            .ok()
            .flatten();
        if info.is_some_and(|i| i.denuvo) {
            cli_emit("denuvo_notice", serde_json::json!({ "where": "cli" })).await;
            errln!("! {}: {}", t("select.denuvoTitle"), t("select.denuvoText"));
        }
    }
    if plan.game_name.is_none() {
        let info = tokio::select! {
            r = smd_core::services::steam_store_api::get_game_info(
                &core.http_client,
                &core.steam_cache,
                &plan.app_id,
            ) => r,
            _ = stopped() => return 130,
        };
        if let Ok(Some(info)) = info {
            plan.game_name = info.name;
            plan.header_image = info.header_image;
        }
    }
    let wanted: Vec<String> = args
        .depots
        .iter()
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
        .collect();
    let mut pins: HashMap<String, String> = args
        .manifests
        .iter()
        .filter_map(|m| {
            m.split_once('=')
                .map(|(d, id)| (d.trim().to_string(), id.trim().to_string()))
        })
        .collect();
    let mut wanted = wanted;
    if args.repair {
        let dir = args.update.clone().unwrap_or_default();
        let installed = smd_core::services::install_state::installed(&dir);
        if wanted.is_empty() {
            wanted = installed.iter().map(|d| d.depot_id.clone()).collect();
        }
        for d in installed {
            pins.entry(d.depot_id).or_insert(d.manifest_id);
        }
    }
    if !args.repair && (args.latest || settings.latest_manifests || args.update.is_some()) {
        let latest = tokio::select! {
            r = smd_core::ops::search::fetch_latest_manifest_ids(&core, &dir, &plan.app_id) => r,
            _ = stopped() => return 130,
        };
        let origin = if args.latest { "cli" } else if args.update.is_some() { "update" } else { "setting" };
        match latest {
            Ok(l) => {
                let current: Vec<(String, String)> = plan
                    .depots
                    .iter()
                    .map(|(id, manifest, ..)| (id.clone(), manifest.clone().unwrap_or_default()))
                    .collect();
                let newer = smd_core::ops::search::newer_manifests(&current, &l.manifests);
                let mut changed = 0;
                for (depot, gid) in newer {
                    if !pins.contains_key(&depot) {
                        pins.insert(depot, gid);
                        changed += 1;
                    }
                }
                let matched = current.iter().filter(|(id, _)| l.manifests.contains_key(id)).count();
                cli_emit("manifest_tool", smd_core::services::diag::manifest_refresh(origin, &l.source, matched, current.len(), changed)).await;
                if !args.json {
                    let none = if matched == 0 { "select.latestNoMatch" } else { "select.latestNone" };
                    errln!("{}", if changed > 0 { tf("select.latestApplied", &[("count", &changed)]) } else { t(none) });
                }
            }
            Err(e) => {
                let key = crate::i18n::error_key(&e).unwrap_or_else(|| "unmatched".into());
                cli_emit("manifest_tool", serde_json::json!({"action":"fetch_latest_all","origin":origin,"ok":false,"key":key})).await;
                if args.latest {
                    errln!("{}", tf("depots.fetchLatestError", &[("message", &crate::i18n::localize_error(&e))]));
                }
            }
        }
    }
    let like_steam = args.like_steam || (settings.auto_select_depots && !args.all_depots);
    let selection = if !args.depots.is_empty() {
        "manual"
    } else if like_steam && args.update.is_none() {
        "like_steam"
    } else {
        "default"
    };
    let mut redist_ids: Vec<String> = Vec::new();
    if wanted.is_empty() && args.update.is_none() && like_steam {
        let meta = match plan.app_id.parse::<u32>() {
            Ok(n) => tokio::select! {
                r = smd_core::services::steam_pics::fetch_depots_with_names(meta_session.clone(), n) => r,
                _ = stopped() => return 130,
            },
            Err(_) => Err("invalid app id".to_string()),
        };
        match meta {
            Ok(meta) if !meta.is_empty() => {
                redist_ids = meta
                    .iter()
                    .filter(|m| m.role == smd_core::services::steam_pics::DepotRole::Redistributable)
                    .map(|m| m.depot_id.clone())
                    .collect();
                let mut prefs_settings = settings.clone();
                if let Some(p) = &args.platform {
                    prefs_settings.target_platform = p.clone();
                }
                if let Some(l) = &args.language {
                    prefs_settings.game_language = l.clone();
                }
                if args.dlc {
                    prefs_settings.include_dlc = true;
                }
                let prefs = smd_core::services::depot_select::prefs_from_settings(
                    &prefs_settings,
                    crate::i18n::language(),
                );
                let candidates: Vec<String> = plan.depots.iter().map(|(id, ..)| id.clone()).collect();
                let choice = smd_core::services::depot_select::recommend_keyed(
                    &meta,
                    &candidates,
                    |id| {
                        args.uses_account()
                            || plan.depots.iter().any(|(d, _, key, _)| d == id && key.as_deref().is_some_and(|k| !k.trim().is_empty()))
                            || plan.key_vdf.as_ref().and_then(|keys| keys.get(id)).is_some_and(|k| !k.trim().is_empty())
                    },
                    &prefs,
                );
                if choice.known {
                    if !args.json {
                        outln!("{}", auto_choice_line(&choice, candidates.len()));
                    }
                    wanted = choice.selected.clone();
                }
            }
            Ok(_) => {}
            Err(e) => {
                if !args.json {
                    errln!("{}", tf("tui.cli.autoSelectFailed", &[("message", &e)]));
                }
            }
        }
    }
    let mut chosen: Vec<_> = plan
        .depots
        .iter()
        .filter(|(id, ..)| wanted.is_empty() || wanted.contains(id))
        .cloned()
        .collect();
    for file in &args.keys {
        let path = crate::ui::file_browser::expand_tilde(&file.to_string_lossy());
        match smd_core::ops::files::read_key_file(&path.to_string_lossy()).await {
            Ok(keys) => {
                let found = fill_missing_keys(&mut chosen, &keys);
                cli_emit("key_file_used", serde_json::json!({ "found": found, "where": "cli" })).await;
                if !args.json {
                    errln!("{}", tf("tui.cli.keyFileUsed", &[("found", &found)]));
                }
            }
            Err(e) => {
                errln!("{}", tf("tui.cli.error", &[("message", &crate::i18n::localize_error(&e))]));
                return 1;
            }
        }
    }
    if let Some(keys) = &plan.key_vdf {
        fill_missing_keys(&mut chosen, keys);
    }
    let mut keyless: Vec<String> = chosen
        .iter()
        .filter(|(_, _, key, _)| key.as_deref().is_none_or(|k| k.trim().is_empty()))
        .filter(|(id, ..)| !redist_ids.contains(id))
        .map(|(id, ..)| id.clone())
        .collect();
    if args.steam_keys && !keyless.is_empty() {
        let local = smd_core::services::steam_local_keys::read(&keyless).await;
        fill_missing_keys(&mut chosen, &local.keys);
        cli_emit("steam_keys_used", serde_json::json!({ "found": local.keys.len(), "missing": keyless.len() - local.keys.len() })).await;
        if !args.json {
            let msg = if local.steam_found {
                tf("select.steamKeysFound", &[("found", &local.keys.len()), ("count", &keyless.len())])
            } else {
                t("select.steamKeysNoSteam")
            };
            errln!("{}", msg);
        }
        keyless.retain(|id| !local.keys.contains_key(id));
    }
    if !keyless.is_empty() && !args.uses_account() && !args.json && !args.list {
        let ids = keyless.iter().map(String::as_str).collect::<Vec<_>>();
        let preview = smd_core::ops::download::depot_list_preview(&ids);
        errln!("{}", tf("tui.cli.missingKeys", &[("ids", &preview)]));
    }

    let title = match &plan.game_name {
        Some(name) => format!("{} (App {})", name, plan.app_id),
        None => format!("App {}", plan.app_id),
    };
    if args.json {
        let depots: Vec<Value> = chosen
            .iter()
            .map(|(id, manifest, key, size)| {
                serde_json::json!({
                    "depotId": id,
                    "manifestId": pins.get(id).or(manifest.as_ref()),
                    "sizeBytes": size,
                    "hasKey": key.as_deref().is_some_and(|k| !k.trim().is_empty()),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "type": "plan",
                "appId": plan.app_id,
                "gameName": plan.game_name,
                "totalDepots": plan.depots.len(),
                "depots": depots,
            })
        );
    } else {
        outln!(
            "{}",
            tf(
                "tui.cli.plan",
                &[
                    ("title", &title),
                    ("count", &chosen.len()),
                    ("total", &plan.depots.len()),
                ],
            )
        );
    }
    for (id, manifest, key, size) in chosen.iter().filter(|_| !args.json) {
        outln!(
            "  {:>10}  {} {}{}{}",
            id,
            t("tui.cli.manifest"),
            pins.get(id)
                .or(manifest.as_ref())
                .map(String::as_str)
                .unwrap_or("N/A"),
            size.map(|s| format!("  {}", fmt_bytes(s)))
                .unwrap_or_default(),
            if key.as_deref().is_none_or(|k| k.trim().is_empty()) && !args.uses_account() && !redist_ids.contains(id) {
                format!("  {}", t("tui.cli.noKeyInFile"))
            } else {
                String::new()
            }
        );
    }
    if args.list {
        return 0;
    }
    if chosen.is_empty() {
        errln!(
            "{}",
            tf("tui.cli.error", &[("message", &t("tui.cli.noDepots"))])
        );
        return 1;
    }

    let mut config = DownloadConfig {
        telemetry_job: None,
        app_id: plan.app_id.clone(),
        game_name: plan.game_name.clone(),
        depots: chosen
            .iter()
            .map(|(id, manifest, key, _)| DepotConfig {
                depot_id: id.clone(),
                manifest_id: manifest.clone().unwrap_or_else(|| "N/A".into()),
                custom_manifest_id: pins.get(id).cloned(),
                depot_key: key.clone(),
                uploaded_manifest_path: None,
                display_name: None,
            })
            .collect(),
        mode: Some(
            if plan.repo.is_some() {
                "search"
            } else {
                "upload"
            }
            .into(),
        ),
        key_vdf_keys: plan.key_vdf.clone(),
        download_location: Some(
            args.out
                .clone()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or(settings.download_location.clone()),
        ),
        manifest_hub_api_key: args.mh_key.clone().filter(|k| !k.is_empty()),
        header_image: plan.header_image.clone(),
        source_type: plan.source_type.clone(),
        update_dir: args
            .update
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
        speed_limit: args.speed_limit.clone(),
        resume_mode: None,
        repair: args.repair,
        like_steam: Some(like_steam),
        folder_style: args
            .folder_style
            .as_deref()
            .map(|s| if s == "default" { String::new() } else { s.to_string() }),
        download_server: args.server.clone(),
        all_app_ids: Some(plan.all_app_ids.clone()),
        include_dlc: args.dlc.then_some(true),
        branch: args.branch.clone(),
        branch_password: args.branch_password.clone(),
        use_account: args.uses_account(),
    };
    if let Err(error) = config.validate_manifests(config.uses_account()) {
        let key = crate::i18n::error_key(&error).unwrap_or_else(|| "unmatched".into());
        cli_emit("error_shown", serde_json::json!({"area":"select","key":key})).await;
        errln!("{}", tf("tui.cli.error", &[("message", &crate::i18n::localize_error(&error))]));
        return 1;
    }
    if let Some(server) = config.download_server.as_deref() {
        if let Err(e) = smd_core::services::cdn_servers::parse_override(server) {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            return 1;
        }
    }
    if let Some(limit) = config.speed_limit.as_deref() {
        if let Err(e) = smd_core::services::speed_limit::parse_speed_limit(limit) {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            return 1;
        }
    }
    if !args.ignore_space && config.update_dir.is_none() {
        let needed: u64 = chosen.iter().filter_map(|(_, _, _, size)| *size).sum();
        let base = smd_core::ops::download::base_download_dir(config.download_location.as_deref());
        let check = smd_core::services::disk_space::check(&base, needed);
        if let Some(free) = check.free.filter(|_| needed > 0 && !check.enough) {
            errln!(
                "{}",
                tf(
                    "tui.cli.error",
                    &[(
                        "message",
                        &tf(
                            "tui.cli.noSpace",
                            &[
                                ("needed", &fmt_bytes(needed)),
                                ("free", &fmt_bytes(free)),
                                ("path", &check.path),
                            ],
                        )
                    )]
                )
            );
            return 1;
        }
    }
    let depot_ids: Vec<String> = config.depots.iter().map(|d| d.depot_id.clone()).collect();
    let job_tag: String = uuid::Uuid::new_v4().simple().to_string().chars().take(16).collect();
    config.telemetry_job = Some(job_tag.clone());
    let mut ctx = serde_json::Map::new();
    for (k, v) in [
        ("job", serde_json::json!(job_tag)),
        ("keyless", serde_json::json!(config.keyless_bucket())),
        ("account", serde_json::json!(config.uses_account())),
        ("engine", serde_json::json!(if settings.use_native_downloader { "native" } else { "ddm" })),
        ("source_count", serde_json::json!(settings.depot_sources.len())),
        ("had_mh_key", serde_json::json!(config.manifest_hub_api_key.is_some())),
        ("mode", serde_json::json!(if config.repair { "repair" } else if config.update_dir.is_some() { "update" } else { "new" })),
        ("selection", serde_json::json!(selection)),
        ("source", serde_json::json!(plan.source_type.clone().unwrap_or_else(|| if is_numeric(&args.source) { "search".into() } else { "upload".into() }))),
        ("queue", serde_json::json!(false)),
        ("dlc", serde_json::json!(config.include_dlc)),
        ("custom_manifest", serde_json::json!(!args.manifests.is_empty())),
    ] {
        ctx.insert(k.to_string(), v);
    }
    cli_emit("download_started", merged(&ctx, serde_json::json!({ "depot_count": depot_ids.len(), "json": args.json, "shutdown": args.shutdown }))).await;

    let (tx, mut rx) = unbounded_channel();
    let sink: smd_core::services::events::Sink = Arc::new(ChannelSink(tx));
    let core = Arc::new(core);
    let started_at = chrono::Utc::now().to_rfc3339();
    let started =
        match smd_core::ops::download::start_download(sink.clone(), &core, &dir, config).await {
            Ok(v) => v,
            Err(e) => {
                let mut props = smd_core::services::diag::start_failure(&e);
                props["err_key"] = serde_json::json!(crate::i18n::error_key(&e).unwrap_or_else(|| "unmatched".into()));
                cli_emit("download_completed", merged(&ctx, props)).await;
                errln!("{}", tf("tui.cli.error", &[("message", &e)]));
                return 1;
            }
        };
    let job = started["jobId"].as_str().unwrap_or_default().to_string();
    let work_dir = started["downloadDir"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if args.json {
        println!(
            "{}",
            serde_json::json!({ "type": "started", "jobId": job, "downloadDir": work_dir })
        );
    } else {
        outln!("→ {}", work_dir);
    }

    let tty = std::io::stdout().is_terminal() && !args.json;
    let mut printer = Printer::new(tty);
    let mut stop = Box::pin(stopped());
    let mut interrupted = false;
    let code = loop {
        tokio::select! {
            ev = rx.recv() => {
                let Some(ev) = ev else { break 1 };
                if args.json {
                    println!("{}", ev);
                    let _ = std::io::stdout().flush();
                } else {
                    printer.event(&ev);
                }
                match ev["type"].as_str() {
                    Some("complete") => {
                        let outcome = ev["diag"]["outcome"].as_str().unwrap_or("complete");
                        let mut props = merged(&ctx, ev["diag"].clone());
                        props["success"] = serde_json::json!(outcome == "complete");
                        cli_emit("download_completed", props).await;
                        let results = ev["results"].as_array().cloned().unwrap_or_default();
                        record_history(&dir, &plan, &work_dir, &started_at, &results, &depot_ids).await;
                        break match outcome {
                            "complete" => 0,
                            "partial" => 2,
                            _ => 1,
                        };
                    }
                    Some("error") if ev.get("depotId").is_none() => {
                        let mut props = merged(&ctx, ev["diag"].clone());
                        props["success"] = serde_json::json!(false);
                        props["err_key"] = serde_json::json!(ev["key"].as_str().map(String::from)
                            .or_else(|| crate::i18n::error_key(ev["message"].as_str().unwrap_or("")))
                            .unwrap_or_else(|| "unmatched".into()));
                        cli_emit("download_completed", props).await;
                        break 1;
                    }
                    Some("cancelled") => {
                        if interrupted {
                            cli_emit("download_abandoned", merged(&ctx, serde_json::json!({ "outcome": "abandoned", "via": "signal" }))).await;
                        } else {
                            cli_emit("download_completed", merged(&ctx, serde_json::json!({ "success": false, "outcome": "cancelled" }))).await;
                        }
                        break if interrupted { 130 } else { 1 };
                    }
                    _ => {}
                }
            }
            _ = &mut stop, if !interrupted => {
                interrupted = true;
                printer.clear();
                errln!("\n{}", t("tui.cli.interrupted"));
                let _ = smd_core::ops::download::cancel_download(&sink, &core, &dir, job.clone()).await;
            }
        }
    };
    printer.clear();
    if interrupted {
        tokio::time::sleep(Duration::from_millis(300)).await;
        return code;
    }
    if args.shutdown {
        shutdown_after_download().await;
    }
    code
}

async fn shutdown_after_download() {
    errln!("{}", t("tui.cli.shutdownIn"));
    cli_emit("shutdown_after", serde_json::json!({ "action": "countdown" })).await;
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_secs(60)) => {}
        _ = stopped() => {
            cli_emit("shutdown_after", serde_json::json!({ "action": "aborted" })).await;
            errln!("{}", t("tui.cli.shutdownAborted"));
            return;
        }
    }
    cli_emit("shutdown_after", serde_json::json!({ "action": "powered_off", "followup": false })).await;
    telemetry_finish().await;
    let result = tokio::task::spawn_blocking(smd_core::ops::system::power_off)
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
    if let Err(e) = result {
        errln!(
            "{}",
            tf(
                "tui.cli.error",
                &[("message", &tf("tui.cli.shutdownFailed", &[("message", &e)]))]
            )
        );
    }
}

async fn record_history(
    dir: &std::path::Path,
    plan: &Plan,
    work_dir: &str,
    started_at: &str,
    results: &[Value],
    ids: &[String],
) {
    let total = if results.is_empty() {
        ids.len()
    } else {
        results.len()
    };
    let ok = if results.is_empty() {
        total
    } else {
        results
            .iter()
            .filter(|r| r["success"].as_bool() == Some(true))
            .count()
    };
    if ok == 0 {
        return;
    }
    let entry = HistoryEntry {
        id: uuid::Uuid::new_v4().to_string(),
        app_id: plan.app_id.clone(),
        game_name: plan.game_name.clone(),
        header_image: plan.header_image.clone(),
        depot_count: total,
        depots_downloaded: ok,
        status: if ok == total { "complete" } else { "partial" }.into(),
        download_dir: work_dir.to_string(),
        started_at: started_at.to_string(),
        completed_at: Some(chrono::Utc::now().to_rfc3339()),
        source_repo: plan.repo.clone(),
        depot_ids: if results.is_empty() {
            ids.to_vec()
        } else {
            results
                .iter()
                .filter_map(|r| r["depotId"].as_str().map(String::from))
                .collect()
        },
        resume_payload: None,
        size_bytes: None,
    };
    let _ = smd_core::services::history::add_entry(dir, entry).await;
}

struct Printer {
    tty: bool,
    live: bool,
    last_line: Instant,
    samples: std::collections::VecDeque<(Instant, u64)>,
}

impl Printer {
    fn new(tty: bool) -> Self {
        Printer {
            tty,
            live: false,
            last_line: Instant::now() - Duration::from_secs(60),
            samples: Default::default(),
        }
    }

    fn clear(&mut self) {
        if self.live {
            print!("\r\x1b[2K");
            self.live = false;
        }
    }

    fn line(&mut self, s: &str) {
        self.clear();
        outln!("{}", s);
    }

    fn event(&mut self, ev: &Value) {
        let depot = ev["depotId"].as_str().unwrap_or("");
        match ev["type"].as_str().unwrap_or("") {
            "status" => match ev["step"].as_str().unwrap_or("") {
                "disk_space" => self.line(&format!(
                    "  {}",
                    tf(
                        "tui.cli.diskSpace",
                        &[
                            ("gb", &ev["freeGB"]),
                            ("drive", &ev["drive"].as_str().unwrap_or("")),
                        ],
                    )
                )),
                "running_downloader" => {
                    self.samples.clear();
                    if let (Some(c), Some(t)) = (ev["current"].as_u64(), ev["total"].as_u64()) {
                        self.line(&tf(
                            "tui.cli.depotHeader",
                            &[("current", &c), ("total", &t), ("depot", &depot)],
                        ));
                    }
                }
                "keys_generated" => self.line(&format!(
                    "  {}",
                    tf("tui.progress.keysGenerated", &[("count", &ev["depotCount"])])
                )),
                "branch_found" => {
                    let text = if ev.get("key").is_some() {
                        crate::i18n::event_text(ev)
                    } else {
                        ev["lastUpdated"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| t("tui.cli.sourceFound"))
                    };
                    self.line(&format!("  {}", text));
                }
                "manifest_hub_rate_limited" | "retrying_depot" | "depot_up_to_date" | "removed_stale_files" => {
                    self.line(&format!("  {}", crate::i18n::event_text(ev)))
                }
                _ => {}
            },
            "manifest_source" => {
                let source = ev["source"].as_str().unwrap_or("");
                let label_key = format!("events.src.label.{}", source);
                let label = match t(&label_key) {
                    l if l == label_key => source.to_string(),
                    l => l,
                };
                self.line(&format!(
                    "  {}",
                    tf(
                        "events.line",
                        &[
                            ("label", &label),
                            ("depot", &depot),
                            ("text", &crate::i18n::event_text(ev)),
                        ],
                    )
                ));
                if source == "manifesthub_unavailable" {
                    self.line(&format!("  {}", t("tui.cli.mhHint")));
                }
            }
            "output" => {
                if let (Some(done), Some(total)) =
                    (ev["completedBytes"].as_u64(), ev["totalBytes"].as_u64())
                {
                    let net = ev["networkBytes"].as_u64().unwrap_or(done);
                    let now = Instant::now();
                    self.samples.push_back((now, net));
                    while self.samples.len() > 2
                        && self
                            .samples
                            .front()
                            .is_some_and(|s| now.duration_since(s.0) > Duration::from_secs(3))
                    {
                        self.samples.pop_front();
                    }
                    let speed = match (self.samples.front(), self.samples.back()) {
                        (Some(a), Some(b)) if b.0 > a.0 => {
                            let bps = b.1.saturating_sub(a.1) as f64
                                / b.0.duration_since(a.0).as_secs_f64();
                            format!("  {}/s", fmt_bytes(bps as u64))
                        }
                        _ => String::new(),
                    };
                    let pct = ev["percent"].as_f64().unwrap_or(0.0);
                    let text = format!(
                        "  {}  {:5.1}%  {} / {}{}",
                        tf("tui.cli.depotProgress", &[("depot", &depot)]),
                        pct,
                        fmt_bytes(done),
                        fmt_bytes(total),
                        speed
                    );
                    if self.tty {
                        print!("\r\x1b[2K{}", crate::ui::glyphs::text(&text));
                        let _ = std::io::stdout().flush();
                        self.live = true;
                    } else if self.last_line.elapsed() > Duration::from_secs(5) {
                        self.last_line = Instant::now();
                        outln!("{}", text);
                    }
                } else if let Some(out) = ev["output"].as_str() {
                    for l in out.lines() {
                        self.line(&format!("  {}", l));
                    }
                }
            }
            "depot_complete" => self.line(&format!(
                "  {}",
                tf("tui.cli.depotDone", &[("depot", &depot)])
            )),
            "error" => self.line(&format!("  ✗ {}", crate::i18n::event_text(ev))),
            "cancelled" => {
                let text = match ev["step"].as_str() {
                    Some("cancelled_kept") => t("progress.cancelledKept"),
                    Some("cancelled_cleanup") => t("progress.cancelledCleanup"),
                    _ => crate::i18n::event_text(ev),
                };
                self.line(&text)
            }
            "complete" => self.line(&crate::i18n::event_text(ev)),
            _ => {}
        }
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

fn print_qr(url: &str) {
    use std::io::IsTerminal;
    let tty = std::io::stdout().is_terminal();
    match smd_core::services::steam_auth::qr_text(url, !tty) {
        Ok(lines) => {
            for line in lines {
                if tty {
                    outln!("  \x1b[30;47m{}\x1b[0m", line);
                } else {
                    outln!("  {}", line);
                }
            }
        }
        Err(e) => errln!("{}", tf("tui.cli.error", &[("message", &e)])),
    }
    outln!("  {}", url);
}

fn storage_line(info: &smd_core::services::steam_account::AccountInfo, dir: &std::path::Path) -> String {
    use smd_core::services::steam_account::Storage;
    match info.storage {
        Storage::Keychain => t("tui.cli.loginStoredKeychain"),
        Storage::File => tf(
            "tui.cli.loginStoredFile",
            &[("path", &dir.join("steam-login.json").display())],
        ),
        Storage::Session => t("tui.cli.loginStoredSession"),
    }
}

pub async fn login(dir: PathBuf, args: LoginArgs) -> i32 {
    use smd_core::ops::account::{self, QrStatus};
    let _ = tokio::fs::create_dir_all(&dir).await;
    let core = AppState::new();
    if let Some(info) = account::status(&core, &dir).await {
        outln!("{}", tf("tui.cli.loginReplacing", &[("name", &info.account_name)]));
    }
    outln!("{}", t("tui.cli.loginIntro"));
    outln!("{}", t("tui.cli.loginRisk"));
    outln!();
    let mut restarts = 0;
    let qr = match account::start_qr(&core).await {
        Ok(q) => q,
        Err(e) => {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            return 1;
        }
    };
    print_qr(&qr.challenge_url);
    let mut interval = qr.interval_secs;
    let mut told_scanned = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
    loop {
        tokio::time::sleep(std::time::Duration::from_secs_f32(interval)).await;
        if tokio::time::Instant::now() > deadline {
            account::cancel_qr(&core).await;
            errln!("{}", tf("tui.cli.error", &[("message", &t("tui.cli.loginTimeout"))]));
            return 1;
        }
        match account::poll_qr(&core, &dir, args.store_file).await {
            Ok(QrStatus::Waiting { scanned, qr }) => {
                if scanned && !told_scanned {
                    told_scanned = true;
                    outln!("{}", t("tui.cli.loginScanned"));
                }
                if let Some(q) = qr {
                    outln!("{}", t("tui.cli.loginNewCode"));
                    print_qr(&q.challenge_url);
                    interval = q.interval_secs;
                }
            }
            Ok(QrStatus::Done { account: info }) => {
                outln!("{}", tf("tui.cli.loginDone", &[("name", &info.account_name)]));
                outln!("{}", storage_line(&info, &dir));
                if info.storage == smd_core::services::steam_account::Storage::Session {
                    account::logout(&core, &dir).await;
                    return 1;
                }
                return 0;
            }
            Ok(QrStatus::Expired) if restarts < 3 => {
                restarts += 1;
                match account::start_qr(&core).await {
                    Ok(q) => {
                        outln!("{}", t("tui.cli.loginNewCode"));
                        print_qr(&q.challenge_url);
                        interval = q.interval_secs;
                        told_scanned = false;
                    }
                    Err(e) => {
                        errln!("{}", tf("tui.cli.error", &[("message", &e)]));
                        return 1;
                    }
                }
            }
            Ok(QrStatus::Expired) | Ok(QrStatus::Idle) => {
                errln!("{}", tf("tui.cli.error", &[("message", &t("tui.cli.loginTimeout"))]));
                return 1;
            }
            Err(e) => {
                account::cancel_qr(&core).await;
                errln!("{}", tf("tui.cli.error", &[("message", &e)]));
                return 1;
            }
        }
    }
}

pub async fn logout(dir: PathBuf) -> i32 {
    let core = AppState::new();
    match smd_core::ops::account::status(&core, &dir).await {
        Some(info) => {
            smd_core::ops::account::logout(&core, &dir).await;
            outln!("{}", tf("tui.cli.logoutDone", &[("name", &info.account_name)]));
        }
        None => outln!("{}", t("tui.cli.accountNone")),
    }
    0
}

pub async fn account(dir: PathBuf, args: AccountArgs) -> i32 {
    let core = AppState::new();
    let result = if args.check {
        smd_core::ops::account::check(&core, &dir).await
    } else {
        Ok(smd_core::ops::account::status(&core, &dir).await)
    };
    match result {
        Ok(info) if args.json => {
            println!("{}", serde_json::json!({ "signedIn": info.is_some(), "account": info }));
            0
        }
        Ok(Some(info)) => {
            outln!("{}", tf("tui.cli.accountSignedIn", &[("name", &info.account_name), ("id", &info.steam_id)]));
            outln!("{}", storage_line(&info, &dir));
            if let Some(exp) = info.expires_at.and_then(|e| chrono::DateTime::from_timestamp(e, 0)) {
                outln!("{}", tf("tui.cli.accountExpires", &[("date", &exp.format("%Y-%m-%d"))]));
            }
            if args.check {
                outln!("{}", t("tui.cli.accountCheckOk"));
            }
            0
        }
        Ok(None) => {
            outln!("{}", t("tui.cli.accountNone"));
            0
        }
        Err(e) => {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            1
        }
    }
}

pub async fn branches(dir: PathBuf, args: BranchesArgs) -> i32 {
    let core = AppState::new();
    let (signed_in, list) = match smd_core::ops::account::branches(&core, &dir, args.app_id).await {
        Ok(l) => (l.signed_in, l.branches),
        Err(e) => {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            return 1;
        }
    };
    if args.json {
        println!("{}", serde_json::json!({ "appId": args.app_id, "signedIn": signed_in, "branches": list }));
        return 0;
    }
    outln!("{}", tf("tui.cli.branchesTitle", &[("app", &args.app_id)]));
    for b in &list {
        let mut tags = Vec::new();
        if b.password_required {
            tags.push(t("tui.cli.branchesPassword"));
        }
        tags.push(t(if b.available { "tui.cli.branchesAvailable" } else { "tui.cli.branchesLocked" }));
        let updated = chrono::DateTime::from_timestamp(b.time_updated as i64, 0)
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        outln!(
            "  {:<24} {:>10}  {}  [{}]{}",
            b.name,
            b.build_id,
            updated,
            tags.join(", "),
            if b.description.is_empty() { String::new() } else { format!("  {}", b.description) }
        );
    }
    if !signed_in {
        outln!("{}", t("tui.cli.branchesHintLogin"));
    }
    0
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
