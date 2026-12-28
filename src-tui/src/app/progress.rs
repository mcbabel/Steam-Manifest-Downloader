mod completion;
mod view;

use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Sparkline, Widget};
use serde_json::Value;
use smd_core::services::followup::PendingFollowup;
use smd_core::services::history::HistoryEntry;
use smd_core::services::telemetry::CANCEL_REASONS;

use super::action::{Action, ListId, Page, ScrollTarget, Step};
use super::state::{DepotState, Finished, LogKind, LogLine, Wizard};
use super::{apply, App, Modal};
use crate::i18n::{t, tf};
use crate::theme;
use crate::ui::widgets::{self, Btn, ButtonSpec, Tone};
use crate::ui::{split_h, take_bottom, take_top, Ctx, Fid, Kind};

const SPEED_WINDOW: Duration = Duration::from_millis(3000);
const SPEED_MIN_WINDOW: Duration = Duration::from_millis(1500);
const ETA_INTERVAL: Duration = Duration::from_millis(1500);
const LOG_CAP: usize = 5000;
const SHUTDOWN_DELAY: Duration = Duration::from_secs(60);
const SPEED_HISTORY: usize = 120;

fn s(v: &Value, k: &str) -> Option<String> {
    match v.get(k)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn u(v: &Value, k: &str) -> Option<u64> {
    v.get(k)
        .and_then(|x| x.as_u64().or_else(|| x.as_f64().map(|f| f as u64)))
}

fn format_eta(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return t("tui.progress.calculating");
    }
    let secs = secs as u64;
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    let span = if h > 0 {
        format!("{}h {}m", h, m)
    } else if m > 0 {
        format!("{}m {}s", m, s)
    } else {
        format!("{}s", s)
    };
    tf("tui.progress.remaining", &[("time", &span)])
}

fn format_elapsed(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{}h {}m {}s", h, m, s)
    } else if m > 0 {
        format!("{}m {}s", m, s)
    } else {
        format!("{}s", s)
    }
}

fn speed_text(bps: f64) -> String {
    let mbps = bps / (1024.0 * 1024.0);
    if mbps >= 1.0 {
        format!("↓ {:.1} MB/s", mbps)
    } else {
        format!("↓ {:.0} KB/s", bps / 1024.0)
    }
}

impl App {
    pub(super) fn log(&mut self, kind: LogKind, text: impl Into<String>) {
        if let Some(p) = self.wiz.progress.as_mut() {
            for line in text.into().split('\n') {
                p.log.push(LogLine {
                    text: line.to_string(),
                    kind,
                });
            }
            if p.log.len() > LOG_CAP {
                let drop = p.log.len() - LOG_CAP;
                p.log.drain(..drop);
            }
        }
    }

    pub(super) fn scroll_log(&mut self, delta: i64) {
        if let Some(p) = self.wiz.progress.as_mut() {
            let max = p.log.len().saturating_sub(1) as i64;
            let off = (p.log_offset as i64 - delta).clamp(0, max);
            p.log_offset = off as usize;
            p.log_follow = off == 0;
        }
    }

    fn depot_status(&mut self, depot_id: &str, state: DepotState, text: impl Into<String>) {
        if let Some(p) = self.wiz.progress.as_mut() {
            if let Some(d) = p.depots.iter_mut().find(|d| d.depot_id == depot_id) {
                d.state = state;
                d.text = text.into();
            }
        }
    }

    fn overall(&mut self, current: usize, total: usize) {
        if total == 0 {
            return;
        }
        if let Some(p) = self.wiz.progress.as_mut() {
            let pct = ((current as f64 / total as f64) * 100.0).round().min(99.0);
            p.overall = pct / 100.0;
        }
    }

