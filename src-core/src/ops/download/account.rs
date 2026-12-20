use super::*;

pub(super) async fn prepare_account_download(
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

pub(super) fn account_key_error(depot: &str, reason: &str) -> String {
    format!("Steam gave your account no key for depot {}: {}", depot, reason)
}
