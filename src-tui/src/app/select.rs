mod keys;
mod view;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use smd_core::ops::download::{DepotConfig, DownloadConfig};
use smd_core::services::depot_select;
use smd_core::services::steam_pics::{DepotMetadata, DepotRole};

use super::action::{Action, BrowsePurpose, InputId, ListId, ScrollTarget, Step};
use super::state::{DepotRow, ProgressState};
use super::{apply, hint, App, Modal};
use crate::i18n::{self, t, tf};
use crate::theme;
use crate::ui::widgets::{self, Btn, ButtonSpec, InputSpec, Tone};
use crate::ui::{split_h, take_bottom, take_top, Ctx, Fid, Kind, ScrollView};

fn bind_depot_row(ctx: &mut Ctx, r: Rect, list_fid: Fid, pos: usize) {
    ctx.row(r, list_fid, Action::ListSelect(ListId::Depots, pos), Action::ToggleDepot(pos));
    ctx.row(
        Rect::new(r.x, r.y, r.width.min(5), 1),
        list_fid,
        Action::ToggleDepot(pos),
        Action::ListSelect(ListId::Depots, pos),
    );
}

impl App {
    pub(super) fn dispatch_select(&mut self, a: &Action) -> bool {
        match a {
            Action::KeysFromFile => self.open_browser(super::action::BrowsePurpose::KeyFile),
            Action::SteamKeys(look) => {
                if *look {
                    self.look_for_steam_keys();
                } else {
                    self.wiz.steam_keys_asked = self.wiz.parsed.as_ref().map(|p| p.main_app_id.clone());
                }
            }
            Action::ToggleDepot(pos) => {
                self.touch_depot_selection();
                let vis = self.wiz.visible_depots();
                if let (Some(&i), Some(p)) = (vis.get(*pos), self.wiz.parsed.as_ref()) {
                    let id = p.depots[i].depot_id.clone();
                    if !self.wiz.selected.remove(&id) {
                        self.wiz.selected.insert(id);
                    }
                    self.wiz.depot_cursor = *pos;
                }
            }
            Action::AutoSelectDepots => {
                self.touch_depot_selection();
                self.apply_auto_selection(true);
            }
            Action::CancelAutoStart => self.wiz.auto_start_at = None,
            Action::FetchLatestManifests => self.fetch_latest_all(),
            Action::ToggleDlcSelection => {
                self.touch_depot_selection();
                let on = self.wiz.depot_include_dlc.unwrap_or(self.settings.include_dlc);
                self.wiz.depot_include_dlc = Some(!on);
                self.apply_auto_selection(true);
            }
            Action::SelectAll => {
                self.touch_depot_selection();
                if let Some(p) = &self.wiz.parsed {
                    self.wiz.selected = p.depots.iter().map(|d| d.depot_id.clone()).collect();
                }
            }
            Action::DeselectAll => {
                self.touch_depot_selection();
                self.wiz.selected.clear();
            }
            Action::ToggleShowSelected => {
                self.wiz.show_selected_only = !self.wiz.show_selected_only;
                self.wiz.depot_cursor = 0;
                self.wiz.depot_offset = 0;
            }
            Action::FetchLatest(i) => self.fetch_latest(*i),
            Action::ClearDepotManifest(i) => {
                if let Some(d) = self.wiz.parsed.as_mut().and_then(|p| p.depots.get_mut(*i)) {
                    d.uploaded_manifest = None;
                    d.status = None;
                }
            }
            Action::ToggleMask(id) => {
                if let Some(input) = self.input_mut(*id) {
                    input.masked = !input.masked;
                }
            }
            Action::StartDownload | Action::QueueAdd => {
                self.wiz.auto_start_at = None;
                let queue = matches!(a, Action::QueueAdd);
                let missing = self.selected_missing_keys();
                if missing.is_empty() {
                    self.check_download_space(queue);
                } else {
                    let ids = smd_core::ops::download::depot_list_preview(&missing);
                    self.queue_modal(Modal::confirm(
                        tf("select.selectedMissingKeys", &[("missing", &missing.len()), ("selected", &self.wiz.selected.len())]),
                        tf("select.missingKeyBody", &[("ids", &ids)]),
                        t("select.continueWithMissingKeys"),
                        t("advice.actions.review_selection"),
                        false,
                        Action::CheckSpace { queue },
                    ));
                }
            }
            Action::CheckSpace { queue } => {
                self.close_modal();
                self.check_download_space(*queue);
            }
            Action::StartDownloadAnyway => {
                self.close_modal();
                self.start_download();
            }
            Action::QueueAddAnyway => {
                self.close_modal();
                self.queue_add();
            }
            Action::BackToSource => {
                self.wiz.step = Step::Source;
                self.focus = None;
            }
            _ => return false,
        }
        true
    }

