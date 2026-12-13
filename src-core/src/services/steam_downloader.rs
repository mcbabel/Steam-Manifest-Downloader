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
    SteamSession,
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
    let transfer = Arc::new(Transfer {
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
        token_cache: Mutex::new(HashMap::new()),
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
    token_cache: Mutex<HashMap<String, Option<String>>>,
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
    network_bytes: u64,
    reserved: u64,
}

impl ChunkQueue {
    async fn collect(&mut self, state: &mut DownloadState) -> Result<(), String> {
        if let Some(joined) = self.tasks.join_next().await {
            let result = joined.map_err(|e| format!("chunk task join failed: {e}"))??;
            self.reserved -= result.reserved;
            state.record(
                result.index,
                result.bytes_written,
                Some(result.network_bytes),
            );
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
                    self.collect(state).await?;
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
            self.collect(state).await?;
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
    crate::services::speed_limit::throttle(u64::from(expected_bytes), &transfer.cancel).await?;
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
        let token = get_or_fetch_token(
            &transfer.token_cache,
            transfer.session.clone(),
            &server.host,
            transfer.app_id,
            transfer.depot_id,
        )
        .await;
        let mut encrypted = match steam_cdn::fetch_encrypted_chunk(
            &transfer.http,
            &server.host,
            transfer.depot_id,
            &sha_hex,
            token.as_deref(),
            server.use_https(),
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
        let network_bytes = encrypted.len() as u64;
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
            network_bytes,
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

fn prepare_files(
    manifest: DecodedManifest,
    out_dir: &Path,
    cancel: &AtomicBool,
    resume: &ResumeOptions,
) -> Result<DownloadPlan, String> {
    let mut plan = DownloadPlan {
        manifest_files: crate::services::install_state::manifest_files(&manifest),
        ..Default::default()
    };
    if let Some(path) = resume
        .checkpoint
        .as_deref()
        .filter(|_| resume.trust_checkpoint)
    {
        let count = manifest
            .payload
            .mappings
            .iter()
            .filter(|m| m.filename.is_some() && m.flags.unwrap_or(0) & 0x40 == 0)
            .flat_map(|m| &m.chunks)
            .filter(|chunk| chunk.sha.is_some())
            .count();
        plan.watermark = load_checkpoint(path, &resume.manifest_id, count as u64);
    }
    for mapping in manifest.payload.mappings {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let Some(rel) = mapping.filename else {
            continue;
        };
        let directory = mapping.flags.unwrap_or(0) & 0x40 != 0;
        if rel.is_empty() && directory {
            continue;
        }
        let path =
            crate::services::install_state::safe_join(out_dir, &sanitise_relative_path(&rel))
                .ok_or_else(|| "Invalid depot file path".to_string())?;
        if directory {
            std::fs::create_dir_all(&path).map_err(|e| format!("create dir failed: {e}"))?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create parent dir failed: {e}"))?;
        }
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| format!("pre-create file failed: {e}"))?;
        let original_len = file
            .metadata()
            .map_err(|e| format!("file metadata failed: {e}"))?
            .len();
        let size_matches = mapping.size == Some(original_len);
        if let Some(expected) = mapping.size.filter(|_| !size_matches) {
            if let Some(path) = resume.checkpoint.as_ref().filter(|_| {
                (plan.total_chunks as u64) < plan.watermark.map(trusted_end).unwrap_or(0)
            }) {
                plan.watermark = None;
                match std::fs::remove_file(path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(format!("could not invalidate stale checkpoint: {e}")),
                }
            }
            file.set_len(expected)
                .map_err(|e| format!("set_len failed: {e}"))?;
        }
        let mut chunks = mapping.chunks;
        chunks.retain(|c| c.sha.is_some());
        if chunks.is_empty() {
            continue;
        }
        let first = plan.total_chunks;
        plan.total_chunks += chunks.len();
        for chunk in &chunks {
            let len = chunk.cb_original.unwrap_or(0);
            plan.total_bytes += u64::from(len);
            if chunk.offset.unwrap_or(0) >= original_len && len <= 4 * 1024 * 1024 {
                plan.zero_hashes.entry(len).or_default();
            }
        }
        plan.files.push(Arc::new(PlannedFile {
            path,
            original_len,
            size_matches,
            first,
            chunks,
        }));
    }
    let mut hash = Sha1::new();
    let mut hashed = 0;
    for (&len, digest) in &mut plan.zero_hashes {
        while hashed < len {
            let n = (len - hashed).min(8192);
            hash.update(&[0u8; 8192][..n as usize]);
            hashed += n;
        }
        *digest = hash.clone().finalize().into();
    }
    Ok(plan)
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
            self.status.network_bytes += received;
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

fn verify_batch(
    file: Arc<PlannedFile>,
    mut indices: Vec<usize>,
    cancel: Arc<AtomicBool>,
) -> Vec<(usize, u64)> {
    use std::io::{BufRead, BufReader, Seek, SeekFrom};

    let mut matches = Vec::new();
    let Ok(input) = std::fs::File::open(&file.path) else {
        return matches;
    };
    indices.sort_unstable_by_key(|&i| file.chunks[i].offset.unwrap_or(0));
    let mut reader = BufReader::with_capacity(BUFFER_SIZE, input);
    let mut position = Some(0);
    for i in indices {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let chunk = &file.chunks[i];
        let offset = chunk.offset.unwrap_or(0);
        let len = chunk.cb_original.unwrap_or(0) as usize;
        let Some(end) = offset.checked_add(len as u64) else {
            continue;
        };
        if position != Some(offset) && reader.seek(SeekFrom::Start(offset)).is_err() {
            position = None;
            continue;
        }
        let mut remaining = len;
        let mut hash = Sha1::new();
        while remaining > 0 {
            let Ok(buf) = reader.fill_buf() else { break };
            let n = remaining.min(buf.len());
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            reader.consume(n);
            remaining -= n;
        }
        if remaining != 0 {
            position = None;
            continue;
        }
        position = Some(end);
        if chunk.sha.as_deref() == Some(hash.finalize().as_slice()) {
            matches.push((file.first + i, len as u64));
        }
    }
    matches
}

type VerifyTasks = tokio::task::JoinSet<Vec<(usize, u64)>>;

async fn collect_verified(
    tasks: &mut VerifyTasks,
    state: &mut DownloadState,
) -> Result<(), String> {
    if let Some(result) = tasks.join_next().await {
        for (index, bytes) in result.map_err(|e| format!("verification task failed: {e}"))? {
            state.record(index, bytes, None);
        }
        state.report(false);
    }
    Ok(())
}

async fn verify_files(
    plan: &DownloadPlan,
    state: &mut DownloadState,
    cancel: &Arc<AtomicBool>,
    workers: usize,
) -> Result<(), String> {
    let mut tasks = VerifyTasks::new();
    let trust = plan.watermark.map(trusted_end).unwrap_or(0);
    let check_end = plan
        .watermark
        .map_or(u64::MAX, |n| n.saturating_add(RESUME_MARGIN));
    for file in &plan.files {
        let mut indices = Vec::new();
        let mut bytes = 0;
        for (i, chunk) in file.chunks.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            let index = file.first + i;
            let len = chunk.cb_original.unwrap_or(0);
            let offset = chunk.offset.unwrap_or(0);
            if (index as u64) < trust && file.size_matches {
                state.record(index, u64::from(len), None);
                continue;
            }
            if (index as u64) < trust || index as u64 >= check_end {
                continue;
            }
            if offset >= file.original_len
                && plan
                    .zero_hashes
                    .get(&len)
                    .is_some_and(|zero| chunk.sha.as_deref() != Some(zero))
            {
                continue;
            }
            indices.push(i);
            bytes += u64::from(len);
            if bytes >= VERIFY_BATCH_BYTES || indices.len() == VERIFY_BATCH_CHUNKS {
                if tasks.len() >= workers {
                    collect_verified(&mut tasks, state).await?;
                }
                let batch = std::mem::take(&mut indices);
                let file = file.clone();
                let cancel = cancel.clone();
                tasks.spawn_blocking(move || verify_batch(file, batch, cancel));
                bytes = 0;
            }
        }
        if !indices.is_empty() {
            if tasks.len() >= workers {
                collect_verified(&mut tasks, state).await?;
            }
            let file = file.clone();
            let cancel = cancel.clone();
            tasks.spawn_blocking(move || verify_batch(file, indices, cancel));
        }
    }
    while !tasks.is_empty() {
        collect_verified(&mut tasks, state).await?;
    }
    if state.status.completed_chunks > 0
        && state.status.completed_chunks < state.status.total_chunks
    {
        state.report(true);
    }
    Ok(())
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

    #[test]
    fn concurrent_chunks_share_only_their_target_writer() {
        let mut writers = FileWriters::default();
        let path = Path::new("/game/data.bin");
        let first = writers.writer(path);
        let second = writers.writer(path);
        let other = writers.writer(Path::new("/game/b.bin"));
        assert!(Arc::ptr_eq(&first, &second));
        assert!(!Arc::ptr_eq(&first, &other));
        let weak = Arc::downgrade(&first);
        drop(first);
        drop(second);
        assert!(weak.upgrade().is_none());
    }
}

#[cfg(test)]
mod checkpoint_tests {
    use super::*;
    use tokio::fs;

    #[tokio::test]
    async fn only_files_with_the_original_size_can_skip_verification() {
        use steam_vent_proto::content_manifest::{
            content_manifest_payload::FileMapping, ContentManifestPayload,
        };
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
                chunks: vec![ChunkData {
                    sha: Some(vec![0; 20]),
                    ..Default::default()
                }],
                ..Default::default()
            });
        }
        let manifest = DecodedManifest { payload };
        let plan = prepare_files(
            manifest,
            &dir,
            &AtomicBool::new(false),
            &ResumeOptions::default(),
        )
        .unwrap();
        let trusted = plan
            .files
            .iter()
            .filter(|f| f.size_matches)
            .map(|f| f.path.clone())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(
            trusted,
            std::collections::HashSet::from([dir.join("intact")])
        );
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

#[cfg(test)]
mod pipeline_tests {
    use super::*;
    use steam_vent_proto::content_manifest::{
        content_manifest_payload::FileMapping, ContentManifestPayload,
    };

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("smd-engine-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn chunk(offset: u64, data: &[u8]) -> ChunkData {
        ChunkData {
            offset: Some(offset),
            cb_original: Some(data.len() as u32),
            sha: Some(Sha1::digest(data).to_vec()),
            ..Default::default()
        }
    }

    fn mapping(name: &str, size: u64, chunks: Vec<ChunkData>) -> FileMapping {
        FileMapping {
            filename: Some(name.to_owned()),
            size: Some(size),
            chunks,
            ..Default::default()
        }
    }

    fn manifest(mappings: Vec<FileMapping>) -> DecodedManifest {
        DecodedManifest {
            payload: ContentManifestPayload {
                mappings,
                ..Default::default()
            },
        }
    }

    async fn offline(
        dir: &TestDir,
        data: DecodedManifest,
        cancel: Arc<AtomicBool>,
        progress: impl Fn(NativeDownloadProgress) + Send + Sync + 'static,
    ) -> Result<NativeDownloadOutcome, String> {
        download_chunks_from_manifest(
            Client::new(),
            Arc::new(SteamSession::new()),
            Arc::new(ServerPool::new(vec![], 1)),
            1,
            2,
            [0; 32],
            data,
            dir.0.clone(),
            cancel,
            Arc::new(AtomicBool::new(false)),
            progress,
            2,
            ResumeOptions {
                checkpoint: Some(dir.0.join("checkpoint.json")),
                manifest_id: "fixture".into(),
                trust_checkpoint: true,
            },
        )
        .await
    }

    #[tokio::test]
    async fn fresh_zero_chunks_and_partial_files_are_verified_before_skipping() {
        let dir = TestDir::new();
        std::fs::write(dir.0.join("partial"), b"ab").unwrap();
        let data = manifest(vec![
            mapping("partial", 5, vec![chunk(3, &[0; 2]), chunk(0, b"ab\0")]),
            mapping("empty", 7, vec![chunk(0, &[0; 7])]),
            mapping("nested\\data", 131075, vec![chunk(0, &vec![0; 131075])]),
        ]);
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let output = events.clone();
        let result = offline(&dir, data, Arc::new(AtomicBool::new(false)), move |p| {
            output.lock().unwrap().push(p)
        })
        .await
        .unwrap();
        assert_eq!(result.downloaded_bytes, 0);
        assert_eq!(result.files_written, 3);
        assert_eq!(result.bytes_written, 131087);
        assert_eq!(std::fs::read(dir.0.join("partial")).unwrap(), b"ab\0\0\0");
        let events = events.lock().unwrap();
        assert_eq!(events.iter().filter(|p| p.percent == 100.0).count(), 1);
        let last = events.last().unwrap();
        assert_eq!(last.skipped_chunks, 4);
        assert_eq!(last.completed_chunks, 4);
        assert_eq!(last.skipped_bytes, 131087);
        assert_eq!(last.network_bytes, 0);
    }

    #[tokio::test]
    async fn cancellation_saves_only_the_contiguous_verified_prefix_and_can_resume() {
        let dir = TestDir::new();
        let path = dir.0.join("data");
        std::fs::write(&path, b"AAAACCCCAAAA").unwrap();
        let data = || {
            manifest(vec![
                mapping(
                    "data",
                    12,
                    vec![chunk(0, b"AAAA"), chunk(4, b"AAAA"), chunk(8, b"AAAA")],
                ),
                mapping("other", 4, vec![chunk(0, b"AAAA")]),
            ])
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let result = offline(&dir, data(), cancel, move |progress| {
            if progress.skipped_chunks == 2 {
                stop.store(true, Ordering::SeqCst);
            }
        })
        .await;
        assert_eq!(result.err().as_deref(), Some("cancelled"));
        let checkpoint = dir.0.join("checkpoint.json");
        assert_eq!(load_checkpoint(&checkpoint, "fixture", 4), Some(1));
        std::fs::write(path, b"AAAAAAAAAAAA").unwrap();
        std::fs::write(dir.0.join("other"), b"AAAA").unwrap();
        let result = offline(&dir, data(), Arc::new(AtomicBool::new(false)), |_| {})
            .await
            .unwrap();
        assert_eq!(result.downloaded_bytes, 0);
        assert_eq!(result.bytes_written, 16);
        assert!(!checkpoint.exists());
    }

    #[test]
    fn resizing_a_trusted_file_invalidates_the_checkpoint_before_restart() {
        let dir = TestDir::new();
        let path = dir.0.join("checkpoint.json");
        let mut checkpoint = CheckpointTracker::new(Some(path.clone()), "fixture".into(), 100);
        for i in 0..100 {
            checkpoint.mark(i);
        }
        checkpoint.save();
        std::fs::write(dir.0.join("file"), b"a").unwrap();
        let resume = ResumeOptions {
            checkpoint: Some(path.clone()),
            manifest_id: "fixture".into(),
            trust_checkpoint: true,
        };
        let data = || {
            manifest(vec![mapping(
                "file",
                100,
                (0..100).map(|i| chunk(i, b"a")).collect(),
            )])
        };
        for _ in 0..2 {
            let plan = prepare_files(data(), &dir.0, &AtomicBool::new(false), &resume).unwrap();
            assert_eq!(plan.watermark, None);
            assert!(!path.exists());
            assert_eq!(
                verify_batch(
                    plan.files[0].clone(),
                    (0..100).collect(),
                    Arc::new(AtomicBool::new(false))
                ),
                vec![(0, 1)]
            );
        }
    }

    #[test]
    fn out_of_order_writes_reuse_the_handle_and_keep_file_offsets() {
        let dir = TestDir::new();
        let path = dir.0.join("data");
        let writer = FileWriter::default();
        assert!(writer.write(&path, 0, b"absent").is_err());
        std::fs::write(&path, [0; 12]).unwrap();
        writer.write(&path, 8, b"last").unwrap();
        writer.write(&path, 0, b"zero").unwrap();
        writer.write(&path, 4, b"next").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"zeronextlast");
    }

    #[test]
    fn verification_rejects_short_reads_bad_digests_and_overflow() {
        let dir = TestDir::new();
        let path = dir.0.join("data");
        std::fs::write(&path, b"abc").unwrap();
        let file = Arc::new(PlannedFile {
            path,
            first: 12,
            original_len: 3,
            size_matches: false,
            chunks: vec![
                chunk(2, b"c"),
                chunk(0, b"a"),
                chunk(0, b"abcX"),
                chunk(1, b"a"),
                chunk(u64::MAX, b"a"),
            ],
        });
        let verified = verify_batch(file, vec![0, 1, 2, 3, 4], Arc::new(AtomicBool::new(false)));
        assert_eq!(verified, vec![(13, 1), (12, 1)]);
    }

    #[test]
    fn preparation_rejects_paths_outside_the_target() {
        let dir = TestDir::new();
        let data = manifest(vec![mapping("../other", 1, vec![chunk(0, b"x")])]);
        assert!(prepare_files(
            data,
            &dir.0,
            &AtomicBool::new(false),
            &ResumeOptions::default()
        )
        .is_err());
    }
}
