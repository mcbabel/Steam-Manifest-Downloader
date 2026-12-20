use super::*;

pub(super) fn fetch_depot_metadata_async(app: &mut App, app_id: String) {
    let serial = app.state.parsed_serial;
    app.tasks.call("fetch_depot_metadata", json!({ "appId": app_id }), move |app, depots: Result<Vec<Value>, String>| {
        if app.state.parsed_serial != serial {
            return;
        }
        for info in depots.unwrap_or_default() {
            render_depot_tags(app, &info);
        }
    });
}

pub(super) fn fetch_depot_names_from_steam(app: &mut App, app_id: String) {
    let serial = app.state.parsed_serial;
    app.tasks.call("fetch_depot_metadata_steam", json!({ "appId": app_id }), move |app, depots: Result<Vec<Value>, String>| {
        if app.state.parsed_serial != serial {
            return;
        }
        let depots = match depots {
            Ok(depots) => depots,
            Err(_) => {
                app.state.depot_auto_pending = false;
                return;
            }
        };
        app.state.depot_pics_info.clear();
        for meta in &depots {
            let id = str_of(meta, "depotId");
            if id.is_empty() {
                continue;
            }
            app.state.depot_pics_info.insert(id.clone(), meta.clone());
            match meta["name"].as_str().map(str::trim).filter(|name| !name.is_empty()) {
                Some(label) => {
                    app.state.depot_names.insert(id.clone(), label.to_string());
                    app.state.depot_name_shown.insert(id.clone(), label.to_string());
                }
                None => {
                    app.state.depot_name_shown.remove(&id);
                }
            }
            app.state.depot_badge_shown.insert(id.clone());
            mark_empty_manifest(app, meta);
            if meta["role"] == "redistributable" {
                app.state.depot_nokey_removed.insert(id);
            }
        }
        reorder_depot_cards(app);
        update_download_button(app);
        if !app.ui.hidden("steam-keys-offer") {
            offer_steam_keys(app);
        }
        app.ui.set_disabled("btn-auto-select", depots.is_empty());
        app.state.depot_pics_list = Some(depots.clone());
        sync_dlc_button(app);
        maybe_fill_latest_manifests(app, depots);
    });
}

fn mark_empty_manifest(app: &mut App, meta: &Value) {
    let gid = str_of(meta, "manifestGid");
    if meta["manifestSize"].as_u64() != Some(0) || gid.is_empty() {
        return;
    }
    let id = str_of(meta, "depotId");
    let matches = app.state.parsed_data.as_ref().and_then(|data| data.depots.iter().find(|d| d.depot_id == id)).is_some_and(|depot| depot.manifest_id == gid);
    if !matches {
        return;
    }
    app.state.depot_empty_note.insert(id, localized(|i18n| tr!(i18n, "select.emptyManifest")));
}

fn latest_from_pics(depots: &[Value]) -> HashMap<String, String> {
    depots.iter().filter_map(|d| Some((opt_str(d, "depotId")?, opt_str(d, "manifestGid")?))).collect()
}

fn apply_latest_manifests(app: &mut App, latest: &HashMap<String, String>, origin: &str, source: &str) -> usize {
    let Some(data) = app.state.parsed_data.clone() else { return 0 };
    let mut changed = 0;
    let mut matched = 0;
    for depot in &data.depots {
        let id = &depot.depot_id;
        let Some(gid) = latest.get(id) else { continue };
        matched += 1;
        if app.state.depot_manifests.contains_key(id) {
            continue;
        }
        let current = app.state.depot_custom.get(id).map(|v| v.trim().to_string()).unwrap_or_default();
        let was_latest = app.state.depot_latest.contains(id);
        if !current.is_empty() && !was_latest {
            continue;
        }
        if was_latest && current == *gid && *gid != depot.manifest_id {
            continue;
        }
        if *gid == depot.manifest_id {
            if was_latest {
                app.state.depot_custom.remove(id);
                app.state.depot_latest.remove(id);
                changed += 1;
            }
            continue;
        }
        app.state.depot_custom.insert(id.clone(), gid.clone());
        app.state.depot_latest.insert(id.clone());
        changed += 1;
    }
    let none = if matched == 0 { "select.latestNoMatch" } else { "select.latestNone" };
    app.ui.set_text_with(&app.i18n, "latest-manifests-note", move |i18n| if changed > 0 { tr!(i18n, "select.latestApplied", count = changed) } else { i18n.t(none).to_string() });
    app.ui.show("latest-manifests-note");
    if origin == "button" {
        let text = if changed > 0 { t!(app, "select.latestAppliedShort", count = changed) } else { app.i18n.t(none).to_string() };
        ui::show_toast(app, text, if changed > 0 { "success" } else { "info" }, 4000);
    }
    app.emit_event("manifest_tool", smd_core::services::diag::manifest_refresh(origin, source, matched, data.depots.len(), changed));
    changed
}

fn maybe_fill_latest_manifests(app: &mut App, depots: Vec<Value>) {
    let serial = app.state.parsed_serial;
    app.tasks.call("get_settings", Value::Null, move |app, settings: Result<Value, String>| {
        if app.state.parsed_serial != serial {
            return;
        }
        let settings = settings.unwrap_or(Value::Null);
        let wanted = app.state.latest_on_select || settings["latest_manifests"].as_bool().unwrap_or(false);
        let origin = if app.state.latest_on_select { "update" } else { "setting" };
        app.state.latest_on_select = false;
        if wanted {
            apply_latest_manifests(app, &latest_from_pics(&depots), origin, "steam");
        }
        maybe_auto_select_depots(app, depots, settings);
    });
}

pub fn fetch_latest_manifests_for_all(app: &mut App) {
    let Some(data) = app.state.parsed_data.as_ref() else { return };
    let serial = app.state.parsed_serial;
    app.ui.set_disabled("btn-latest-manifests", true);
    app.tasks.call("fetch_latest_manifest_ids", json!({ "appId": data.main_app_id }), move |app, result: Result<Value, String>| {
        if app.state.parsed_serial != serial {
            return;
        }
        app.ui.set_disabled("btn-latest-manifests", false);
        match result {
            Ok(result) => {
                let latest: HashMap<String, String> = result["manifests"]
                    .as_object()
                    .map(|map| map.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str().map(str::to_string).or_else(|| v.as_u64().map(|n| n.to_string()))?))).collect())
                    .unwrap_or_default();
                apply_latest_manifests(app, &latest, "button", &str_of(&result, "source"));
            }
            Err(error) => {
                let shown = error.clone();
                app.ui.set_text_with(&app.i18n, "latest-manifests-note", move |i18n| tr!(i18n, "depots.fetchLatestError", message = i18n.localize_error(&shown)));
                app.ui.show("latest-manifests-note");
                app.emit_event("manifest_tool", json!({ "action": "fetch_latest_all", "origin": "button", "ok": false, "key": telemetry::error_key_or_unmatched(&error) }));
            }
        }
    });
}
