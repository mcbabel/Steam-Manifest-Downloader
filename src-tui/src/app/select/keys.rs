use super::*;

impl App {
    pub(super) fn has_depot_key(&self, depot: &DepotRow) -> bool {
        depot.depot_key.as_deref().is_some_and(|key| !key.trim().is_empty())
            || (self.wiz.from_search && self.wiz.search_key_vdf.as_ref()
                .and_then(|keys| keys.get(&depot.depot_id))
                .is_some_and(|key| !key.trim().is_empty()))
    }

    fn depots_without_key(&self) -> Vec<String> {
        self.wiz
            .parsed
            .as_ref()
            .map(|p| {
                p.depots
                    .iter()
                    .filter(|d| !self.has_depot_key(d))
                    .filter(|d| !self.wiz.depot_pics.get(&d.depot_id).is_some_and(|m| m.role == DepotRole::Redistributable))
                    .map(|d| d.depot_id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn look_for_steam_keys(&mut self) {
        let Some(app_id) = self.wiz.parsed.as_ref().map(|p| p.main_app_id.clone()) else {
            return;
        };
        self.wiz.steam_keys_asked = Some(app_id.clone());
        let missing = self.depots_without_key();
        self.spawn(async move {
            let found = smd_core::services::steam_local_keys::read(&missing).await;
            apply(move |app| {
                let Some(parsed) = app.wiz.parsed.as_mut().filter(|p| p.main_app_id == app_id) else {
                    return;
                };
                let mut count = 0;
                for d in parsed.depots.iter_mut() {
                    if let Some(key) = found.keys.get(&d.depot_id) {
                        d.depot_key = Some(key.clone());
                        count += 1;
                    }
                }
                app.emit(
                    "steam_keys_used",
                    Some(serde_json::json!({ "found": count, "missing": missing.len() - count })),
                );
                app.wiz.steam_keys_note = Some(if !found.steam_found {
                    (Tone::Warning, t("select.steamKeysNoSteam"))
                } else if count > 0 {
                    (Tone::Success, tf("select.steamKeysFound", &[("found", &count), ("count", &missing.len())]))
                } else {
                    (Tone::Warning, t("select.steamKeysNone"))
                });
            })
        });
    }

    pub(in crate::app) fn apply_key_file(&mut self, path: String) {
        let Some(app_id) = self.wiz.parsed.as_ref().map(|p| p.main_app_id.clone()) else {
            return;
        };
        let missing = self.depots_without_key();
        self.spawn(async move {
            let r = smd_core::ops::files::read_key_file(&path).await;
            apply(move |app| {
                let Some(parsed) = app.wiz.parsed.as_mut().filter(|p| p.main_app_id == app_id) else {
                    return;
                };
                app.wiz.steam_keys_asked = Some(app_id);
                let keys = match r {
                    Ok(k) => k,
                    Err(e) => {
                        app.report_error("select", &e);
                        app.wiz.steam_keys_note = Some((Tone::Warning, crate::i18n::localize_error(&e)));
                        return;
                    }
                };
                let mut count = 0;
                for d in parsed.depots.iter_mut().filter(|d| missing.contains(&d.depot_id)) {
                    if let Some(key) = keys.get(&d.depot_id) {
                        d.depot_key = Some(key.clone());
                        count += 1;
                    }
                }
                app.emit(
                    "key_file_used",
                    Some(serde_json::json!({ "found": count, "missing": missing.len() - count, "where": "select" })),
                );
                app.wiz.steam_keys_note = Some(if count > 0 {
                    (Tone::Success, tf("select.keyFileFound", &[("found", &count), ("count", &missing.len())]))
                } else {
                    (Tone::Warning, t("select.keyFileNone"))
                });
            })
        });
    }

    pub(super) fn render_steam_keys_offer(&self, sv: &mut ScrollView, w: u16, ctx: &mut Ctx) {
        if self.acct.uses_account() {
            return;
        }
        if let Some((tone, msg)) = &self.wiz.steam_keys_note {
            let h = widgets::status_height(msg, w);
            let r_ = sv.next(h);
            widgets::status(&mut sv.buf, r_, *tone, msg, self.tick);
            sv.gap(1);
            return;
        }
        let Some(app_id) = self.wiz.parsed.as_ref().map(|p| p.main_app_id.clone()) else {
            return;
        };
        let missing = self.depots_without_key().len();
        if missing == 0 || self.wiz.steam_keys_asked.as_deref() == Some(app_id.as_str()) {
            return;
        }
        let msg = tf("select.steamKeysOffer", &[("count", &missing)]);
        let h = widgets::status_height(&msg, w);
        let r_ = sv.next(h);
        widgets::status(&mut sv.buf, r_, Tone::Info, &msg, self.tick);
        let r_ = sv.next(1);
        widgets::buttons(
            &mut sv.buf,
            ctx,
            r_,
            &[
                ButtonSpec::new(t("select.steamKeysLook"), Fid::new("select.steamKeysLook"), Action::SteamKeys(true), Btn::Primary),
                ButtonSpec::new(t("select.keysFromFile"), Fid::new("select.keysFromFile"), Action::KeysFromFile, Btn::Secondary),
                ButtonSpec::new(t("select.steamKeysNo"), Fid::new("select.steamKeysNo"), Action::SteamKeys(false), Btn::Secondary),
            ],
            false,
        );
        sv.gap(1);
    }
}
