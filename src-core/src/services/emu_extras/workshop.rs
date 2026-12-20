use super::*;

pub fn parse_workshop_id(text: &str) -> Option<String> {
    let text = text.trim();
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_digit()) {
        return Some(text.to_string());
    }
    let after = text.split("id=").nth(1)?;
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    (!digits.is_empty()).then_some(digits)
}

fn read_mods_json(dir: &Path) -> serde_json::Map<String, Value> {
    read_json(&dir.join(MODS_JSON))
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub fn mods(target: &Path) -> Vec<ModEntry> {
    let Some(dir) = settings_dir(target) else { return Vec::new() };
    let meta = read_mods_json(&dir);
    let Ok(entries) = fs::read_dir(dir.join(MODS_DIR)) else { return Vec::new() };
    let mut out: Vec<ModEntry> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let id = e.file_name().to_string_lossy().to_string();
            let info = meta.get(&id);
            let (files, size_bytes, _) = dir_stats(&e.path());
            let preview = info
                .and_then(|i| i.get("preview_filename"))
                .and_then(|v| v.as_str())
                .map(|f| dir.join(MOD_IMAGES_DIR).join(&id).join(f))
                .filter(|p| p.is_file())
                .map(|p| p.to_string_lossy().to_string());
            ModEntry {
                title: info
                    .and_then(|i| i.get("title"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&id)
                    .to_string(),
                id,
                files,
                size_bytes,
                preview,
            }
        })
        .collect();
    out.sort_by_key(|m| m.title.to_lowercase());
    out
}

fn copy_tree(src: &Path, dest: &Path) -> Result<(Option<String>, u64), String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    if src.is_file() {
        let name = src.file_name().ok_or("bad file")?;
        fs::copy(src, dest.join(name)).map_err(|e| e.to_string())?;
        let size = fs::metadata(src).map(|m| m.len()).unwrap_or(0);
        return Ok((Some(name.to_string_lossy().to_string()), size));
    }
    let mut first: Option<String> = None;
    let mut total = 0;
    for entry in WalkDir::new(src).follow_links(false).into_iter().flatten() {
        let Ok(rel) = entry.path().strip_prefix(src) else { continue };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out = dest.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::copy(entry.path(), &out).map_err(|e| e.to_string())?;
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
            if first.is_none() {
                first = Some(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    Ok((first, total))
}

async fn workshop_details(http: &reqwest::Client, id: &str) -> Option<Value> {
    let resp = http
        .post("https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("itemcount=1&publishedfileids%5B0%5D={}", id))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let body: Value = resp.json().await.ok()?;
    let d = body.pointer("/response/publishedfiledetails/0")?.clone();
    (d.get("result").and_then(|r| r.as_i64()) == Some(1)).then_some(d)
}

async fn download_preview(http: &reqwest::Client, url: &str) -> Option<(Vec<u8>, &'static str)> {
    if !url.starts_with("https://") {
        return None;
    }
    let resp = http.get(url).send().await.ok()?.error_for_status().ok()?;
    let mime = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = if mime.contains("png") { "png" } else if mime.contains("gif") { "gif" } else { "jpg" };
    let bytes = resp.bytes().await.ok()?;
    (bytes.len() <= MAX_PREVIEW_BYTES).then(|| (bytes.to_vec(), ext))
}

pub async fn add_mod(
    http: &reqwest::Client,
    targets: &[String],
    app_id: &str,
    id_text: &str,
    src: &Path,
) -> Result<AddedMod, String> {
    let id = parse_workshop_id(id_text).ok_or("Enter the workshop ID or link of the mod")?;
    let dirs = settings_dirs(targets)?;
    let src_abs = src.canonicalize().map_err(|e| format!("read {}: {}", src.display(), e))?;
    for t in targets {
        let game = Path::new(t).parent().and_then(|p| p.canonicalize().ok());
        if let Some(game) = game {
            if src_abs.is_dir() && (game.starts_with(&src_abs) || src_abs.starts_with(&game)) {
                return Err("Choose the mod's own folder, not the game's".into());
            }
        }
    }
    let details = workshop_details(http, &id).await;
    let title = details
        .as_ref()
        .and_then(|d| d.get("title"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&id)
        .to_string();
    let other_app = details
        .as_ref()
        .and_then(|d| d.get("consumer_app_id").or_else(|| d.get("creator_app_id")))
        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .map(|n| n.to_string())
        .filter(|app| !app_id.trim().is_empty() && app != app_id.trim() && app != "0");
    let preview = match details.as_ref().and_then(|d| d.get("preview_url")).and_then(|v| v.as_str()) {
        Some(url) => download_preview(http, url).await,
        None => None,
    };
    for dir in &dirs {
        let dest = dir.join(MODS_DIR).join(&id);
        let _ = fs::remove_dir_all(&dest);
        let (primary, total) = copy_tree(&src_abs, &dest)?;
        let mut entry = serde_json::json!({
            "title": title,
            "primary_filename": primary.clone().unwrap_or_default(),
            "total_files_sizes": total,
            "workshop_item_url": format!("https://steamcommunity.com/sharedfiles/filedetails/?id={}", id),
        });
        if let Some(d) = &details {
            for key in ["description", "time_created", "time_updated", "tags"] {
                if let Some(v) = d.get(key) {
                    if key == "tags" {
                        let tags: Vec<String> = v
                            .as_array()
                            .map(|a| a.iter().filter_map(|t| t.get("tag").and_then(|x| x.as_str()).map(str::to_string)).collect())
                            .unwrap_or_default();
                        entry["tags"] = Value::String(tags.join(","));
                    } else {
                        entry[key] = v.clone();
                    }
                }
            }
        }
        if let Some((bytes, ext)) = &preview {
            let img_dir = dir.join(MOD_IMAGES_DIR).join(&id);
            let _ = fs::remove_dir_all(&img_dir);
            fs::create_dir_all(&img_dir).map_err(|e| e.to_string())?;
            let name = format!("preview.{}", ext);
            fs::write(img_dir.join(&name), bytes).map_err(|e| e.to_string())?;
            entry["preview_filename"] = Value::String(name);
        }
        let mut all = read_mods_json(dir);
        all.insert(id.clone(), entry);
        fs::write(dir.join(MODS_JSON), serde_json::to_string_pretty(&Value::Object(all)).unwrap_or_default())
            .map_err(|e| format!("write {}: {}", MODS_JSON, e))?;
    }
    Ok(AddedMod { id, title, other_app })
}

pub fn remove_mod(targets: &[String], id: &str) -> Result<(), String> {
    let id = parse_workshop_id(id).ok_or("Enter the workshop ID or link of the mod")?;
    for dir in settings_dirs(targets)? {
        let _ = fs::remove_dir_all(dir.join(MODS_DIR).join(&id));
        let _ = fs::remove_dir_all(dir.join(MOD_IMAGES_DIR).join(&id));
        let mut all = read_mods_json(&dir);
        if all.remove(&id).is_some() {
            let path = dir.join(MODS_JSON);
            if all.is_empty() {
                let _ = fs::remove_file(&path);
            } else {
                fs::write(&path, serde_json::to_string_pretty(&Value::Object(all)).unwrap_or_default())
                    .map_err(|e| format!("write {}: {}", MODS_JSON, e))?;
            }
        }
    }
    Ok(())
}
