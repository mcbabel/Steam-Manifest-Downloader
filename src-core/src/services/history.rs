use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::fs;

pub(crate) mod recovery;

const MAX_HISTORY_ENTRIES: usize = 100;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub app_id: String,
    pub game_name: Option<String>,
    pub header_image: Option<String>,
    pub depot_count: usize,
    pub depots_downloaded: usize,
    pub status: String,
    pub download_dir: String,
    pub started_at: String,
    pub completed_at: Option<String>,
    pub source_repo: Option<String>,
    #[serde(default)]
    pub depot_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_payload: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct History {
    pub entries: Vec<HistoryEntry>,
}

fn history_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("history.json")
}

fn transact(dir: &Path, edit: impl FnOnce(&mut History) -> bool) -> Result<History, String> {
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create history directory: {e}"))?;
    let lock = fs::File::options().create(true).truncate(false).read(true).write(true)
        .open(dir.join("history.lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let path = history_path(dir);
    let mut history: History = match fs::read(&path) {
        Ok(content) => serde_json::from_slice(&content).map_err(|e| format!("Failed to read history: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => History::default(),
        Err(e) => return Err(e.to_string()),
    };
    let pending = recovery::recover(dir, &mut history);
    let mut changed = !pending.is_empty();
    for entry in &mut history.entries {
        if let Some(payload) = entry.resume_payload.as_mut() {
            changed |= crate::services::config_secrets::strip(payload);
        }
    }
    if edit(&mut history) || changed {
        recovery::write_json(&path, &history, false).map_err(|e| format!("Failed to write history file: {e}"))?;
        for entry in pending {
            entry.finish();
        }
    }
    Ok(history)
}

async fn update(dir: &Path, edit: impl FnOnce(&mut History) -> bool + Send + 'static) -> Result<History, String> {
    let dir = dir.to_owned();
    tokio::task::spawn_blocking(move || transact(&dir, edit)).await.map_err(|e| e.to_string())?
}

pub async fn load_history(app_data_dir: &Path) -> History {
    update(app_data_dir, |_| false).await.unwrap_or_default()
}

pub fn supersedes_resumable(entry: &HistoryEntry, old: &HistoryEntry) -> bool {
    if old.status != "cancelled_resumable" {
        return false;
    }
    if !matches!(entry.status.as_str(), "complete" | "partial" | "cancelled_resumable" | "cancelled") {
        return false;
    }
    old.app_id == entry.app_id && old.download_dir == entry.download_dir
}

pub fn supersedes_same_install(entry: &HistoryEntry, old: &HistoryEntry) -> bool {
    if entry.status != "complete" && entry.status != "partial" {
        return false;
    }
    !entry.download_dir.is_empty()
        && old.app_id == entry.app_id
        && old.download_dir == entry.download_dir
}

fn folder_size(dir: &Path) -> Option<u64> {
    if !dir.is_dir() {
        return None;
    }
    let total = walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum();
    Some(total)
}

fn wants_size(entry: &HistoryEntry) -> bool {
    entry.size_bytes.is_none()
        && (entry.status == "complete" || entry.status == "partial")
        && !entry.download_dir.is_empty()
}

async fn measure(dir: &str) -> Option<u64> {
    let dir = PathBuf::from(dir);
    tokio::task::spawn_blocking(move || folder_size(&dir))
        .await
        .ok()
        .flatten()
}

pub async fn fill_missing_sizes(app_data_dir: &Path) -> History {
    let mut history = load_history(app_data_dir).await;
    let mut sizes = std::collections::HashMap::new();
    for entry in history.entries.iter_mut().filter(|e| wants_size(e)) {
        if let Some(size) = measure(&entry.download_dir).await {
            entry.size_bytes = Some(size);
            sizes.insert(entry.id.clone(), size);
        }
    }
    if sizes.is_empty() {
        return history;
    }
    update(app_data_dir, move |current| {
        for entry in &mut current.entries {
            if let Some(size) = sizes.get(&entry.id) {
                entry.size_bytes = Some(*size);
            }
        }
        true
    }).await.unwrap_or(history)
}

fn insert(history: &mut History, mut entry: HistoryEntry) {
    if let Some(payload) = entry.resume_payload.as_mut() {
        crate::services::config_secrets::strip(payload);
    }
    history.entries.retain(|old| {
        !supersedes_same_install(&entry, old) && !supersedes_resumable(&entry, old)
    });
    history.entries.insert(0, entry);
    history.entries.truncate(MAX_HISTORY_ENTRIES);
}

pub async fn add_entry(app_data_dir: &Path, mut entry: HistoryEntry) -> Result<(), String> {
    if wants_size(&entry) {
        entry.size_bytes = measure(&entry.download_dir).await;
    }
    update(app_data_dir, move |history| {
        insert(history, entry);
        true
    }).await.map(|_| ())
}

pub async fn remove_entry(app_data_dir: &Path, entry_id: &str) -> Result<(), String> {
    let id = entry_id.to_owned();
    update(app_data_dir, move |history| {
        history.entries.retain(|e| e.id != id);
        true
    }).await.map(|_| ())
}

pub async fn clear(app_data_dir: &Path) -> Result<(), String> {
    update(app_data_dir, |history| {
        history.entries.clear();
        true
    }).await.map(|_| ())
}

#[cfg(test)]
mod supersede_tests {
    use super::*;

    fn entry(status: &str, app: &str, dir: &str) -> HistoryEntry {
        HistoryEntry {
            id: format!("{}-{}-{}", status, app, dir),
            app_id: app.to_string(),
            game_name: None,
            header_image: None,
            depot_count: 1,
            depots_downloaded: 1,
            status: status.to_string(),
            download_dir: dir.to_string(),
            started_at: String::new(),
            completed_at: None,
            source_repo: None,
            depot_ids: vec![],
            resume_payload: None,
            size_bytes: None,
        }
    }

    #[test]
    fn finishing_a_download_clears_its_stale_resumable_entry() {
        let done = entry("complete", "730", "/games/730");
        let stale = entry("cancelled_resumable", "730", "/games/730");
        assert!(supersedes_resumable(&done, &stale));
    }

    #[test]
    fn a_partial_run_also_supersedes_it() {
        let partial = entry("partial", "730", "/games/730");
        let stale = entry("cancelled_resumable", "730", "/games/730");
        assert!(supersedes_resumable(&partial, &stale));
    }

    #[test]
    fn a_resumable_entry_for_another_game_survives() {
        let done = entry("complete", "730", "/games/730");
        let other = entry("cancelled_resumable", "440", "/games/440");
        assert!(!supersedes_resumable(&done, &other));
    }

    #[test]
    fn the_same_game_in_a_different_folder_survives() {
        let done = entry("complete", "730", "/games/730");
        let elsewhere = entry("cancelled_resumable", "730", "/other/730");
        assert!(!supersedes_resumable(&done, &elsewhere));
    }

    #[test]
    fn a_failed_run_does_not_discard_a_resumable_entry() {
        let failed = entry("failed", "730", "/games/730");
        let stale = entry("cancelled_resumable", "730", "/games/730");
        assert!(!supersedes_resumable(&failed, &stale));
    }

    #[test]
    fn completed_entries_are_never_discarded() {
        let done = entry("complete", "730", "/games/730");
        let older_done = entry("complete", "730", "/games/730");
        assert!(!supersedes_resumable(&done, &older_done));
    }

    #[test]
    fn an_update_of_the_same_folder_replaces_the_old_entry() {
        let done = entry("complete", "480", "/g/480");
        let older_done = entry("complete", "480", "/g/480");
        assert!(supersedes_same_install(&done, &older_done));
        assert!(!supersedes_same_install(&done, &entry("complete", "480", "/other/480")));
        assert!(!supersedes_same_install(&entry("failed", "480", "/g/480"), &older_done));
    }
}
