use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use futures::stream::{FuturesUnordered, StreamExt};
use reqwest::Client;
use sha1::{Digest, Sha1};
use tokio::fs;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{Mutex, Semaphore};

use crate::services::cdn_servers;
use crate::services::manifest_code_provider::fetch_manifest_request_code_external;
use crate::services::steam_cdn;
use crate::services::steam_chunks::decode_chunk;
use crate::services::steam_manifest::{decode_manifest, DecodedManifest};
use crate::services::steam_session::{
    discover_cdn_servers, fetch_cdn_auth_token, fetch_manifest_request_code, CdnServer,
    SteamSession,
};

const CHUNK_RETRY_COUNT: usize = 8;

pub const DEFAULT_CHUNK_CONCURRENCY: u32 = 16;
pub const MAX_CHUNK_CONCURRENCY: u32 = 64;

fn effective_chunk_concurrency(setting: u32) -> usize {
    setting.clamp(1, MAX_CHUNK_CONCURRENCY) as usize
}

type FileLocks = Arc<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>>;

async fn file_lock_for(locks: &FileLocks, path: &Path) -> Arc<Mutex<()>> {
    let mut guard = locks.lock().await;
    if let Some(existing) = guard.get(path) {
        return existing.clone();
    }
    let lock = Arc::new(Mutex::new(()));
    guard.insert(path.to_path_buf(), lock.clone());
    lock
}

#[derive(Clone, Debug)]
pub struct NativeDownloadProgress {
    pub depot_id: u32,
    pub total_chunks: u64,
    pub completed_chunks: u64,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    pub network_bytes: u64,
    pub skipped_chunks: u64,
    pub skipped_bytes: u64,
    pub percent: f64,
}

pub struct NativeDownloadOutcome {
    pub files_written: usize,
    pub bytes_written: u64,
    pub downloaded_bytes: u64,
    pub manifest_files: Vec<String>,
}

pub const RESUME_MARGIN: u64 = 64;
const CHECKPOINT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

#[derive(Clone, Debug, Default)]
pub struct ResumeOptions {
    pub checkpoint: Option<PathBuf>,
    pub manifest_id: String,
    pub trust_checkpoint: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Checkpoint {
    manifest_id: String,
    total_chunks: u64,
    watermark: u64,
}

fn load_checkpoint(path: &Path, manifest_id: &str, total_chunks: u64) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    let cp: Checkpoint = serde_json::from_slice(&bytes).ok()?;
    (cp.manifest_id == manifest_id && cp.total_chunks == total_chunks)
        .then_some(cp.watermark.min(total_chunks))
}

fn trusted_end(watermark: u64) -> u64 {
    watermark.saturating_sub(RESUME_MARGIN)
}

struct CheckpointTracker {
    path: Option<PathBuf>,
    manifest_id: String,
    done: Vec<bool>,
    watermark: u64,
    saved_watermark: u64,
    last_save: Instant,
}

impl CheckpointTracker {
    fn new(path: Option<PathBuf>, manifest_id: String, total_chunks: u64) -> Self {
        Self {
            path,
            manifest_id,
            done: vec![false; total_chunks as usize],
            watermark: 0,
            saved_watermark: 0,
            last_save: Instant::now(),
        }
    }

    fn mark(&mut self, index: u64) {
        if let Some(slot) = self.done.get_mut(index as usize) {
            *slot = true;
        }
        while self.done.get(self.watermark as usize).copied().unwrap_or(false) {
            self.watermark += 1;
        }
        if self.watermark > self.saved_watermark
            && self.last_save.elapsed() >= CHECKPOINT_INTERVAL
        {
            self.save();
        }
    }

    fn save(&mut self) {
        let Some(path) = &self.path else {
            return;
        };
        let cp = Checkpoint {
            manifest_id: self.manifest_id.clone(),
            total_chunks: self.done.len() as u64,
            watermark: self.watermark,
        };
        let Ok(json) = serde_json::to_vec(&cp) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() && std::fs::rename(&tmp, path).is_ok() {
            self.saved_watermark = self.watermark;
        }
        self.last_save = Instant::now();
    }
}

pub async fn download_depot_native(
    http: Client,
    session: Arc<SteamSession>,
    app_id: u32,
    depot_id: u32,
    manifest_id: u64,
    depot_key: [u8; 32],
    out_dir: PathBuf,
    cancel: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    progress: impl Fn(NativeDownloadProgress) + Send + Sync + 'static,
    chunk_concurrency: u32,
    resume: ResumeOptions,
) -> Result<NativeDownloadOutcome, String> {
    let pool = Arc::new(ServerPool::discover(session.clone(), app_id).await?);
    if cancel.load(Ordering::SeqCst) {
        return Err("cancelled".to_string());
    }

    let request_code = resolve_manifest_request_code(
        &http,
        session.clone(),
        app_id,
        depot_id,
        manifest_id,
    )
    .await?;

    if cancel.load(Ordering::SeqCst) {
        return Err("cancelled".to_string());
    }

    let manifest = fetch_manifest_with_fallback(
        &http,
        &pool.servers,
        session.clone(),
        app_id,
        depot_id,
        manifest_id,
        request_code,
        &depot_key,
    )
    .await?;

    download_chunks_from_manifest(
        http,
        session,
        pool,
        app_id,
        depot_id,
        depot_key,
        manifest,
        out_dir,
        cancel,
        pause,
        progress,
        chunk_concurrency,
        resume,
    )
    .await
}

