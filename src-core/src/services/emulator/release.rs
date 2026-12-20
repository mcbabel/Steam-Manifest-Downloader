use super::*;

pub fn cache_root(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("gbe_fork_cache")
}

fn vs_number(name: &str) -> Option<u32> {
    let lower = name.to_lowercase();
    let mut best: Option<u32> = None;
    let mut search = lower.as_str();
    while let Some(pos) = search.find("vs") {
        let rest = &search[pos + 2..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u32>() {
            best = Some(best.map_or(n, |b| b.max(n)));
        }
        search = rest;
    }
    best
}

pub(super) fn pick_asset<'a>(
    assets: &'a [serde_json::Value],
    name: &str,
    keyword: &str,
    extension: &str,
    required: &[&str],
    excluded: &[&str],
) -> Result<&'a serde_json::Value, String> {
    let mut candidates: Vec<&serde_json::Value> = assets
        .iter()
        .filter(|a| {
            a.get("name").and_then(|v| v.as_str()).is_some_and(|n| {
                let lower = n.to_lowercase();
                lower.contains(keyword)
                    && lower.ends_with(extension)
                    && required.iter().all(|r| lower.contains(r))
                    && !excluded.iter().any(|x| lower.contains(x))
            })
        })
        .collect();
    candidates.sort_by_key(|a| {
        let n = a.get("name").and_then(|v| v.as_str()).and_then(vs_number);
        (n.is_none(), n.map(std::cmp::Reverse))
    });
    if let Some(a) = candidates.iter().find(|a| {
        a.get("name")
            .and_then(|v| v.as_str())
            .and_then(vs_number)
            .is_some()
    }) {
        return Ok(a);
    }
    if let Some(a) = assets
        .iter()
        .find(|a| a.get("name").and_then(|v| v.as_str()) == Some(name))
    {
        return Ok(a);
    }
    if let Some(a) = candidates.into_iter().next() {
        return Ok(a);
    }
    let available: Vec<String> = assets
        .iter()
        .filter_map(|a| {
            a.get("name")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .collect();
    Err(format!(
        "Asset {} not present in release (available: {})",
        name,
        if available.is_empty() {
            "none".to_string()
        } else {
            available.join(", ")
        }
    ))
}

#[derive(Debug, Deserialize)]
struct BundledRelease {
    tag: String,
    #[serde(default)]
    published_at: String,
    windows: String,
    linux: String,
}

pub(super) fn bundled_release_info(app_data_dir: &Path) -> Option<ReleaseInfo> {
    let manifest = crate::paths::bundled_file(&["gbe_fork", "release.json"])?;
    let dir = manifest.parent()?.to_path_buf();
    let release: BundledRelease = serde_json::from_slice(&fs::read(&manifest).ok()?).ok()?;
    let windows = dir.join(&release.windows);
    let linux = dir.join(&release.linux);
    let windows_size = fs::metadata(&windows).ok().filter(|m| m.is_file())?.len();
    let linux_size = fs::metadata(&linux).ok().filter(|m| m.is_file())?.len();
    let root = cache_root(app_data_dir).join(&release.tag);
    Some(ReleaseInfo {
        windows_cached: root
            .join(Platform::Windows.cache_subdir())
            .join(".extracted")
            .exists(),
        linux_cached: root
            .join(Platform::Linux.cache_subdir())
            .join(".extracted")
            .exists(),
        tag: release.tag,
        published_at: release.published_at,
        windows_url: windows.to_string_lossy().to_string(),
        windows_size,
        linux_url: linux.to_string_lossy().to_string(),
        linux_size,
        cache_root: root.to_string_lossy().to_string(),
        bundled: true,
        local_tag: None,
    })
}

pub async fn fetch_release_info(client: &Client, app_data_dir: &Path) -> Result<ReleaseInfo, String> {
    if let Some(info) = bundled_release_info(app_data_dir) {
        return Ok(info);
    }
    match fetch_release_online(client, app_data_dir).await {
        Ok(info) => Ok(info),
        Err(e) => match offline_release_info(app_data_dir) {
            Some(info) => {
                crate::dlog!("emu", "release info unavailable ({}), using cached {}", e, info.tag);
                Ok(info)
            }
            None => Err(e),
        },
    }
}

pub fn offline_release_info(app_data_dir: &Path) -> Option<ReleaseInfo> {
    let (tag, root) = local_release(app_data_dir, "")?;
    Some(ReleaseInfo {
        tag,
        published_at: String::new(),
        windows_url: String::new(),
        windows_size: 0,
        linux_url: String::new(),
        linux_size: 0,
        windows_cached: root.join(Platform::Windows.cache_subdir()).join(".extracted").exists(),
        linux_cached: root.join(Platform::Linux.cache_subdir()).join(".extracted").exists(),
        cache_root: root.to_string_lossy().to_string(),
        bundled: false,
        local_tag: None,
    })
}

async fn fetch_release_online(client: &Client, app_data_dir: &Path) -> Result<ReleaseInfo, String> {
    let resp = client
        .get(RELEASES_API)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("GitHub fetch failed: {}", crate::services::net::describe(&e)))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub returned HTTP {}", resp.status()));
    }

    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("GitHub JSON parse failed: {}", e))?;

    let tag = body
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or("Missing tag_name in release info")?
        .to_string();
    let published_at = body
        .get("published_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let assets = body
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or("Missing assets array")?;

    let pick = |platform: Platform| -> Result<(String, u64), String> {
        let name = platform.asset_name();
        let (keyword, extension, required, excluded) = platform.asset_match();
        let a = pick_asset(assets, name, keyword, extension, required, excluded)?;
        let url = a
            .get("browser_download_url")
            .and_then(|v| v.as_str())
            .ok_or("Asset has no browser_download_url")?
            .to_string();
        let size = a.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        Ok((url, size))
    };

    let (windows_url, windows_size) = pick(Platform::Windows)?;
    let (linux_url, linux_size) = pick(Platform::Linux)?;

    let root = cache_root(app_data_dir).join(&tag);
    let windows_cached = root.join(Platform::Windows.cache_subdir()).join(".extracted").exists();
    let linux_cached = root.join(Platform::Linux.cache_subdir()).join(".extracted").exists();

    Ok(ReleaseInfo {
        tag,
        published_at,
        windows_url,
        windows_size,
        linux_url,
        linux_size,
        windows_cached,
        linux_cached,
        cache_root: root.to_string_lossy().to_string(),
        bundled: false,
        local_tag: None,
    })
    .map(|mut info: ReleaseInfo| {
        if !info.windows_cached && !info.linux_cached {
            info.local_tag = local_release(app_data_dir, &info.tag).map(|(t, _)| t);
        }
        info
    })
}