    pub(super) fn on_download_event(&mut self, msg: Value) {
        if self.wiz.progress.as_ref().is_none_or(|p| p.finished.is_some()) {
            return;
        }
        let job = s(&msg, "jobId");
        if self.wiz.job_id.is_none() {
            if let Some(j) = &job {
                if j != "native" {
                    self.wiz.job_id = Some(j.clone());
                }
            }
        }
        if job.is_some() && job != self.wiz.job_id {
            return;
        }
        match msg.get("type").and_then(|v| v.as_str()).unwrap_or("") {
            "status" => {
                if s(&msg, "step").as_deref() == Some("disk_space") {
                    let free = msg.get("freeGB").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let drive = s(&msg, "drive").unwrap_or_default();
                    if let Some(p) = self.wiz.progress.as_mut() {
                        p.disk = Some((free, drive));
                    }
                } else {
                    self.on_status(&msg);
                }
            }
            "output" => self.on_output(&msg),
            "depot_complete" => {
                let id = s(&msg, "depotId").unwrap_or_default();
                self.depot_status(&id, DepotState::Done, t("history.statusComplete"));
                let (cur, tot) = (
                    u(&msg, "current").unwrap_or(0) as usize,
                    u(&msg, "total").unwrap_or(0) as usize,
                );
                self.overall(cur, tot);
                if let Some(p) = self.wiz.progress.as_mut() {
                    p.depot_ratio = 1.0;
                    p.depot_text = "100%".into();
                }
            }
            "manifest_source" => {
                let source = s(&msg, "source").unwrap_or_default();
                let kind = match source.as_str() {
                    "manifesthub_fallback" => LogKind::Warn,
                    "manifesthub_unavailable" => LogKind::Stderr,
                    _ => LogKind::Info,
                };
                let label_key = format!("events.src.label.{}", source);
                let label = match t(&label_key) {
                    l if l == label_key => source.clone(),
                    l => l,
                };
                let line = tf(
                    "events.line",
                    &[
                        ("label", &label),
                        ("depot", &s(&msg, "depotId").unwrap_or_default()),
                        ("text", &crate::i18n::event_text(&msg)),
                    ],
                );
                self.log(kind, line);
            }
            "complete" => self.on_complete(&msg),
            "error" => self.on_error(&msg),
            "cancelled" => self.on_cancelled(&msg),
            _ => {}
        }
    }