pub async fn download_depot_from_local_manifest(
    http: Client,
    session: Arc<SteamSession>,
    app_id: u32,
    depot_id: u32,
    depot_key: [u8; 32],
    manifest_bytes: Vec<u8>,
    out_dir: PathBuf,
    cancel: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    progress: impl Fn(NativeDownloadProgress) + Send + Sync + 'static,
    chunk_concurrency: u32,
    resume: ResumeOptions,
) -> Result<NativeDownloadOutcome, String> {
    let pool = Arc::new(ServerPool::discover(session.clone(), app_id).await?);
    let manifest = decode_manifest(&manifest_bytes, &depot_key)?;
    download_chunks_from_manifest(
        http,
        session,
        pool,
        app_id,
        depot_id,
        depot_key,
        manifest,
        out_dir,
        cancel,
        pause,
        progress,
        chunk_concurrency,
        resume,
    )
    .await
}

async fn download_chunks_from_manifest(
    http: Client,
    session: Arc<SteamSession>,
    pool: Arc<ServerPool>,
    app_id: u32,
    depot_id: u32,
    depot_key: [u8; 32],
    manifest: DecodedManifest,
    out_dir: PathBuf,
    cancel: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    progress: impl Fn(NativeDownloadProgress) + Send + Sync + 'static,
    chunk_concurrency: u32,
    resume: ResumeOptions,
) -> Result<NativeDownloadOutcome, String> {
    crate::dlog!(
        "native",
        "depot {} download_chunks_with_manifest: pre-creating file structure",
        depot_id
    );
    if cancel.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    let existing_files = pre_create_files(&manifest, &out_dir, resume.trust_checkpoint).await?;
    let manifest_files = crate::services::install_state::manifest_files(&manifest);

    let total_chunks: u64 = manifest
        .payload
        .mappings
        .iter()
        .map(|m| m.chunks.len() as u64)
        .sum();
    let total_bytes: u64 = manifest
        .payload
        .mappings
        .iter()
        .flat_map(|m| m.chunks.iter())
        .map(|c| c.cb_original.unwrap_or(0) as u64)
        .sum();
    crate::dlog!(
        "native",
        "depot {} manifest decoded: {} chunks, {:.2} GiB total uncompressed",
        depot_id,
        total_chunks,
        total_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
    );

    let progress = Arc::new(progress);
    let completed_chunks = Arc::new(Mutex::new(0u64));
    let completed_bytes = Arc::new(Mutex::new(0u64));
    let network_bytes = Arc::new(Mutex::new(0u64));
    let skipped_chunks = Arc::new(Mutex::new(0u64));
    let skipped_bytes = Arc::new(Mutex::new(0u64));
    let network_limit = effective_chunk_concurrency(chunk_concurrency);
    let semaphore = Arc::new(Semaphore::new(network_limit * 2));
    let network_slots = Arc::new(Semaphore::new(network_limit));
    let file_locks: FileLocks = Arc::new(Mutex::new(HashMap::new()));
    let token_cache: Arc<Mutex<HashMap<String, Option<String>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let last_emit_ms = Arc::new(AtomicU64::new(0));
    let start_instant = Instant::now();

    let indexed: Vec<(PathBuf, u64)> = manifest
        .payload
        .mappings
        .iter()
        .filter(|m| m.flags.unwrap_or(0) & 0x40 == 0)
        .filter_map(|m| m.filename.as_ref().map(|rel| (m, rel)))
        .flat_map(|(m, rel)| {
            let file_path = out_dir.join(sanitise_relative_path(rel));
            m.chunks
                .iter()
                .filter(|c| c.sha.is_some())
                .map(move |c| (file_path.clone(), c.cb_original.unwrap_or(0) as u64))
        })
        .collect();
    let indexed_total = indexed.len() as u64;
    let watermark = if resume.trust_checkpoint {
        resume
            .checkpoint
            .as_deref()
            .and_then(|p| load_checkpoint(p, &resume.manifest_id, indexed_total))
    } else {
        None
    };
    let trusted_until = watermark.map(trusted_end).unwrap_or(0);
    let verify_range = watermark.map(|w| (trusted_until, w.saturating_add(RESUME_MARGIN)));
    let tracker = Arc::new(std::sync::Mutex::new(CheckpointTracker::new(
        resume.checkpoint.clone(),
        resume.manifest_id.clone(),
        indexed_total,
    )));
    let trusted: Arc<Vec<bool>> = Arc::new(
        indexed
            .iter()
            .enumerate()
            .map(|(i, (path, _))| (i as u64) < trusted_until && existing_files.contains(path))
            .collect(),
    );
    let (trusted_count, trusted_bytes) = indexed
        .iter()
        .zip(trusted.iter())
        .filter(|(_, ok)| **ok)
        .fold((0u64, 0u64), |(n, b), ((_, len), _)| (n + 1, b + len));
    if trusted_count > 0 {
        {
            let mut t = tracker.lock().unwrap_or_else(|e| e.into_inner());
            for (i, ok) in trusted.iter().enumerate() {
                if *ok {
                    t.mark(i as u64);
                }
            }
        }
        *completed_chunks.lock().await = trusted_count;
        *completed_bytes.lock().await = trusted_bytes;
        *skipped_chunks.lock().await = trusted_count;
        *skipped_bytes.lock().await = trusted_bytes;
        crate::dlog!(
            "native",
            "depot {} resuming from checkpoint: {} of {} chunks trusted",
            depot_id,
            trusted_count,
            indexed_total
        );
        progress(NativeDownloadProgress {
            depot_id,
            total_chunks,
            completed_chunks: trusted_count,
            total_bytes,
            completed_bytes: trusted_bytes,
            network_bytes: 0,
            skipped_chunks: trusted_count,
            skipped_bytes: trusted_bytes,
            percent: if total_bytes > 0 {
                trusted_bytes as f64 * 100.0 / total_bytes as f64
            } else {
                0.0
            },
        });
    }

    let verified_chunks = run_verify_phase(
        &manifest,
        &out_dir,
        depot_id,
        total_chunks,
        total_bytes,
        cancel.clone(),
        progress.clone(),
        completed_chunks.clone(),
        completed_bytes.clone(),
        skipped_chunks.clone(),
        skipped_bytes.clone(),
        last_emit_ms.clone(),
        start_instant,
        verify_range,
    )
    .await;
    crate::dlog!(
        "native",
        "depot {} verify phase done: {} chunks pre-validated",
        depot_id,
        verified_chunks.len()
    );

    let mut tasks = tokio::task::JoinSet::new();
    let mut next_index: u64 = 0;
    for mapping in &manifest.payload.mappings {
        let Some(relative_path) = mapping.filename.clone() else {
            continue;
        };
        if mapping.flags.unwrap_or(0) & 0x40 != 0 {
            continue;
        }
        let file_path = out_dir.join(sanitise_relative_path(&relative_path));

        for chunk in &mapping.chunks {
            let Some(sha) = chunk.sha.as_ref() else {
                continue;
            };
            let index = next_index;
            next_index += 1;
            let tracker = tracker.clone();
            if trusted.get(index as usize).copied().unwrap_or(false) {
                let file_path = file_path.clone();
                let bytes = chunk.cb_original.unwrap_or(0) as u64;
                tasks.spawn(async move {
                    Ok(ChunkOutcome {
                        file_path,
                        bytes_written: bytes,
                        network_bytes: 0,
                        from_cache: true,
                        pre_accounted: true,
                    })
                });
                continue;
            }
            let chunk_meta = ChunkJob {
                sha: sha.clone(),
                offset: chunk.offset.unwrap_or(0),
                cb_original: chunk.cb_original.unwrap_or(0),
                cb_compressed: chunk.cb_compressed.unwrap_or(0),
                file_path: file_path.clone(),
            };
            let http = http.clone();
            let session = session.clone();
            let pool = pool.clone();
            let depot_key = depot_key;
            let progress = progress.clone();
            let completed_chunks = completed_chunks.clone();
            let completed_bytes = completed_bytes.clone();
            let network_bytes = network_bytes.clone();
            let skipped_chunks = skipped_chunks.clone();
            let skipped_bytes = skipped_bytes.clone();
            let permit = semaphore.clone();
            let network_slots = network_slots.clone();
            let file_locks = file_locks.clone();
            let token_cache = token_cache.clone();
            let cancel = cancel.clone();
            let pause = pause.clone();
            let last_emit_ms = last_emit_ms.clone();
            let verified_chunks = verified_chunks.clone();

            if cancel.load(Ordering::SeqCst) {
                break;
            }

            tasks.spawn(async move {
                if cancel.load(Ordering::SeqCst) {
                    return Err("cancelled".to_string());
                }
                if verified_chunks.contains(&chunk_key(
                    &chunk_meta.file_path,
                    chunk_meta.offset,
                    &chunk_meta.sha,
                )) {
                    tracker
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .mark(index);
                    return Ok(ChunkOutcome {
                        file_path: chunk_meta.file_path,
                        bytes_written: chunk_meta.cb_original as u64,
                        network_bytes: 0,
                        from_cache: true,
                        pre_accounted: true,
                    });
                }
                let _permit = permit.acquire_owned().await;
                if cancel.load(Ordering::SeqCst) {
                    return Err("cancelled".to_string());
                }
                let expected_bytes = if chunk_meta.cb_compressed > 0 {
                    chunk_meta.cb_compressed
                } else {
                    chunk_meta.cb_original
                } as u64;
                crate::services::speed_limit::throttle(expected_bytes, &cancel).await?;
                while pause.load(Ordering::SeqCst) {
                    if cancel.load(Ordering::SeqCst) {
                        return Err("cancelled".to_string());
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
                let res = process_chunk(
                    http,
                    session,
                    network_slots,
                    &pool,
                    index as usize,
                    app_id,
                    depot_id,
                    &depot_key,
                    chunk_meta,
                    token_cache,
                    file_locks,
                )
                .await;
                if res.is_ok() {
                    tracker
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .mark(index);
                }
                if let Ok(ref outcome) = res {
                    let (cc_val, cb_val, nb_val) = if outcome.pre_accounted {
                        let cc_val = *completed_chunks.lock().await;
                        let cb_val = *completed_bytes.lock().await;
                        let nb_val = *network_bytes.lock().await;
                        (cc_val, cb_val, nb_val)
                    } else {
                        let mut cc = completed_chunks.lock().await;
                        *cc += 1;
                        let cc_val = *cc;
                        drop(cc);
                        let mut cb = completed_bytes.lock().await;
                        *cb += outcome.bytes_written;
                        let cb_val = *cb;
                        drop(cb);
                        let mut nb = network_bytes.lock().await;
                        *nb += outcome.network_bytes;
                        let nb_val = *nb;
                        drop(nb);
                        if outcome.from_cache {
                            let mut sc = skipped_chunks.lock().await;
                            *sc += 1;
                            let mut sb = skipped_bytes.lock().await;
                            *sb += outcome.bytes_written;
                        }
                        (cc_val, cb_val, nb_val)
                    };

                    let elapsed_ms = start_instant.elapsed().as_millis() as u64;
                    let last = last_emit_ms.load(Ordering::Relaxed);
                    let is_final = cc_val == total_chunks;
                    let should_emit = is_final
                        || elapsed_ms.saturating_sub(last) >= 150
                            && last_emit_ms
                                .compare_exchange(
                                    last,
                                    elapsed_ms,
                                    Ordering::Relaxed,
                                    Ordering::Relaxed,
                                )
                                .is_ok();

                    if should_emit {
                        let skipped_chunks_val = *skipped_chunks.lock().await;
                        let skipped_bytes_val = *skipped_bytes.lock().await;
                        let percent = if total_bytes > 0 {
                            (cb_val as f64) * 100.0 / (total_bytes as f64)
                        } else {
                            0.0
                        };
                        progress(NativeDownloadProgress {
                            depot_id,
                            total_chunks,
                            completed_chunks: cc_val,
                            total_bytes,
                            completed_bytes: cb_val,
                            network_bytes: nb_val,
                            skipped_chunks: skipped_chunks_val,
                            skipped_bytes: skipped_bytes_val,
                            percent,
                        });
                    }
                }
                res
            });
        }
    }

    crate::dlog!(
        "native",
        "depot {} chunk task queue built; awaiting completion",
        depot_id
    );

    let mut files_written_unique = std::collections::HashSet::new();
    let mut bytes_written = 0u64;
    let mut downloaded_bytes = 0u64;
    while let Some(joined) = tasks.join_next().await {
        let chunk_outcome = match joined
            .map_err(|e| format!("chunk task join failed: {}", e))
            .and_then(|r| r)
        {
            Ok(outcome) => outcome,
            Err(e) => {
                tasks.shutdown().await;
                tracker.lock().unwrap_or_else(|e| e.into_inner()).save();
                return Err(e);
            }
        };
        bytes_written += chunk_outcome.bytes_written;
        if !chunk_outcome.from_cache && !chunk_outcome.pre_accounted {
            downloaded_bytes += chunk_outcome.bytes_written;
        }
        files_written_unique.insert(chunk_outcome.file_path);
    }
    if cancel.load(Ordering::SeqCst) {
        tracker.lock().unwrap_or_else(|e| e.into_inner()).save();
        return Err("cancelled".into());
    }
    if let Some(path) = &resume.checkpoint {
        let _ = std::fs::remove_file(path);
    }

    crate::dlog!(
        "native",
        "depot {} chunks complete: {} files touched, {} bytes written",
        depot_id,
        files_written_unique.len(),
        bytes_written
    );

    Ok(NativeDownloadOutcome {
        files_written: files_written_unique.len(),
        bytes_written,
        downloaded_bytes,
        manifest_files,
    })
}

struct ChunkJob {
    sha: Vec<u8>,
    offset: u64,
    cb_original: u32,
    cb_compressed: u32,
    file_path: PathBuf,
}

struct ChunkOutcome {
    file_path: PathBuf,
    bytes_written: u64,
    network_bytes: u64,
    from_cache: bool,
    pre_accounted: bool,
}

async fn process_chunk(
    http: Client,
    session: Arc<SteamSession>,
    network_slots: Arc<Semaphore>,
    pool: &ServerPool,
    slot: usize,
    app_id: u32,
    depot_id: u32,
    depot_key: &[u8; 32],
    job: ChunkJob,
    token_cache: Arc<Mutex<HashMap<String, Option<String>>>>,
    file_locks: FileLocks,
) -> Result<ChunkOutcome, String> {
    let sha_hex = hex::encode(&job.sha);

    let mut last_err: Option<String> = None;
    let mut hard_errors = 0;
    for attempt in 0..CHUNK_RETRY_COUNT {
        if attempt > 0 {
            let delay_ms = chunk_retry_backoff_ms(attempt);
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
        }
        let slot_permit = network_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| format!("chunk scheduler closed: {}", e))?;
        let server_idx = pool.pick(slot, attempt);
        let server = &pool.servers[server_idx];
        let token = get_or_fetch_token(
            &token_cache,
            session.clone(),
            &server.host,
            app_id,
            depot_id,
        )
        .await;
        let encrypted = match steam_cdn::fetch_encrypted_chunk(
            &http,
            &server.host,
            depot_id,
            &sha_hex,
            token.as_deref(),
            server.use_https(),
        )
        .await
        {
            Ok(b) if b.len() as u32 == job.cb_compressed || job.cb_compressed == 0 => b,
            Ok(b) => {
                pool.failed(server_idx);
                last_err = Some(format!(
                    "chunk size mismatch: got {} bytes, expected {}",
                    b.len(),
                    job.cb_compressed
                ));
                continue;
            }
            Err(e) => {
                pool.failed(server_idx);
                if is_hard_chunk_error(&e) {
                    hard_errors += 1;
                    if hard_errors > 1 || pool.servers.len() < 2 {
                        return Err(e);
                    }
                }
                last_err = Some(e);
                continue;
            }
        };
        drop(slot_permit);
        let network_bytes = encrypted.len() as u64;

        let key = *depot_key;
        let expected_sha = job.sha.clone();
        let cb_original = job.cb_original;
        let checked = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
            let decoded = decode_chunk(&encrypted, &key, cb_original).map_err(|e| format!("chunk decode failed: {}", e))?;
            let actual_sha = Sha1::digest(&decoded).to_vec();
            if actual_sha != expected_sha {
                return Err(format!("chunk SHA mismatch: got {} expected {}", hex::encode(&actual_sha), hex::encode(&expected_sha)));
            }
            Ok(decoded)
        })
        .await
        .map_err(|e| format!("chunk decode task failed: {}", e))?;
        let decoded = match checked {
            Ok(d) => d,
            Err(e) => {
                pool.failed(server_idx);
                last_err = Some(e);
                continue;
            }
        };
        pool.worked(server_idx);

        if let Some(parent) = job.file_path.parent() {
            fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("create dir failed: {}", e))?;
        }
        let write_lock = file_lock_for(&file_locks, &job.file_path).await;
        let _held = write_lock.lock().await;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .open(&job.file_path)
            .await
            .map_err(|e| format!("open file failed: {}", e))?;
        let _ = file
            .seek(std::io::SeekFrom::Start(job.offset))
            .await
            .map_err(|e| format!("seek failed: {}", e))?;
        file.write_all(&decoded)
            .await
            .map_err(|e| format!("write failed: {}", e))?;

        return Ok(ChunkOutcome {
            file_path: job.file_path,
            bytes_written: decoded.len() as u64,
            network_bytes,
            from_cache: false,
            pre_accounted: false,
        });
    }
    Err(last_err.unwrap_or_else(|| "chunk download exhausted retries".to_string()))
}

