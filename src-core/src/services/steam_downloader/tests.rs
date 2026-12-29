use super::planning::verify_batch;
use super::*;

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
        fs::write(&checkpoint, include_bytes!("../../../tests/fixtures/1.5.0/resume.json")).await.unwrap();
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
                transfer: Default::default(),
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
                transfer: Default::default(),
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
            transfer: Default::default(),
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

#[tokio::test]
async fn parallel_requests_share_one_lookup_per_content_server() {
    let calls = Arc::new(AtomicU32::new(0));
    let cache = Arc::new(TokenCache::default());
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..16 {
        let calls = calls.clone();
        let cache = cache.clone();
        tasks.spawn(async move {
            get_or_fetch_token(&cache, "one", || async {
                calls.fetch_add(1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                Ok(Some("fixture".to_owned()))
            }).await
        });
    }
    while let Some(task) = tasks.join_next().await {
        assert_eq!(task.unwrap().unwrap().as_deref(), Some("fixture"));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let next = get_or_fetch_token(&cache, "two", || async { Ok(None) }).await;
    assert!(next.unwrap().is_none());
}

fn test_transfer(servers: Vec<CdnServer>) -> Transfer {
    Transfer {
        stats: Default::default(),
        http: Client::new(),
        session: Arc::new(SteamSession::new()),
        pool: Arc::new(ServerPool::new(servers, 1)),
        app_id: 1,
        depot_id: 2,
        depot_key: [0; 32],
        cancel: Arc::default(),
        pause: Arc::default(),
        network: Semaphore::new(1),
        processing: Arc::new(Semaphore::new(1)),
    }
}

#[tokio::test]
async fn a_denial_stops_both_manifest_and_chunk_requests() {
    let server = CdnServer { host: "test.invalid".into(), steam_cache: true, ..Default::default() };
    let transfer = Arc::new(test_transfer(vec![server]));
    let cache = &transfer.pool.token_cache;
    let rejection = steam_vent::EResult::AccessDenied;
    let _ = get_or_fetch_token(cache, "test.invalid", || async { Err(CdnTokenError::Rejected(rejection)) }).await;
    let manifest = fetch_manifest_with_fallback(
        &transfer.http, &transfer.pool, transfer.session.clone(),
        transfer.app_id, transfer.depot_id, 1, 1, &transfer.depot_key,
    ).await;
    assert_eq!(manifest.err().as_deref(), Some("GetCDNAuthToken failed: AccessDenied"));
    let file = PlannedFile {
        path: PathBuf::new(),
        original_len: 0,
        size_matches: false,
        first: 0,
        chunks: vec![ChunkData { sha: Some(vec![0; 20]), ..Default::default() }],
    };
    let chunk = process_chunk(transfer, Arc::new(file), 0, Arc::default(), 0).await;
    assert_eq!(chunk.err().as_deref(), Some("GetCDNAuthToken failed: AccessDenied"));
}

#[tokio::test]
async fn partial_traffic_updates_speed_before_a_chunk_can_be_checkpointed() {
    let transfer = test_transfer(vec![]);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut state = DownloadState {
        checkpoint: CheckpointTracker::new(None, "test".into(), 1),
        status: NativeDownloadProgress {
            depot_id: 2, total_chunks: 1, total_bytes: 4096,
            completed_chunks: 0, completed_bytes: 0, network_bytes: 0,
            skipped_chunks: 0, skipped_bytes: 0, percent: 0.0,
        },
        emit: Box::new(move |p| { tx.send(p).unwrap(); }),
        last_emit: Instant::now(),
    };
    transfer.stats.begin(0);
    transfer.stats.request().received(512);
    let mut queue = ChunkQueue::default();
    let (release, ready) = tokio::sync::oneshot::channel();
    queue.tasks.spawn(async move {
        ready.await.unwrap();
        Ok(ChunkOutcome { index: 0, bytes_written: 4096, reserved: 0 })
    });
    let poll = queue.collect(&mut state, &transfer);
    let receive = async {
        let event = tokio::time::timeout(std::time::Duration::from_secs(4), rx.recv()).await.unwrap().unwrap();
        assert_eq!((event.network_bytes, event.completed_bytes, event.completed_chunks), (512, 0, 0));
        transfer.stats.request().received(1024);
        release.send(()).unwrap();
    };
    tokio::join!(poll, receive).0.unwrap();
    assert_eq!(state.status.network_bytes, 1536);
    assert_eq!(state.status.completed_bytes, 4096);
    assert_eq!(state.checkpoint.watermark, 1);
}

#[tokio::test]
async fn parallel_workers_share_negative_results_and_transient_failures() {
    for transient in [false, true] {
        let cache = Arc::new(TokenCache::default());
        let calls = Arc::new(AtomicU32::new(0));
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..16 {
            let cache = cache.clone();
            let calls = calls.clone();
            tasks.spawn(async move {
                get_or_fetch_token(&cache, "one", || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::task::yield_now().await;
                    if transient {
                        Err(CdnTokenError::Temporary("timeout".into()))
                    } else {
                        Ok(None)
                    }
                }).await
            });
        }
        while let Some(task) = tasks.join_next().await {
            let result = task.unwrap();
            if transient {
                assert!(matches!(result, Err(CdnTokenError::Temporary(_))));
            } else {
                assert!(result.unwrap().is_none());
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn only_temporary_failures_expire_and_cancelled_lookups_can_restart() {
    let cache = TokenCache::default();
    for (host, result) in [
        ("none", Ok(None)),
        ("refused", Err(CdnTokenError::Rejected(steam_vent::EResult::AccessDenied))),
        ("temporary", Err(CdnTokenError::Temporary("timeout".into()))),
    ] {
        let old = TokenSlot::new_with(Some((Instant::now() - TOKEN_RETRY_DELAY, result)));
        cache.lock().await.insert(host.to_owned(), Arc::new(old));
    }
    let fresh = || async { Ok(Some("fresh".into())) };
    assert!(get_or_fetch_token(&cache, "none", fresh).await.unwrap().is_none());
    assert!(matches!(get_or_fetch_token(&cache, "refused", fresh).await, Err(CdnTokenError::Rejected(_))));
    assert_eq!(get_or_fetch_token(&cache, "temporary", fresh).await.unwrap().as_deref(), Some("fresh"));
    let pending = get_or_fetch_token(&cache, "cancel", std::future::pending);
    assert!(tokio::time::timeout(std::time::Duration::from_millis(20), pending).await.is_err());
    assert_eq!(get_or_fetch_token(&cache, "cancel", fresh).await.unwrap().as_deref(), Some("fresh"));
}
