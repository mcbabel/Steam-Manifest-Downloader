mod account;
mod directory;
mod pipeline;
mod native;

use account::{account_key_error, prepare_account_download};
use pipeline::run_download_pipeline_inner;
use native::run_native_pipeline;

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
        self.manifest_problem(resolve_from_account).map_or(Ok(()), |(_, error)| Err(error))
    }

    pub fn manifest_problem(&self, resolve_from_account: bool) -> Option<(&str, String)> {
        self.depots.iter().find_map(|d| {
            validate_manifest_id(&d.depot_id, &d.manifest_id, d.custom_manifest_id.as_deref(),
                resolve_from_account && d.uploaded_manifest_path.is_none()).err().map(|error| (d.depot_id.as_str(), error))
        })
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
    mut config: DownloadConfig,
) -> Result<serde_json::Value, String> {
    crate::services::depot_select::unique_depots(&mut config.depots, |d| &d.depot_id);
    validate_download_ids(&config)?;

    let job_id = Uuid::new_v4().to_string();
    crate::dlog!(
        "ipc",
        "start_download(app_id={}, depots={}) -> job {}",
        config.app_id,
        config.depots.len(),
        job_id
    );

    let update_target = config.update_target();
    let base_dir = base_download_dir(config.download_location.as_deref());
    if update_target.is_none() {
        if !base_dir.is_absolute() {
            return Err("Download folder path is relative. Enter the full path to the folder.".into());
        }
        tokio::fs::create_dir_all(&base_dir).await.map_err(directory::explain)?;
    }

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
    let settings = crate::services::settings::load_settings(app_data_dir).await;
    let folder_style = config.folder_style.clone().unwrap_or(settings.folder_style);
    config.folder_style = Some(folder_style.clone());
    config.game_name = Some(game_name.clone().unwrap_or_default());
    config.header_image = header_image.clone();
    config.download_location = Some(base_dir.to_string_lossy().into_owned());
    config.like_steam.get_or_insert(settings.auto_select_depots);
    let folder_name = steam_store_api::game_folder_name(&config.app_id, game_name.as_deref(), &folder_style);

    let update = update_target.is_some();
    let (base_dir, folder_name) = match update_target {
        Some(target) => {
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
    let work_dir = download_dir.clone();
    let created_work_dir = tokio::task::spawn_blocking(move || directory::prepare(&work_dir, update))
        .await
        .map_err(|e| e.to_string())??;

    let started_at = chrono::Utc::now().to_rfc3339();
    let mut snapshot = serde_json::to_value(&config).map_err(|e| e.to_string())?;
    crate::services::config_secrets::strip(&mut snapshot);
    let recovery = history::HistoryEntry {
        id: job_id.clone(),
        app_id: config.app_id.clone(),
        game_name: game_name.clone(),
        header_image: header_image.clone(),
        depot_count: config.depots.len(),
        depots_downloaded: 0,
        status: "cancelled_resumable".into(),
        download_dir: download_dir.to_string_lossy().into_owned(),
        started_at: started_at.clone(),
        completed_at: None,
        source_repo: None,
        depot_ids: config.depots.iter().map(|d| d.depot_id.clone()).collect(),
        resume_payload: Some(snapshot.clone()),
        size_bytes: None,
    };
    let data = app_data_dir.to_owned();
    let pending = tokio::task::spawn_blocking(move || history::recovery::Pending::start(&data, recovery))
        .await.map_err(|e| e.to_string())?
        .map_err(|e| format!("Could not save download recovery data: {e}"))?;

    {
        let mut jobs = state.active_jobs.lock().await;
        jobs.insert(
            job_id.clone(),
            JobInfo {
                status: "running".to_string(),
                child_pid: None,
                depot_dirs: Vec::new(),
                cancel_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                transfer: Default::default(),
                pause_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                config_snapshot: Some(snapshot),
                started_at: Some(started_at),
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
                    let mut details = diag::failure(&e, diag::Stage::Unknown);
                    if let Some(job) = active_jobs.lock().await.get(&job_id_clone) {
                        job.transfer.append(&mut details);
                    }
                    event.diag = Some(details);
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

        pending.finish();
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

pub async fn cancel_download(
    sink: &Sink,
    state: &AppState,
    app_data_dir: &Path,
    job_id: String,
) -> Result<(), String> {
    cancel_inner(sink, state, app_data_dir, job_id, CancelMode::Interactive).await
}

pub async fn cancel_before_exit(
    sink: &Sink,
    state: &AppState,
    app_data_dir: &Path,
    job_id: String,
) -> Result<(), String> {
    cancel_inner(sink, state, app_data_dir, job_id, CancelMode::BeforeExit).await
}

pub async fn interrupt_download(
    sink: &Sink,
    state: &AppState,
    app_data_dir: &Path,
    job_id: String,
) -> Result<(), String> {
    cancel_inner(sink, state, app_data_dir, job_id, CancelMode::Interrupted).await
}

enum CancelMode {
    Interactive,
    BeforeExit,
    Interrupted,
}

async fn cancel_inner(
    sink: &Sink,
    state: &AppState,
    app_data_dir: &Path,
    job_id: String,
    mode: CancelMode,
) -> Result<(), String> {
    crate::dlog!("ipc", "cancel_download({}) entry", job_id);
    let (
        depot_dirs,
        transfer,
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
            job.transfer.clone(),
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

    transfer.end();
    cancel_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    depot_runner::kill_job(state, &job_id).await;

    let is_update = snapshot
        .as_ref()
        .and_then(|p| p.get("updateDir"))
        .and_then(|v| v.as_str())
        .is_some_and(|d| !d.trim().is_empty());
    let keep_files = matches!(mode, CancelMode::Interrupted) || is_update
        || crate::services::settings::load_settings(app_data_dir)
            .await
            .cancel_keep_files;

    let mut event = ProgressEvent::new("cancelled", &job_id);
    event.step = Some(if keep_files {
        "cancelled_kept".to_string()
    } else {
        "cancelled_cleanup".to_string()
    });
    let mut details = serde_json::json!({
        "outcome": diag::Outcome::Cancelled.as_str(),
        "keep_files": keep_files,
    });
    transfer.append(&mut details);
    event.diag = Some(details);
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
    } else {
        history::recovery::cancelled(app_data_dir, &job_id);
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

    if game_root.is_none() && depot_dirs_final.is_empty() {
        return Ok(());
    }
    let cleanup = async move {
        tokio::time::sleep(tokio::time::Duration::from_millis(2500)).await;
        if let Some(root) = game_root {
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
        } else {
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
        }
    };
    if matches!(mode, CancelMode::BeforeExit) {
        cleanup.await;
    } else {
        tokio::spawn(cleanup);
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
        job.transfer.pause(paused);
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
    if let Some(path) = location.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(path);
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join("Documents").join("SteamDownloads")
}

#[cfg(test)]
mod tests;