const VERIFY_FILE_CONCURRENCY: usize = 8;

pub type ChunkKey = (PathBuf, u64, Vec<u8>);

pub fn chunk_key(path: &Path, offset: u64, sha: &[u8]) -> ChunkKey {
    (path.to_path_buf(), offset, sha.to_vec())
}

async fn run_verify_phase(
    manifest: &DecodedManifest,
    out_dir: &Path,
    depot_id: u32,
    total_chunks: u64,
    total_bytes: u64,
    cancel: Arc<AtomicBool>,
    progress: Arc<dyn Fn(NativeDownloadProgress) + Send + Sync>,
    completed_chunks: Arc<Mutex<u64>>,
    completed_bytes: Arc<Mutex<u64>>,
    skipped_chunks: Arc<Mutex<u64>>,
    skipped_bytes: Arc<Mutex<u64>>,
    last_emit_ms: Arc<AtomicU64>,
    start_instant: Instant,
    range: Option<(u64, u64)>,
) -> Arc<std::collections::HashSet<ChunkKey>> {
    let mut by_file: HashMap<PathBuf, Vec<(u64, u32, Vec<u8>)>> = HashMap::new();
    let mut index: u64 = 0;
    for mapping in &manifest.payload.mappings {
        let Some(rel) = mapping.filename.as_ref() else {
            continue;
        };
        if mapping.flags.unwrap_or(0) & 0x40 != 0 {
            continue;
        }
        let file_path = out_dir.join(sanitise_relative_path(rel));
        for chunk in &mapping.chunks {
            let Some(sha) = chunk.sha.as_ref() else {
                continue;
            };
            let current = index;
            index += 1;
            if let Some((start, end)) = range {
                if current < start || current >= end {
                    continue;
                }
            }
            by_file.entry(file_path.clone()).or_default().push((
                chunk.offset.unwrap_or(0),
                chunk.cb_original.unwrap_or(0),
                sha.clone(),
            ));
        }
    }

    let verified: Arc<Mutex<std::collections::HashSet<ChunkKey>>> =
        Arc::new(Mutex::new(std::collections::HashSet::new()));
    let sem = Arc::new(Semaphore::new(VERIFY_FILE_CONCURRENCY));
    let mut tasks: FuturesUnordered<tokio::task::JoinHandle<()>> = FuturesUnordered::new();

    for (path, chunks) in by_file {
        if !path.exists() {
            continue;
        }
        let cancel = cancel.clone();
        let progress = progress.clone();
        let completed_chunks = completed_chunks.clone();
        let completed_bytes = completed_bytes.clone();
        let skipped_chunks = skipped_chunks.clone();
        let skipped_bytes = skipped_bytes.clone();
        let last_emit_ms = last_emit_ms.clone();
        let verified = verified.clone();
        let sem_clone = sem.clone();

        if cancel.load(Ordering::SeqCst) {
            break;
        }

        tasks.push(tokio::spawn(async move {
            let _permit = sem_clone.acquire_owned().await;
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            verify_one_file(
                path,
                chunks,
                depot_id,
                total_chunks,
                total_bytes,
                cancel,
                progress,
                completed_chunks,
                completed_bytes,
                skipped_chunks,
                skipped_bytes,
                last_emit_ms,
                start_instant,
                verified,
            )
            .await;
        }));
    }

    while tasks.next().await.is_some() {}

    let inner: std::collections::HashSet<ChunkKey> = match Arc::try_unwrap(verified) {
        Ok(mutex) => mutex.into_inner(),
        Err(arc) => arc.lock().await.clone(),
    };
    Arc::new(inner)
}

