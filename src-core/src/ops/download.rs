use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::services::depot_keys_generator;
use crate::services::depot_runner::{self, emit_progress, DepotRunConfig, ProgressEvent};
use crate::services::depot_sources;
use crate::services::diag;
use crate::services::disk_space;
use crate::services::events::{Sink, DOWNLOAD_PROGRESS};
use crate::services::history;
use crate::services::hubcap_api;
use crate::services::install_state;
use crate::services::lua_parser::DepotInfo;
use crate::services::manifest_hub_api;
use crate::services::ryuu_api;
use crate::services::settings as settings_service;
use crate::services::steam_downloader::{
    download_depot_from_local_manifest, download_depot_native, NativeDownloadProgress,
    ResumeOptions,
};
use crate::services::steam_store_api;
use crate::services::{AppState, JobInfo};
use std::sync::Arc;

const JOB_RETENTION: std::time::Duration = std::time::Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct DownloadConfig {
    #[serde(default, rename = "telemetryJob", skip_serializing)]
    pub telemetry_job: Option<String>,
    #[serde(rename = "mainAppId", alias = "app_id")]
    pub app_id: String,
    #[serde(rename = "gameName", alias = "game_name")]
    pub game_name: Option<String>,
    #[serde(rename = "selectedDepots", alias = "depots")]
    pub depots: Vec<DepotConfig>,
    #[allow(dead_code)]
    pub mode: Option<String>,
    #[serde(rename = "keyVdfKeys", alias = "key_vdf_keys")]
    pub key_vdf_keys: Option<HashMap<String, String>>,
    #[serde(rename = "downloadDir", alias = "download_location")]
    pub download_location: Option<String>,
    #[serde(rename = "manifestHubApiKey")]
    pub manifest_hub_api_key: Option<String>,
    #[serde(rename = "headerImage", default)]
    pub header_image: Option<String>,
    #[serde(rename = "sourceType", default)]
    pub source_type: Option<String>,
    #[serde(rename = "updateDir", alias = "update_dir", default)]
    pub update_dir: Option<String>,
    #[serde(rename = "speedLimit", alias = "speed_limit", default)]
    pub speed_limit: Option<String>,
    #[serde(rename = "resumeMode", alias = "resume_mode", default)]
    pub resume_mode: Option<String>,
    #[serde(default)]
    pub repair: bool,
    #[serde(rename = "likeSteam", alias = "like_steam", default)]
    pub like_steam: Option<bool>,
    #[serde(rename = "folderStyle", alias = "folder_style", default, skip_serializing_if = "Option::is_none")]
    pub folder_style: Option<String>,
    #[serde(rename = "downloadServer", alias = "download_server", default, skip_serializing_if = "Option::is_none")]
    pub download_server: Option<String>,
    #[serde(rename = "allAppIds", alias = "all_app_ids", default)]
    pub all_app_ids: Option<Vec<String>>,
    #[serde(rename = "includeDlc", alias = "include_dlc", default)]
    pub include_dlc: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(rename = "branchPassword", default, skip_serializing_if = "Option::is_none")]
    pub branch_password: Option<String>,
    #[serde(rename = "useAccount", alias = "use_account", default)]
    pub use_account: bool,
}

pub fn branch_kind(config: &DownloadConfig) -> &'static str {
    match config.branch.as_deref() {
        Some(b) if !crate::services::steam_branches::is_public(b) => {
            if config.branch_password.is_some() {
                "password"
            } else {
                "other"
            }
        }
        _ => "public",
    }
}

impl DownloadConfig {
    pub fn uses_account(&self) -> bool {
        self.use_account
            || self
                .branch
                .as_deref()
                .is_some_and(|b| !crate::services::steam_branches::is_public(b))
    }

    pub fn update_target(&self) -> Option<PathBuf> {
        self.update_dir
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
    }
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct DepotConfig {
    #[serde(rename = "depotId", alias = "depot_id")]
    pub depot_id: String,
    #[serde(rename = "manifestId", alias = "manifest_id")]
    pub manifest_id: String,
    #[serde(rename = "customManifestId", alias = "custom_manifest_id")]
    pub custom_manifest_id: Option<String>,
    #[serde(rename = "depotKey", alias = "depot_key")]
    pub depot_key: Option<String>,
    #[serde(rename = "uploadedManifestPath")]
    pub uploaded_manifest_path: Option<String>,
    #[serde(rename = "displayName", default)]
    pub display_name: Option<String>,
}

impl DepotConfig {
    fn input_key<'a>(&'a self, keys: Option<&'a HashMap<String, String>>) -> Option<&'a str> {
        self.depot_key.as_deref().filter(|k| !k.trim().is_empty())
            .or_else(|| keys?.get(&self.depot_id).map(String::as_str).filter(|k| !k.trim().is_empty()))
    }
}

pub fn validate_manifest_id(depot: &str, base: &str, custom: Option<&str>, resolve_from_account: bool) -> Result<(), String> {
    if resolve_from_account && custom.is_none() {
        return Ok(());
    }
    let id = custom.unwrap_or(base);
    if id.is_empty() || id == "N/A" {
        return Err(format!("Missing manifest ID for depot {}. Fetch the latest manifest, enter an ID or deselect this depot.", depot));
    }
    if !crate::services::steam_manifest::valid_id(id) {
        return Err(format!("Invalid manifest ID for depot {}. Enter a positive numeric ID or deselect this depot.", depot));
    }
    Ok(())
}

pub fn depot_list_preview(ids: &[&str]) -> String {
    let mut list = ids[..ids.len().min(5)].join(", ");
    if ids.len() > 5 {
        list.push_str(", …");
    }
    list
}

impl DownloadConfig {
    pub fn keyless_bucket(&self) -> &'static str {
        diag::count_bucket(self.depots.iter().filter(|d| d.input_key(self.key_vdf_keys.as_ref()).is_none()).count())
    }

    pub fn validate_manifests(&self, resolve_from_account: bool) -> Result<(), String> {
        for d in &self.depots {
            validate_manifest_id(&d.depot_id, &d.manifest_id, d.custom_manifest_id.as_deref(),
                resolve_from_account && d.uploaded_manifest_path.is_none())?;
        }
        Ok(())
    }
}

fn validate_download_ids(config: &DownloadConfig) -> Result<(), String> {
    if config.depots.is_empty() {
        return Err("No depots selected".into());
    }
    config.app_id.parse::<std::num::NonZeroU32>().map_err(|_| {
        format!(
            "Invalid App ID '{}': expected a numeric Steam App ID",
            config.app_id
        )
    })?;

    for depot in &config.depots {
        depot.depot_id.parse::<std::num::NonZeroU32>().map_err(|_| {
            format!(
                "Invalid depot ID '{}': expected a numeric Steam depot ID",
                depot.depot_id
            )
        })?;
    }

    config.validate_manifests(config.uses_account())
}

pub async fn start_download(
    sink: Sink,
    state: &AppState,
    app_data_dir: &Path,
    config: DownloadConfig,
) -> Result<serde_json::Value, String> {
    validate_download_ids(&config)?;

    let job_id = Uuid::new_v4().to_string();
    crate::dlog!(
        "ipc",
        "start_download(app_id={}, depots={}) -> job {}",
        config.app_id,
        config.depots.len(),
        job_id
    );

    let base_dir = base_download_dir(config.download_location.as_deref());

    tokio::fs::create_dir_all(&base_dir)
        .await
        .map_err(|e| format!("Cannot create download directory: {}", e))?;

    let mut game_name = config.game_name.clone();
    let mut header_image: Option<String> = config.header_image.clone();

    if game_name.is_none() {
        match steam_store_api::get_game_info(&state.http_client, &state.steam_cache, &config.app_id)
            .await
        {
            Ok(Some(info)) => {
                game_name = info.name.clone();
                header_image = info.header_image.clone();
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!(
                    "[Download] Steam Store lookup failed for app {}: {}. Using App ID as folder name.",
                    config.app_id, e
                );
            }
        }
    }
    let folder_style = match &config.folder_style {
        Some(s) => s.clone(),
        None => crate::services::settings::load_settings(app_data_dir).await.folder_style,
    };
    let folder_name = steam_store_api::game_folder_name(&config.app_id, game_name.as_deref(), &folder_style);

    let (base_dir, folder_name) = match config.update_target() {
        Some(target) => {
            if !target.is_dir() {
                return Err(format!(
                    "Folder to update not found: {}",
                    target.display()
                ));
            }
            let name = target
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .ok_or_else(|| format!("Invalid folder to update: {}", target.display()))?;
            let parent = target
                .parent()
                .map(Path::to_path_buf)
                .ok_or_else(|| format!("Invalid folder to update: {}", target.display()))?;
            (parent, name)
        }
        None => (base_dir, folder_name),
    };
    let download_dir = base_dir.join(&folder_name);
    let created_work_dir = !download_dir.exists();

    {
        let mut jobs = state.active_jobs.lock().await;
        jobs.insert(
            job_id.clone(),
            JobInfo {
                status: "running".to_string(),
                child_pid: None,
                depot_dirs: Vec::new(),
                cancel_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                pause_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                config_snapshot: serde_json::to_value(&config).ok().map(|mut v| {
                    crate::services::config_secrets::strip(&mut v);
                    v
                }),
                started_at: Some(chrono::Utc::now().to_rfc3339()),
                game_name: game_name.clone(),
                header_image: header_image.clone(),
                work_dir: Some(download_dir.to_string_lossy().to_string()),
                created_work_dir,
                history_written: false,
                #[cfg(target_os = "windows")]
                job_object: None,
            },
        );
    }

    let response = serde_json::json!({
        "jobId": job_id,
        "downloadDir": download_dir.to_string_lossy(),
        "folderName": folder_name,
    });

    let job_id_clone = job_id.clone();
    let sink_clone = sink.clone();
    let active_jobs = state.active_jobs.clone();
    let steam_cache = state.steam_cache.clone();
    let steam_session = state.steam_session.clone();
    let account = state.account.clone();
    let pending_qr = state.pending_qr.clone();
    let app_data_dir = app_data_dir.to_path_buf();
    let download_dir_for_history = download_dir.to_string_lossy().to_string();
    tokio::spawn(async move {
        let started_at = chrono::Utc::now();

        let state_ref = AppState {
            active_jobs: active_jobs.clone(),
            http_client: crate::services::net::HttpClient,
            steam_cache: steam_cache.clone(),
            telemetry: None,
            steam_session: steam_session.clone(),
            shutdown_flush_done: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            account: account.clone(),
            pending_qr: pending_qr.clone(),
        };

        let result = run_download_pipeline(
            &sink_clone,
            &state_ref,
            &job_id_clone,
            &config,
            &base_dir,
            &folder_name,
            game_name.as_deref(),
            header_image.as_deref(),
            &app_data_dir,
        )
        .await;

        let (is_cancelled, history_already_written) = {
            let jobs = active_jobs.lock().await;
            jobs.get(&job_id_clone)
                .map(|j| (j.status == "cancelled", j.history_written))
                .unwrap_or((false, false))
        };

        match result {
            Ok(_) => {
                if is_cancelled && !history_already_written {
                    let entry = history::HistoryEntry {
                        id: Uuid::new_v4().to_string(),
                        app_id: config.app_id.clone(),
                        game_name: game_name.clone(),
                        header_image: header_image.clone(),
                        depot_count: config.depots.len(),
                        depots_downloaded: 0,
                        status: "cancelled".to_string(),
                        download_dir: download_dir_for_history.clone(),
                        started_at: started_at.to_rfc3339(),
                        completed_at: Some(chrono::Utc::now().to_rfc3339()),
                        source_repo: None,
                        depot_ids: config.depots.iter().map(|d| d.depot_id.clone()).collect(),
                        resume_payload: None,
                        size_bytes: None,
                    };
                    if let Err(err) = history::add_entry(&app_data_dir, entry).await {
                        eprintln!(
                            "[Download] Failed to record cancelled job in history: {}",
                            err
                        );
                    }
                }
            }
            Err(e) => {
                if !is_cancelled && e != ALREADY_REPORTED {
                    let mut event = ProgressEvent::new("error", &job_id_clone);
                    event.localized(
                        format!("Unexpected error: {}", e),
                        "events.unexpectedError",
                        serde_json::json!({ "error": e.to_string() }),
                    );
                    event.diag = Some(diag::failure(&e, diag::Stage::Unknown));
                    emit_progress(&sink_clone, &event);
                }

                if !history_already_written {
                    let entry = history::HistoryEntry {
                        id: Uuid::new_v4().to_string(),
                        app_id: config.app_id.clone(),
                        game_name: game_name.clone(),
                        header_image: header_image.clone(),
                        depot_count: config.depots.len(),
                        depots_downloaded: 0,
                        status: if is_cancelled { "cancelled" } else { "failed" }.to_string(),
                        download_dir: download_dir_for_history.clone(),
                        started_at: started_at.to_rfc3339(),
                        completed_at: Some(chrono::Utc::now().to_rfc3339()),
                        source_repo: None,
                        depot_ids: config.depots.iter().map(|d| d.depot_id.clone()).collect(),
                        resume_payload: None,
                        size_bytes: None,
                    };
                    if let Err(err) = history::add_entry(&app_data_dir, entry).await {
                        eprintln!("[Download] Failed to record failed job in history: {}", err);
                    }
                }
            }
        }

        let active_jobs_cleanup = active_jobs.clone();
        let job_id_cleanup = job_id_clone.clone();
        tokio::spawn(async move {
            tokio::time::sleep(JOB_RETENTION).await;
            let mut jobs = active_jobs_cleanup.lock().await;
            jobs.remove(&job_id_cleanup);
        });
    });

    Ok(response)
}