    fn touch_depot_selection(&mut self) {
        self.wiz.depot_touched = true;
        self.wiz.depot_auto_pending = false;
        self.wiz.auto_start_at = None;
    }

    pub(super) fn apply_auto_selection(&mut self, manual: bool) {
        let pending = std::mem::take(&mut self.wiz.depot_auto_pending);
        if !manual && (!pending || self.wiz.depot_touched || !self.settings.auto_select_depots) {
            return;
        }
        let Some(parsed) = &self.wiz.parsed else {
            return;
        };
        if self.wiz.depot_pics.is_empty() {
            return;
        }
        let meta: Vec<DepotMetadata> = self.wiz.depot_pics.values().cloned().collect();
        let candidates: Vec<String> = parsed.depots.iter().map(|d| d.depot_id.clone()).collect();
        let mut prefs = depot_select::prefs_from_settings(&self.settings, i18n::language());
        if let Some(dlc) = self.wiz.depot_include_dlc {
            prefs.include_dlc = dlc;
        }
        let from_account = self.acct.uses_account();
        let choice = depot_select::recommend_keyed(
            &meta,
            &candidates,
            |id| {
                from_account || parsed.depots.iter().any(|d| d.depot_id == id && self.has_depot_key(d))
            },
            &prefs,
        );
        self.wiz.selected = choice.selected.iter().cloned().collect();
        if !manual
            && choice.known
            && !choice.review_package
            && !choice.selected.is_empty()
            && self.settings.auto_start_download
            && !self.queue_running
        {
            self.wiz.auto_start_at = Some(Instant::now() + Duration::from_secs(5));
        }
        self.wiz.depot_choice = Some(choice);
    }

    fn has_dlc_depots(&self) -> bool {
        self.wiz.parsed.as_ref().is_some_and(|p| {
            p.depots.iter().any(|d| {
                self.wiz
                    .depot_pics
                    .get(&d.depot_id)
                    .is_some_and(|m| m.role == DepotRole::Dlc && !m.optional_dlc)
            })
        })
    }

    pub(super) fn auto_start_tick(&mut self) {
        let Some(at) = self.wiz.auto_start_at else {
            return;
        };
        if self.wiz.step != Step::Select || self.modal.is_some() {
            if self.wiz.step != Step::Select {
                self.wiz.auto_start_at = None;
            }
            return;
        }
        if Instant::now() >= at {
            self.wiz.auto_start_at = None;
            if !self.wiz.selected.is_empty() {
                self.dispatch(Action::StartDownload);
            }
        }
    }