async fn verify_one_file(
    path: PathBuf,
    chunks: Vec<(u64, u32, Vec<u8>)>,
    depot_id: u32,
    total_chunks: u64,
    total_bytes: u64,
    cancel: Arc<AtomicBool>,
    progress: Arc<dyn Fn(NativeDownloadProgress) + Send + Sync>,
    completed_chunks: Arc<Mutex<u64>>,
    completed_bytes: Arc<Mutex<u64>>,
    skipped_chunks: Arc<Mutex<u64>>,
    skipped_bytes: Arc<Mutex<u64>>,
    last_emit_ms: Arc<AtomicU64>,
    start_instant: Instant,
    verified: Arc<Mutex<std::collections::HashSet<ChunkKey>>>,
) {
    use tokio::io::AsyncReadExt;
    let Ok(mut file) = tokio::fs::File::open(&path).await else {
        return;
    };
    let Ok(meta) = file.metadata().await else {
        return;
    };
    let file_len = meta.len();
    let mut sorted = chunks;
    sorted.sort_by_key(|(off, _, _)| *off);

    for (offset, len, expected_sha) in sorted {
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        if offset.checked_add(u64::from(len)).is_none_or(|end| end > file_len) {
            continue;
        }
        if file.seek(std::io::SeekFrom::Start(offset)).await.is_err() {
            continue;
        }
        let mut buf = vec![0u8; len as usize];
        if file.read_exact(&mut buf).await.is_err() {
            continue;
        }
        let mut hasher = Sha1::new();
        hasher.update(&buf);
        if hasher.finalize().to_vec() != expected_sha {
            continue;
        }

        {
            let mut set = verified.lock().await;
            set.insert(chunk_key(&path, offset, &expected_sha));
        }

        let mut cc = completed_chunks.lock().await;
        *cc += 1;
        let cc_val = *cc;
        drop(cc);
        let mut cb = completed_bytes.lock().await;
        *cb += len as u64;
        let cb_val = *cb;
        drop(cb);
        let mut sc = skipped_chunks.lock().await;
        *sc += 1;
        drop(sc);
        let mut sb = skipped_bytes.lock().await;
        *sb += len as u64;
        drop(sb);

        let elapsed_ms = start_instant.elapsed().as_millis() as u64;
        let last = last_emit_ms.load(Ordering::Relaxed);
        if elapsed_ms.saturating_sub(last) >= 150
            && last_emit_ms
                .compare_exchange(last, elapsed_ms, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let skipped_chunks_val = *skipped_chunks.lock().await;
            let skipped_bytes_val = *skipped_bytes.lock().await;
            let percent = if total_bytes > 0 {
                (cb_val as f64) * 100.0 / (total_bytes as f64)
            } else {
                0.0
            };
            progress(NativeDownloadProgress {
                depot_id,
                total_chunks,
                completed_chunks: cc_val,
                total_bytes,
                completed_bytes: cb_val,
                network_bytes: 0,
                skipped_chunks: skipped_chunks_val,
                skipped_bytes: skipped_bytes_val,
                percent,
            });
        }
    }
}

