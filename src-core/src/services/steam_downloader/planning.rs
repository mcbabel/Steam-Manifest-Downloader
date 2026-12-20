use super::*;

pub(super) fn prepare_files(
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

pub(super) fn verify_batch(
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

pub(super) async fn verify_files(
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