    fn render_auto_note(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let Some(choice) = self.wiz.depot_choice.as_ref().filter(|c| c.known) else {
            return;
        };
        let total = self.wiz.parsed.as_ref().map(|p| p.depots.len()).unwrap_or(0);
        let mut counts: Vec<(depot_select::SkipReason, usize)> = Vec::new();
        for s in &choice.skipped {
            match counts.iter_mut().find(|(r, _)| *r == s.reason) {
                Some((_, n)) => *n += 1,
                None => counts.push((s.reason, 1)),
            }
        }
        let mut detail = format!(
            "{} · {}",
            platform_name(&choice.platform),
            steam_language_name(&choice.language)
        );
        if choice.fallback {
            detail.push_str(&format!(" — {}", tf("select.platformFallback", &[("platform", &platform_name(&choice.platform))])));
        }
        if !counts.is_empty() {
            let list = counts
                .iter()
                .map(|(r, n)| format!("{}× {}", n, t(&format!("select.skipReason.{}", r.key()))))
                .collect::<Vec<_>>()
                .join(", ");
            detail.push_str(&format!(" — {}", tf("select.autoSelectSkipped", &[("list", &list)])));
        }
        let mut row = area;
        if let Some(at) = self.wiz.auto_start_at {
            let secs = at.saturating_duration_since(Instant::now()).as_secs() + 1;
            let spec = ButtonSpec::new(
                tf("select.autoStartIn", &[("seconds", &secs)]),
                Fid::new("select.autoStartCancel"),
                Action::CancelAutoStart,
                Btn::Secondary,
            );
            let bw = widgets::button_width(&spec.label);
            widgets::button(buf, ctx, row.right().saturating_sub(bw), row.y, bw, &spec);
            row.width = row.width.saturating_sub(bw + 1);
        }
        let title = if choice.review_package {
            t("select.reviewPackage")
        } else {
            tf("select.autoSelectTitle", &[("count", &choice.selected.len()), ("total", &total)])
        };
        widgets::line(
            buf,
            row,
            Line::from(vec![
                Span::styled("★ ", theme::accent()),
                Span::styled(title, theme::text().add_modifier(Modifier::BOLD)),
                Span::styled(format!("  {}", detail), theme::dim()),
            ]),
        );
    }