async fn get_or_fetch_token(
    cache: &Mutex<HashMap<String, Option<String>>>,
    session: Arc<SteamSession>,
    host: &str,
    app_id: u32,
    depot_id: u32,
) -> Option<String> {
    let key = format!("{}:{}:{}", host, app_id, depot_id);
    {
        let guard = cache.lock().await;
        if let Some(entry) = guard.get(&key) {
            return entry.clone();
        }
    }
    let token = fetch_cdn_auth_token(session, host, app_id, depot_id).await.ok()?;
    let mut guard = cache.lock().await;
    guard.entry(key).or_insert_with(|| token.clone());
    token
}

async fn resolve_manifest_request_code(
    http: &Client,
    session: Arc<SteamSession>,
    app_id: u32,
    depot_id: u32,
    manifest_id: u64,
) -> Result<u64, String> {
    match fetch_manifest_request_code(session, app_id, depot_id, manifest_id).await {
        Ok(code) if code != 0 => return Ok(code),
        Ok(_) => {
            eprintln!(
                "[manifest-code] Steam returned request_code=0 for depot {}, falling back to external providers",
                depot_id
            );
        }
        Err(e) => {
            eprintln!(
                "[manifest-code] Steam GetManifestRequestCode failed for depot {} ({}), falling back to external providers",
                depot_id, e
            );
        }
    }
    match fetch_manifest_request_code_external(http, manifest_id).await {
        Ok(resolved) => {
            eprintln!(
                "[manifest-code] resolved depot {} via {}",
                depot_id,
                resolved.source.label()
            );
            Ok(resolved.request_code)
        }
        Err(e) => Err(e),
    }
}