pub fn local_release(app_data_dir: &Path, except: &str) -> Option<(String, PathBuf)> {
    let root = cache_root(app_data_dir);
    let mut tags: Vec<(std::time::SystemTime, String)> = fs::read_dir(&root)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|tag| tag != except)
        .filter(|tag| {
            [Platform::Windows, Platform::Linux]
                .iter()
                .any(|p| root.join(tag).join(p.cache_subdir()).join(".extracted").exists())
        })
        .map(|tag| {
            let t = fs::metadata(root.join(&tag)).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
            (t, tag)
        })
        .collect();
    tags.sort();
    let (_, tag) = tags.pop()?;
    let path = root.join(&tag);
    Some((tag, path))
}

pub fn local_info(app_data_dir: &Path, base: &ReleaseInfo) -> Option<ReleaseInfo> {
    let (tag, root) = local_release(app_data_dir, &base.tag)?;
    Some(ReleaseInfo {
        tag,
        windows_cached: root.join(Platform::Windows.cache_subdir()).join(".extracted").exists(),
        linux_cached: root.join(Platform::Linux.cache_subdir()).join(".extracted").exists(),
        cache_root: root.to_string_lossy().to_string(),
        local_tag: None,
        ..base.clone()
    })
}

pub fn platform_cached(info: &ReleaseInfo, platform: Platform) -> bool {
    PathBuf::from(&info.cache_root)
        .join(platform.cache_subdir())
        .join(".extracted")
        .exists()
}

