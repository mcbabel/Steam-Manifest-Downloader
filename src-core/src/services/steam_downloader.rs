mod planning;

use planning::{prepare_files, verify_files};

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use reqwest::Client;
use sha1::{Digest, Sha1};
use steam_vent_proto::content_manifest::content_manifest_payload::file_mapping::ChunkData;
use tokio::sync::{Mutex, Semaphore};

use crate::services::cdn_servers;
use crate::services::manifest_code_provider::fetch_manifest_request_code_external;
use crate::services::steam_cdn;
use crate::services::steam_chunks::decode_chunk_in_place;
use crate::services::steam_manifest::{decode_manifest, DecodedManifest};
use crate::services::steam_session::{
    discover_cdn_servers, fetch_cdn_auth_token, fetch_manifest_request_code, CdnServer,
    CdnTokenError, CdnTokenResult, SteamSession,
};

const CHUNK_RETRY_COUNT: usize = 8;

pub const DEFAULT_CHUNK_CONCURRENCY: u32 = 16;
pub const MAX_CHUNK_CONCURRENCY: u32 = 64;

fn effective_chunk_concurrency(setting: u32) -> usize {
    setting.clamp(1, MAX_CHUNK_CONCURRENCY) as usize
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
    pub transfer: super::transfer_stats::TransferStats,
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
        if self.path.is_some() && self.watermark > self.saved_watermark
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
        &pool,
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
    let preparing = cancel.clone();
    let (plan, resume) = tokio::task::spawn_blocking(move || {
        prepare_files(manifest, &out_dir, &preparing, &resume).map(|plan| (plan, resume))
    })
    .await
    .map_err(|e| format!("file preparation failed: {e}"))??;
    let total_chunks = plan.total_chunks as u64;
    crate::dlog!(
        "native",
        "depot {} manifest decoded: {} chunks, {:.2} GiB total uncompressed",
        depot_id,
        total_chunks,
        plan.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
    );
    let mut state = DownloadState {
        checkpoint: CheckpointTracker::new(
            resume.checkpoint.clone(),
            resume.manifest_id,
            total_chunks,
        ),
        status: NativeDownloadProgress {
            depot_id,
            total_chunks,
            total_bytes: plan.total_bytes,
            completed_chunks: 0,
            completed_bytes: 0,
            network_bytes: 0,
            skipped_chunks: 0,
            skipped_bytes: 0,
            percent: 0.0,
        },
        emit: Box::new(progress),
        last_emit: Instant::now(),
    };
    let workers = std::thread::available_parallelism()
        .map_or(2, usize::from)
        .min(8);
    verify_files(&plan, &mut state, &cancel, workers).await?;
    crate::dlog!(
        "native",
        "depot {} verify phase done: {} chunks pre-validated",
        depot_id,
        state.status.skipped_chunks
    );
    let network_limit = effective_chunk_concurrency(chunk_concurrency);
    let processors = match workers {
        1 => 2,
        2 | 3 => 4,
        n => n,
    };
    let stats = resume.transfer;
    if state.status.completed_chunks < total_chunks {
        stats.begin(state.status.completed_bytes.saturating_mul(100) / plan.total_bytes.max(1));
    }
    let transfer = Arc::new(Transfer {
        stats,
        http,
        session,
        pool,
        app_id,
        depot_id,
        depot_key,
        cancel,
        pause,
        network: Semaphore::new(network_limit),
        processing: Arc::new(Semaphore::new(processors)),
    });
    let mut queue = ChunkQueue::default();
    let result = tokio::select! {
        result = queue.run(&plan, &mut state, &transfer, network_limit) => result,
        _ = async {
            while !transfer.cancel.load(Ordering::Relaxed) {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        } => Err("cancelled".into()),
    };
    transfer.stats.end();
    if let Err(e) = result {
        queue.tasks.shutdown().await;
        let _idle = transfer.processing.acquire_many(processors as u32).await;
        state.checkpoint.save();
        return Err(e);
    }
    if let Some(path) = &resume.checkpoint {
        let _ = std::fs::remove_file(path);
    }
    state.report(true);
    let files_written = plan
        .files
        .iter()
        .map(|f| &f.path)
        .collect::<std::collections::HashSet<_>>()
        .len();
    crate::dlog!(
        "native",
        "depot {} chunks complete: {} files touched, {} bytes written",
        depot_id,
        files_written,
        state.status.completed_bytes
    );
    Ok(NativeDownloadOutcome {
        files_written,
        bytes_written: state.status.completed_bytes,
        downloaded_bytes: state.status.completed_bytes - state.status.skipped_bytes,
        manifest_files: plan.manifest_files,
    })
}

struct Transfer {
    stats: super::transfer_stats::TransferStats,
    http: Client,
    session: Arc<SteamSession>,
    pool: Arc<ServerPool>,
    app_id: u32,
    depot_id: u32,
    depot_key: [u8; 32],
    cancel: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    network: Semaphore,
    processing: Arc<Semaphore>,
}

#[derive(Default)]
struct FileWriter {
    handle: std::sync::Mutex<Option<(std::fs::File, u64)>>,
}

impl FileWriter {
    fn write(&self, path: &Path, offset: u64, bytes: &[u8]) -> Result<(), String> {
        use std::io::{Seek, SeekFrom, Write};

        let mut handle = self
            .handle
            .lock()
            .map_err(|_| "file writer failed".to_string())?;
        if handle.is_none() {
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(path)
                .map_err(|e| format!("open file failed: {e}"))?;
            *handle = Some((file, 0));
        }
        let (file, position) = handle.as_mut().ok_or("missing file handle")?;
        if *position != offset {
            file.seek(SeekFrom::Start(offset))
                .map_err(|e| format!("seek failed: {e}"))?;
        }
        if let Err(e) = file.write_all(bytes) {
            *handle = None;
            return Err(format!("write failed: {e}"));
        }
        *position = offset.saturating_add(bytes.len() as u64);
        Ok(())
    }
}

#[derive(Default)]
struct FileWriters {
    active: HashMap<PathBuf, std::sync::Weak<FileWriter>>,
}

impl FileWriters {
    fn writer(&mut self, path: &Path) -> Arc<FileWriter> {
        if let Some(writer) = self.active.get(path).and_then(std::sync::Weak::upgrade) {
            return writer;
        }
        if self.active.len() >= 64 {
            self.active.retain(|_, w| w.strong_count() > 0);
        }
        let writer = Arc::new(FileWriter::default());
        self.active.insert(path.to_owned(), Arc::downgrade(&writer));
        writer
    }
}

const IN_FLIGHT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Default)]
struct ChunkQueue {
    tasks: tokio::task::JoinSet<Result<ChunkOutcome, String>>,
    reserved: u64,
}