const ALREADY_REPORTED: &str = "\u{0}already-reported";

#[allow(clippy::too_many_arguments)]
async fn run_download_pipeline(
    sink: &Sink,
    state: &AppState,
    job_id: &str,
    config: &DownloadConfig,
    base_dir: &Path,
    folder_name: &str,
    game_name: Option<&str>,
    header_image: Option<&str>,
    app_data_dir: &Path,
) -> Result<(), String> {
    if !config.uses_account() {
        let r = run_download_pipeline_inner(
            sink, state, job_id, config, base_dir, folder_name, game_name, header_image, app_data_dir,
        )
        .await;
        if r.is_ok() {
            install_state::save_branch(&base_dir.join(folder_name), None);
        }
        return r;
    }
    let mut config = config.clone();
    let session = match prepare_account_download(sink, state, app_data_dir, job_id, &mut config).await {
        Ok(session) => session,
        Err(e) => {
            let mut event = ProgressEvent::new("error", job_id);
            event.localized(e.clone(), "events.accountError", serde_json::json!({ "error": e }));
            event.diag = Some(diag::failure(&e, diag::Stage::Login));
            emit_progress(sink, &event);
            return Err(ALREADY_REPORTED.to_string());
        }
    };
    let account_state = AppState {
        active_jobs: state.active_jobs.clone(),
        http_client: crate::services::net::HttpClient,
        steam_cache: state.steam_cache.clone(),
        telemetry: None,
        steam_session: session,
        shutdown_flush_done: state.shutdown_flush_done.clone(),
        account: state.account.clone(),
        pending_qr: state.pending_qr.clone(),
    };
    let r = run_download_pipeline_inner(
        sink,
        &account_state,
        job_id,
        &config,
        base_dir,
        folder_name,
        game_name,
        header_image,
        app_data_dir,
    )
    .await;
    if r.is_ok() {
        install_state::save_branch(&base_dir.join(folder_name), config.branch.as_deref());
    }
    r
}