fn prune_keep(rel: &Path) -> bool {
    let lower = rel.to_string_lossy().replace('\\', "/").to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    name == ".extracted"
        || name.ends_with(".dll")
        || name.ends_with(".so")
        || name.contains(".so.")
        || (lower.contains("tools/lobby_connect/") && name.starts_with("lobby_connect"))
        || (lower.contains("steamclient_experimental/")
            && (name.starts_with("steamclient_loader") || name == "coldclientloader.ini"))
        || (lower.contains("controller.example/glyphs/") && name.ends_with(".png"))
}

pub fn tools_present(platform_dir: &Path, platform: Platform) -> bool {
    let has = |name: &str| {
        WalkDir::new(platform_dir)
            .max_depth(6)
            .into_iter()
            .flatten()
            .any(|e| e.file_type().is_file() && e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
    };
    match platform {
        Platform::Windows => has("lobby_connect_x64.exe") && has("steamclient_loader_x64.exe"),
        Platform::Linux => has("lobby_connect_x64"),
    }
}

pub fn forget_extracted(info: &ReleaseInfo, platform: Platform) {
    let _ = fs::remove_file(PathBuf::from(&info.cache_root).join(platform.cache_subdir()).join(".extracted"));
}

pub(super) fn prune_platform_dir(dir: &Path) {
    for entry in WalkDir::new(dir)
        .min_depth(1)
        .contents_first(true)
        .into_iter()
        .flatten()
    {
        let path = entry.path();
        if path.is_file() {
            let keep = path.strip_prefix(dir).is_ok_and(prune_keep);
            if !keep {
                let _ = fs::remove_file(path);
            }
        } else if path != dir {
            let _ = fs::remove_dir(path);
        }
    }
}

pub async fn ensure_cached(
    client: &Client,
    info: &ReleaseInfo,
    platform: Platform,
    on_progress: impl Fn(u64, u64) + Send + Sync,
) -> Result<PathBuf, String> {
    let platform_dir = PathBuf::from(&info.cache_root).join(platform.cache_subdir());
    let extracted_marker = platform_dir.join(".extracted");
    if extracted_marker.exists() {
        prune_platform_dir(&platform_dir);
        return Ok(platform_dir);
    }

    fs::create_dir_all(&platform_dir).map_err(|e| format!("create cache dir: {}", e))?;
    let asset_name = platform.asset_name();
    let asset_url = match platform {
        Platform::Windows => &info.windows_url,
        Platform::Linux => &info.linux_url,
    };
    let archive_path = platform_dir.join(asset_name);

    if !archive_path.exists() && info.bundled {
        fs::copy(asset_url, &archive_path)
            .map_err(|e| format!("copy bundled archive {}: {}", asset_url, e))?;
        let size = fs::metadata(&archive_path).map(|m| m.len()).unwrap_or(0);
        on_progress(size, size);
    }
    if !archive_path.exists() && asset_url.is_empty() {
        return Err(format!(
            "GitHub is not reachable and gbe_fork {} has no {} files on this PC yet",
            info.tag,
            platform.cache_subdir()
        ));
    }
    if !archive_path.exists() {
        let mut resp = client
            .get(asset_url)
            .header("User-Agent", USER_AGENT)
            .timeout(Duration::from_secs(600))
            .send()
            .await
            .map_err(|e| format!("download failed: {}", crate::services::net::describe(&e)))?;
        if !resp.status().is_success() {
            return Err(format!("download returned HTTP {}", resp.status()));
        }
        let total = match platform {
            Platform::Windows => info.windows_size,
            Platform::Linux => info.linux_size,
        };
        let tmp_path = platform_dir.join(format!("{}.part", asset_name));
        {
            let mut file =
                BufWriter::new(File::create(&tmp_path).map_err(|e| format!("create archive: {}", e))?);
            let mut downloaded: u64 = 0;
            let mut next_emit_at: u64 = 1024 * 1024;
            while let Some(chunk) = resp.chunk().await.map_err(|e| format!("chunk: {}", e))? {
                file.write_all(&chunk).map_err(|e| format!("write archive: {}", e))?;
                downloaded += chunk.len() as u64;
                if downloaded >= next_emit_at {
                    next_emit_at += 1024 * 1024;
                    on_progress(downloaded, total);
                }
            }
            file.flush().map_err(|e| format!("flush archive: {}", e))?;
            on_progress(downloaded, total);
        }
        fs::rename(&tmp_path, &archive_path).map_err(|e| format!("finalize archive: {}", e))?;
    }

    if let Err(e) = extract_archive(&archive_path, &platform_dir, platform) {
        if e.starts_with("AV_BLOCKED") {
            let _ = fs::remove_file(&archive_path);
        }
        return Err(e);
    }
    let _ = fs::remove_file(&archive_path);
    prune_platform_dir(&platform_dir);
    fs::write(&extracted_marker, info.tag.as_bytes())
        .map_err(|e| format!("write extracted marker: {}", e))?;

    Ok(platform_dir)
}

fn extract_archive(archive: &Path, dst: &Path, platform: Platform) -> Result<(), String> {
    match platform {
        Platform::Linux => extract_tar_bz2(archive, dst),
        Platform::Windows => extract_7z(archive, dst),
    }
}

fn extract_tar_bz2(archive: &Path, dst: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|e| format!("open archive: {}", e))?;
    let mut decoder = BzDecoder::new(BufReader::new(file));
    let mut tmp = Vec::with_capacity(64 * 1024 * 1024);
    decoder
        .read_to_end(&mut tmp)
        .map_err(|e| format!("bzip2 decompress: {}", e))?;
    let mut tar = Archive::new(io::Cursor::new(tmp));
    tar.unpack(dst).map_err(|e| format!("tar unpack: {}", e))?;
    Ok(())
}