struct ChunkOutcome {
    index: usize,
    bytes_written: u64,
    reserved: u64,
}

impl ChunkQueue {
    async fn collect(&mut self, state: &mut DownloadState, transfer: &Transfer) -> Result<(), String> {
        let joined = loop {
            match tokio::time::timeout(std::time::Duration::from_secs(1), self.tasks.join_next()).await {
                Ok(task) => break task,
                Err(_) if !transfer.pause.load(Ordering::Relaxed) => {
                    let bytes = transfer.stats.depot_bytes();
                    if bytes > state.status.network_bytes {
                        state.status.network_bytes = bytes;
                        state.report(false);
                    }
                }
                Err(_) => {}
            }
        };
        if let Some(joined) = joined {
            let result = joined.map_err(|e| format!("chunk task join failed: {e}"))??;
            self.reserved -= result.reserved;
            let done = state.status.completed_bytes.saturating_add(result.bytes_written);
            let received = transfer.stats.progress(done.saturating_mul(100) / state.status.total_bytes.max(1));
            state.record(result.index, result.bytes_written, Some(received));
            state.report(false);
        }
        Ok(())
    }

    async fn run(
        &mut self,
        plan: &DownloadPlan,
        state: &mut DownloadState,
        transfer: &Arc<Transfer>,
        network_limit: usize,
    ) -> Result<(), String> {
        let mut writers = FileWriters::default();
        for file in &plan.files {
            let mut writer = None;
            for (i, chunk) in file.chunks.iter().enumerate() {
                if transfer.cancel.load(Ordering::Relaxed) {
                    return Err("cancelled".into());
                }
                if state.checkpoint.done[file.first + i] {
                    continue;
                }
                let len = u64::from(chunk.cb_original.unwrap_or(0));
                let compressed = u64::from(chunk.cb_compressed.unwrap_or(0));
                let reserved = len + if compressed > 0 { compressed } else { len };
                while self.tasks.len() >= network_limit * 2
                    || (!self.tasks.is_empty() && self.reserved + reserved > IN_FLIGHT_BYTES)
                {
                    self.collect(state, transfer).await?;
                }
                let writer = writer
                    .get_or_insert_with(|| writers.writer(&file.path))
                    .clone();
                self.reserved += reserved;
                self.tasks.spawn(process_chunk(
                    transfer.clone(),
                    file.clone(),
                    i,
                    writer,
                    reserved,
                ));
            }
        }
        while !self.tasks.is_empty() {
            self.collect(state, transfer).await?;
        }
        if transfer.cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        Ok(())
    }
}