async fn prepare_account_download(
    sink: &Sink,
    state: &AppState,
    app_data_dir: &Path,
    job_id: &str,
    config: &mut DownloadConfig,
) -> Result<Arc<crate::services::steam_session::SteamSession>, String> {
    use crate::services::steam_branches::{self, BranchError};
    let account = state.account.get(app_data_dir).await.ok_or_else(|| {
        "Sign in with your Steam account first (Settings → Steam in the app, or smd login).".to_string()
    })?;
    if account.is_expired(chrono::Utc::now().timestamp()) {
        return Err("Your Steam sign-in has expired. Sign in again.".to_string());
    }
    let branch = config
        .branch
        .clone()
        .map(|b| b.trim().to_string())
        .filter(|b| !steam_branches::is_public(b));
    let branch_label = branch.clone().unwrap_or_else(|| steam_branches::PUBLIC.to_string());

    let mut event = ProgressEvent::new("status", job_id);
    event.step = Some("account_logon".to_string());
    event.localized(
        format!("Logging on to Steam as {}", account.account_name),
        "events.accountLogon",
        serde_json::json!({ "name": account.account_name }),
    );
    emit_progress(sink, &event);

    let session = Arc::new(crate::services::steam_session::SteamSession::for_account(account, branch.clone()));
    session.connection().await?;

    let mut event = ProgressEvent::new("status", job_id);
    event.step = Some("branch_manifests".to_string());
    event.localized(
        format!("Reading the builds on branch {}", branch_label),
        "events.branchManifests",
        serde_json::json!({ "branch": branch_label }),
    );
    emit_progress(sink, &event);

    let app_id: u32 = config.app_id.parse().map_err(|_| "Invalid App ID".to_string())?;
    let gids = steam_branches::manifests(session.clone(), app_id, &branch_label, config.branch_password.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    let mut missing = Vec::new();
    for depot in config.depots.iter_mut() {
        if depot.uploaded_manifest_path.is_some() || depot.custom_manifest_id.is_some() {
            continue;
        }
        match gids.get(&depot.depot_id) {
            Some(gid) => depot.manifest_id = gid.clone(),
            None if branch.is_some() => missing.push(depot.depot_id.clone()),
            None => {}
        }
    }
    if !missing.is_empty() {
        return Err(BranchError::NoBuild(missing).to_string());
    }

    config.validate_manifests(false)?;

    for depot in config.depots.iter_mut() {
        if depot.input_key(config.key_vdf_keys.as_ref()).is_some() {
            continue;
        }
        let Ok(depot_id) = depot.depot_id.parse::<u32>() else {
            continue;
        };
        match steam_branches::depot_key(session.clone(), app_id, depot_id).await {
            Ok(key) => depot.depot_key = Some(hex::encode(key)),
            Err(reason) => {
                crate::dlog!("account", "no key for depot {}: {}", depot.depot_id, reason);
                session.note_key_error(&depot.depot_id, reason);
            }
        }
    }
    Ok(session)
}

fn account_key_error(depot: &str, reason: &str) -> String {
    format!("Steam gave your account no key for depot {}: {}", depot, reason)
}

#[allow(clippy::too_many_arguments)]
async fn run_download_pipeline_inner(
    sink: &Sink,
    state: &AppState,
    job_id: &str,
    config: &DownloadConfig,
    base_dir: &Path,
    folder_name: &str,
    _game_name: Option<&str>,
    _header_image: Option<&str>,
    app_data_dir: &Path,
) -> Result<(), String> {
    let _started_at = chrono::Utc::now();
    let started = std::time::Instant::now();
    let work_dir = base_dir.join(folder_name);
    let loaded_settings = settings_service::load_settings(app_data_dir).await;
    let depot_sources_list = loaded_settings.depot_sources.clone();
    let use_native = loaded_settings.use_native_downloader || config.uses_account();
    let merged = install_state::use_merged_layout(
        &work_dir,
        config.like_steam.unwrap_or(loaded_settings.auto_select_depots),
    );
    let engine_label: &'static str = if use_native { "native" } else { "ddm" };
    let mode = if config.repair {
        "repair"
    } else if config.update_target().is_some() {
        "update"
    } else {
        "new"
    };
    let mut active = crate::services::telemetry::ActiveDownload::start(
        app_data_dir,
        job_id,
        serde_json::json!({
            "engine": engine_label,
            "job": config.telemetry_job.as_deref().filter(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())),
            "depot_bucket": diag::count_bucket(config.depots.len()),
            "mode": mode,
            "resumed": config.resume_mode.is_some(),
            "merged": merged,
            "account": config.uses_account(),
            "branch": branch_kind(config),
            "step": "manifests",
        }),
    );
    let is_hubcap = config.source_type.as_deref() == Some("hubcap");
    let is_ryuu = config.source_type.as_deref() == Some("ryuu");
    let is_cached_manifest_source = is_hubcap || is_ryuu;
    let cached_source_label = if is_ryuu {
        Some("Ryuu")
    } else if is_hubcap {
        Some("Hubcap")
    } else {
        None
    };

    tokio::fs::create_dir_all(&work_dir)
        .await
        .map_err(|e| format!("Failed to create download directory: {}", e))?;

    if let Some(disk_info) = disk_space::info(base_dir) {
        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("disk_space".to_string());
        event.free_gb = Some(disk_info.free_gb);
        event.drive = Some(disk_info.drive);
        emit_progress(sink, &event);
    }

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    let uploaded_depots: Vec<&DepotConfig> = config
        .depots
        .iter()
        .filter(|d| d.uploaded_manifest_path.is_some())
        .collect();
    let custom_depots: Vec<&DepotConfig> = config
        .depots
        .iter()
        .filter(|d| d.uploaded_manifest_path.is_none() && d.custom_manifest_id.is_some())
        .collect();
    let standard_depots: Vec<&DepotConfig> = config
        .depots
        .iter()
        .filter(|d| d.uploaded_manifest_path.is_none() && d.custom_manifest_id.is_none())
        .collect();

    if !standard_depots.is_empty() && !use_native {
        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("checking_branch".to_string());
        event.app_id = Some(config.app_id.clone());
        emit_progress(sink, &event);

        if check_cancelled(state, job_id).await {
            return Ok(());
        }

        if let Some(source_label) = cached_source_label {
            let mut event = ProgressEvent::new("status", job_id);
            event.step = Some("branch_found".to_string());
            event.app_id = Some(config.app_id.clone());
            event.last_updated = Some(format!("Source: {}", source_label));
            event.key = Some("events.branchFoundIn".to_string());
            event.params = Some(serde_json::json!({ "source": source_label }));
            emit_progress(sink, &event);
        } else {
            if depot_sources_list.is_empty() {
                let mut event = ProgressEvent::new("error", job_id);
                event.localized(
                    "No manifest sources configured. Add one in Settings → Sources & network → Depot Sources."
                        .to_string(),
                    "events.noSources",
                    serde_json::json!({}),
                );
                event.diag = Some(diag::failure("no manifest sources configured", diag::Stage::SourceProbe));
                emit_progress(sink, &event);
                return Ok(());
            }

            match depot_sources::probe_app(&state.http_client, &depot_sources_list, &config.app_id)
                .await
            {
                depot_sources::ProbeOutcome::Found => {
                    let mut event = ProgressEvent::new("status", job_id);
                    event.step = Some("branch_found".to_string());
                    event.app_id = Some(config.app_id.clone());
                    event.last_updated = Some("Source: configured manifest source".to_string());
                    event.key = Some("events.branchFoundSources".to_string());
                    emit_progress(sink, &event);
                }
                depot_sources::ProbeOutcome::Missing => {
                    let mut event = ProgressEvent::new("error", job_id);
                    event.localized(
                        format!(
                            "App {} is not present in any configured manifest source.",
                            config.app_id
                        ),
                        "events.appMissing",
                        serde_json::json!({ "app": config.app_id }),
                    );
                    event.diag = Some(diag::summarize(
                        &[diag::DepotDiag::failed_at(
                            diag::Stage::SourceProbe,
                            diag::NOT_FOUND,
                            diag::SourceKind::DepotSource,
                        )],
                        &[],
                        started.elapsed().as_secs(),
                        engine_label,
                    ));
                    emit_progress(sink, &event);
                    return Ok(());
                }
                depot_sources::ProbeOutcome::Inconclusive(class) => {
                    let mut event = ProgressEvent::new("error", job_id);
                    event.localized(
                        format!(
                            "Could not reach your manifest sources to check for app {} ({}). \
                             This is a problem with the source, not with the app — try again shortly.",
                            config.app_id, class
                        ),
                        "events.sourcesUnreachable",
                        serde_json::json!({ "app": config.app_id, "reason": class }),
                    );
                    event.diag = Some(diag::summarize(
                        &[diag::DepotDiag::failed_at(
                            diag::Stage::SourceProbe,
                            class,
                            diag::SourceKind::DepotSource,
                        )],
                        &[],
                        started.elapsed().as_secs(),
                        engine_label,
                    ));
                    emit_progress(sink, &event);
                    return Ok(());
                }
                depot_sources::ProbeOutcome::NoSources => {
                    let mut event = ProgressEvent::new("error", job_id);
                    event.localized(
                        "No usable manifest sources configured. Add one in Settings → Sources & network → Depot Sources."
                            .to_string(),
                        "events.noUsableSources",
                        serde_json::json!({}),
                    );
                    event.diag = Some(diag::summarize(
                        &[diag::DepotDiag::failed(
                            diag::Stage::SourceProbe,
                            diag::NO_SOURCES,
                        )],
                        &[],
                        started.elapsed().as_secs(),
                        engine_label,
                    ));
                    emit_progress(sink, &event);
                    return Ok(());
                }
            }
        }
    }

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    let total_manifests = config.depots.len();
    let mut event = ProgressEvent::new("status", job_id);
    event.step = Some("downloading_manifests".to_string());
    event.total = Some(total_manifests);
    emit_progress(sink, &event);

    let mut manifest_results: Vec<(String, bool)> = Vec::new();
    let mut manifest_diags: Vec<diag::DepotDiag> = Vec::new();

    let manifest_source_kind = if is_ryuu {
        diag::SourceKind::Ryuu
    } else if is_hubcap {
        diag::SourceKind::Hubcap
    } else {
        diag::SourceKind::DepotSource
    };

    for depot in &uploaded_depots {
        if let Some(ref uploaded_path) = depot.uploaded_manifest_path {
            let manifest_id = depot
                .custom_manifest_id
                .as_deref()
                .unwrap_or(&depot.manifest_id);
            let filename = format!("{}_{}.manifest", depot.depot_id, manifest_id);
            let dest_path = work_dir.join(&filename);

            match tokio::fs::copy(uploaded_path, &dest_path).await {
                Ok(_) => {
                    let mut event = ProgressEvent::new("status", job_id);
                    event.step = Some("downloading_manifest".to_string());
                    event.depot_id = Some(depot.depot_id.clone());
                    event.manifest_id = Some(manifest_id.to_string());
                    event.filename = Some(filename);
                    event.localized(
                        "Using uploaded manifest file".to_string(),
                        "events.usingUploaded",
                        serde_json::json!({}),
                    );
                    emit_progress(sink, &event);
                    manifest_results.push((depot.depot_id.clone(), true));
                    manifest_diags.push(diag::DepotDiag::ok(diag::SourceKind::Uploaded));
                }
                Err(e) => {
                    let mut event = ProgressEvent::new("error", job_id);
                    event.depot_id = Some(depot.depot_id.clone());
                    event.localized(
                        format!(
                            "Failed to use uploaded manifest for depot {}: {}",
                            depot.depot_id, e
                        ),
                        "events.uploadedFailed",
                        serde_json::json!({ "depot": depot.depot_id, "error": e.to_string() }),
                    );
                    emit_progress(sink, &event);
                    manifest_results.push((depot.depot_id.clone(), false));
                    manifest_diags.push(diag::DepotDiag::failed_at(
                        diag::Stage::Disk,
                        diag::IO,
                        diag::SourceKind::Uploaded,
                    ));
                }
            }
        }
    }

    for depot in &standard_depots {
        if use_native {
            manifest_results.push((depot.depot_id.clone(), true));
            manifest_diags.push(diag::DepotDiag::ok(diag::SourceKind::SteamDirect));
            continue;
        }
        if check_cancelled(state, job_id).await {
            return Ok(());
        }

        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("downloading_manifest".to_string());
        event.depot_id = Some(depot.depot_id.clone());
        event.manifest_id = Some(depot.manifest_id.clone());
        emit_progress(sink, &event);

        let manifest_result = if is_ryuu {
            ryuu_api::copy_cached_manifest(
                app_data_dir,
                &config.app_id,
                &depot.depot_id,
                &depot.manifest_id,
                &work_dir,
            )
            .await
        } else if is_hubcap {
            hubcap_api::copy_cached_manifest(
                app_data_dir,
                &config.app_id,
                &depot.depot_id,
                &depot.manifest_id,
                &work_dir,
            )
            .await
        } else {
            depot_sources::download_manifest_file(
                &state.http_client,
                &depot_sources_list,
                &config.app_id,
                &depot.depot_id,
                &depot.manifest_id,
                &work_dir,
            )
            .await
        };

        match manifest_result {
            Ok(_) => {
                manifest_results.push((depot.depot_id.clone(), true));
                manifest_diags.push(diag::DepotDiag::ok(manifest_source_kind));
            }
            Err(e) => {
                let mut event = ProgressEvent::new("error", job_id);
                event.depot_id = Some(depot.depot_id.clone());
                event.localized(
                    format!(
                        "Failed to download manifest for depot {}: {}",
                        depot.depot_id, e
                    ),
                    "events.manifestFailed",
                    serde_json::json!({ "depot": depot.depot_id, "error": e.to_string() }),
                );
                emit_progress(sink, &event);
                manifest_results.push((depot.depot_id.clone(), false));
                let (stage, class) = diag::classify_pipeline_error(&e);
                manifest_diags.push(diag::DepotDiag::failed_at(
                    stage,
                    class,
                    manifest_source_kind,
                ));
            }
        }
    }

    const MANIFEST_HUB_SPACING_MS: u64 = 2000;
    for (idx, depot) in custom_depots.iter().enumerate() {
        if use_native {
            manifest_results.push((depot.depot_id.clone(), true));
            manifest_diags.push(diag::DepotDiag::ok(diag::SourceKind::SteamDirect));
            continue;
        }
        if check_cancelled(state, job_id).await {
            return Ok(());
        }

        if idx > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(MANIFEST_HUB_SPACING_MS)).await;
            if check_cancelled(state, job_id).await {
                return Ok(());
            }
        }

        let manifest_id = depot
            .custom_manifest_id
            .as_deref()
            .unwrap_or(&depot.manifest_id);

        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("downloading_manifest_hub".to_string());
        event.depot_id = Some(depot.depot_id.clone());
        event.manifest_id = Some(manifest_id.to_string());
        emit_progress(sink, &event);

        let api_key = config.manifest_hub_api_key.as_deref().unwrap_or_default();

        let mut last_err: Option<String> = None;
        for attempt in 0..3 {
            match manifest_hub_api::download_from_manifest_hub(
                &state.http_client,
                &config.app_id,
                &depot.depot_id,
                manifest_id,
                &work_dir,
                api_key,
            )
            .await
            {
                Ok(_) => {
                    last_err = None;
                    break;
                }
                Err(e) => {
                    let is_rate_limited = e.contains("429")
                        || e.to_lowercase().contains("too many requests")
                        || e.contains("error code: 1015");
                    last_err = Some(e);
                    if !is_rate_limited || attempt == 2 {
                        break;
                    }
                    let backoff_ms = 4000u64 << attempt;
                    let mut event = ProgressEvent::new("status", job_id);
                    event.step = Some("manifest_hub_rate_limited".to_string());
                    event.depot_id = Some(depot.depot_id.clone());
                    event.localized(
                        format!(
                            "ManifestHub rate-limited depot {} — backing off {}s before retry",
                            depot.depot_id,
                            backoff_ms / 1000
                        ),
                        "events.rateLimited",
                        serde_json::json!({ "depot": depot.depot_id, "secs": backoff_ms / 1000 }),
                    );
                    emit_progress(sink, &event);
                    tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                    if check_cancelled(state, job_id).await {
                        return Ok(());
                    }
                }
            }
        }

        match last_err {
            None => {
                manifest_results.push((depot.depot_id.clone(), true));
                manifest_diags.push(diag::DepotDiag::ok(diag::SourceKind::ManifestHub));
            }
            Some(e) => {
                let mut event = ProgressEvent::new("error", job_id);
                event.depot_id = Some(depot.depot_id.clone());
                event.localized(
                    format!(
                        "Failed to download custom manifest for depot {}: {}",
                        depot.depot_id, e
                    ),
                    "events.customManifestFailed",
                    serde_json::json!({ "depot": depot.depot_id, "error": e.to_string() }),
                );
                emit_progress(sink, &event);
                manifest_results.push((depot.depot_id.clone(), false));
                let class = if e.contains("429")
                    || e.to_lowercase().contains("too many requests")
                    || e.contains("error code: 1015")
                {
                    diag::RATE_LIMITED
                } else {
                    diag::classify_pipeline_error(&e).1
                };
                manifest_diags.push(diag::DepotDiag::failed_at(
                    diag::Stage::ManifestFetch,
                    class,
                    diag::SourceKind::ManifestHub,
                ));
            }
        }
    }

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    let success_count = manifest_results.iter().filter(|(_, s)| *s).count();
    if success_count == 0 && !manifest_results.is_empty() {
        let error_msg = "All manifest downloads failed".to_string();
        let mut event = ProgressEvent::new("error", job_id);
        event.localized(
            error_msg.clone(),
            "events.allManifestsFailed",
            serde_json::json!({}),
        );
        event.diag = Some(diag::summarize(
            &manifest_diags,
            &diag::tried_from_diags(&manifest_diags),
            started.elapsed().as_secs(),
            engine_label,
        ));
        emit_progress(sink, &event);

        let entry = history::HistoryEntry {
            id: uuid::Uuid::new_v4().to_string(),
            app_id: config.app_id.clone(),
            game_name: _game_name.map(|s| s.to_string()),
            header_image: _header_image.map(|s| s.to_string()),
            depot_count: config.depots.len(),
            depots_downloaded: 0,
            status: "failed".to_string(),
            download_dir: work_dir.to_string_lossy().to_string(),
            started_at: _started_at.to_rfc3339(),
            completed_at: Some(chrono::Utc::now().to_rfc3339()),
            source_repo: None,
            depot_ids: config.depots.iter().map(|d| d.depot_id.clone()).collect(),
            resume_payload: None,
            size_bytes: None,
        };
        if let Err(err) = history::add_entry(app_data_dir, entry).await {
            eprintln!(
                "[Download] Failed to record failed download in history: {}",
                err
            );
        }

        return Ok(());
    }

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    active.step("keys");
    let mut event = ProgressEvent::new("status", job_id);
    event.step = Some("generating_keys".to_string());
    emit_progress(sink, &event);

    let mut depot_infos: Vec<DepotInfo> = config
        .depots
        .iter()
        .map(|d| {
            let key = d.input_key(config.key_vdf_keys.as_ref()).map(str::to_owned);
            DepotInfo {
                depot_id: d
                    .depot_id
                    .parse()
                    .expect("depot IDs are validated at entry"),
                depot_key: key,
                manifest_id: Some(
                    d.custom_manifest_id
                        .as_deref()
                        .unwrap_or(&d.manifest_id)
                        .to_string(),
                ),
                size_bytes: None,
            }
        })
        .collect();

    if !is_cached_manifest_source && depot_infos.iter().any(|d| d.depot_key.is_none()) {
        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("downloading_keyvdf".to_string());
        emit_progress(sink, &event);

        match depot_sources::download_text_file(
            &state.http_client,
            &depot_sources_list,
            &config.app_id,
            "key.vdf",
        )
        .await
        {
            Ok(vdf_content) => {
                let vdf_keys = crate::services::vdf_parser::parse_key_vdf(&vdf_content, None);
                for depot in &mut depot_infos {
                    if depot.depot_key.is_none() {
                        if let Some(key) = vdf_keys.get(&depot.depot_id.to_string()) {
                            depot.depot_key = Some(key.clone());
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("[Download] Key.vdf download/parse skipped: {}", e);
            }
        }
    }

    let keys_result = depot_keys_generator::generate_depot_keys(
        config.app_id.parse().expect("app_id is validated at entry"),
        &depot_infos,
        Some(folder_name),
        base_dir,
    )
    .await?;

    let mut event = ProgressEvent::new("status", job_id);
    event.step = Some("keys_generated".to_string());
    event.depot_count = Some(keys_result.depot_count);
    emit_progress(sink, &event);

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    let successful_depot_ids: Vec<String> = manifest_results
        .iter()
        .filter(|(_, s)| *s)
        .map(|(id, _)| id.clone())
        .collect();

    let mut run_depots: Vec<DepotRunConfig> = config
        .depots
        .iter()
        .filter(|d| successful_depot_ids.contains(&d.depot_id))
        .map(|d| DepotRunConfig {
            depot_id: d.depot_id.clone(),
            manifest_id: d
                .custom_manifest_id
                .as_deref()
                .unwrap_or(&d.manifest_id)
                .to_string(),
            display_name: d.display_name.clone(),
        })
        .collect();
    if merged {
        run_depots.sort_by_key(|d| d.depot_id.parse::<u64>().unwrap_or(u64::MAX));
    }

    active.step("download");
    let mut event = ProgressEvent::new("status", job_id);
    event.step = Some("starting_downloader".to_string());
    event.total = Some(run_depots.len());
    emit_progress(sink, &event);

    let settings = crate::services::settings::load_settings(app_data_dir).await;
    let speed_limit_text = config
        .speed_limit
        .as_deref()
        .unwrap_or(&settings.download_speed_limit);
    let speed_limit = crate::services::speed_limit::parse_speed_limit(speed_limit_text)?;
    crate::services::speed_limit::set_limit(speed_limit);
    let server_choice = match config.download_server.as_deref() {
        Some(v) => crate::services::cdn_servers::parse_override(v)?,
        None => crate::services::cdn_servers::ServerChoice::from_settings(settings.download_region, &settings.download_server),
    };
    crate::services::cdn_servers::set_choice(server_choice.clone());
    let mut extra_args = if settings.dd_extra_args.is_empty() {
        vec![
            "-max-downloads".to_string(),
            "8".to_string(),
            "-verify-all".to_string(),
        ]
    } else {
        settings.dd_extra_args.clone()
    };
    if let Some(cell) = server_choice.cell() {
        if !extra_args.iter().any(|a| a.eq_ignore_ascii_case("-cellid")) {
            extra_args.push("-cellid".to_string());
            extra_args.push(cell.to_string());
        }
    }

    let download_results = if use_native {
        run_native_pipeline(
            sink,
            state,
            &config.app_id,
            &run_depots,
            &depot_infos,
            &work_dir,
            job_id,
            config.manifest_hub_api_key.as_deref(),
            &depot_sources_list,
            is_hubcap,
            is_hubcap
                || (config.mode.as_deref() == Some("search")
                    && config.source_type.as_deref() != Some("ryuu")
                    && !depot_sources_list.is_empty()),
            app_data_dir,
            settings.native_chunk_concurrency,
            config.update_target().is_some(),
            config.resume_mode.as_deref() == Some("fast") && !config.repair,
            config.repair,
            merged,
            settings.max_retries,
        )
        .await?
    } else {
        if !merged {
            let mut jobs = state.active_jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                for depot in run_depots.iter() {
                    let p = work_dir
                        .join("depots")
                        .join(&depot.depot_id)
                        .to_string_lossy()
                        .to_string();
                    if !job.depot_dirs.contains(&p) {
                        job.depot_dirs.push(p);
                    }
                }
                let p = work_dir
                    .join("depots")
                    .join(".DepotDownloader")
                    .to_string_lossy()
                    .to_string();
                if !job.depot_dirs.contains(&p) {
                    job.depot_dirs.push(p);
                }
            }
        }
        let exe_path = depot_runner::get_exe_path_async().await?;
        depot_runner::run_all_depots(
            sink,
            &exe_path,
            &config.app_id,
            &run_depots,
            &work_dir,
            &extra_args,
            job_id,
            state,
            merged,
            settings.max_retries,
        )
        .await?
    };

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    for dd_cache in [work_dir.join("depots").join(".DepotDownloader"), work_dir.join(".DepotDownloader")] {
        if dd_cache.exists() {
            if let Err(e) = tokio::fs::remove_dir_all(&dd_cache).await {
                eprintln!("[Cleanup] Failed to remove .DepotDownloader cache: {}", e);
            }
        }
    }

    let dl_success_count = download_results
        .iter()
        .filter(|r| r["success"].as_bool().unwrap_or(false))
        .count();
    let selected_total = config.depots.len();
    let outcome = diag::Outcome::from_counts(dl_success_count, selected_total);
    if dl_success_count > 0 {
        let succeeded: Vec<String> = download_results
            .iter()
            .filter(|r| r["success"].as_bool().unwrap_or(false))
            .filter_map(|r| r["depotId"].as_str().map(String::from))
            .collect();
        if merged {
            record_dlc_choice(state, config, &work_dir, &succeeded).await;
        }
    }

    let mut all_diags = diag::from_download_results(
        &download_results,
        if use_native {
            diag::SourceKind::SteamDirect
        } else {
            manifest_source_kind
        },
    );
    all_diags.extend(manifest_diags.iter().filter(|d| !d.ok).copied());

    let mut event = ProgressEvent::new("complete", job_id);
    let complete_ok = matches!(outcome, diag::Outcome::Complete);
    event.localized(
        if complete_ok {
            format!(
                "Download complete. {}/{} depots downloaded successfully.",
                dl_success_count, selected_total
            )
        } else {
            format!(
                "Download incomplete — {}/{} depots downloaded. The rest could not be fetched.",
                dl_success_count, selected_total
            )
        },
        if complete_ok {
            "events.downloadComplete"
        } else {
            "events.downloadIncomplete"
        },
        serde_json::json!({ "ok": dl_success_count, "total": selected_total }),
    );
    let elapsed = started.elapsed();
    let mut summary = diag::summarize(
        &all_diags,
        &diag::tried_from_results(&download_results),
        elapsed.as_secs(),
        engine_label,
    );
    if use_native && complete_ok && speed_limit.is_none() && crate::services::speed_limit::current_limit().is_none() {
        if let Some(bucket) = diag::write_rate_bucket(&download_results, elapsed) {
            summary["write_mib_s"] = serde_json::json!(bucket);
        }
    }
    event.results = Some(serde_json::Value::Array(download_results));
    event.diag = Some(summary);
    emit_progress(sink, &event);

    let status = outcome.as_str();
    if status == "failed" {
        let entry = history::HistoryEntry {
            id: uuid::Uuid::new_v4().to_string(),
            app_id: config.app_id.clone(),
            game_name: _game_name.map(|s| s.to_string()),
            header_image: _header_image.map(|s| s.to_string()),
            depot_count: run_depots.len(),
            depots_downloaded: dl_success_count,
            status: status.to_string(),
            download_dir: work_dir.to_string_lossy().to_string(),
            started_at: _started_at.to_rfc3339(),
            completed_at: Some(chrono::Utc::now().to_rfc3339()),
            source_repo: None,
            depot_ids: run_depots.iter().map(|d| d.depot_id.clone()).collect(),
            resume_payload: None,
            size_bytes: None,
        };
        if let Err(err) = history::add_entry(app_data_dir, entry).await {
            eprintln!("[Download] Failed to record failed job in history: {}", err);
        }
    }

    {
        let mut jobs = state.active_jobs.lock().await;
        if let Some(job) = jobs.get_mut(job_id) {
            job.status = "complete".to_string();
        }
    }

    Ok(())
}

pub async fn cancel_download(
    sink: &Sink,
    state: &AppState,
    app_data_dir: &Path,
    job_id: String,
) -> Result<(), String> {
    crate::dlog!("ipc", "cancel_download({}) entry", job_id);
    let (
        depot_dirs,
        cancel_flag,
        snapshot,
        started_at,
        game_name,
        header_image,
        work_dir_str,
        created_work_dir,
        claim_ok,
    ) = {
        let mut jobs = state.active_jobs.lock().await;
        let job = jobs
            .get_mut(&job_id)
            .ok_or_else(|| "Job not found".to_string())?;
        let claim_ok = job.status == "running" && !job.history_written;
        if claim_ok {
            job.history_written = true;
        }
        (
            job.depot_dirs.clone(),
            job.cancel_flag.clone(),
            job.config_snapshot.clone(),
            job.started_at.clone(),
            job.game_name.clone(),
            job.header_image.clone(),
            job.work_dir.clone(),
            job.created_work_dir,
            claim_ok,
        )
    };

    if !claim_ok {
        crate::dlog!(
            "ipc",
            "cancel_download({}) early-return: not running or already claimed",
            job_id
        );
        return Ok(());
    }
    crate::dlog!(
        "ipc",
        "cancel_download({}) claim acquired, setting flags",
        job_id
    );

    cancel_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    depot_runner::kill_job(state, &job_id).await;

    let is_update = snapshot
        .as_ref()
        .and_then(|p| p.get("updateDir"))
        .and_then(|v| v.as_str())
        .is_some_and(|d| !d.trim().is_empty());
    let keep_files = is_update
        || crate::services::settings::load_settings(app_data_dir)
            .await
            .cancel_keep_files;

    let mut event = ProgressEvent::new("cancelled", &job_id);
    event.step = Some(if keep_files {
        "cancelled_kept".to_string()
    } else {
        "cancelled_cleanup".to_string()
    });
    event.diag = Some(serde_json::json!({
        "outcome": diag::Outcome::Cancelled.as_str(),
        "keep_files": keep_files,
    }));
    emit_progress(sink, &event);

    let snapshot_app_id = snapshot
        .as_ref()
        .and_then(|p| p.get("mainAppId"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let snapshot_depot_ids: Vec<String> = snapshot
        .as_ref()
        .and_then(|p| p.get("selectedDepots"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|d| d.get("depotId").and_then(|v| v.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default();

    let entry = crate::services::history::HistoryEntry {
        id: uuid::Uuid::new_v4().to_string(),
        app_id: snapshot_app_id,
        game_name,
        header_image,
        depot_count: snapshot_depot_ids.len(),
        depots_downloaded: 0,
        status: if keep_files {
            "cancelled_resumable"
        } else {
            "cancelled"
        }
        .to_string(),
        download_dir: work_dir_str.clone().unwrap_or_default(),
        started_at: started_at.unwrap_or_else(|| chrono::Utc::now().to_rfc3339()),
        completed_at: Some(chrono::Utc::now().to_rfc3339()),
        source_repo: None,
        depot_ids: snapshot_depot_ids,
        resume_payload: if keep_files { snapshot } else { None },
        size_bytes: None,
    };
    if let Err(err) = crate::services::history::add_entry(app_data_dir, entry).await {
        eprintln!("[Cancel] Failed to record history entry: {}", err);
        let mut jobs = state.active_jobs.lock().await;
        if let Some(job) = jobs.get_mut(&job_id) {
            job.history_written = false;
        }
    }

    if keep_files {
        return Ok(());
    }

    let mut depot_dirs_final: Vec<String> = if depot_dirs.is_empty() {
        let jobs = state.active_jobs.lock().await;
        jobs.get(&job_id)
            .map(|j| j.depot_dirs.clone())
            .unwrap_or_default()
    } else {
        depot_dirs
    };
    let game_root = work_dir_str
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| created_work_dir && is_safe_game_root(p) && !install_state::has_depot_folders(p));
    if game_root.is_some() {
        depot_dirs_final.clear();
    }

    if let Some(root) = game_root {
        tokio::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_millis(2500)).await;
            for attempt in 0..6 {
                match tokio::fs::remove_dir_all(&root).await {
                    Ok(_) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                    Err(e) => {
                        eprintln!("[Cancel] Attempt {} to delete {:?} failed: {}", attempt + 1, root, e);
                        tokio::time::sleep(tokio::time::Duration::from_millis(1500)).await;
                    }
                }
            }
        });
    }

    if !depot_dirs_final.is_empty() {
        tokio::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_millis(2500)).await;
            for dir in depot_dirs_final {
                let dir_path = std::path::PathBuf::from(&dir);
                if !is_safe_depot_cleanup_path(&dir_path) {
                    eprintln!("[Cancel] Refusing to delete unsafe path: {:?}", dir_path);
                    continue;
                }
                if !dir_path.exists() {
                    continue;
                }
                for attempt in 0..6 {
                    match tokio::fs::remove_dir_all(&dir_path).await {
                        Ok(_) => {
                            eprintln!("[Cancel] Cleaned up depot directory: {:?}", dir_path);
                            break;
                        }
                        Err(e) => {
                            eprintln!(
                                "[Cancel] Attempt {} to delete {:?} failed: {}",
                                attempt + 1,
                                dir_path,
                                e
                            );
                            if attempt < 5 {
                                tokio::time::sleep(tokio::time::Duration::from_millis(1500)).await;
                            }
                        }
                    }
                }
            }
        });
    }

    Ok(())
}