    fn on_status(&mut self, msg: &Value) {
        let step = s(msg, "step").unwrap_or_default();
        let depot = s(msg, "depotId").unwrap_or_default();
        let current = u(msg, "current").map(|n| n as usize);
        let total = u(msg, "total").map(|n| n as usize);
        if let Some(p) = self.wiz.progress.as_mut() {
            p.stage = step.clone();
        }
        let set_status = |app: &mut App, text: String| {
            if let Some(p) = app.wiz.progress.as_mut() {
                p.status = text;
            }
        };
        match step.as_str() {
            "checking_branch" => {
                let app_id = s(msg, "appId").unwrap_or_default();
                set_status(self, tf("tui.progress.checkingBranch", &[("app", &app_id)]));
                self.log(
                    LogKind::Info,
                    tf("tui.progress.checkingBranch", &[("app", &app_id)]),
                );
            }
            "branch_found" => {
                let line = if msg.get("key").is_some() {
                    crate::i18n::event_text(msg)
                } else {
                    tf(
                        "tui.progress.branchFound",
                        &[("info", &s(msg, "lastUpdated").unwrap_or_default())],
                    )
                };
                self.log(LogKind::Success, format!("✓ {}", line));
            }
            "downloading_manifests" => {
                set_status(
                    self,
                    tf(
                        "tui.progress.downloadingManifests",
                        &[("total", &total.unwrap_or(0))],
                    ),
                );
            }
            "downloading_manifest" => {
                if let (Some(c), Some(tot)) = (current, total) {
                    set_status(
                        self,
                        tf(
                            "tui.progress.downloadingManifest",
                            &[("current", &c), ("total", &tot), ("depot", &depot)],
                        ),
                    );
                    self.overall(c.saturating_sub(1), tot * 2);
                }
                self.depot_status(&depot, DepotState::Active, t("tui.progress.manifestActive"));
                if let Some(f) = s(msg, "filename") {
                    self.log(
                        LogKind::Info,
                        tf("tui.progress.downloadingFile", &[("file", &f)]),
                    );
                }
            }
            "downloading_manifest_hub" => {
                let mid = s(msg, "manifestId").unwrap_or_default();
                set_status(self, tf("tui.progress.manifestHub", &[("depot", &depot)]));
                self.depot_status(
                    &depot,
                    DepotState::Active,
                    tf("tui.progress.customManifest", &[("id", &mid)]),
                );
                self.log(
                    LogKind::Info,
                    tf(
                        "tui.progress.manifestHubLine",
                        &[("depot", &depot), ("id", &mid)],
                    ),
                );
            }
            "manifest_hub_rate_limited" | "retrying_depot" => {
                if msg.get("message").is_some() {
                    self.log(LogKind::Warn, crate::i18n::event_text(msg));
                }
            }
            "depot_up_to_date" | "removed_stale_files" => {
                if msg.get("message").is_some() {
                    self.log(LogKind::Info, crate::i18n::event_text(msg));
                }
            }
            "generating_keys" => {
                set_status(self, t("tui.progress.generatingKeys"));
                self.log(LogKind::Info, t("tui.progress.generatingKeys"));
            }
            "keys_generated" => {
                let n = u(msg, "depotCount").unwrap_or(0);
                self.log(
                    LogKind::Success,
                    format!("✓ {}", tf("tui.progress.keysGenerated", &[("count", &n)])),
                );
            }
            "starting_downloader" => {
                set_status(
                    self,
                    tf(
                        "tui.progress.startingDownloader",
                        &[("total", &total.unwrap_or(0))],
                    ),
                );
            }
            "running_downloader" => {
                let size = self
                    .wiz
                    .parsed
                    .as_ref()
                    .and_then(|p| p.depots.iter().find(|d| d.depot_id == depot))
                    .and_then(|d| d.size_bytes)
                    .unwrap_or(0);
                let base = self.wiz.selected.len();
                if let Some(p) = self.wiz.progress.as_mut() {
                    p.byte_samples.clear();
                    p.percent_samples.clear();
                    p.last_update = Instant::now();
                    p.last_speed_display = None;
                    if !depot.is_empty() {
                        p.current_depot = Some(depot.clone());
                        p.current_depot_size = size;
                    }
                    p.depot_ratio = 0.0;
                    p.depot_text = "0%".into();
                }
                if let (Some(c), Some(tot)) = (current, total) {
                    set_status(
                        self,
                        tf(
                            "tui.progress.runningDownloader",
                            &[("current", &c), ("total", &tot), ("depot", &depot)],
                        ),
                    );
                    self.overall(base + c - 1, base + tot);
                }
                self.depot_status(&depot, DepotState::Active, t("tui.progress.depotActive"));
                if let Some(cmd) = s(msg, "command") {
                    let text = if msg.get("key").is_some() {
                        crate::i18n::event_text(msg)
                    } else {
                        cmd
                    };
                    self.log(LogKind::Info, format!("> {}", text));
                }
            }
            "paused" | "resumed" => {}
            _ => {}
        }
    }

    fn on_output(&mut self, msg: &Value) {
        let completed = u(msg, "completedBytes");
        let total = u(msg, "totalBytes");
        if let (Some(done), Some(tot)) = (completed, total) {
            if tot > 0 {
                let pct = msg
                    .get("percent")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(done as f64 * 100.0 / tot as f64);
                let net = u(msg, "networkBytes");
                self.depot_bytes(pct, done, tot, net);
                let skipped = u(msg, "skippedChunks").unwrap_or(0);
                if skipped > 0 {
                    let milestone = skipped / 25;
                    let shown = self
                        .wiz
                        .progress
                        .as_ref()
                        .map(|p| p.last_skipped_shown)
                        .unwrap_or(0);
                    if milestone > shown {
                        if let Some(p) = self.wiz.progress.as_mut() {
                            p.last_skipped_shown = milestone;
                        }
                        let mb = format!(
                            "{:.1}",
                            u(msg, "skippedBytes").unwrap_or(0) as f64 / (1024.0 * 1024.0)
                        );
                        self.log(
                            LogKind::Success,
                            format!(
                                "✓ {}",
                                tf(
                                    "progress.resumedChunks",
                                    &[("count", &skipped), ("mb", &mb)]
                                )
                            ),
                        );
                    }
                }
                return;
            }
        }
        let text = s(msg, "output").or_else(|| s(msg, "line"));
        if let Some(text) = text {
            let kind = if s(msg, "stream").as_deref() == Some("stderr") {
                LogKind::Stderr
            } else {
                LogKind::Stdout
            };
            for line in text.lines() {
                let trimmed = line.trim_start();
                if let Some(pct) = trimmed
                    .split('%')
                    .next()
                    .and_then(|p| p.parse::<f64>().ok())
                {
                    if trimmed.contains('%') && pct <= 100.0 {
                        self.depot_percent(pct);
                    }
                }
            }
            self.log(kind, text);
        }
    }