fn extract_7z(archive: &Path, dst: &Path) -> Result<(), String> {
    sevenz_rust2::decompress_file(archive, dst).map_err(|e| {
        let msg = e.to_string();
        if is_antivirus_block(&e) {
            format!("AV_BLOCKED: {}", msg)
        } else {
            format!("7z decompress: {}", msg)
        }
    })
}

pub fn patch_error_class(error: &str) -> &'static str {
    if error.starts_with("AV_BLOCKED:") {
        "av_blocked"
    } else if error.starts_with("7z decompress:") || error.starts_with("tar unpack:") || error.starts_with("bzip2 decompress:") {
        "archive_extract"
    } else if ["create cache dir:", "create archive:", "write archive:", "flush archive:", "finalize archive:", "write extracted marker:"].iter().any(|prefix| error.starts_with(prefix)) {
        "cache_write_failed"
    } else if error.starts_with("copy bundled archive ") {
        "bundled_copy_failed"
    } else if error.contains("GitHub") {
        "release_fetch_failed"
    } else if error.starts_with("download failed:") || error.starts_with("chunk:") || error.contains("download returned HTTP") {
        "emu_download_failed"
    } else {
        "unknown"
    }
}

pub(super) fn is_antivirus_block(error: &sevenz_rust2::Error) -> bool {
    match error {
        sevenz_rust2::Error::Io(err, _) | sevenz_rust2::Error::FileOpen(err, _) => {
            matches!(err.raw_os_error(), Some(225 | 226))
        }
        _ => false,
    }
}