async fn fetch_manifest_with_fallback(
    http: &Client,
    servers: &[CdnServer],
    session: Arc<SteamSession>,
    app_id: u32,
    depot_id: u32,
    manifest_id: u64,
    request_code: u64,
    depot_key: &[u8; 32],
) -> Result<DecodedManifest, String> {
    let mut last_err: Option<String> = None;
    for (idx, server) in servers.iter().enumerate().take(5) {
        let token = fetch_cdn_auth_token(session.clone(), &server.host, app_id, depot_id)
            .await
            .unwrap_or(None);
        let use_https = server.use_https();
        match steam_cdn::fetch_decoded_manifest(
            http,
            &server.host,
            depot_id,
            manifest_id,
            request_code,
            token.as_deref(),
            depot_key,
            use_https,
        )
        .await
        {
            Ok(m) => return Ok(m),
            Err(e) => {
                last_err = Some(format!("server #{} ({}) failed: {}", idx, server.host, e));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| "no servers tried".to_string()))
}

const SERVER_PENALTY: u32 = 3;

pub(crate) struct ServerPool {
    servers: Vec<CdnServer>,
    spread: usize,
    preferred: usize,
    failures: Vec<AtomicU32>,
}

impl ServerPool {
    fn new(servers: Vec<CdnServer>, spread: usize) -> Self {
        let failures = servers.iter().map(|_| AtomicU32::new(0)).collect();
        let spread = spread.clamp(1, servers.len().max(1));
        let preferred = servers.len();
        Self { servers, spread, preferred, failures }
    }

    async fn discover(session: Arc<SteamSession>, app_id: u32) -> Result<Self, String> {
        let choice = cdn_servers::choice();
        let found = discover_cdn_servers(session, choice.cell(), 30).await;
        let found = match (found, &choice) {
            (Ok(list), _) => list,
            (Err(e), cdn_servers::ServerChoice::Custom(_)) => {
                crate::dlog!("native", "content server list failed ({}), using the own server only", e);
                Vec::new()
            }
            (Err(e), _) => return Err(e),
        };
        let (servers, spread) = cdn_servers::order(found, app_id, &choice);
        if servers.is_empty() {
            return Err("no CDN servers returned by Steam".to_string());
        }
        crate::dlog!(
            "native",
            "content servers ({}): {}",
            choice.kind(),
            servers.iter().take(6).map(|s| s.host.as_str()).collect::<Vec<_>>().join(", ")
        );
        let mut pool = Self::new(servers, spread);
        pool.preferred = match &choice {
            cdn_servers::ServerChoice::Auto => pool.servers.len(),
            cdn_servers::ServerChoice::Region(cell) => pool.servers.iter().filter(|s| s.cell_id == *cell).count(),
            cdn_servers::ServerChoice::Custom(_) => 1,
        };
        Ok(pool)
    }

    fn pick(&self, slot: usize, attempt: usize) -> usize {
        let n = self.servers.len();
        let base = slot % self.spread + attempt;
        (0..n)
            .map(|k| (base + k) % n)
            .find(|&i| self.failures[i].load(Ordering::Relaxed) < SERVER_PENALTY)
            .unwrap_or(base % n)
    }

    fn failed(&self, idx: usize) {
        self.failures[idx].fetch_add(1, Ordering::Relaxed);
    }

    fn worked(&self, idx: usize) {
        if idx >= self.preferred {
            cdn_servers::note_fallback();
        }
        if self.failures[idx].load(Ordering::Relaxed) != 0 {
            self.failures[idx].store(0, Ordering::Relaxed);
        }
    }
}

fn chunk_retry_backoff_ms(attempt: usize) -> u64 {
    let base = 250u64 << attempt.min(7);
    base.min(15_000)
}

fn is_hard_chunk_error(err: &str) -> bool {
    err.contains(" 400 ")
        || err.contains(" 401 ")
        || err.contains(" 403 ")
        || err.contains(" 404 ")
        || err.contains(" 410 ")
}

fn sanitise_relative_path(p: &str) -> String {
    p.replace('\\', "/")
}

async fn pre_create_files(
    manifest: &DecodedManifest,
    out_dir: &Path,
    resuming: bool,
) -> Result<std::collections::HashSet<PathBuf>, String> {
    let mut existing = std::collections::HashSet::new();
    for mapping in &manifest.payload.mappings {
        let Some(rel) = mapping.filename.as_ref() else {
            continue;
        };
        let rel = sanitise_relative_path(rel);
        if rel.is_empty() && mapping.flags.unwrap_or(0) & 0x40 != 0 {
            continue;
        }
        let target = crate::services::install_state::safe_join(out_dir, &rel)
            .ok_or_else(|| "Invalid depot file path".to_string())?;
        if mapping.flags.unwrap_or(0) & 0x40 != 0 {
            fs::create_dir_all(&target)
                .await
                .map_err(|e| format!("create dir failed: {}", e))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("create parent dir failed: {}", e))?;
        }
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&target)
            .await
            .map_err(|e| format!("pre-create file failed: {}", e))?;
        if let Some(expected) = mapping.size {
            if resuming && file.metadata().await.is_ok_and(|meta| meta.len() == expected) {
                existing.insert(target);
            } else {
                file.set_len(expected)
                    .await
                    .map_err(|e| format!("set_len failed: {}", e))?;
            }
        }
    }
    Ok(existing)
}