    fn depot_bytes(&mut self, pct: f64, done: u64, total: u64, net: Option<u64>) {
        let Some(p) = self.wiz.progress.as_mut() else {
            return;
        };
        p.depot_ratio = (pct / 100.0).min(1.0);
        p.depot_text = format!(
            "{:.1}% — {} / {}",
            pct,
            widgets::fmt_bytes(done),
            widgets::fmt_bytes(total)
        );
        let now = Instant::now();
        p.last_update = now;
        p.byte_samples.push_back((now, net.unwrap_or(done), done));
        while p.byte_samples.len() > 2
            && p.byte_samples
                .front()
                .is_some_and(|s| now.duration_since(s.0) > SPEED_WINDOW)
        {
            p.byte_samples.pop_front();
        }
        if p.byte_samples.len() < 2 {
            return;
        }
        let (t0, n0, d0) = *p.byte_samples.front().unwrap();
        let (t1, n1, d1) = *p.byte_samples.back().unwrap();
        let dt = t1.duration_since(t0);
        if dt < SPEED_MIN_WINDOW || n1 <= n0 {
            return;
        }
        let secs = dt.as_secs_f64();
        let net_bps = (n1 - n0) as f64 / secs;
        let dec_bps = d1.saturating_sub(d0) as f64 / secs;
        let remaining = total.saturating_sub(done) as f64;
        let eta = if total > 0 && dec_bps > 0.0 {
            remaining / dec_bps
        } else {
            f64::INFINITY
        };
        if p.last_speed_display
            .is_some_and(|l| now.duration_since(l) < ETA_INTERVAL)
        {
            return;
        }
        p.last_speed_display = Some(now);
        p.speed = Some(speed_text(net_bps));
        p.eta = Some(format_eta(eta));
        p.speed_history.push_back(net_bps as u64);
        while p.speed_history.len() > SPEED_HISTORY {
            p.speed_history.pop_front();
        }
    }

    fn depot_percent(&mut self, pct: f64) {
        let Some(p) = self.wiz.progress.as_mut() else {
            return;
        };
        p.depot_ratio = (pct / 100.0).min(1.0);
        p.depot_text = format!("{:.1}%", pct);
        let now = Instant::now();
        p.last_update = now;
        p.percent_samples.push_back((now, pct));
        while p.percent_samples.len() > 10 {
            p.percent_samples.pop_front();
        }
        if p.percent_samples.len() < 2 {
            return;
        }
        let (t0, p0) = *p.percent_samples.front().unwrap();
        let (t1, p1) = *p.percent_samples.back().unwrap();
        let dt = t1.duration_since(t0).as_secs_f64();
        if dt <= 0.0 || p1 <= p0 {
            return;
        }
        if p.last_speed_display
            .is_some_and(|l| now.duration_since(l) < ETA_INTERVAL)
        {
            return;
        }
        p.last_speed_display = Some(now);
        let per_sec = (p1 - p0) / dt;
        p.eta = Some(format_eta((100.0 - pct) / per_sec));
        if p.current_depot_size > 0 {
            let bps = p.current_depot_size as f64 * (p1 - p0) / 100.0 / dt;
            p.speed = Some(speed_text(bps));
            p.speed_history.push_back(bps as u64);
            while p.speed_history.len() > SPEED_HISTORY {
                p.speed_history.pop_front();
            }
        } else {
            p.speed = Some(format!("↓ {:.2}%/s", per_sec));
        }
    }

    pub(super) fn progress_tick(&mut self) {
        let Some(p) = self.wiz.progress.as_mut() else {
            return;
        };
        if p.finished.is_some() || p.current_depot.is_none() || p.paused {
            return;
        }
        let idle = p.last_update.elapsed();
        if idle > Duration::from_secs(5) {
            p.speed = Some(t("progress.waitingProgress"));
            p.eta = Some(tf(
                "tui.progress.waiting",
                &[("time", &format_elapsed(idle.as_secs()))],
            ));
        }
    }