async fn process_chunk(
    transfer: Arc<Transfer>,
    file: Arc<PlannedFile>,
    i: usize,
    writer: Arc<FileWriter>,
    reserved: u64,
) -> Result<ChunkOutcome, String> {
    let index = file.first + i;
    let chunk = &file.chunks[i];
    let sha_hex = hex::encode(chunk.sha.as_deref().ok_or("missing chunk SHA")?);
    let cb_compressed = chunk.cb_compressed.unwrap_or(0);
    let cb_original = chunk.cb_original.unwrap_or(0);
    let expected_bytes = if cb_compressed > 0 {
        cb_compressed
    } else {
        cb_original
    };
    let pool = &transfer.pool;
    let mut last_err = None;
    let mut hard_errors = 0;
    for attempt in 0..CHUNK_RETRY_COUNT {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(chunk_retry_backoff_ms(
                attempt,
            )))
            .await;
        }
        while transfer.pause.load(Ordering::SeqCst) {
            if transfer.cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        let slot_permit = transfer
            .network
            .acquire()
            .await
            .map_err(|e| format!("chunk scheduler closed: {e}"))?;
        if transfer.cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        let server_idx = pool.pick(index, attempt);
        let server = &pool.servers[server_idx];
        let token = match pool.token(server, &transfer.session, transfer.app_id, transfer.depot_id).await {
            Ok(token) => token,
            Err(e @ CdnTokenError::Rejected(_)) => return Err(e.to_string()),
            Err(CdnTokenError::Temporary(error)) => {
                pool.failed(server_idx);
                last_err = Some(error);
                continue;
            }
        };
        if crate::services::speed_limit::current_limit().is_some() {
            transfer.stats.limited();
        }
        crate::services::speed_limit::throttle_active(u64::from(expected_bytes), &transfer.cancel, &transfer.pause).await?;
        if attempt > 0 {
            transfer.stats.retry();
        }
        let mut encrypted = match steam_cdn::fetch_encrypted_chunk(
            &transfer.http,
            &server.host,
            transfer.depot_id,
            &sha_hex,
            token.as_deref(),
            server.use_https(),
            &transfer.stats,
        )
        .await
        {
            Ok(b) if b.len() == cb_compressed as usize || cb_compressed == 0 => b,
            Ok(b) => {
                pool.failed(server_idx);
                last_err = Some(format!(
                    "chunk size mismatch: got {} bytes, expected {}",
                    b.len(),
                    cb_compressed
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
        let permit = transfer
            .processing
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| format!("chunk processor closed: {e}"))?;
        if transfer.cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let key = transfer.depot_key;
        let target = file.clone();
        let output = writer.clone();
        let checked = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let chunk = &target.chunks[i];
            let decoded = match decode_chunk_in_place(&mut encrypted, &key, cb_original) {
                Ok(bytes) => bytes,
                Err(e) => return Err(format!("chunk decode failed: {e}")),
            };
            let actual_sha = Sha1::digest(&decoded);
            if chunk.sha.as_deref() != Some(actual_sha.as_slice()) {
                return Err(format!(
                    "chunk SHA mismatch: got {} expected {}",
                    hex::encode(actual_sha),
                    hex::encode(chunk.sha.as_deref().unwrap())
                ));
            }
            Ok(output.write(&target.path, chunk.offset.unwrap_or(0), &decoded))
        })
        .await
        .map_err(|e| format!("chunk decode task failed: {e}"))?;
        match checked {
            Ok(written) => written?,
            Err(e) => {
                pool.failed(server_idx);
                last_err = Some(e);
                continue;
            }
        }
        pool.worked(server_idx);
        return Ok(ChunkOutcome {
            index,
            bytes_written: u64::from(cb_original),
            reserved,
        });
    }
    Err(last_err.unwrap_or_else(|| "chunk download exhausted retries".to_string()))
}

