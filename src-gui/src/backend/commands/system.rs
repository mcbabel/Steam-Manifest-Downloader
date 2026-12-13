use crate::backend::{parse, plain, reply, Cx};

pub fn get_debug_log_path() -> Option<String> {
    smd_core::services::debug_log::log_path().map(|p| p.to_string_lossy().to_string())
}

pub async fn get_build_info(app: &Cx) -> serde_json::Value {
    let settings = Some(smd_core::services::settings::load_settings(&app.data_dir()).await);
    let diagnostic_id = settings
        .as_ref()
        .filter(|s| s.telemetry_consent == smd_core::services::settings::TelemetryConsent::Accepted)
        .map(|s| smd_core::services::telemetry::diagnostic_id(&s.installation_id))
        .filter(|id| !id.is_empty());
    let engine = settings.as_ref().map(|s| if s.use_native_downloader { "native" } else { "ddm" });
    let channel = option_env!("SMD_BUILD_CHANNEL").unwrap_or("dev-local");
    let git_sha = option_env!("SMD_GIT_SHA").unwrap_or("unknown");
    let build_date = option_env!("SMD_BUILD_DATE").unwrap_or("unknown");

    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };

    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "channel": channel,
        "gitSha": git_sha,
        "buildDate": build_date,
        "profile": profile,
        "targetOs": std::env::consts::OS,
        "targetArch": std::env::consts::ARCH,
        "package": smd_core::services::telemetry::package_kind(),
        "engine": engine,
        "ddmAvailable": smd_core::services::embedded_tools::AVAILABLE,
        "diagnosticId": diagnostic_id,
    })
}

pub async fn power_off_system(app: &Cx) -> Result<(), String> {
    app.end_session("shutdown", 3).await;
    tokio::task::spawn_blocking(smd_core::ops::system::power_off)
        .await
        .map_err(|e| e.to_string())?
}

pub fn check_free_space(download_dir: Option<String>, needed: u64) -> serde_json::Value {
    let base = smd_core::ops::download::base_download_dir(download_dir.as_deref());
    serde_json::to_value(smd_core::services::disk_space::check(&base, needed))
        .unwrap_or(serde_json::Value::Null)
}

pub async fn check_dotnet() -> Result<serde_json::Value, String> {
    serde_json::to_value(smd_core::ops::system::check_dotnet()).map_err(|e| e.to_string())
}

pub fn get_disk_space(path: &str) -> Result<smd_core::services::disk_space::DiskSpace, String> {
    smd_core::services::disk_space::info(std::path::Path::new(path))
        .ok_or_else(|| "Failed to get filesystem stats".to_string())
}

pub async fn remote_refresh(app: &Cx) -> Result<smd_core::services::remote::RemoteView, String> {
    let state = app.state();
    let dir = app.data_dir();
    Ok(smd_core::ops::system::remote_refresh(&state, &dir, env!("CARGO_PKG_VERSION"), "gui").await)
}

pub async fn connectivity_check(app: &Cx) -> Result<bool, String> {
    let state = app.state();
    Ok(smd_core::ops::system::connectivity_check(&state).await)
}

pub(crate) async fn dispatch(app: &Cx, name: &str, args: serde_json::Value) -> Option<Result<serde_json::Value, String>> {
    Some(match name {
        "get_debug_log_path" => plain(get_debug_log_path()),
        "get_build_info" => plain(get_build_info(app).await),
        "power_off_system" => reply(power_off_system(app).await),
        "check_free_space" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args { download_dir: Option<String>, needed: u64, }
            let a: Args = match parse(args) {
                Ok(a) => a,
                Err(e) => return Some(Err(e)),
            };
            plain(check_free_space(a.download_dir, a.needed))
        }
        "check_dotnet" => reply(check_dotnet().await),
        "get_disk_space" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args { path: String, }
            let a: Args = match parse(args) {
                Ok(a) => a,
                Err(e) => return Some(Err(e)),
            };
            reply(get_disk_space(&a.path))
        }
        "remote_refresh" => reply(remote_refresh(app).await),
        "connectivity_check" => reply(connectivity_check(app).await),
        _ => return None,
    })
}