    fn maybe_feedback_prompt(&mut self) {
        if self.settings.feedback_prompt_done {
            return;
        }
        let dir = self.data_dir.clone();
        self.spawn(async move {
            let mut settings = smd_core::services::settings::load_settings(&dir).await;
            if settings.feedback_prompt_done {
                return apply(|_| {});
            }
            let history = smd_core::services::history::load_history(&dir).await;
            let complete = history.entries.iter().filter(|e| e.status == "complete").count();
            if complete < FEEDBACK_MIN_DOWNLOADS {
                return apply(|_| {});
            }
            settings.feedback_prompt_done = true;
            let _ = smd_core::services::settings::save_settings(&dir, &settings).await;
            apply(move |app| {
                app.settings.feedback_prompt_done = true;
                app.set.draft.feedback_prompt_done = true;
                if let Some(f) = app.wiz.progress.as_mut().and_then(|p| p.finished.as_mut()) {
                    f.feedback = true;
                }
                app.emit("feedback_prompt", Some(serde_json::json!({ "action": "shown" })));
            })
        });
    }

    pub(super) fn set_advice(&mut self, msg: &Value) {
        let Some(advice) = msg.get("advice") else { return };
        let Some(id) = advice.get("id").and_then(|v| v.as_str()).and_then(advice_id) else {
            return;
        };
        let actions: Vec<&'static str> = advice
            .get("actions")
            .and_then(|v| v.as_array())
            .map(|list| list.iter().filter_map(|a| a.as_str()).filter_map(advice_action).collect())
            .unwrap_or_default();
        if let Some(f) = self.wiz.progress.as_mut().and_then(|p| p.finished.as_mut()) {
            f.advice = Some((id, actions));
        }
        self.emit("advice_shown", Some(serde_json::json!({ "advice": id })));
    }

    fn run_advice(&mut self, id: &'static str, action: &'static str) {
        self.emit("advice_action", Some(serde_json::json!({ "advice": id, "action": action })));
        match action {
            "enter_mh_key" => {
                self.wiz.step = Step::Select;
                self.wiz.mh_hint = Some(t("advice.no_api_key.text"));
                self.focus = Some(Fid::new("select.mh"));
            }
            "sources" => {
                self.dispatch(Action::Nav(Page::Settings));
                self.dispatch(Action::SettingsTab(2));
            }
            "report_bug" => self.dispatch(Action::ReportBug),
            "review_selection" => {
                self.wiz.step = Step::Select;
                self.wiz.depot_filter.clear();
                self.wiz.show_selected_only = true;
                self.wiz.depot_cursor = 0;
                self.wiz.depot_offset = 0;
                self.wiz.select_scroll = 0;
                self.focus = None;
            }
            "proxy" | "server_settings" => {
                self.dispatch(Action::Nav(Page::Settings));
                self.dispatch(Action::SettingsTab(1));
                self.focus = Some(if action == "server_settings" {
                    Fid::new("settings.serverNext")
                } else {
                    Fid::idx("settings.input", super::state::SETTING_PROXY)
                });
            }
            "upload" => {
                self.reset_wizard();
                self.dispatch(Action::SourceTab(super::action::SourceTab::Upload));
            }
            "retry" => {
                self.wiz.step = Step::Select;
                self.dispatch(Action::StartDownload);
            }
            _ => {}
        }
    }

    fn check_emulator_support(&mut self) {
        self.emulator_available = false;
        let Some(dir) = self.wiz.result_dir.clone() else {
            return;
        };
        self.spawn(async move {
            let r = smd_core::ops::emulator::scan_game_dir(&dir).await;
            apply(move |app| {
                app.emulator_available = matches!(&r, Ok(v) if !v.is_empty());
            })
        });
    }

