use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

use crate::services::{depot_sources, diag};
use crate::services::hubcap_api;
use crate::services::ryuu_api;

pub const HUBCAP_REPO_NAME: &str = "Hubcap (hubcapmanifest.com)";
pub const RYUU_REPO_NAME: &str = "Ryuu (generator.ryuu.lol)";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoResult {
    pub repo: String,
    pub date: Option<String>,
    pub sha: Option<String>,
    #[serde(rename = "type")]
    pub source_type: String,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
    pub repos: Vec<RepoResult>,
    #[serde(rename = "sourceProbe", skip_serializing_if = "Option::is_none")]
    pub source_probe: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchIssue {
    pub title: &'static str,
    pub detail: &'static str,
    pub advice: &'static str,
}

impl SearchIssue {
    pub fn actions(self) -> &'static [(&'static str, &'static str)] {
        const SOURCES: (&str, &str) = ("sources", "search.manageSources");
        const UPLOAD: (&str, &str) = ("upload", "search.useUpload");
        const RETRY: (&str, &str) = ("retry", "advice.actions.retry");
        match self.advice {
            "search_no_results" => &[("edit", "search.checkId"), SOURCES, UPLOAD],
            "search_access_denied" | "no_sources" => &[SOURCES, RETRY, UPLOAD],
            _ => &[RETRY, SOURCES, UPLOAD],
        }
    }

    pub fn from_probe(probe: Option<&str>) -> Self {
        let (title, detail, advice) = match probe {
            Some("missing") => ("search.noResultsTitle", "search.noResultsText", "search_no_results"),
            Some("no_sources") => ("advice.no_sources.title", "advice.no_sources.text", "no_sources"),
            Some("unreachable:rate_limited") => ("advice.rate_limited.title", "advice.rate_limited.text", "rate_limited"),
            Some("unreachable:timeout") => ("search.timeoutTitle", "search.timeoutText", "search_timeout"),
            Some("unreachable:unauthorized") => ("search.accessDeniedTitle", "search.accessDeniedText", "search_access_denied"),
            _ => ("search.incompleteTitle", "search.incompleteText", "search_incomplete"),
        };
        Self { title, detail, advice }
    }
}

fn provider_failure(error: &str) -> &'static str {
    if let Some((_, status)) = error.split_once(" returned HTTP ") {
        if let Some(code) = status.split_whitespace().next().and_then(|v| v.parse().ok()) {
            return diag::classify_status(code);
        }
    }
    if error.contains("request failed") {
        diag::CONNECT
    } else if error.contains("not a valid zip") || error.contains("Failed to parse") {
        diag::DECODE
    } else {
        diag::UNKNOWN
    }
}