#[cfg(test)]
mod verify_cache_tests {
    use super::*;

    #[test]
    fn same_content_at_a_second_offset_is_not_treated_as_already_written() {
        let mut verified = std::collections::HashSet::new();
        let file = PathBuf::from("/game/data.bin");
        let sha = vec![0xAA; 20];

        verified.insert(chunk_key(&file, 0, &sha));

        assert!(verified.contains(&chunk_key(&file, 0, &sha)));
        assert!(!verified.contains(&chunk_key(&file, 4096, &sha)));
    }

    #[test]
    fn same_content_in_a_second_file_is_not_treated_as_already_written() {
        let mut verified = std::collections::HashSet::new();
        let sha = vec![0xBB; 20];
        verified.insert(chunk_key(Path::new("/game/a.bin"), 0, &sha));

        assert!(!verified.contains(&chunk_key(Path::new("/game/b.bin"), 0, &sha)));
    }

    #[test]
    fn a_different_sha_at_a_known_slot_is_not_satisfied() {
        let mut verified = std::collections::HashSet::new();
        let file = PathBuf::from("/game/data.bin");
        verified.insert(chunk_key(&file, 512, &[0x01; 20]));

        assert!(!verified.contains(&chunk_key(&file, 512, &[0x02; 20])));
    }
}

#[cfg(test)]
mod server_pool_tests {
    use super::*;

    fn pool(n: usize, spread: usize) -> ServerPool {
        ServerPool::new((0..n).map(|i| CdnServer { host: format!("s{}", i), ..Default::default() }).collect(), spread)
    }

    #[test]
    fn first_tries_spread_over_the_best_servers() {
        let p = pool(5, 3);
        let firsts: Vec<usize> = (0..6).map(|slot| p.pick(slot, 0)).collect();
        assert_eq!(firsts, [0, 1, 2, 0, 1, 2]);
        assert_eq!(p.pick(0, 1), 1);
        assert_eq!(p.pick(2, 3), 0);
    }

    #[test]
    fn a_failing_server_is_passed_over_until_it_works_again() {
        let p = pool(3, 3);
        for _ in 0..SERVER_PENALTY {
            p.failed(1);
        }
        assert_eq!(p.pick(1, 0), 2);
        p.worked(1);
        assert_eq!(p.pick(1, 0), 1);
        for i in 0..3 {
            for _ in 0..SERVER_PENALTY {
                p.failed(i);
            }
        }
        assert_eq!(p.pick(1, 0), 1, "all failing: keep rotating");
    }

    #[test]
    fn serving_from_outside_the_chosen_servers_counts_as_fallback() {
        cdn_servers::set_choice(cdn_servers::ServerChoice::Custom("lan".into()));
        let mut p = pool(3, 1);
        p.preferred = 1;
        p.worked(0);
        assert!(!cdn_servers::fell_back());
        p.worked(2);
        assert!(cdn_servers::fell_back());
        cdn_servers::set_choice(cdn_servers::ServerChoice::Auto);
    }
}

#[cfg(test)]
mod chunk_concurrency_tests {
    use super::*;

    #[test]
    fn normal_values_pass_through_unchanged() {
        assert_eq!(effective_chunk_concurrency(1), 1);
        assert_eq!(effective_chunk_concurrency(8), 8);
        assert_eq!(effective_chunk_concurrency(32), 32);
        assert_eq!(effective_chunk_concurrency(64), 64);
    }

    #[test]
    fn zero_and_overflow_are_clamped_into_range() {
        assert_eq!(effective_chunk_concurrency(0), 1);
        assert_eq!(effective_chunk_concurrency(1000), 64);
        assert_eq!(effective_chunk_concurrency(u32::MAX), 64);
    }

