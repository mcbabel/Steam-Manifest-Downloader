use chrono::Utc;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

const STEAMCMD_API: &str = "https://api.steamcmd.net/v1/info/";
const CACHE_TTL_SECONDS: i64 = 7 * 24 * 60 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DepotInfo {
    pub depot_id: String,
    #[serde(default)]
    pub dlc_app_id: Option<u32>,
    #[serde(default)]
    pub shared_install: bool,
    #[serde(default)]
    pub optional_dlc: bool,
    #[serde(default)]
    pub low_violence: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub oslist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub osarch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub download_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub manifest_gid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheFile {
    #[serde(default)]
    selection_metadata: bool,
    fetched_at: i64,
    depots: Vec<DepotInfo>,
}

fn cache_path(app_data_dir: &Path, app_id: &str) -> PathBuf {
    app_data_dir
        .join("depot_info_cache")
        .join(format!("{}.json", app_id))
}

async fn read_cache(path: &Path) -> Option<CacheFile> {
    let contents = tokio::fs::read_to_string(path).await.ok()?;
    serde_json::from_str(&contents).ok()
}

async fn write_cache(path: &Path, cache: &CacheFile) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("create cache dir: {}", e))?;
    }
    let json = serde_json::to_string(cache).map_err(|e| format!("serialize cache: {}", e))?;
    tokio::fs::write(path, json)
        .await
        .map_err(|e| format!("write cache: {}", e))
}

pub async fn fetch_depot_info(
    client: &Client,
    app_data_dir: &Path,
    app_id: &str,
) -> Result<Vec<DepotInfo>, String> {
    fetch_depot_info_inner(client, app_data_dir, app_id, false).await
}

impl From<DepotInfo> for super::steam_pics::DepotMetadata {
    fn from(info: DepotInfo) -> Self {
        let role = if info.shared_install {
            super::steam_pics::DepotRole::Redistributable
        } else {
            super::steam_pics::classify_role(info.dlc_app_id, &info.oslist, &info.language)
        };
        Self {
            depot_id: info.depot_id,
            name: None,
            dlc_app_id: info.dlc_app_id,
            oslist: info.oslist,
            osarch: info.osarch,
            language: info.language,
            manifest_gid: info.manifest_gid,
            manifest_size: info.size_bytes,
            role,
            low_violence: info.low_violence,
            optional_dlc: info.optional_dlc,
            shared_install: info.shared_install,
            package_exclusion: None,
        }
    }
}

pub async fn selection_metadata(
    state: &super::AppState,
    session: std::sync::Arc<super::steam_session::SteamSession>,
    app_data_dir: &Path,
    app_id: u32,
) -> Result<Vec<super::steam_pics::DepotMetadata>, String> {
    let mut depots = available_depots(session.clone(), app_data_dir, app_id).await?;
    super::steam_packages::annotate(state, session, app_id, &mut depots).await;
    Ok(depots)
}

async fn available_depots(
    session: std::sync::Arc<super::steam_session::SteamSession>,
    app_data_dir: &Path,
    app_id: u32,
) -> Result<Vec<super::steam_pics::DepotMetadata>, String> {
    let result = super::steam_pics::fetch_depots_with_names(session, app_id).await;
    if result.as_ref().is_ok_and(|list| !list.is_empty()) {
        return result;
    }
    let id = app_id.to_string();
    if let Some(cache) = read_cache(&cache_path(app_data_dir, &id)).await {
        let age = Utc::now().timestamp() - cache.fetched_at;
        if cache.selection_metadata && (0..CACHE_TTL_SECONDS).contains(&age) && !cache.depots.is_empty() {
            return Ok(cache.depots.into_iter().map(Into::into).collect());
        }
    }
    result
}

pub async fn fetch_depot_info_fresh(
    client: &Client,
    app_data_dir: &Path,
    app_id: &str,
) -> Result<Vec<DepotInfo>, String> {
    fetch_depot_info_inner(client, app_data_dir, app_id, true).await
}

async fn fetch_depot_info_inner(
    client: &Client,
    app_data_dir: &Path,
    app_id: &str,
    bypass_cache: bool,
) -> Result<Vec<DepotInfo>, String> {
    let cache_file = cache_path(app_data_dir, app_id);
    if !bypass_cache {
        if let Some(cached) = read_cache(&cache_file).await {
            let age = Utc::now().timestamp() - cached.fetched_at;
            if cached.selection_metadata && age >= 0 && age < CACHE_TTL_SECONDS {
                return Ok(cached.depots);
            }
        }
    }

    let url = format!("{}{}", STEAMCMD_API, app_id);
    let depots = fetch_depots(client, &url, app_id, bypass_cache).await?;
    let cache = CacheFile {
        selection_metadata: true,
        fetched_at: Utc::now().timestamp(),
        depots: depots.clone(),
    };
    let _ = write_cache(&cache_file, &cache).await;
    Ok(depots)
}

async fn fetch_depots(
    client: &Client,
    url: &str,
    app_id: &str,
    fresh: bool,
) -> Result<Vec<DepotInfo>, String> {
    let first = request_depots(client, url, app_id).await?;
    if let Some(depots) = first {
        return Ok(depots);
    }
    if fresh {
        tokio::time::sleep(Duration::from_millis(300)).await;
        if let Some(depots) = request_depots(client, url, app_id).await? {
            return Ok(depots);
        }
    }
    Err(format!(
        "No public depot data is available for app {}. Check the App ID or try again later.",
        app_id
    ))
}