pub async fn pause_download(
    sink: &Sink,
    state: &AppState,
    job_id: String,
    paused: bool,
) -> Result<(), String> {
    crate::dlog!("ipc", "pause_download({}, paused={}) entry", job_id, paused);
    let pause_flag = {
        let jobs = state.active_jobs.lock().await;
        let job = jobs
            .get(&job_id)
            .ok_or_else(|| "Job not found".to_string())?;
        job.pause_flag.clone()
    };
    pause_flag.store(paused, std::sync::atomic::Ordering::SeqCst);
    let mut event = ProgressEvent::new("status", &job_id);
    event.step = Some(if paused {
        "paused".to_string()
    } else {
        "resumed".to_string()
    });
    emit_progress(sink, &event);
    Ok(())
}

async fn check_cancelled(state: &AppState, job_id: &str) -> bool {
    let jobs = state.active_jobs.lock().await;
    jobs.get(job_id)
        .map(|j| j.status == "cancelled")
        .unwrap_or(false)
}

fn prepare_native_depot(
    depot: &DepotRunConfig,
    depot_infos: &[DepotInfo],
) -> Result<(u32, u64, [u8; 32]), String> {
    let depot_id_u: u32 = depot
        .depot_id
        .parse()
        .map_err(|_| format!("invalid depot id '{}'", depot.depot_id))?;
    let manifest_id_u = depot
        .manifest_id
        .trim()
        .parse::<std::num::NonZeroU64>()
        .map_err(|_| format!("invalid manifest id '{}'", depot.manifest_id))?
        .get();
    let info = depot_infos
        .iter()
        .find(|d| d.depot_id.to_string() == depot.depot_id)
        .ok_or_else(|| format!("depot {} missing DepotInfo / key", depot.depot_id))?;
    let key_hex = info
        .depot_key
        .as_ref()
        .ok_or_else(|| format!("depot {} has no key", depot.depot_id))?;
    let key_bytes = hex::decode(key_hex.trim())
        .map_err(|e| format!("depot {} key hex invalid: {}", depot.depot_id, e))?;
    if key_bytes.len() != 32 {
        return Err(format!("depot {} key length != 32 bytes", depot.depot_id));
    }
    let mut depot_key = [0u8; 32];
    depot_key.copy_from_slice(&key_bytes);
    Ok((depot_id_u, manifest_id_u, depot_key))
}