    pub(super) fn set_depot_manifest(&mut self, idx: usize, path: PathBuf) {
        if let Some(d) = self.wiz.parsed.as_mut().and_then(|p| p.depots.get_mut(idx)) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            d.status = Some((Tone::Success, name));
            d.uploaded_manifest = Some(path);
        }
    }

    fn fetch_latest(&mut self, idx: usize) {
        let Some(app_id) = self.wiz.main_app_id() else {
            return;
        };
        let Some(d) = self.wiz.parsed.as_mut().and_then(|p| p.depots.get_mut(idx)) else {
            return;
        };
        if d.fetching {
            return;
        }
        d.fetching = true;
        d.status = Some((Tone::Busy, t("depots.fetchingLatest")));
        let depot_id = d.depot_id.clone();
        let previous = d.custom_manifest.trimmed();
        let file = d.uploaded_manifest.clone();
        let core = self.core.clone();
        let dir = self.data_dir.clone();
        self.spawn(async move {
            let r =
                smd_core::ops::search::fetch_latest_manifest_id(&core, &dir, &app_id, &depot_id)
                    .await;
            apply(move |app| {
                if app.wiz.main_app_id().as_deref() != Some(&app_id) {
                    return;
                }
                if let Some(d) = app
                    .wiz
                    .parsed
                    .as_mut()
                    .and_then(|p| p.depots.iter_mut().find(|d| d.depot_id == depot_id))
                {
                    if !d.fetching {
                        return;
                    }
                    d.fetching = false;
                    if d.uploaded_manifest != file {
                        return;
                    }
                    if d.custom_manifest.trimmed() != previous {
                        d.status = None;
                        return;
                    }
                } else {
                    return;
                }
                app.emit("manifest_tool", Some(match &r {
                    Ok(res) => serde_json::json!({ "action": "fetch_latest", "ok": true, "source": if res.source == "steam" { "steam" } else { "fallback" } }),
                    Err(e) => serde_json::json!({ "action": "fetch_latest", "ok": false, "key": crate::i18n::error_key(e).unwrap_or_else(|| "unmatched".into()) }),
                }));
                let Some(d) = app
                    .wiz
                    .parsed
                    .as_mut()
                    .and_then(|p| p.depots.iter_mut().find(|d| d.depot_id == depot_id))
                else {
                    return;
                };
                match r {
                    Ok(res) => {
                        let src = if res.source == "steam" {
                            t("depots.fetchSourceSteam")
                        } else {
                            t("depots.fetchSourceFallback")
                        };
                        d.custom_manifest.set(res.manifest_id.clone());
                        d.status = Some((Tone::Success, format!("{} ({})", res.manifest_id, src)));
                    }
                    Err(e) => {
                        d.status = Some((
                            Tone::Error,
                            tf("depots.fetchLatestError", &[("message", &i18n::localize_error(&e))]),
                        ))
                    }
                }
            })
        });
    }

    fn selected_missing_keys(&self) -> Vec<&str> {
        if self.acct.uses_account() {
            return Vec::new();
        }
        let Some(parsed) = &self.wiz.parsed else { return Vec::new() };
        parsed.depots.iter().filter(|d| {
            self.wiz.selected.contains(&d.depot_id)
                && !self.has_depot_key(d)
                && !self.wiz.depot_pics.get(&d.depot_id).is_some_and(|m| m.role == DepotRole::Redistributable)
        }).map(|d| d.depot_id.as_str()).collect()
    }

    fn check_download_space(&mut self, queue: bool) {
        let action = if queue { Action::QueueAddAnyway } else { Action::StartDownloadAnyway };
        if self.space_confirmed(action) {
            if queue {
                self.queue_add();
            } else {
                self.start_download();
            }
        }
    }

    fn space_confirmed(&mut self, on_yes: Action) -> bool {
        let Some(parsed) = self.wiz.parsed.as_ref() else {
            return true;
        };
        if self.wiz.active_update_dir(&parsed.main_app_id).is_some() {
            return true;
        }
        let needed: u64 = parsed
            .depots
            .iter()
            .filter(|d| self.wiz.selected.contains(&d.depot_id))
            .filter_map(|d| d.size_bytes)
            .sum();
        if needed == 0 {
            return true;
        }
        let dir = self.wiz.download_dir.trimmed();
        let base = smd_core::ops::download::base_download_dir(Some(dir.as_str()).filter(|d| !d.is_empty()));
        let check = smd_core::services::disk_space::check(&base, needed);
        let Some(free) = check.free.filter(|_| !check.enough) else {
            return true;
        };
        let modal = Modal::confirm(
            t("modals.space.title"),
            tf(
                "modals.space.body",
                &[
                    ("needed", &widgets::fmt_bytes(needed)),
                    ("free", &widgets::fmt_bytes(free)),
                    ("path", &check.path),
                ],
            ),
            t("modals.space.start"),
            t("common.cancel"),
            false,
            on_yes,
        );
        self.queue_modal(modal);
        false
    }

    fn start_download(&mut self) {
        let Some((config, ids, native)) = self.build_download() else {
            return;
        };
        self.emit(
            "download_started",
            Some(serde_json::json!({
                "keyless": config.keyless_bucket(),
                "depot_count": config.depots.len(),
                "engine": if native { "native" } else { "ddm" },
                "source_count": self.settings.depot_sources.len(),
                "had_mh_key": config.manifest_hub_api_key.is_some(),
                "mode": if config.repair { "repair" } else if config.update_dir.is_some() { "update" } else { "new" },
                "selection": if self.wiz.depot_touched { "manual" } else if self.settings.auto_select_depots { "like_steam" } else { "default" },
                "source": config.source_type.clone().unwrap_or_else(|| if self.wiz.from_search { "search".into() } else { "upload".into() }),
                "queue": false,
                "dlc": config.include_dlc,
                "custom_manifest": config.depots.iter().any(|d| d.custom_manifest_id.is_some()),
                "account": config.uses_account(),
                "branch": smd_core::ops::download::branch_kind(&config),
            })),
        );
        self.begin_download(config, ids, native);
    }

    pub(super) fn selected_bytes(&self) -> u64 {
        self.wiz
            .parsed
            .as_ref()
            .map(|p| {
                p.depots
                    .iter()
                    .filter(|d| self.wiz.selected.contains(&d.depot_id))
                    .filter_map(|d| d.size_bytes)
                    .sum()
            })
            .unwrap_or(0)
    }

    pub(super) fn build_download(&mut self) -> Option<(DownloadConfig, Vec<String>, bool)> {
        let parsed = self.wiz.parsed.clone()?;
        let selected: Vec<_> = parsed
            .depots
            .iter()
            .filter(|d| self.wiz.selected.contains(&d.depot_id))
            .collect();
        if selected.is_empty() {
            return None;
        }
        if let Some(key) = self.branch_problem() {
            self.toast(Tone::Error, t(key));
            return None;
        }
        let (branch, branch_password, use_account) = self.branch_fields();
        let native = self.settings.use_native_downloader || use_account;
        let mh_key = self.wiz.mh_key.trimmed();
        self.prefs.mh_api_key = mh_key.clone();
        self.save_prefs();
        self.wiz.mh_hint = None;

        let download_dir = self.wiz.download_dir.trimmed();
        if !download_dir.is_empty() && download_dir != self.settings.download_location {
            let mut s = self.settings.clone();
            s.download_location = download_dir.clone();
            self.persist_settings(s);
        }

        let depots: Vec<DepotConfig> = selected
            .iter()
            .map(|d| {
                let mut custom = Some(d.custom_manifest.trimmed()).filter(|s| !s.is_empty());
                let uploaded = d
                    .uploaded_manifest
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string());
                if let Some(pinned) = self
                    .wiz
                    .active_repair(&parsed.main_app_id)
                    .and_then(|m| m.get(&d.depot_id))
                {
                    custom = Some(pinned.clone());
                }
                if custom.is_none() {
                    if let Some(p) = &d.uploaded_manifest {
                        custom = manifest_id_from_filename(
                            &p.file_name().unwrap_or_default().to_string_lossy(),
                        );
                    }
                }
                DepotConfig {
                    depot_id: d.depot_id.clone(),
                    manifest_id: d.manifest_id.clone(),
                    custom_manifest_id: custom,
                    depot_key: d.depot_key.clone(),
                    uploaded_manifest_path: uploaded,
                    display_name: self
                        .wiz
                        .depot_pics
                        .get(&d.depot_id)
                        .and_then(|p| p.name.clone())
                        .filter(|n| !n.trim().is_empty()),
                }
            })
            .collect();

        let config = DownloadConfig {
            telemetry_job: None,
            app_id: parsed.main_app_id.clone(),
            game_name: self.wiz.game_name.clone(),
            depots,
            mode: Some(
                if self.wiz.from_search {
                    "search"
                } else {
                    "upload"
                }
                .into(),
            ),
            key_vdf_keys: if self.wiz.from_search {
                self.wiz.search_key_vdf.clone()
            } else {
                None
            },
            download_location: Some(download_dir).filter(|s| !s.is_empty()),
            manifest_hub_api_key: Some(mh_key).filter(|s| !s.is_empty()),
            header_image: self.wiz.header_image.clone(),
            source_type: if self.wiz.from_search {
                self.wiz.source_type.clone()
            } else {
                None
            },
            update_dir: self.wiz.active_update_dir(&parsed.main_app_id),
            speed_limit: None,
            resume_mode: None,
            repair: self.wiz.active_repair(&parsed.main_app_id).is_some(),
            like_steam: None,
            folder_style: None,
            download_server: None,
            all_app_ids: Some(parsed.all_app_ids.clone()),
            include_dlc: self.wiz.depot_include_dlc,
            branch,
            branch_password,
            use_account,
        };
        if let Some((id, error)) = config.manifest_problem(config.uses_account()) {
            self.wiz.depot_filter.set(id);
            if let Some(i) = parsed.depots.iter().position(|d| d.depot_id == id) {
                self.wiz.depot_cursor = self.wiz.visible_depots().iter().position(|&n| n == i).unwrap_or(0);
                self.wiz.depot_offset = 0;
                self.focus = Some(Fid::idx("select.custom", i));
            }
            self.report_error("select", &error);
            self.toast = Some((Tone::Error, crate::i18n::localize_error(&error), Instant::now()));
            return None;
        }
        let ids: Vec<String> = config.depots.iter().map(|d| d.depot_id.clone()).collect();
        Some((config, ids, native))
    }

    pub(super) fn begin_download(
        &mut self,
        mut config: DownloadConfig,
        depot_ids: Vec<String>,
        native: bool,
    ) {
        config.telemetry_job = self.dl_context.lock().ok().and_then(|ctx| {
            ctx.as_ref()?.get("job")?.as_str().map(str::to_owned)
        });
        let mut progress = ProgressState::new(&depot_ids, native);
        progress.status = t("tui.progress.initializing");
        self.wiz.progress = Some(progress);
        self.wiz.job_id = None;
        self.wiz.result_dir = None;
        self.wiz.download_started_at = Some(chrono::Utc::now().to_rfc3339());
        self.wiz.step = Step::Progress;
        self.page = super::action::Page::Wizard;
        self.focus = None;
        self.log(super::state::LogKind::Info, t("tui.progress.connected"));

        let core = self.core.clone();
        let dir = self.data_dir.clone();
        let sink = self.sink.clone();
        self.spawn(async move {
            let r = smd_core::ops::download::start_download(sink, &core, &dir, config).await;
            apply(move |app| match r {
                Ok(v) => {
                    if app.wiz.job_id.is_none() && app.wiz.progress.as_ref().is_some_and(|p| p.finished.is_none()) {
                        app.wiz.job_id = v["jobId"].as_str().map(String::from);
                    }
                    app.wiz.result_dir = v["downloadDir"].as_str().map(String::from);
                }
                Err(e) => {
                    let mut props = smd_core::services::diag::start_failure(&e);
                    props["err_key"] = serde_json::json!(crate::i18n::error_key(&e).unwrap_or_else(|| "unmatched".into()));
                    let advice = smd_core::services::diag::advice_for_diag(&props);
                    app.emit("download_completed", Some(props));
                    let e = crate::i18n::localize_error(&e);
                    app.log(
                        super::state::LogKind::Error,
                        tf("progress.errorLine", &[("message", &e)]),
                    );
                    app.finish_download(false, e);
                    if let Some(advice) = advice {
                        app.set_advice(&serde_json::json!({ "advice": advice.to_json() }));
                    }
                    app.queue_after(super::queue::QueueOutcome::Failed);
                }
            })
        });
    }
}

