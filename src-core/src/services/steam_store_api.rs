use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameInfo {
    pub name: Option<String>,
    #[serde(rename = "headerImage")]
    pub header_image: Option<String>,
    #[serde(rename = "shortDescription")]
    pub short_description: Option<String>,
    #[serde(rename = "type")]
    pub app_type: Option<String>,
    #[serde(default)]
    pub dlc: Vec<u32>,
    #[serde(default)]
    pub packages: Vec<u32>,
    #[serde(rename = "drmNotice", default, skip_serializing_if = "Option::is_none")]
    pub drm_notice: Option<String>,
    #[serde(default)]
    pub denuvo: bool,
}

pub fn mentions_denuvo(drm_notice: &str) -> bool {
    drm_notice.to_ascii_lowercase().contains("denuvo")
}

const MAX_CACHE_SIZE: usize = 500;

pub async fn get_game_info(
    client: &reqwest::Client,
    cache: &Arc<Mutex<HashMap<String, serde_json::Value>>>,
    app_id: &str,
) -> Result<Option<GameInfo>, String> {
    let id = app_id.to_string();

    {
        let mut cache_lock = cache.lock().await;
        if cache_lock.len() > MAX_CACHE_SIZE {
            cache_lock.clear();
        }
        if let Some(cached) = cache_lock.get(&id) {
            let info: Option<GameInfo> = serde_json::from_value(cached.clone()).ok();
            return Ok(info);
        }
    }

    let url = format!(
        "https://store.steampowered.com/api/appdetails?appids={}",
        id
    );

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("[SteamAPI] Request failed for appId {}: {}", id, crate::services::net::describe(&e)))?;

    if !response.status().is_success() {
        return Ok(None);
    }

    let data: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("[SteamAPI] Failed to parse JSON for appId {}: {}", id, e))?;

    let app_data = match data.get(&id) {
        Some(entry) => {
            let success = entry.get("success").and_then(|v| v.as_bool()).unwrap_or(false);
            if !success {
                return Ok(None);
            }
            match entry.get("data") {
                Some(d) => d,
                None => return Ok(None),
            }
        }
        None => return Ok(None),
    };

    let info = GameInfo {
        name: app_data
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        header_image: app_data
            .get("header_image")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        short_description: app_data
            .get("short_description")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        app_type: app_data
            .get("type")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        packages: app_data["packages"].as_array().into_iter().flatten()
            .filter_map(|id| u32::try_from(id.as_u64()?).ok())
            .filter(|&id| id != 0)
            .collect(),
        dlc: app_data
            .get("dlc")
            .and_then(|v| v.as_array())
            .map(|ids| ids.iter().filter_map(|id| id.as_u64()).map(|id| id as u32).collect())
            .unwrap_or_default(),
        drm_notice: app_data
            .get("drm_notice")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        denuvo: app_data
            .get("drm_notice")
            .and_then(|v| v.as_str())
            .is_some_and(mentions_denuvo),
    };

    {
        let mut cache_lock = cache.lock().await;
        if let Ok(val) = serde_json::to_value(&info) {
            cache_lock.insert(id, val);
        }
    }

    Ok(Some(info))
}

pub const FOLDER_STYLES: [&str; 3] = ["", "underscore", "dash"];

pub fn game_folder_name(app_id: &str, name: Option<&str>, style: &str) -> String {
    let clean = name.map(sanitize_game_name).unwrap_or_default();
    let base = if clean.is_empty() { app_id.to_string() } else { format!("{} - {}", app_id, clean) };
    let sep = match style {
        "underscore" => '_',
        "dash" => '-',
        _ => return base,
    };
    let mut out = String::with_capacity(base.len());
    for part in base.split(' ').filter(|p| !p.is_empty() && *p != "-") {
        if !out.is_empty() {
            out.push(sep);
        }
        out.push_str(part);
    }
    out
}

pub fn sanitize_game_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        .collect();

    let mut result = String::new();
    let mut prev_space = false;
    for c in cleaned.chars() {
        if c.is_whitespace() {
            if !prev_space {
                result.push(' ');
                prev_space = true;
            }
        } else {
            result.push(c);
            prev_space = false;
        }
    }

    result = result.trim().to_string();
    result.trim_end_matches(|c: char| c == '.' || c == ' ').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_follow_the_style() {
        assert_eq!(game_folder_name("220", Some("Half-Life 2"), ""), "220 - Half-Life 2");
        assert_eq!(game_folder_name("220", Some("Half-Life 2"), "underscore"), "220_Half-Life_2");
        assert_eq!(game_folder_name("220", Some("Half-Life 2"), "dash"), "220-Half-Life-2");
        assert_eq!(game_folder_name("220", Some("A: B  C"), "underscore"), "220_A_B_C");
        assert_eq!(game_folder_name("220", None, "dash"), "220");
        assert_eq!(game_folder_name("220", Some("???"), ""), "220");
    }
}

#[cfg(test)]
mod denuvo_tests {
    use super::*;

    #[test]
    fn the_drm_notice_names_denuvo() {
        assert!(mentions_denuvo("Denuvo Anti-tamper"));
        assert!(mentions_denuvo("Incorporates 3rd-party DRM: DENUVO"));
        assert!(!mentions_denuvo("Requires 3rd-Party Account: EA app"));
        let info: GameInfo = serde_json::from_value(serde_json::json!({ "name": "x" })).unwrap();
        assert!(!info.denuvo && info.drm_notice.is_none());
    }
}