    pub(super) fn dispatch_progress(&mut self, a: &Action) -> bool {
        match a {
            Action::PauseResume => self.pause_resume(),
            Action::AskCancel => {
                if self.wiz.job_id.is_none() || !self.download_active() {
                    return true;
                }
                let keep = self.settings.cancel_keep_files || self.dl_context.lock().is_ok_and(|context| {
                    matches!(context.as_ref().and_then(|c| c.get("mode")?.as_str()), Some("update" | "repair"))
                });
                let ask = smd_core::services::telemetry::env_consent().unwrap_or(
                    self.settings.telemetry_consent == smd_core::services::settings::TelemetryConsent::Accepted,
                );
                self.queue_modal(Modal::confirm(
                    t("modals.cancel.title"),
                    t(if keep {
                        "modals.cancel.bodyKeep"
                    } else {
                        "modals.cancel.body"
                    }),
                    t(if keep {
                        "modals.cancel.yesKeep"
                    } else {
                        "modals.cancel.yes"
                    }),
                    t("modals.cancel.no"),
                    true,
                    Action::CancelConfirmed(ask.then_some(0)),
                ));
            }
            Action::NextCancelReason => {
                if let Some(Modal::Confirm(c)) = self.modal.as_mut() {
                    if let Action::CancelConfirmed(Some(index)) = &mut c.on_yes {
                        *index = (*index + 1) % CANCEL_REASONS.len();
                    }
                }
            }
            Action::CancelConfirmed(choice) => {
                if let Some(p) = self.wiz.progress.as_mut() {
                    p.cancel_reason = choice.and_then(|i| CANCEL_REASONS.get(i))
                        .map(|r| r.0).filter(|r| !r.is_empty());
                }
                self.close_modal();
                self.cancel_download();
            }
            Action::ProgressNext => self.progress_next(),
            Action::Advice(id, action) => self.run_advice(id, action),
            Action::Home => self.reset_wizard(),
            Action::ToggleShutdownAfter => self.shutdown_after = !self.shutdown_after,
            Action::ShutdownAbort => {
                if self.shutdown_deadline.is_some() {
                    self.emit("shutdown_after", Some(serde_json::json!({ "action": "aborted" })));
                }
                self.shutdown_deadline = None;
                self.shutdown_after = false;
                self.close_modal();
            }
            Action::ShutdownNow => self.shutdown_now(),
            Action::FollowupResume => {
                self.close_modal();
                self.emit("followup", Some(serde_json::json!({ "action": "resumed" })));
                if let Some(f) = self.followup.take() {
                    self.clear_followup_file(&f.download_dir);
                    self.resume_followup(f);
                }
            }
            Action::FollowupLater => {
                let discard = self.followup_dont_ask();
                self.close_modal();
                self.emit("followup", Some(serde_json::json!({ "action": if discard { "discarded" } else { "later" } })));
                if let Some(f) = self.followup.take().filter(|_| discard) {
                    self.clear_followup_file(&f.download_dir);
                }
            }
            _ => return false,
        }
        true
    }

    fn pause_resume(&mut self) {
        let Some(job) = self.wiz.job_id.clone() else {
            return;
        };
        let Some(p) = self.wiz.progress.as_ref() else {
            return;
        };
        if !p.engine_native || p.finished.is_some() {
            return;
        }
        let pause = !p.paused;
        let core = self.core.clone();
        let sink = self.sink.clone();
        self.spawn(async move {
            let r = smd_core::ops::download::pause_download(&sink, &core, job, pause).await;
            apply(move |app| {
                if r.is_ok() {
                    app.emit("download_paused", Some(serde_json::json!({ "paused": pause, "engine": "native" })));
                    if let Some(p) = app.wiz.progress.as_mut() {
                        p.paused = pause;
                        p.byte_samples.clear();
                        p.percent_samples.clear();
                        p.speed = None;
                        p.eta = None;
                        p.last_update = Instant::now();
                    }
                    app.log(
                        LogKind::Info,
                        t(if pause {
                            "progress.pausedLine"
                        } else {
                            "progress.resumedLine"
                        }),
                    );
                }
            })
        });
    }

    fn cancel_download(&mut self) {
        let Some(job) = self.wiz.job_id.clone() else {
            return;
        };
        if let Some(p) = self.wiz.progress.as_mut() {
            p.cancelling = true;
        }
        self.log(LogKind::Info, t("tui.progress.cancelling"));
        let core = self.core.clone();
        let sink = self.sink.clone();
        let dir = self.data_dir.clone();
        self.spawn(async move {
            let r = smd_core::ops::download::cancel_download(&sink, &core, &dir, job).await;
            apply(move |app| {
                if let Err(e) = r {
                    let lower = e.to_lowercase();
                    if lower.contains("not found") || lower.contains("not running") {
                        app.log(LogKind::Info, t("tui.progress.noLongerRunning"));
                        app.finish_download(false, t("tui.progress.ended"));
                    } else {
                        app.log(LogKind::Error, tf("progress.cancelFailed", &[("message", &e)]));
                        if let Some(p) = app.wiz.progress.as_mut() {
                            p.cancelling = false;
                        }
                    }
                }
            })
        });
    }