    #[test]
    fn the_default_matches_the_documented_fallback() {
        assert_eq!(DEFAULT_CHUNK_CONCURRENCY, 16);
        assert_eq!(effective_chunk_concurrency(DEFAULT_CHUNK_CONCURRENCY), 16);
    }

    #[tokio::test]
    async fn the_same_file_resolves_to_the_same_write_lock() {
        let locks: FileLocks = Arc::new(Mutex::new(HashMap::new()));
        let path = Path::new("/game/data.bin");
        let first = file_lock_for(&locks, path).await;
        let second = file_lock_for(&locks, path).await;
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[tokio::test]
    async fn different_files_get_independent_write_locks() {
        let locks: FileLocks = Arc::new(Mutex::new(HashMap::new()));
        let first = file_lock_for(&locks, Path::new("/game/a.bin")).await;
        let second = file_lock_for(&locks, Path::new("/game/b.bin")).await;
        assert!(!Arc::ptr_eq(&first, &second));
    }

    #[tokio::test]
    async fn a_released_write_lock_can_be_acquired_again() {
        let locks: FileLocks = Arc::new(Mutex::new(HashMap::new()));
        let lock = file_lock_for(&locks, Path::new("/game/data.bin")).await;
        {
            let _held = lock.lock().await;
        }
        assert!(lock.try_lock().is_ok());
    }
}

#[cfg(test)]
mod checkpoint_tests {
    use super::*;

    #[tokio::test]
    async fn only_files_with_the_original_size_can_skip_verification() {
        use steam_vent_proto::content_manifest::{content_manifest_payload::FileMapping, ContentManifestPayload};
        let dir = std::env::temp_dir().join(format!("smd-resume-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).await.unwrap();
        fs::write(dir.join("intact"), b"data").await.unwrap();
        fs::write(dir.join("short"), b"d").await.unwrap();
        fs::write(dir.join("empty"), b"stale").await.unwrap();
        let mut payload = ContentManifestPayload::default();
        for (path, size) in [("intact", 4), ("short", 4), ("missing", 4), ("empty", 0)] {
            payload.mappings.push(FileMapping {
                filename: Some(path.into()),
                size: Some(size),
                ..Default::default()
            });
        }
        let manifest = DecodedManifest { payload };
        let trusted = pre_create_files(&manifest, &dir, true).await.unwrap();
        assert_eq!(trusted, std::collections::HashSet::from([dir.join("intact")]));
        assert_eq!(fs::read(dir.join("intact")).await.unwrap(), b"data");
        assert_eq!(fs::metadata(dir.join("short")).await.unwrap().len(), 4);
        assert_eq!(fs::metadata(dir.join("empty")).await.unwrap().len(), 0);
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn v150_checkpoint_resumes_an_existing_file_without_network_access() {
        use steam_vent_proto::content_manifest::{
            content_manifest_payload::{file_mapping::ChunkData, FileMapping},
            ContentManifestPayload,
        };
        let dir = std::env::temp_dir().join(format!("smd-checkpoint-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).await.unwrap();
        let checkpoint = dir.join(".smd-depot-481.resume.json");
        fs::write(&checkpoint, include_bytes!("../../tests/fixtures/1.5.0/resume.json")).await.unwrap();
        assert_eq!(load_checkpoint(&checkpoint, "777", 200), Some(150));
        let data = (0..200u8).collect::<Vec<_>>();
        fs::write(dir.join("data.bin"), &data).await.unwrap();
        let mut payload = ContentManifestPayload::default();
        payload.mappings.push(FileMapping {
            filename: Some("data.bin".into()),
            size: Some(200),
            chunks: data.iter().enumerate().map(|(i, byte)| ChunkData {
                offset: Some(i as u64),
                cb_original: Some(1),
                sha: Some(Sha1::digest([*byte]).to_vec()),
                ..Default::default()
            }).collect(),
            ..Default::default()
        });
        let result = download_chunks_from_manifest(
            Client::new(), Arc::new(SteamSession::new()), Arc::new(ServerPool::new(vec![], 1)),
            480, 481, [0; 32], DecodedManifest { payload }, dir.clone(),
            Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)), |_| {}, 4,
            ResumeOptions {
                checkpoint: Some(checkpoint.clone()),
                manifest_id: "777".into(),
                trust_checkpoint: true,
            },
        ).await.unwrap();
        assert_eq!(result.downloaded_bytes, 0);
        assert_eq!(result.bytes_written, 200);
        assert_eq!(fs::read(dir.join("data.bin")).await.unwrap(), data);
        assert!(!checkpoint.exists());
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[test]
    fn the_watermark_only_moves_over_a_gapless_prefix() {
        let mut t = CheckpointTracker::new(None, "1".into(), 6);
        t.mark(1);
        t.mark(2);
        assert_eq!(t.watermark, 0);
        t.mark(0);
        assert_eq!(t.watermark, 3);
        t.mark(5);
        assert_eq!(t.watermark, 3);
        t.mark(3);
        t.mark(4);
        assert_eq!(t.watermark, 6);
    }

    #[test]
    fn a_saved_checkpoint_is_only_used_for_the_same_manifest() {
        let dir = std::env::temp_dir().join(format!("smd-checkpoint-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".smd-depot-1.resume.json");
        let mut t = CheckpointTracker::new(Some(path.clone()), "777".into(), 200);
        for i in 0..150 {
            t.mark(i);
        }
        t.save();
        assert_eq!(load_checkpoint(&path, "777", 200), Some(150));
        assert_eq!(load_checkpoint(&path, "778", 200), None);
        assert_eq!(load_checkpoint(&path, "777", 201), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_last_chunks_before_the_watermark_are_checked_again() {
        assert_eq!(trusted_end(1000), 1000 - RESUME_MARGIN);
        assert_eq!(trusted_end(10), 0);
    }
}
