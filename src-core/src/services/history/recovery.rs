use super::{History, HistoryEntry};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const DIRECTORY: &str = "active-downloads";

pub(crate) struct Pending {
    path: PathBuf,
    file: File,
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_: &Path) -> io::Result<()> {
    Ok(())
}

pub(super) fn write_json(path: &Path, value: &impl serde::Serialize, lock: bool) -> io::Result<File> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    if lock {
        tmp.as_file().try_lock().map_err(io::Error::from)?;
    }
    tmp.write_all(&serde_json::to_vec_pretty(value)?)?;
    tmp.as_file().sync_all()?;
    let file = tmp.persist(path)?;
    sync_directory(dir)?;
    Ok(file)
}

impl Pending {
    pub(crate) fn start(dir: &Path, mut entry: HistoryEntry) -> io::Result<Self> {
        if let Some(payload) = entry.resume_payload.as_mut() {
            crate::services::config_secrets::strip(payload);
        }
        let path = dir.join(DIRECTORY).join(format!("{}.json", entry.id));
        let file = write_json(&path, &entry, true)?;
        Ok(Self { path, file })
    }

    pub(crate) fn finish(self) {
        let _ = fs::remove_file(&self.path);
        drop(self.file);
    }
}

pub(crate) fn cancelled(dir: &Path, job_id: &str) {
    if uuid::Uuid::parse_str(job_id).is_ok() {
        let _ = fs::remove_file(dir.join(DIRECTORY).join(format!("{job_id}.json")));
    }
}

pub(super) fn recover(dir: &Path, history: &mut History) -> Vec<Pending> {
    let Ok(items) = fs::read_dir(dir.join(DIRECTORY)) else {
        return Vec::new();
    };
    let mut pending = Vec::new();
    for item in items.flatten() {
        let path = item.path();
        if path.extension().is_none_or(|ext| ext != "json") || !item.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let Ok(file) = File::options().read(true).write(true).open(&path) else {
            continue;
        };
        if file.try_lock().is_err() {
            continue;
        }
        let Ok(mut entry) = serde_json::from_reader::<_, HistoryEntry>(&file) else {
            continue;
        };
        if path.file_stem().and_then(|v| v.to_str()) != Some(&entry.id)
            || entry.status != "cancelled_resumable"
            || entry.resume_payload.is_none()
        {
            continue;
        }
        pending.push(Pending { path, file });
        if history.entries.iter().any(|e| {
            e.id == entry.id
                || (e.app_id == entry.app_id
                    && e.download_dir == entry.download_dir
                    && e.started_at >= entry.started_at
                    && matches!(
                        e.status.as_str(),
                        "complete" | "partial" | "cancelled_resumable" | "cancelled"
                    ))
        }) {
            continue;
        }
        entry.completed_at = None;
        super::insert(history, entry);
    }
    pending
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::history::{add_entry, load_history};
    use serde_json::json;

    fn sample(id: &str) -> HistoryEntry {
        HistoryEntry {
            id: id.into(),
            app_id: "480".into(),
            game_name: Some("Test".into()),
            header_image: None,
            depot_count: 1,
            depots_downloaded: 0,
            status: "cancelled_resumable".into(),
            download_dir: "test-game".into(),
            started_at: "2026-01-02T03:04:05Z".into(),
            completed_at: None,
            source_repo: None,
            depot_ids: vec!["481".into()],
            resume_payload: Some(json!({
                "mainAppId":"480", "selectedDepots":[{"depotId":"481","manifestId":"123"}],
                "manifestHubApiKey":"private-hub", "branchPassword":"private-branch", "likeSteam":true
            })),
            size_bytes: None,
        }
    }

    #[tokio::test]
    async fn only_recovers_unlocked_jobs_once_and_strips_credentials() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let live = Pending::start(dir, sample("live")).unwrap();
        let path = live.path.clone();
        assert!(load_history(dir).await.entries.is_empty());
        drop(live);
        assert!(!fs::read_to_string(&path).unwrap().contains("private-"));
        let (a, b) = tokio::join!(load_history(dir), load_history(dir));
        assert_eq!(a.entries.len(), 1);
        assert_eq!(b.entries.len(), 1);
        assert!(!path.exists());
        let entry = &a.entries[0];
        let payload = entry.resume_payload.as_ref().unwrap();
        assert_eq!(entry.status, "cancelled_resumable");
        assert_eq!(payload["selectedDepots"][0]["manifestId"], "123");
        assert_eq!(payload["likeSteam"], true);
        assert!(payload.get("branchPassword").is_none());
        assert!(payload.get("manifestHubApiKey").is_none());
        assert_eq!(load_history(dir).await.entries.len(), 1);
        let mut done = sample("done");
        done.status = "complete".into();
        done.resume_payload = None;
        done.size_bytes = Some(42);
        add_entry(dir, done).await.unwrap();
        let list = load_history(dir).await.entries;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].status, "complete");
    }

    #[tokio::test]
    async fn normal_exit_and_manual_cancel_do_not_reappear_as_interrupted() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        Pending::start(dir, sample("finished")).unwrap().finish();
        let id = uuid::Uuid::new_v4().to_string();
        let live = Pending::start(dir, sample(&id)).unwrap();
        cancelled(dir, &id);
        drop(live);
        assert!(load_history(dir).await.entries.is_empty());
    }

    #[tokio::test]
    async fn a_second_interruption_replaces_the_prior_resume_record_but_keeps_other_games() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut old = sample("first");
        old.started_at = "2026-01-01T00:00:00Z".into();
        let mut other = sample("other");
        other.download_dir = "another-folder".into();
        add_entry(dir, old).await.unwrap();
        add_entry(dir, other).await.unwrap();
        drop(Pending::start(dir, sample("second")).unwrap());
        let history = load_history(dir).await;
        assert_eq!(history.entries.len(), 2);
        assert_eq!(history.entries[0].id, "second");
        assert_eq!(history.entries[1].id, "other");
    }
}