pub type ChunkKey = (PathBuf, u64, Vec<u8>);

pub fn chunk_key(path: &Path, offset: u64, sha: &[u8]) -> ChunkKey {
    (path.to_path_buf(), offset, sha.to_vec())
}

struct PlannedFile {
    path: PathBuf,
    original_len: u64,
    size_matches: bool,
    first: usize,
    chunks: Vec<ChunkData>,
}

#[derive(Default)]
struct DownloadPlan {
    files: Vec<Arc<PlannedFile>>,
    manifest_files: Vec<String>,
    total_chunks: usize,
    total_bytes: u64,
    zero_hashes: BTreeMap<u32, [u8; 20]>,
    watermark: Option<u64>,
}

struct DownloadState {
    checkpoint: CheckpointTracker,
    status: NativeDownloadProgress,
    emit: Box<dyn Fn(NativeDownloadProgress) + Send + Sync>,
    last_emit: Instant,
}

impl DownloadState {
    fn record(&mut self, index: usize, bytes: u64, network: Option<u64>) {
        self.checkpoint.mark(index as u64);
        self.status.completed_chunks += 1;
        self.status.completed_bytes += bytes;
        if let Some(received) = network {
            self.status.network_bytes = received;
        } else {
            self.status.skipped_chunks += 1;
            self.status.skipped_bytes += bytes;
        }
    }

    fn report(&mut self, force: bool) {
        if !force
            && (self.status.completed_chunks == self.status.total_chunks
                || self.last_emit.elapsed().as_millis() < 150)
        {
            return;
        }
        self.last_emit = Instant::now();
        if self.status.total_bytes > 0 {
            self.status.percent =
                self.status.completed_bytes as f64 * 100.0 / self.status.total_bytes as f64;
        }
        (self.emit)(self.status.clone());
    }
}

const VERIFY_BATCH_BYTES: u64 = 8 * 1024 * 1024;
const VERIFY_BATCH_CHUNKS: usize = 4096;
const BUFFER_SIZE: usize = 128 * 1024;

const TOKEN_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(5);
type TokenSlot = tokio::sync::OnceCell<(Instant, CdnTokenResult)>;
type TokenCache = Mutex<HashMap<String, Arc<TokenSlot>>>;

async fn get_or_fetch_token<F>(
    cache: &TokenCache,
    host: &str,
    fetch: impl FnOnce() -> F,
) -> CdnTokenResult
where
    F: std::future::Future<Output = CdnTokenResult>,
{
    let entry = {
        let mut cache = cache.lock().await;
        let cell = cache.entry(host.to_owned()).or_default();
        if matches!(cell.get(), Some((at, Err(CdnTokenError::Temporary(_)))) if at.elapsed() >= TOKEN_RETRY_DELAY) {
            *cell = Arc::default();
        }
        cell.clone()
    };
    let (_, result) = entry.get_or_init(|| async {
        let result = fetch().await;
        (Instant::now(), result)
    }).await;
    result.clone()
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
    pool: &ServerPool,
    session: Arc<SteamSession>,
    app_id: u32,
    depot_id: u32,
    manifest_id: u64,
    request_code: u64,
    depot_key: &[u8; 32],
) -> Result<DecodedManifest, String> {
    let mut last_err: Option<String> = None;
    for (idx, server) in pool.servers.iter().enumerate().take(5) {
        let token = match pool.token(server, &session, app_id, depot_id).await {
            Ok(token) => token,
            Err(e @ CdnTokenError::Rejected(_)) => return Err(e.to_string()),
            Err(CdnTokenError::Temporary(error)) => {
                last_err = Some(error);
                continue;
            }
        };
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
    token_cache: TokenCache,
}

impl ServerPool {
    fn new(servers: Vec<CdnServer>, spread: usize) -> Self {
        let failures = servers.iter().map(|_| AtomicU32::new(0)).collect();
        let spread = spread.clamp(1, servers.len().max(1));
        let preferred = servers.len();
        Self { servers, spread, preferred, failures, token_cache: TokenCache::default() }
    }

    async fn token(&self, server: &CdnServer, session: &Arc<SteamSession>, app_id: u32, depot_id: u32) -> CdnTokenResult {
        get_or_fetch_token(&self.token_cache, &server.host, || {
            fetch_cdn_auth_token(session.clone(), server, app_id, depot_id)
        }).await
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

#[cfg(test)]
mod tests;
