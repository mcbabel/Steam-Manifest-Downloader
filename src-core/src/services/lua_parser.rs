use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DepotInfo {
    pub depot_id: u64,
    pub depot_key: Option<String>,
    pub manifest_id: Option<String>,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LuaParseResult {
    pub main_app_id: Option<u64>,
    pub depots: Vec<DepotInfo>,
    #[serde(default)]
    pub all_app_ids: Vec<u64>,
}

fn add_app_id_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r#"(?i)\baddappid\s*\(\s*([0-9]+)(?:\s*,\s*[0-9]+\s*,\s*(?:"([a-f0-9]+)"|'([a-f0-9]+)'))?\s*\)"#)
            .expect("addappid pattern is a valid regex")
    })
}

fn set_manifest_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r#"(?i)\bsetManifestid\s*\(\s*([0-9]+)\s*,\s*(?:"([0-9]+)"|'([0-9]+)'|([0-9]+))\s*(?:,\s*([0-9]+)?[^)]*)?\)"#)
            .expect("setManifestid pattern is a valid regex")
    })
}

pub fn parse_lua_file(content: &str) -> Result<LuaParseResult, String> {
    let mut result = LuaParseResult {
        main_app_id: None,
        depots: Vec::new(),
        all_app_ids: Vec::new(),
    };

    let mut depot_map: HashMap<u64, DepotInfo> = HashMap::new();
    let mut seen_app_ids: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();

    for cap in add_app_id_pattern().captures_iter(content) {
        let id: u64 = match cap[1].parse() {
            Ok(n) => n,
            Err(_) => continue,
        };
        let key = cap.get(2).or_else(|| cap.get(3));

        if let Some(key) = key {
            let depot_key = key.as_str().to_string();
            depot_map
                .entry(id)
                .and_modify(|d| d.depot_key = Some(depot_key.clone()))
                .or_insert(DepotInfo {
                    depot_id: id,
                    depot_key: Some(depot_key),
                    manifest_id: None,
                    size_bytes: None,
                });
        } else {
            if seen_app_ids.insert(id) {
                result.all_app_ids.push(id);
            }
            if result.main_app_id.is_none() {
                result.main_app_id = Some(id);
            }
        }
    }

    for cap in set_manifest_pattern().captures_iter(content) {
        let depot_id: u64 = match cap[1].parse() {
            Ok(n) => n,
            Err(_) => continue,
        };
        let Some(id) = (2..=4).find_map(|i| cap.get(i)) else {
            continue;
        };
        let manifest_id = id.as_str().to_string();
        let size_bytes = cap.get(5).and_then(|m| m.as_str().parse::<u64>().ok());

        depot_map
            .entry(depot_id)
            .and_modify(|d| {
                d.manifest_id = Some(manifest_id.clone());
                if size_bytes.is_some() {
                    d.size_bytes = size_bytes;
                }
            })
            .or_insert(DepotInfo {
                depot_id,
                depot_key: None,
                manifest_id: Some(manifest_id),
                size_bytes,
            });
    }

    result.depots = depot_map.into_values().collect();

    if result.main_app_id.is_none() && !result.depots.is_empty() {
        result.main_app_id = result.depots.iter().map(|d| d.depot_id).min();
    }

    if result.main_app_id.is_none() && result.depots.is_empty() {
        return Err(
            "The file does not contain any recognised entries. Expected at least one addappid(...) or setManifestid(...) call."
                .to_string(),
        );
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lua_import_preserves_exact_ids_and_optional_sizes() {
        let data = parse_lua_file(
            r#"
            addappid ( 10 )
            addappid ( 11, 1, 'aabb' )
            setManifestid ( 11,  "18446744073709551615", 321 )
            setmanifestid(12, '123', 45)
            SetManifestId(13, 9007199254740993)
            setmanifestid(14, 12.5)
            setmanifestid(15, "123')
            unsetmanifestid(16, 345)
        "#,
        )
        .unwrap();
        assert_eq!(data.main_app_id, Some(10));
        assert_eq!(data.depots.len(), 3);
        let depot = |id| data.depots.iter().find(|d| d.depot_id == id).unwrap();
        assert_eq!(depot(11).depot_key.as_deref(), Some("aabb"));
        assert_eq!(
            depot(11).manifest_id.as_deref(),
            Some("18446744073709551615")
        );
        assert_eq!(depot(11).size_bytes, Some(321));
        assert_eq!(depot(12).manifest_id.as_deref(), Some("123"));
        assert_eq!(depot(12).size_bytes, Some(45));
        assert_eq!(depot(13).manifest_id.as_deref(), Some("9007199254740993"));
    }
}