async fn request_depots(
    client: &Client,
    url: &str,
    app_id: &str,
) -> Result<Option<Vec<DepotInfo>>, String> {
    let resp = client
        .get(url)
        .header("User-Agent", "SteamManifestDownloader")
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| {
            format!(
                "steamcmd API request failed: {}",
                crate::services::net::describe(&e)
            )
        })?;

    if !resp.status().is_success() {
        return Err(format!("steamcmd API returned HTTP {}", resp.status()));
    }

    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("steamcmd API returned invalid JSON: {}", e))?;

    Ok(parse_depots(&json, app_id))
}

fn parse_depots(json: &serde_json::Value, app_id: &str) -> Option<Vec<DepotInfo>> {
    let depots_obj = json["data"][app_id]["depots"].as_object()?;

    let mut depots = Vec::new();
    for (key, value) in depots_obj.iter() {
        if key.parse::<std::num::NonZeroU32>().is_err() || !value.is_object() {
            continue;
        }
        let config = &value["config"];
        let manifest = &value["manifests"]["public"];
        let gid = manifest.get("gid").unwrap_or(manifest);
        let manifest_gid = gid
            .as_str()
            .map(String::from)
            .or_else(|| gid.as_u64().map(|n| n.to_string()))
            .filter(|id| crate::services::steam_manifest::valid_id(id));
        let enabled = |value: &serde_json::Value| value == "1" || value == 1 || value == true;
        depots.push(DepotInfo {
            dlc_app_id: value["dlcappid"].as_str().and_then(|v| v.parse().ok())
                .or_else(|| value["dlcappid"].as_u64().and_then(|v| v.try_into().ok())),
            shared_install: enabled(&value["sharedinstall"]) || value.get("depotfromapp").is_some(),
            optional_dlc: enabled(&config["optionaldlc"]),
            low_violence: enabled(&config["lowviolence"]),
            depot_id: key.clone(),
            oslist: config["oslist"].as_str().map(String::from),
            osarch: config["osarch"].as_str().map(String::from),
            language: config["language"].as_str().map(String::from),
            size_bytes: manifest["size"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok()),
            download_bytes: manifest["download"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok()),
            manifest_gid,
        });
    }

    (!depots.is_empty()).then_some(depots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fallback_metadata_separates_shared_installers_and_dlc() {
        use super::super::depot_select::{recommend, prefs_from_settings};
        let response = json!({"data":{"30":{"depots":{
            "31":{}, "49":{},
            "67":{"sharedinstall":"1", "depotfromapp":"66","config":{"oslist":"windows"}},
            "95":{"dlcappid":"95"}
        }}}});
        let metadata: Vec<crate::services::steam_pics::DepotMetadata> = parse_depots(&response, "30").unwrap()
            .into_iter().map(Into::into).collect();
        let candidates: Vec<_> = metadata.iter().map(|m| m.depot_id.clone()).collect();
        let prefs = prefs_from_settings(&Default::default(), "de");
        let mut chosen = recommend(&metadata, &candidates, &prefs).selected;
        chosen.sort();
        assert_eq!(chosen, ["31", "49"]);
    }

    #[test]
    fn steamcmd_preserves_u64_ids_and_ignores_invalid_public_builds() {
        let response = json!({"data":{"10":{"depots":{
            "11":{"manifests":{"public":{"gid":u64::MAX}}},
            "12":{"manifests":{"public":"234"}},
            "13":{"manifests":{"public":{"gid":"0"}}},
            "14":{"manifests":{"public":{"gid":"18446744073709551616"}}},
            "branches":{}
        }}}});
        let depots = parse_depots(&response, "10").unwrap();
        assert_eq!(depots.len(), 4);
        let gid = |id| {
            depots
                .iter()
                .find(|d| d.depot_id == id)
                .unwrap()
                .manifest_gid
                .as_deref()
        };
        assert_eq!(gid("11"), Some("18446744073709551615"));
        assert_eq!(gid("12"), Some("234"));
        assert_eq!(gid("13"), None);
        assert_eq!(gid("14"), None);
        assert!(parse_depots(&response, "20").is_none());
        assert!(parse_depots(&json!({"data":{"10":{"depots":{"branches":{}}}}}), "10").is_none());
    }

    #[tokio::test]
    async fn fresh_lookup_retries_missing_depots_once() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for recover in [true, false] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                for attempt in 0..2 {
                    let (mut client, _) = listener.accept().await.unwrap();
                    let mut buf = [0; 1024];
                    assert!(client.read(&mut buf).await.unwrap() > 0);
                    let body = if recover && attempt == 1 {
                        r#"{"data":{"10":{"depots":{"11":{"manifests":{"public":"123"}}}}}}"#
                    } else {
                        r#"{"data":{"10":{}}}"#
                    };
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    client.write_all(reply.as_bytes()).await.unwrap();
                }
            });
            let client = Client::builder().no_proxy().build().unwrap();
            let result = fetch_depots(&client, &url, "10", true).await;
            if recover {
                assert_eq!(result.unwrap()[0].manifest_gid.as_deref(), Some("123"));
            } else {
                assert!(result.unwrap_err().starts_with("No public depot data"));
            }
            tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .unwrap()
                .unwrap();
        }
    }
}