fn manifest_can_help(error: &str) -> bool {
    let (stage, class) = diag::classify_pipeline_error(error);
    !crate::services::net::is_connection_problem(error)
        && matches!(
            (stage, class),
            (diag::Stage::ManifestCode | diag::Stage::ManifestFetch, diag::NOT_FOUND)
                | (diag::Stage::ManifestDecode, diag::DECODE)
                | (diag::Stage::SourceProbe, diag::NO_SOURCES)
        )
}

fn retryable_depot_error(error: &str) -> bool {
    let (stage, class) = diag::classify_pipeline_error(error);
    if matches!(class, diag::RATE_LIMITED | diag::UNAUTHORIZED | diag::CANCELLED)
        || matches!(stage, diag::Stage::Disk | diag::Stage::DepotKey)
    {
        return false;
    }
    crate::services::net::is_connection_problem(error)
        || matches!((stage, class),
            (diag::Stage::ManifestFetch, diag::SERVER_ERROR | diag::TIMEOUT)
            | (diag::Stage::CdnToken, diag::DISCOVERY | diag::NOT_FOUND | diag::TIMEOUT))
}

async fn run_native_pipeline(
    sink: &Sink,
    state: &AppState,
    app_id: &str,
    run_depots: &[DepotRunConfig],
    depot_infos: &[DepotInfo],
    work_dir: &Path,
    job_id: &str,
    mh_api_key: Option<&str>,
    depot_sources_list: &[String],
    is_hubcap: bool,
    source_first: bool,
    app_data_dir: &Path,
    chunk_concurrency: u32,
    update_mode: bool,
    trust_checkpoint: bool,
    repair: bool,
    merged: bool,
    max_retries: u32,
) -> Result<Vec<serde_json::Value>, String> {
    let app_id_u: u32 = app_id
        .parse()
        .map_err(|_| format!("invalid app id '{}'", app_id))?;
    let session = state.steam_session.clone();
    let mut results: Vec<serde_json::Value> = Vec::with_capacity(run_depots.len());

    let (cancel_flag, pause_flag) = {
        let mut jobs = state.active_jobs.lock().await;
        match jobs.get_mut(job_id) {
            Some(j) => {
                for depot in run_depots.iter().filter(|_| !merged) {
                    let folder = depot
                        .display_name
                        .as_deref()
                        .filter(|n| !n.trim().is_empty())
                        .map(|n| format!("{} - {}", sanitize_folder_segment(n), depot.depot_id))
                        .unwrap_or_else(|| depot.depot_id.clone());
                    let p = work_dir
                        .join("depots")
                        .join(&folder)
                        .to_string_lossy()
                        .to_string();
                    if !j.depot_dirs.contains(&p) {
                        j.depot_dirs.push(p);
                    }
                }
                (j.cancel_flag.clone(), j.pause_flag.clone())
            }
            None => (
                Arc::new(std::sync::atomic::AtomicBool::new(false)),
                Arc::new(std::sync::atomic::AtomicBool::new(false)),
            ),
        }
    };

    let mut rewritten: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut any_success = false;
    let mut connection_failures = 0usize;
    let max_retries = max_retries.min(10);
    for (idx, depot) in run_depots.iter().enumerate() {
        if check_cancelled(state, job_id).await {
            return Ok(results);
        }

        let (depot_id_u, manifest_id_u, depot_key) = match prepare_native_depot(depot, depot_infos) {
            Ok(prepared) => prepared,
            Err(e) => {
                let e = match session.key_error(&depot.depot_id) {
                    Some(reason) => account_key_error(&depot.depot_id, &reason),
                    None => e,
                };
                let mut err_event = ProgressEvent::new("error", job_id);
                err_event.localized(
                    format!(
                        "Native download failed for depot {}: {}",
                        depot.depot_id, e
                    ),
                    "events.nativeFailed",
                    serde_json::json!({ "depot": depot.depot_id, "error": e }),
                );
                err_event.depot_id = Some(depot.depot_id.clone());
                emit_progress(sink, &err_event);
                results.push(serde_json::json!({
                    "depotId": depot.depot_id,
                    "success": false,
                    "error": e,
                    "sourcesTried": Vec::<&str>::new(),
                }));
                continue;
            }
        };

        let installed = install_state::load(work_dir, &depot.depot_id);
        let overwritten_by_earlier = merged
            && installed.as_ref().is_some_and(|i| {
                i.files
                    .iter()
                    .any(|f| rewritten.contains(&install_state::normalize(f).to_lowercase()))
            });
        if update_mode
            && !repair
            && !overwritten_by_earlier
            && installed
                .as_ref()
                .is_some_and(|i| i.manifest_id == depot.manifest_id)
        {
            let mut event = ProgressEvent::new("status", job_id);
            event.step = Some("depot_up_to_date".to_string());
            event.depot_id = Some(depot.depot_id.clone());
            event.manifest_id = Some(depot.manifest_id.clone());
            event.localized(
                format!(
                    "Depot {} is already up to date (manifest {})",
                    depot.depot_id, depot.manifest_id
                ),
                "events.depotUpToDate",
                serde_json::json!({ "depot": depot.depot_id, "manifest": depot.manifest_id }),
            );
            emit_progress(sink, &event);
            let mut done = ProgressEvent::new("depot_complete", job_id);
            done.depot_id = Some(depot.depot_id.clone());
            done.current = Some(idx + 1);
            done.total = Some(run_depots.len());
            emit_progress(sink, &done);
            results.push(serde_json::json!({
                "depotId": depot.depot_id,
                "success": true,
                "filesWritten": 0,
                "bytesWritten": 0,
                "downloadedBytes": 0,
                "upToDate": true,
                "sourcesTried": Vec::<&str>::new(),
            }));
            any_success = true;
            continue;
        }

        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("running_downloader".to_string());
        event.depot_id = Some(depot.depot_id.clone());
        event.current = Some(idx + 1);
        event.total = Some(run_depots.len());
        event.command = Some(format!(
            "[native] depot {} manifest {}",
            depot.depot_id, depot.manifest_id
        ));
        event.key = Some("events.nativeStart".to_string());
        event.params = Some(serde_json::json!({ "depot": depot.depot_id, "manifest": depot.manifest_id }));
        emit_progress(sink, &event);

        let sink_cb = sink.clone();
        let depot_id_str = depot.depot_id.clone();
        let job_id_owned = job_id.to_string();
        let progress_cb = move |p: NativeDownloadProgress| {
            sink_cb.emit(
                DOWNLOAD_PROGRESS,
                serde_json::json!({
                    "type": "output",
                    "jobId": job_id_owned,
                    "depotId": depot_id_str,
                    "output": format!("{:.2}% depots/{}/", p.percent, p.depot_id),
                    "stream": "stdout",
                    "completedBytes": p.completed_bytes,
                    "totalBytes": p.total_bytes,
                    "networkBytes": p.network_bytes,
                    "skippedChunks": p.skipped_chunks,
                    "skippedBytes": p.skipped_bytes,
                    "completedChunks": p.completed_chunks,
                    "totalChunks": p.total_chunks,
                    "percent": p.percent,
                }),
            );
        };

        let depot_folder_name = depot
            .display_name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            .map(|n| format!("{} - {}", sanitize_folder_segment(n), depot.depot_id))
            .unwrap_or_else(|| depot.depot_id.clone());
        let depot_out = if merged {
            work_dir.to_path_buf()
        } else {
            work_dir.join("depots").join(&depot_folder_name)
        };
        if !merged {
            let mut jobs = state.active_jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                let p = depot_out.to_string_lossy().to_string();
                if !job.depot_dirs.contains(&p) {
                    job.depot_dirs.push(p);
                }
            }
        }

        let resume_opts = ResumeOptions {
            checkpoint: Some(work_dir.join(format!(".smd-depot-{}.resume.json", depot.depot_id))),
            manifest_id: depot.manifest_id.clone(),
            trust_checkpoint: trust_checkpoint && !update_mode,
        };
        let mut sources_tried: Vec<&'static str> = Vec::new();
        let mut no_fallback_left: Option<&'static str>;

        let mut attempt_no: u32 = 0;
        let attempt_outcome = loop {
        if cancel_flag.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(results);
        }
        attempt_no += 1;
        no_fallback_left = None;
        let manifest_already_on_disk = work_dir
            .join(format!("{}_{}.manifest", depot.depot_id, depot.manifest_id))
            .exists();
        let outcome = if manifest_already_on_disk {
            sources_tried.push(diag::SourceKind::Cached.as_str());
            emit_manifest_source(
                sink,
                job_id,
                &depot.depot_id,
                "cached",
                "Using cached manifest already on disk",
                "events.src.cached",
                serde_json::json!({}),
            );
            let path = work_dir.join(format!("{}_{}.manifest", depot.depot_id, depot.manifest_id));
            match tokio::fs::read(&path).await {
                Ok(bytes) => {
                    download_depot_from_local_manifest(
                        state.http_client.clone(),
                        session.clone(),
                        app_id_u,
                        depot_id_u,
                        depot_key,
                        bytes,
                        depot_out.clone(),
                        cancel_flag.clone(),
                        pause_flag.clone(),
                        progress_cb.clone(),
                        chunk_concurrency,
                        resume_opts.clone(),
                    )
                    .await
                }
                Err(e) => Err(format!("read cached manifest failed: {}", e)),
            }
        } else {
            let mut first_result = None;
            if source_first {
                let path = work_dir.join(format!("{}_{}.manifest", depot.depot_id, depot.manifest_id));
                let fetched = if is_hubcap {
                    sources_tried.push(diag::SourceKind::Hubcap.as_str());
                    emit_manifest_source(sink, job_id, &depot.depot_id, "hubcap_fallback", "Using the manifest from the Hubcap cache", "events.src.hubcapFirst", serde_json::json!({}));
                    hubcap_api::copy_cached_manifest(app_data_dir, app_id, &depot.depot_id, &depot.manifest_id, work_dir)
                        .await
                        .map(|_| path)
                } else {
                    sources_tried.push(diag::SourceKind::DepotSource.as_str());
                    emit_manifest_source(sink, job_id, &depot.depot_id, "depot_source_fallback", "Loading the manifest from the depot source", "events.src.depotSourceFirst", serde_json::json!({}));
                    depot_sources::download_manifest_file(&state.http_client, depot_sources_list, app_id, &depot.depot_id, &depot.manifest_id, work_dir).await
                };
                match fetched.and_then(|p| std::fs::read(&p).map_err(|e| format!("read manifest from disk failed: {}", e))) {
                    Ok(bytes) => {
                        let r = download_depot_from_local_manifest(
                            state.http_client.clone(),
                            session.clone(),
                            app_id_u,
                            depot_id_u,
                            depot_key,
                            bytes,
                            depot_out.clone(),
                            cancel_flag.clone(),
                            pause_flag.clone(),
                            progress_cb.clone(),
                            chunk_concurrency,
                            resume_opts.clone(),
                        )
                        .await;
                        let decided = !r.as_ref().is_err_and(|error| manifest_can_help(error));
                        if decided {
                            first_result = Some(r);
                        } else if let Err(e) = r {
                            emit_manifest_source(sink, job_id, &depot.depot_id, "steam", &format!("The source manifest did not work ({}). Fetching it directly from Steam.", e), "events.src.steamAfterSource", serde_json::json!({ "manifest": depot.manifest_id, "error": e }));
                        }
                    }
                    Err(e) => {
                        emit_manifest_source(sink, job_id, &depot.depot_id, "steam", &format!("The source has no manifest {} ({}). Fetching it directly from Steam.", depot.manifest_id, e), "events.src.steamAfterSource", serde_json::json!({ "manifest": depot.manifest_id, "error": e }));
                    }
                }
            }
            let mut steam_result = match first_result {
                Some(r) => r,
                None => {
                    sources_tried.push(diag::SourceKind::SteamDirect.as_str());
                    emit_manifest_source(
                        sink,
                        job_id,
                        &depot.depot_id,
                        "steam",
                        "Fetching manifest directly from Steam CDN",
                        "events.src.steam",
                        serde_json::json!({}),
                    );
                    download_depot_native(
                        state.http_client.clone(),
                        session.clone(),
                        app_id_u,
                        depot_id_u,
                        manifest_id_u,
                        depot_key,
                        depot_out.clone(),
                        cancel_flag.clone(),
                        pause_flag.clone(),
                        progress_cb.clone(),
                        chunk_concurrency,
                        resume_opts.clone(),
                    )
                    .await
                }
            };

            if let Some(steam_err) = steam_result.as_ref().err().filter(|e| !source_first && manifest_can_help(e)).cloned() {
                let mut source_attempt: Option<Result<std::path::PathBuf, String>> = None;

                if is_hubcap {
                    sources_tried.push(diag::SourceKind::Hubcap.as_str());
                    emit_manifest_source(
                        sink,
                        job_id,
                        &depot.depot_id,
                        "hubcap_fallback",
                        &format!("Steam direct failed ({}). Trying Hubcap cache.", steam_err),
                        "events.src.hubcap",
                        serde_json::json!({ "error": steam_err }),
                    );
                    let path =
                        work_dir.join(format!("{}_{}.manifest", depot.depot_id, depot.manifest_id));
                    source_attempt = Some(
                        hubcap_api::copy_cached_manifest(
                            app_data_dir,
                            app_id,
                            &depot.depot_id,
                            &depot.manifest_id,
                            work_dir,
                        )
                        .await
                        .map(|_| path),
                    );
                } else if !depot_sources_list.is_empty() {
                    sources_tried.push(diag::SourceKind::DepotSource.as_str());
                    emit_manifest_source(
                        sink,
                        job_id,
                        &depot.depot_id,
                        "depot_source_fallback",
                        &format!(
                            "Steam direct failed ({}). Falling back to configured manifest source.",
                            steam_err
                        ),
                        "events.src.depotSource",
                        serde_json::json!({ "error": steam_err }),
                    );
                    source_attempt = Some(
                        depot_sources::download_manifest_file(
                            &state.http_client,
                            depot_sources_list,
                            app_id,
                            &depot.depot_id,
                            &depot.manifest_id,
                            work_dir,
                        )
                        .await,
                    );
                }

                if let Some(result) = source_attempt {
                    match result {
                        Ok(path) => match tokio::fs::read(&path).await {
                            Ok(bytes) => {
                                let sink_cb3 = sink.clone();
                                let depot_id_str3 = depot.depot_id.clone();
                                let job_id_owned3 = job_id.to_string();
                                let progress_cb3 = move |p: NativeDownloadProgress| {
                                    sink_cb3.emit(
                                        DOWNLOAD_PROGRESS,
                                        serde_json::json!({
                                            "type": "output",
                                            "jobId": job_id_owned3,
                                            "depotId": depot_id_str3,
                                            "output": format!("{:.2}% depots/{}/", p.percent, p.depot_id),
                                            "stream": "stdout",
                                            "completedBytes": p.completed_bytes,
                                            "totalBytes": p.total_bytes,
                                            "networkBytes": p.network_bytes,
                                            "skippedChunks": p.skipped_chunks,
                                            "skippedBytes": p.skipped_bytes,
                                            "completedChunks": p.completed_chunks,
                                            "totalChunks": p.total_chunks,
                                            "percent": p.percent,
                                        }),
                                    );
                                };
                                steam_result = download_depot_from_local_manifest(
                                    state.http_client.clone(),
                                    session.clone(),
                                    app_id_u,
                                    depot_id_u,
                                    depot_key,
                                    bytes,
                                    depot_out.clone(),
                                    cancel_flag.clone(),
                                    pause_flag.clone(),
                                    progress_cb3,
                                    chunk_concurrency,
                                    resume_opts.clone(),
                                )
                                .await;
                            }
                            Err(e) => {
                                steam_result =
                                    Err(format!("read manifest from disk failed: {}", e));
                            }
                        },
                        Err(e) => {
                            steam_result = Err(format!("configured source failed: {}", e));
                        }
                    }
                }
            }

            if let Some(steam_err) = steam_result.as_ref().err().filter(|e| manifest_can_help(e)) {
                let key_opt = mh_api_key.filter(|k| !k.trim().is_empty());
                if key_opt.is_none() {
                    emit_manifest_source(
                        sink,
                        job_id,
                        &depot.depot_id,
                        "manifesthub_unavailable",
                        &format!(
                            "Manifest unavailable ({}). The optional ManifestHub fallback is not configured.",
                            steam_err
                        ),
                        "events.src.noKey",
                        serde_json::json!({ "error": steam_err }),
                    );
                    no_fallback_left = Some(if depot_sources_list.is_empty() {
                        "no manifest sources configured and No ManifestHub API key"
                    } else {
                        "No ManifestHub API key"
                    });
                }
                if let Some(key) = key_opt {
                    sources_tried.push(diag::SourceKind::ManifestHub.as_str());
                    emit_manifest_source(
                        sink,
                        job_id,
                        &depot.depot_id,
                        "manifesthub_fallback",
                        &format!(
                            "Previous sources failed ({}). Falling back to ManifestHub.",
                            steam_err
                        ),
                        "events.src.manifestHub",
                        serde_json::json!({ "error": steam_err }),
                    );
                    match manifest_hub_api::download_from_manifest_hub(
                        &state.http_client,
                        app_id,
                        &depot.depot_id,
                        &depot.manifest_id,
                        work_dir,
                        key,
                    )
                    .await
                    {
                        Ok(path) => match tokio::fs::read(&path).await {
                            Ok(bytes) => {
                                let sink_cb2 = sink.clone();
                                let depot_id_str2 = depot.depot_id.clone();
                                let job_id_owned2 = job_id.to_string();
                                let progress_cb2 = move |p: NativeDownloadProgress| {
                                    sink_cb2.emit(
                                        DOWNLOAD_PROGRESS,
                                        serde_json::json!({
                                            "type": "output",
                                            "jobId": job_id_owned2,
                                            "depotId": depot_id_str2,
                                            "output": format!("{:.2}% depots/{}/", p.percent, p.depot_id),
                                            "stream": "stdout",
                                            "completedBytes": p.completed_bytes,
                                            "totalBytes": p.total_bytes,
                                            "networkBytes": p.network_bytes,
                                            "skippedChunks": p.skipped_chunks,
                                            "skippedBytes": p.skipped_bytes,
                                            "completedChunks": p.completed_chunks,
                                            "totalChunks": p.total_chunks,
                                            "percent": p.percent,
                                        }),
                                    );
                                };
                                steam_result = download_depot_from_local_manifest(
                                    state.http_client.clone(),
                                    session.clone(),
                                    app_id_u,
                                    depot_id_u,
                                    depot_key,
                                    bytes,
                                    depot_out.clone(),
                                    cancel_flag.clone(),
                                    pause_flag.clone(),
                                    progress_cb2,
                                    chunk_concurrency,
                                    resume_opts.clone(),
                                )
                                .await;
                            }
                            Err(e) => {
                                steam_result =
                                    Err(format!("read MH manifest from disk failed: {}", e));
                            }
                        },
                        Err(e) => {
                            steam_result = Err(format!("ManifestHub fallback failed: {}", e));
                        }
                    }
                }
            }
            steam_result
        };
        let retry = match &outcome {
            Err(e) => attempt_no <= max_retries && retryable_depot_error(e),
            Ok(_) => false,
        };
        if !retry || check_cancelled(state, job_id).await {
            break outcome;
        }
        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("retrying_depot".to_string());
        event.depot_id = Some(depot.depot_id.clone());
        event.localized(
            format!(
                "Connection problem with depot {}, trying again ({}/{})",
                depot.depot_id, attempt_no, max_retries
            ),
            "events.depotRetry",
            serde_json::json!({ "depot": depot.depot_id, "attempt": attempt_no, "max": max_retries }),
        );
        emit_progress(sink, &event);
        for _ in 0..attempt_no * 10 {
            if cancel_flag.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(results);
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        };
        sources_tried.dedup();

        match attempt_outcome {
            Ok(outcome) => {
                let removed = finish_depot_install(
                    work_dir,
                    &depot_out,
                    &depot.depot_id,
                    &depot.manifest_id,
                    &depot_key,
                    installed.as_ref(),
                    &outcome.manifest_files,
                    update_mode,
                    merged,
                );
                if merged && outcome.files_written > 0 {
                    rewritten.extend(install_state::lower_set(&outcome.manifest_files));
                }
                if removed > 0 {
                    let mut event = ProgressEvent::new("status", job_id);
                    event.step = Some("removed_stale_files".to_string());
                    event.depot_id = Some(depot.depot_id.clone());
                    event.localized(
                        format!(
                            "Removed {} file(s) that are no longer part of depot {}",
                            removed, depot.depot_id
                        ),
                        "events.removedStale",
                        serde_json::json!({ "count": removed, "depot": depot.depot_id }),
                    );
                    emit_progress(sink, &event);
                }
                let mut done = ProgressEvent::new("depot_complete", job_id);
                done.depot_id = Some(depot.depot_id.clone());
                done.current = Some(idx + 1);
                done.total = Some(run_depots.len());
                emit_progress(sink, &done);
                any_success = true;
                connection_failures = 0;
                results.push(serde_json::json!({
                    "depotId": depot.depot_id,
                    "success": true,
                    "filesWritten": outcome.files_written,
                    "bytesWritten": outcome.bytes_written,
                    "downloadedBytes": outcome.downloaded_bytes,
                    "sourcesTried": sources_tried,
                }));
            }
            Err(e) => {
                let mut err_event = ProgressEvent::new("error", job_id);
                err_event.localized(
                    format!(
                        "Native download failed for depot {}: {}",
                        depot.depot_id, e
                    ),
                    "events.nativeFailed",
                    serde_json::json!({ "depot": depot.depot_id, "error": e.to_string() }),
                );
                err_event.depot_id = Some(depot.depot_id.clone());
                emit_progress(sink, &err_event);
                let connection_problem = crate::services::net::is_connection_problem(&e);
                let reported = match no_fallback_left {
                    Some(reason) => format!("{} ({})", reason, e),
                    None => e,
                };
                results.push(serde_json::json!({
                    "depotId": depot.depot_id,
                    "success": false,
                    "error": reported,
                    "sourcesTried": sources_tried,
                }));
                connection_failures = if connection_problem { connection_failures + 1 } else { 0 };
                let remaining = &run_depots[idx + 1..];
                if !any_success && connection_failures >= 2 && !remaining.is_empty() {
                    let mut event = ProgressEvent::new("error", job_id);
                    event.localized(
                        format!(
                            "No connection to Steam or any manifest source ({}). The remaining {} depot(s) were skipped. Check your internet connection, firewall, antivirus web protection, VPN or the proxy in the settings.",
                            reported,
                            remaining.len()
                        ),
                        "events.networkUnreachable",
                        serde_json::json!({ "reason": reported, "count": remaining.len() }),
                    );
                    emit_progress(sink, &event);
                    for skipped in remaining {
                        results.push(serde_json::json!({
                            "depotId": skipped.depot_id,
                            "success": false,
                            "error": "skipped: no connection",
                            "sourcesTried": Vec::<&str>::new(),
                        }));
                    }
                    break;
                }
            }
        }
    }

    Ok(results)
}