    fn progress_next(&mut self) {
        let Some(p) = self.wiz.progress.as_ref() else {
            return;
        };
        let Some(fin) = &p.finished else { return };
        if !fin.success {
            let suggest = fin.advice.as_ref().is_some_and(|(id, _)| *id == "no_api_key");
            self.wiz.step = Step::Select;
            if suggest {
                self.wiz.mh_hint = Some(t("select.manifestHubAfterFailure"));
                self.focus = Some(Fid::new("select.mh"));
            } else {
                self.focus = None;
            }
            return;
        }
        if self.shortcut_supported {
            self.go_to_shortcut_step();
        } else if self.steam_install.is_some() {
            self.go_to_steam_step();
        } else if self.emulator_available {
            self.go_to_emulator_step();
        } else {
            self.reset_wizard();
        }
    }

    pub(super) fn reset_wizard(&mut self) {
        if self.download_active() {
            if let Some(job) = self.wiz.job_id.clone() {
                let core = self.core.clone();
                let sink = self.sink.clone();
                let dir = self.data_dir.clone();
                tokio::spawn(async move {
                    let _ = smd_core::ops::download::cancel_download(&sink, &core, &dir, job).await;
                });
            }
        }
        let tab = self.wiz.tab;
        let dl_dir = self.wiz.download_dir.trimmed();
        self.wiz = Wizard::new(&self.settings, &self.prefs.mh_api_key);
        self.wiz.tab = tab;
        if !dl_dir.is_empty() {
            self.wiz.download_dir.set(dl_dir);
        }
        self.emu = None;
        self.emulator_available = false;
        self.page = Page::Wizard;
        self.focus = None;
    }
}

const REPO_URL: &str = "https://github.com/MCbabel/Steam-Manifest-Downloader";
const FEEDBACK_MIN_DOWNLOADS: usize = 3;

fn advice_id(id: &str) -> Option<&'static str> {
    const IDS: &[&str] = &[
        "invalid_selection",
        "no_api_key",
        "server_unavailable",
        "chunk_decode",
        "no_sources",
        "app_missing",
        "no_depot_key",
        "account_no_depot_key",
        "manifest_missing",
        "rate_limited",
        "network",
        "disk",
        "unknown",
    ];
    IDS.iter().find(|i| **i == id).copied()
}

fn advice_action(action: &str) -> Option<&'static str> {
    const ACTIONS: &[&str] = &["review_selection", "report_bug", "server_settings", "enter_mh_key", "sources", "proxy", "upload", "retry"];
    ACTIONS.iter().find(|a| **a == action).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_actions_are_available_for_common_failures() {
        use smd_core::services::diag;
        for (stage, class) in [
            ("chunk", diag::DECODE),
            ("cdn_token", diag::DISCOVERY),
            ("depot_key", diag::NOT_FOUND),
            ("manifest_fetch", diag::NO_KEY),
        ] {
            let hint = diag::advice(stage, class);
            assert_eq!(advice_id(hint.id), Some(hint.id));
            assert!(hint.actions.iter().all(|name| advice_action(name).is_some()));
        }
    }

    #[test]
    fn eta_formatting() {
        crate::i18n::set_language("en");
        assert!(format_eta(f64::INFINITY).contains("calculating"));
        assert!(format_eta(75.0).contains("1m 15s"));
        assert!(format_eta(3700.0).contains("1h 1m"));
        assert_eq!(format_elapsed(65), "1m 5s");
    }

    #[test]
    fn speed_units() {
        assert_eq!(speed_text(2.5 * 1024.0 * 1024.0), "↓ 2.5 MB/s");
        assert_eq!(speed_text(512.0 * 1024.0), "↓ 512 KB/s");
    }
}