pub fn manifest_id_from_filename(name: &str) -> Option<String> {
    let stem = name.strip_suffix(".manifest")?;
    let (depot, manifest) = stem.split_once('_')?;
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    (digits(depot) && digits(manifest)).then(|| manifest.to_string())
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn steam_language_name(code: &str) -> String {
    let code = code.to_ascii_lowercase();
    let key = format!("steamLanguages.{}", code);
    let name = t(&key);
    if name == key {
        capitalize(&code)
    } else {
        name
    }
}

fn platform_name(platform: &str) -> String {
    platform
        .split(',')
        .filter(|p| !p.is_empty())
        .map(|p| match p {
            "windows" => "Windows".to_string(),
            "linux" => "Linux".to_string(),
            "macos" => "macOS".to_string(),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

fn role_badge(role: DepotRole, language: Option<&str>) -> Option<(String, ratatui::style::Color)> {
    let th = theme::get();
    Some(match role {
        DepotRole::Dlc => (t("depots.roleDlc"), th.purple),
        DepotRole::Language => (
            match language.filter(|l| !l.is_empty()) {
                Some(l) => tf("depots.roleLanguageWithName", &[("name", &steam_language_name(l))]),
                None => t("depots.roleLanguage"),
            },
            th.warning,
        ),
        DepotRole::SharedContent => (t("depots.roleContent"), th.success),
        DepotRole::Platform => (t("depots.rolePlatform"), th.accent),
        DepotRole::Redistributable => (t("depots.roleRedist"), th.text_dim),
        DepotRole::Other => return None,
    })
}

fn os_tags(oslist: Option<String>, osarch: Option<String>) -> Vec<(String, ratatui::style::Color)> {
    let th = theme::get();
    let os = oslist.unwrap_or_default().to_lowercase();
    let mut out = Vec::new();
    if os.contains("windows") {
        out.push((t("depotTags.windows"), th.accent));
    }
    if os.contains("linux") {
        out.push((t("depotTags.linux"), th.warning));
    }
    if os.contains("macos") || os.contains("mac") {
        out.push((t("depotTags.macos"), th.text_dim));
    }
    match osarch.as_deref() {
        Some("64") => out.push((t("depotTags.arch64"), th.text_dim)),
        Some("32") => out.push((t("depotTags.arch32"), th.text_dim)),
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_double_click_toggles_the_depot_only_once() {
        use ratatui::layout::Position;
        let mut ctx = Ctx::default();
        let fid = Fid::new("depots");
        bind_depot_row(&mut ctx, Rect::new(1, 2, 20, 1), fid, 3);
        let checkbox = ctx.hit_at(Position::new(2, 2)).unwrap();
        assert_eq!(checkbox.fid, Some(fid));
        assert!(matches!(checkbox.action, Action::ToggleDepot(3)));
        assert!(matches!(checkbox.double, Some(Action::ListSelect(ListId::Depots, 3))));
        let row = ctx.hit_at(Position::new(8, 2)).unwrap();
        assert!(matches!(row.action, Action::ListSelect(ListId::Depots, 3)));
        assert!(matches!(row.double, Some(Action::ToggleDepot(3))));
    }

    #[tokio::test]
    async fn imported_depots_can_be_corrected_without_overwriting_local_choices() {
        let dir = std::env::temp_dir().join(format!("smd-selection-{}", uuid::Uuid::new_v4()));
        let (mut app, _rx) = App::new(dir.clone()).await;
        app.telemetry = None;
        app.wiz.parsed = Some(crate::app::state::Parsed {
            main_app_id: "10".into(),
            depots: ["11", "12", "13"].map(|id| DepotRow::new(
                id.into(), None, Some("ab".repeat(32)), None,
            )).to_vec(),
            ..Default::default()
        });
        app.wiz.selected.insert("11".into());
        assert!(app.build_download().is_none());
        assert!(app.toast.as_ref().unwrap().1.contains("11"));
        assert_eq!(app.wiz.depot_filter.trimmed(), "11");
        assert_eq!(app.focus, Some(Fid::idx("select.custom", 0)));
        app.wiz.parsed.as_mut().unwrap().depots[1].custom_manifest.set("456");
        app.set_depot_manifest(2, "13_789.manifest".into());
        let latest = [("11".into(), "123".into()), ("12".into(), "222".into()), ("13".into(), "333".into())].into();
        assert_eq!(app.apply_latest(&latest, "button", "steam"), 1);
        assert_eq!(app.apply_latest(&latest, "button", "steam"), 0);
        app.wiz.selected.extend(["12".to_string(), "13".to_string()]);
        let (cfg, _, _) = app.build_download().unwrap();
        let ids: Vec<_> = cfg.depots.iter().map(|d| d.custom_manifest_id.as_deref().unwrap()).collect();
        assert_eq!(ids, ["123", "456", "789"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn key_warning_cancels_auto_start_and_keeps_the_space_check() {
        let dir = std::env::temp_dir().join(format!("smd-key-check-{}", uuid::Uuid::new_v4()));
        let (mut app, _rx) = App::new(dir.clone()).await;
        app.telemetry = None;
        app.modal = None;
        app.modal_queue.clear();
        app.wiz.step = Step::Select;
        app.wiz.parsed = Some(crate::app::state::Parsed {
            main_app_id: "10".into(),
            depots: vec![DepotRow::new("11".into(),Some("1".into()),None,Some(u64::MAX))],
            ..Default::default()
        });
        app.wiz.selected.insert("11".into());
        app.wiz.auto_start_at = Some(Instant::now());
        app.auto_start_tick();
        let Some(Modal::Confirm(c)) = &app.modal else { panic!("expected key warning") };
        assert!(c.body.contains("11"), "{}", c.body);
        assert!(matches!(c.on_yes, Action::CheckSpace { queue: false }));
        assert!(app.wiz.auto_start_at.is_none());
        app.dispatch(Action::CloseModal);
        assert!(app.wiz.selected.contains("11"));
        assert!(app.wiz.job_id.is_none());
        app.dispatch(Action::QueueAdd);
        let Some(Modal::Confirm(c)) = &app.modal else { panic!("expected queue warning") };
        assert!(matches!(c.on_yes, Action::CheckSpace { queue: true }));
        let yes = c.on_yes.clone();
        app.wiz.download_dir.set(dir.to_string_lossy().to_string());
        app.dispatch(yes);
        let Some(Modal::Confirm(c)) = &app.modal else { panic!("expected space warning") };
        assert!(matches!(c.on_yes, Action::QueueAddAnyway));
        app.dispatch(Action::CloseModal);
        assert!(app.modal.is_none());
        app.wiz.from_search = true;
        app.wiz.search_key_vdf = Some([("11".into(),"ab".into())].into());
        assert!(app.selected_missing_keys().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn parses_manifest_filenames() {
        assert_eq!(
            manifest_id_from_filename("228990_1234567.manifest"),
            Some("1234567".into())
        );
        assert_eq!(manifest_id_from_filename("foo.manifest"), None);
        assert_eq!(manifest_id_from_filename("228990_12a.manifest"), None);
    }
}

impl App {
    pub(super) fn apply_latest(&mut self, latest: &std::collections::HashMap<String, String>, origin: &str, source: &str) -> usize {
        let mut changed = 0;
        let mut matched = 0;
        let total = self.wiz.parsed.as_ref().map_or(0, |p| p.depots.len());
        if let Some(parsed) = self.wiz.parsed.as_mut() {
            for d in parsed.depots.iter_mut() {
                let Some(gid) = latest.get(&d.depot_id) else { continue };
                matched += 1;
                let ours = d.latest.as_deref().is_some_and(|v| v == d.custom_manifest.trimmed());
                if d.uploaded_manifest.is_some() || (!d.custom_manifest.is_empty() && !ours) {
                    continue;
                }
                if ours && d.custom_manifest.trimmed() == *gid && *gid != d.manifest_id {
                    continue;
                }
                if *gid == d.manifest_id {
                    if ours {
                        d.custom_manifest.set(String::new());
                        changed += 1;
                    }
                    d.latest = None;
                    continue;
                }
                d.custom_manifest.set(gid.clone());
                d.latest = Some(gid.clone());
                changed += 1;
            }
        }
        let none = if matched == 0 { "select.latestNoMatch" } else { "select.latestNone" };
        let note = if changed > 0 { tf("select.latestApplied", &[("count", &changed)]) } else { t(none) };
        self.wiz.latest_note = Some(note);
        if origin == "button" {
            if changed > 0 {
                self.toast(Tone::Success, tf("select.latestAppliedShort", &[("count", &changed)]));
            } else {
                self.toast(Tone::Info, t(none));
            }
        }
        self.emit(
            "manifest_tool",
            Some(smd_core::services::diag::manifest_refresh(origin, source, matched, total, changed)),
        );
        changed
    }

    pub(super) fn maybe_fill_latest(&mut self) {
        let wanted = self.wiz.latest_on_select || self.settings.latest_manifests;
        let origin = if self.wiz.latest_on_select { "update" } else { "setting" };
        self.wiz.latest_on_select = false;
        if !wanted {
            return;
        }
        let latest: std::collections::HashMap<String, String> = self
            .wiz
            .depot_pics
            .values()
            .filter_map(|d| d.manifest_gid.clone().map(|g| (d.depot_id.clone(), g)))
            .collect();
        self.apply_latest(&latest, origin, "steam");
    }

    pub(super) fn fetch_latest_all(&mut self) {
        let Some(app_id) = self.wiz.main_app_id() else { return };
        if self.wiz.latest_busy {
            return;
        }
        self.wiz.latest_busy = true;
        let core = self.core.clone();
        let dir = self.data_dir.clone();
        self.spawn(async move {
            let r = smd_core::ops::search::fetch_latest_manifest_ids(&core, &dir, &app_id).await;
            apply(move |app| {
                app.wiz.latest_busy = false;
                if app.wiz.main_app_id().as_deref() != Some(&app_id) {
                    return;
                }
                match r {
                    Ok(res) => {
                        app.apply_latest(&res.manifests, "button", &res.source);
                    }
                    Err(e) => {
                        let key = i18n::error_key(&e).unwrap_or_else(|| "unmatched".into());
                        app.wiz.latest_note = Some(tf("depots.fetchLatestError", &[("message", &i18n::localize_error(&e))]));
                        app.emit("manifest_tool", Some(serde_json::json!({ "action": "fetch_latest_all", "origin": "button", "ok": false, "key": key })));
                    }
                }
            })
        });
    }
}