async fn record_dlc_choice(
    state: &AppState,
    config: &DownloadConfig,
    work_dir: &Path,
    installed_depots: &[String],
) {
    let Some(all_app_ids) = config.all_app_ids.as_ref() else {
        return;
    };
    let Ok(app_id) = config.app_id.parse::<u32>() else {
        return;
    };
    let meta = crate::services::steam_pics::fetch_depots_with_names(state.steam_session.clone(), app_id)
        .await
        .unwrap_or_default();
    let mut known_ids = all_app_ids.clone();
    if known_ids.iter().all(|id| *id == config.app_id) && config.include_dlc == Some(true) {
        if let Ok(info) = crate::services::steam_pics::fetch_dlc_info(state.steam_session.clone(), app_id, &[]).await {
            known_ids.extend(info.listed.iter().map(|id| id.to_string()));
        }
    }
    let mut chosen = crate::services::depot_select::chosen_dlcs(
        &meta,
        &config.app_id,
        &known_ids,
        installed_depots,
        config.include_dlc,
    );
    if config.update_target().is_some() {
        if let Some(previous) = install_state::load_dlc_choice(work_dir) {
            chosen.extend(previous);
            chosen.sort_by_key(|id| id.parse::<u64>().unwrap_or(u64::MAX));
            chosen.dedup();
        }
    }
    if let Err(e) = install_state::save_dlc_choice(work_dir, &chosen) {
        eprintln!("[Download] {}", e);
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_depot_install(
    work_dir: &Path,
    depot_out: &Path,
    depot_id: &str,
    manifest_id: &str,
    depot_key: &[u8; 32],
    installed: Option<&install_state::DepotInstall>,
    new_files: &[String],
    update_mode: bool,
    merged: bool,
) -> usize {
    let mut removed = 0;
    if update_mode {
        let old_manifests = install_state::other_manifest_files(work_dir, depot_id, manifest_id);
        let old_files: Vec<String> = match installed {
            Some(record) if record.manifest_id != manifest_id => record.files.clone(),
            Some(_) => Vec::new(),
            None => old_manifests
                .iter()
                .filter_map(|p| std::fs::read(p).ok())
                .filter_map(|bytes| crate::services::steam_manifest::decode_manifest(&bytes, depot_key).ok())
                .flat_map(|m| install_state::manifest_files(&m))
                .collect(),
        };
        let mut stale = install_state::stale_files(&old_files, new_files);
        if merged {
            stale = install_state::keep_shared(stale, &install_state::files_of_other_depots(work_dir, depot_id));
        }
        removed = install_state::remove_stale(depot_out, &stale);
        for old in old_manifests {
            let _ = std::fs::remove_file(old);
        }
    }
    let record = install_state::DepotInstall {
        depot_id: depot_id.to_string(),
        manifest_id: manifest_id.to_string(),
        files: new_files.to_vec(),
    };
    if let Err(e) = install_state::save(work_dir, &record) {
        eprintln!("[Download] {}", e);
    }
    removed
}

fn is_safe_game_root(path: &Path) -> bool {
    path.is_absolute() && path.components().count() >= 4 && path.to_string_lossy().len() >= 8
}

fn is_safe_depot_cleanup_path(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    let s = path.to_string_lossy();
    if s.trim().is_empty() || s.len() < 6 {
        return false;
    }
    if path.components().count() < 4 {
        return false;
    }
    let has_depot_segment = path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .map(|seg| seg == "depots" || seg == ".DepotDownloader")
            .unwrap_or(false)
    });
    has_depot_segment
}