fn combined_probe(probe: depot_sources::ProbeOutcome, failures: &[&'static str]) -> String {
    use depot_sources::ProbeOutcome;
    let mut issue = match probe {
        ProbeOutcome::Found => return "found".into(),
        ProbeOutcome::Inconclusive(class) => Some(class),
        ProbeOutcome::Missing | ProbeOutcome::NoSources => None,
    };
    for &class in failures {
        if class != diag::NOT_FOUND {
            issue = Some(depot_sources::escalate(issue, class));
        }
    }
    match issue {
        Some(class) => format!("unreachable:{class}"),
        None if probe == ProbeOutcome::NoSources && failures.is_empty() => "no_sources".into(),
        None => "missing".into(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestWithKey {
    pub depot_id: String,
    pub manifest_id: String,
    pub filename: String,
    pub depot_key: Option<String>,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoManifests {
    pub manifests: Vec<ManifestWithKey>,
    pub has_key_vdf: bool,
    pub key_vdf_filename: Option<String>,
    pub lua_filename: Option<String>,
    pub files: Vec<String>,
    pub depot_keys: HashMap<String, String>,
}

pub async fn search_repos(
    client: &Client,
    sources: &[String],
    app_id: &str,
    ryuu_api_key: &str,
    hubcap_api_key: &str,
    app_data_dir: &Path,
) -> Result<SearchResult, String> {
    let mut found = Vec::new();
    let mut failures = Vec::new();

    if !ryuu_api_key.is_empty() {
        match ryuu_api::fetch_app_data(client, ryuu_api_key, app_data_dir, app_id).await {
            Ok(_) => {
                found.push(RepoResult {
                    repo: RYUU_REPO_NAME.to_string(),
                    date: None,
                    sha: None,
                    source_type: "ryuu".to_string(),
                    source: Some("Ryuu".to_string()),
                });
            }
            Err(e) => {
                failures.push(provider_failure(&e));
            }
        }
    }

    if !hubcap_api_key.is_empty() {
        match hubcap_api::fetch_app_data(client, hubcap_api_key, app_data_dir, app_id).await {
            Ok(_) => {
                found.push(RepoResult {
                    repo: HUBCAP_REPO_NAME.to_string(),
                    date: None,
                    sha: None,
                    source_type: "hubcap".to_string(),
                    source: Some("hubcap".to_string()),
                });
            }
            Err(e) => {
                failures.push(provider_failure(&e));
            }
        }
    }

    let probe = depot_sources::probe_app(client, sources, app_id).await;
    if probe == depot_sources::ProbeOutcome::Found {
        found.push(RepoResult {
            repo: "configured".into(),
            date: None,
            sha: None,
            source_type: "remote".into(),
            source: Some("remote".into()),
        });
    }
    let source_probe = if found.is_empty() {
        Some(combined_probe(probe, &failures))
    } else if sources.is_empty() {
        None
    } else {
        Some(combined_probe(probe, &[]))
    };
    Ok(SearchResult { repos: found, source_probe })
}

pub async fn get_repo_manifests(
    client: &Client,
    sources: &[String],
    app_id: &str,
    repo: &str,
    _sha: &str,
    ryuu_api_key: &str,
    hubcap_api_key: &str,
    app_data_dir: &Path,
) -> Result<RepoManifests, String> {
    let app_data = if repo == RYUU_REPO_NAME {
        ryuu_api::fetch_app_data(client, ryuu_api_key, app_data_dir, app_id).await?
    } else if repo == HUBCAP_REPO_NAME {
        hubcap_api::fetch_app_data(client, hubcap_api_key, app_data_dir, app_id).await?
    } else {
        depot_sources::get_app_data(client, sources, app_id).await?
    };

    let lua_filename = Some(format!("{}.lua", app_id));

    let mut files = Vec::new();
    if let Some(ref lua_file) = lua_filename {
        files.push(lua_file.clone());
    }
    if app_data.has_key_vdf {
        files.push("key.vdf".to_string());
    }

    let manifests_with_keys: Vec<ManifestWithKey> = app_data
        .manifests
        .into_iter()
        .map(|m| {
            let filename = format!("{}_{}.manifest", m.depot_id, m.manifest_id);
            files.push(filename.clone());
            ManifestWithKey {
                depot_id: m.depot_id,
                manifest_id: m.manifest_id,
                filename,
                depot_key: m.depot_key,
                size_bytes: m.size_bytes,
            }
        })
        .collect();

    let key_vdf_filename = if app_data.has_key_vdf {
        Some("key.vdf".to_string())
    } else {
        None
    };

    Ok(RepoManifests {
        manifests: manifests_with_keys,
        has_key_vdf: app_data.has_key_vdf,
        key_vdf_filename,
        lua_filename,
        files,
        depot_keys: app_data.depot_keys,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use depot_sources::ProbeOutcome::*;

    #[test]
    fn only_definitive_misses_show_the_missing_message() {
        assert_eq!(combined_probe(NoSources, &[]), "no_sources");
        assert_eq!(combined_probe(NoSources, &[diag::NOT_FOUND]), "missing");
        assert_eq!(combined_probe(Missing, &[diag::NOT_FOUND]), "missing");
        assert_eq!(combined_probe(Missing, &[diag::CONNECT]), "unreachable:connect");
        assert_eq!(combined_probe(Inconclusive(diag::SERVER_ERROR), &[diag::RATE_LIMITED]), "unreachable:rate_limited");
        assert_eq!(combined_probe(Found, &[diag::UNAUTHORIZED]), "found");
        assert_eq!(SearchIssue::from_probe(Some("missing")).advice, "search_no_results");
        for probe in [None, Some("unreachable:unknown"), Some("no_sources"), Some("unreachable:unauthorized")] {
            assert_ne!(SearchIssue::from_probe(probe).advice, "search_no_results");
        }
    }

    #[test]
    fn search_recovery_depends_on_the_probe_result() {
        for (probe, action) in [
            ("missing", "edit"),
            ("unreachable:timeout", "retry"),
            ("unreachable:unauthorized", "sources"),
            ("no_sources", "sources"),
        ] {
            let issue = SearchIssue::from_probe(Some(probe));
            assert_eq!(issue.actions()[0].0, action);
            assert!(issue.actions().iter().any(|(name, _)| *name == "upload"));
        }
    }

    #[test]
    fn provider_errors_use_only_fixed_labels() {
        assert_eq!(provider_failure("Hubcap returned HTTP 401 Unauthorized"), diag::UNAUTHORIZED);
        assert_eq!(provider_failure("Ryuu returned HTTP 404 Not Found"), diag::NOT_FOUND);
        assert_eq!(provider_failure("Ryuu returned HTTP 429 Too Many Requests"), diag::RATE_LIMITED);
        assert_eq!(provider_failure("Unexpected error with a private filename"), diag::UNKNOWN);
    }
}