fn sanitize_folder_segment(input: &str) -> String {
    let forbidden = ['/', '\\', ':', '*', '?', '"', '<', '>', '|', '\0'];
    let cleaned: String = input
        .chars()
        .map(|c| {
            if forbidden.contains(&c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').to_string();
    if trimmed.is_empty() {
        "depot".to_string()
    } else if trimmed.len() > 80 {
        trimmed
            .chars()
            .take(80)
            .collect::<String>()
            .trim()
            .to_string()
    } else {
        trimmed
    }
}

fn emit_manifest_source(
    sink: &Sink,
    job_id: &str,
    depot_id: &str,
    source: &str,
    note: &str,
    key: &str,
    params: serde_json::Value,
) {
    sink.emit(
        DOWNLOAD_PROGRESS,
        serde_json::json!({
            "type": "manifest_source",
            "jobId": job_id,
            "depotId": depot_id,
            "source": source,
            "message": note,
            "key": key,
            "params": params,
        }),
    );
}

pub fn base_download_dir(location: Option<&str>) -> PathBuf {
    resolve_download_dir(location).unwrap_or_else(|| {
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_else(|_| ".".to_string());
        PathBuf::from(home).join("Documents").join("SteamDownloads")
    })
}

fn resolve_download_dir(dir_path: Option<&str>) -> Option<PathBuf> {
    let path_str = dir_path?.trim();
    if path_str.is_empty() {
        return None;
    }

    let resolved = PathBuf::from(path_str);
    if !resolved.is_absolute() {
        return None;
    }
    if resolved.to_string_lossy().len() < 3 {
        return None;
    }

    Some(resolved)
}

#[cfg(test)]
mod native_depot_prepare_tests {
    use super::*;

    fn run(id: &str, manifest: &str) -> DepotRunConfig {
        DepotRunConfig {
            depot_id: id.to_string(),
            manifest_id: manifest.to_string(),
            display_name: None,
        }
    }

    fn info(id: u64, key: Option<&str>) -> DepotInfo {
        DepotInfo {
            depot_id: id,
            depot_key: key.map(str::to_string),
            manifest_id: None,
            size_bytes: None,
        }
    }

    #[test]
    fn retries_keep_the_original_failure_instead_of_asking_for_an_api_key() {
        for error in [
            "GetServersForSteamPipe failed: no response",
            "Steam CDN server discovery timed out",
            "no CDN servers returned by Steam",
            "Manifest not found: 481_77.manifest (HTTP 503 Service Unavailable)",
            "manifest CDN request failed: connection reset",
        ] {
            assert!(retryable_depot_error(error), "{error}");
            assert!(!manifest_can_help(error), "{error}");
        }
        for error in [
            "chunk decode failed: corrupt data",
            "write failed: disk full",
            "depot 481 has no key",
            "ManifestHub API error for depot 481: 429",
            "cancelled",
        ] {
            assert!(!retryable_depot_error(error), "{error}");
            assert!(!manifest_can_help(error), "{error}");
        }
        assert!(manifest_can_help("Manifest not found: 481_77.manifest (HTTP 404 Not Found)"));
    }

    #[test]
    fn only_count_depots_without_a_supplied_key() {
        let cfg: DownloadConfig = serde_json::from_value(serde_json::json!({
            "mainAppId":"10","selectedDepots":[
                {"depotId":"11","manifestId":"1","depotKey":"a"},
                {"depotId":"12","manifestId":"2","depotKey":"  "},
                {"depotId":"13","manifestId":"3"},
                {"depotId":"14","manifestId":"4"}
            ],
            "keyVdfKeys":{"12":"b","13":" "}
        })).unwrap();
        assert_eq!(cfg.keyless_bucket(), "2");
        assert_eq!(cfg.depots[1].input_key(cfg.key_vdf_keys.as_ref()), Some("b"));
        assert_eq!(depot_list_preview(&["1","2","3","4","5","6"]), "1, 2, 3, 4, 5, …");
    }

    #[test]
    fn validate_the_effective_manifest_before_starting_a_job() {
        let mut cfg: DownloadConfig = serde_json::from_value(serde_json::json!({
            "mainAppId":"10","selectedDepots":[{"depotId":"11","manifestId":"N/A"}]
        })).unwrap();
        let err = validate_download_ids(&cfg).unwrap_err();
        assert_eq!(diag::start_failure(&err)["fail_class"], "invalid_manifest_id");
        cfg.use_account = true;
        assert!(validate_download_ids(&cfg).is_ok());
        assert!(cfg.validate_manifests(false).is_err());
        cfg.depots[0].uploaded_manifest_path = Some("local.manifest".into());
        assert!(validate_download_ids(&cfg).is_err());
        cfg.depots[0].custom_manifest_id = Some(u64::MAX.to_string());
        assert!(validate_download_ids(&cfg).is_ok());
        cfg.use_account = false;
        assert!(validate_download_ids(&cfg).is_ok());
        cfg.depots[0].manifest_id = "123".into();
        for bad in ["0", "", "N/A", "18446744073709551616", "+12", "12/34"] {
            cfg.depots[0].custom_manifest_id = Some(bad.into());
            assert!(validate_download_ids(&cfg).is_err());
        }
    }

    #[test]
    fn reject_invalid_ids_before_filesystem_or_network_work() {
        for (app, depot) in [("0", "1"), ("1", "0"), ("1", "4294967296"), ("wrong", "1")] {
            let config: DownloadConfig = serde_json::from_value(serde_json::json!({
                "mainAppId":app, "selectedDepots":[{"depotId":depot,"manifestId":"1"}]
            })).unwrap();
            assert!(validate_download_ids(&config).is_err());
        }
        let config: DownloadConfig = serde_json::from_value(serde_json::json!({
            "mainAppId":"1", "selectedDepots":[], "telemetryJob":"0123456789abcdef"
        })).unwrap();
        assert!(validate_download_ids(&config).is_err());
        assert!(serde_json::to_value(config).unwrap().get("telemetryJob").is_none());
    }

    #[test]
    fn a_depot_without_key_is_an_error_for_that_depot_only() {
        let infos = vec![info(481, Some(&"ab".repeat(32))), info(482, None)];
        assert!(prepare_native_depot(&run("481", "1"), &infos).is_ok());
        let err = prepare_native_depot(&run("482", "2"), &infos).unwrap_err();
        assert!(err.contains("482"));
        assert!(prepare_native_depot(&run("483", "3"), &infos).is_err());
        assert!(prepare_native_depot(&run("481", "N/A"), &infos).is_err());
    }
}

#[cfg(test)]
mod update_install_tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("smd-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("depots/481/sub")).unwrap();
        dir
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn update_removes_files_dropped_by_the_new_version() {
        let work = tmp("update");
        let depot = work.join("depots/481");
        for f in ["game.exe", "sub/old.pak", "save.dat"] {
            std::fs::write(depot.join(f), b"x").unwrap();
        }
        std::fs::write(work.join("481_100.manifest"), b"old").unwrap();
        let old = install_state::DepotInstall {
            depot_id: "481".into(),
            manifest_id: "100".into(),
            files: s(&["game.exe", "sub/old.pak", "gone.bin"]),
        };
        let removed = finish_depot_install(
            &work,
            &depot,
            "481",
            "200",
            &[0u8; 32],
            Some(&old),
            &s(&["game.exe", "new.pak"]),
            true,
            false,
        );
        assert_eq!(removed, 1);
        assert!(depot.join("game.exe").exists());
        assert!(depot.join("save.dat").exists());
        assert!(!depot.join("sub").exists());
        assert!(!work.join("481_100.manifest").exists());
        let rec = install_state::load(&work, "481").unwrap();
        assert_eq!(rec.manifest_id, "200");
        assert_eq!(rec.files, s(&["game.exe", "new.pak"]));
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn a_normal_download_never_deletes_files() {
        let work = tmp("normal");
        let depot = work.join("depots/481");
        std::fs::write(depot.join("extra.txt"), b"x").unwrap();
        let old = install_state::DepotInstall {
            depot_id: "481".into(),
            manifest_id: "100".into(),
            files: s(&["extra.txt"]),
        };
        let removed = finish_depot_install(
            &work,
            &depot,
            "481",
            "200",
            &[0u8; 32],
            Some(&old),
            &s(&["game.exe"]),
            false,
            false,
        );
        assert_eq!(removed, 0);
        assert!(depot.join("extra.txt").exists());
        assert_eq!(install_state::load(&work, "481").unwrap().manifest_id, "200");
        let _ = std::fs::remove_dir_all(&work);
    }
    #[test]
    fn a_merged_update_keeps_files_another_depot_still_ships() {
        let work = tmp("merged");
        for f in ["content.pak", "shared.dat", "old.pak"] {
            std::fs::write(work.join(f), b"x").unwrap();
        }
        install_state::save(
            &work,
            &install_state::DepotInstall {
                depot_id: "482".into(),
                manifest_id: "1".into(),
                files: s(&["Shared.dat"]),
            },
        )
        .unwrap();
        let old = install_state::DepotInstall {
            depot_id: "481".into(),
            manifest_id: "100".into(),
            files: s(&["content.pak", "shared.dat", "old.pak"]),
        };
        let removed = finish_depot_install(
            &work,
            &work,
            "481",
            "200",
            &[0u8; 32],
            Some(&old),
            &s(&["content.pak"]),
            true,
            true,
        );
        assert_eq!(removed, 1);
        assert!(work.join("shared.dat").exists());
        assert!(!work.join("old.pak").exists());
        assert!(work.join("content.pak").exists());
        let _ = std::fs::remove_dir_all(&work);
    }
}
