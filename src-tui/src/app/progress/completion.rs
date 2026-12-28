use super::*;

impl App {
    pub(super) fn on_complete(&mut self, msg: &Value) {
        let outcome = msg
            .get("diag")
            .and_then(|d| d.get("outcome"))
            .and_then(|o| o.as_str())
            .unwrap_or("complete")
            .to_string();
        let all_ok = outcome == "complete";
        let results: Vec<Value> = msg
            .get("results")
            .and_then(|r| r.as_array())
            .cloned()
            .unwrap_or_default();
        let message = crate::i18n::event_text(msg);
        if let Some(p) = self.wiz.progress.as_mut() {
            if all_ok || results.is_empty() {
                if all_ok {
                    p.overall = 1.0;
                    p.depot_ratio = 1.0;
                }
            } else {
                let ok = results.iter().filter(|r| r.get("success").and_then(|v| v.as_bool()).unwrap_or(false)).count();
                p.overall = ok as f64 / results.len() as f64;
            }
            p.speed = None;
            p.eta = None;
            p.status = match outcome.as_str() {
                "complete" => t("tui.progress.complete"),
                "partial" => t("tui.progress.incomplete"),
                _ => t("tui.progress.failed"),
            };
            p.results = results.clone();
        }
        let mut props = serde_json::json!({ "success": all_ok });
        if let (Some(obj), Some(diag)) = (
            props.as_object_mut(),
            msg.get("diag").and_then(|d| d.as_object()),
        ) {
            for (k, v) in diag {
                obj.insert(k.clone(), v.clone());
            }
        }
        self.emit("download_completed", Some(props));
        for r in &results {
            let id = s(r, "depotId").unwrap_or_default();
            let ok = r.get("success").and_then(|v| v.as_bool()).unwrap_or(false);
            self.depot_status(
                &id,
                if ok {
                    DepotState::Done
                } else {
                    DepotState::Error
                },
                if ok {
                    t("history.statusComplete")
                } else {
                    t("history.statusFailed")
                },
            );
        }
        self.log(
            if all_ok {
                LogKind::Success
            } else {
                LogKind::Error
            },
            format!("\n{}", message),
        );
        let repairing = self
            .wiz
            .main_app_id()
            .is_some_and(|id| self.wiz.active_repair(&id).is_some());
        if repairing && all_ok {
            let repaired: u64 = results
                .iter()
                .filter_map(|r| r.get("downloadedBytes").and_then(|v| v.as_u64()))
                .sum();
            let line = if repaired > 0 {
                tf(
                    "progress.repairDone",
                    &[("size", &widgets::fmt_bytes(repaired))],
                )
            } else {
                t("progress.repairClean")
            };
            self.log(LogKind::Success, format!("✓ {}", line));
        }
        self.record_success_history(&results);
        self.finish_download(all_ok, message);
        if !all_ok {
            self.set_advice(msg);
        } else {
            self.maybe_feedback_prompt();
        }
        if outcome == "partial" {
            if let Some(f) = self.wiz.progress.as_mut().and_then(|p| p.finished.as_mut()) {
                f.tone = Tone::Warning;
            }
        }
        self.check_emulator_support();
        let queue_outcome = if outcome == "failed" { crate::app::queue::QueueOutcome::Failed } else { crate::app::queue::QueueOutcome::Finished };
        if !self.queue_after(queue_outcome) {
            self.schedule_shutdown();
        }
    }

    fn record_success_history(&mut self, results: &[Value]) {
        let Some(dir) = self.wiz.result_dir.clone() else {
            return;
        };
        let total = if results.is_empty() {
            self.wiz.selected.len()
        } else {
            results.len()
        };
        let ok = if results.is_empty() {
            total
        } else {
            results
                .iter()
                .filter(|r| r.get("success").and_then(|v| v.as_bool()).unwrap_or(false))
                .count()
        };
        if ok == 0 {
            return;
        }
        let depot_ids: Vec<String> = if results.is_empty() {
            self.wiz.selected.iter().cloned().collect()
        } else {
            results.iter().filter_map(|r| s(r, "depotId")).collect()
        };
        let entry = HistoryEntry {
            id: uuid::Uuid::new_v4().to_string(),
            app_id: self.wiz.main_app_id().unwrap_or_default(),
            game_name: self.wiz.game_name.clone(),
            header_image: self.wiz.header_image.clone(),
            depot_count: total,
            depots_downloaded: ok,
            status: if ok == total { "complete" } else { "partial" }.into(),
            download_dir: dir,
            started_at: self
                .wiz
                .download_started_at
                .clone()
                .unwrap_or_else(|| chrono::Utc::now().to_rfc3339()),
            completed_at: Some(chrono::Utc::now().to_rfc3339()),
            source_repo: self.wiz.search_repo.clone(),
            depot_ids,
            resume_payload: None,
            size_bytes: None,
        };
        let data = self.data_dir.clone();
        self.spawn(async move {
            let r = smd_core::services::history::add_entry(&data, entry).await;
            apply(move |app| {
                if let Err(e) = r {
                    app.toast(Tone::Error, crate::i18n::localize_error(&e));
                }
            })
        });
    }

    pub(super) fn on_error(&mut self, msg: &Value) {
        let message = crate::i18n::event_text(msg);
        let depot = s(msg, "depotId");
        if let Some(d) = &depot {
            self.depot_status(d, DepotState::Error, t("tui.progress.error"));
        }
        self.log(LogKind::Error, tf("progress.errorLine", &[("message", &message)]));
        if depot.is_none() {
            let mut props = serde_json::json!({ "success": false });
            if let (Some(obj), Some(diag)) = (
                props.as_object_mut(),
                msg.get("diag").and_then(|d| d.as_object()),
            ) {
                for (k, v) in diag {
                    obj.insert(k.clone(), v.clone());
                }
            }
            if let Some(key) = msg["key"].as_str() {
                props["err_key"] = serde_json::json!(key);
            }
            self.emit("download_completed", Some(props));
            self.finish_download(false, message);
            self.set_advice(msg);
            if !self.queue_after(crate::app::queue::QueueOutcome::Failed) {
                self.schedule_shutdown();
            }
        }
    }

    fn schedule_shutdown(&mut self) {
        if !self.shutdown_after {
            return;
        }
        self.shutdown_deadline = Some(Instant::now() + SHUTDOWN_DELAY);
        self.emit("shutdown_after", Some(serde_json::json!({ "action": "countdown" })));
        let mut modal = Modal::confirm(
            t("modals.shutdown.title"),
            tf("modals.shutdown.body", &[("seconds", &SHUTDOWN_DELAY.as_secs())]),
            t("modals.shutdown.now"),
            t("modals.shutdown.abort"),
            true,
            Action::ShutdownNow,
        );
        if let Modal::Confirm(c) = &mut modal {
            c.on_no = Some(Action::ShutdownAbort);
        }
        self.show_modal(modal);
    }

    fn shutdown_modal_body(&mut self, body: String) {
        if let Some(Modal::Confirm(c)) = self.modal.as_mut() {
            if c.on_yes == Action::ShutdownNow {
                c.body = body;
            }
        }
    }

    pub(in crate::app) fn shutdown_tick(&mut self) {
        let Some(deadline) = self.shutdown_deadline else {
            return;
        };
        let now = Instant::now();
        if now >= deadline {
            self.shutdown_now();
            return;
        }
        let secs = (deadline - now).as_secs() + 1;
        self.shutdown_modal_body(tf("modals.shutdown.body", &[("seconds", &secs)]));
    }

    pub(in crate::app) fn pending_followup(&self) -> Option<PendingFollowup> {
        let success = self
            .wiz
            .progress
            .as_ref()
            .and_then(|p| p.finished.as_ref())
            .is_some_and(|f| f.success);
        let has_next =
            self.shortcut_supported || self.steam_install.is_some() || self.emulator_available;
        if !success || !has_next {
            return None;
        }
        Some(PendingFollowup {
            app_id: self.wiz.main_app_id()?,
            game_name: self.wiz.game_name.clone(),
            header_image: self.wiz.header_image.clone(),
            download_dir: self.wiz.result_dir.clone()?,
            created_at: Some(chrono::Utc::now().to_rfc3339()),
        })
    }

    pub(in crate::app) fn offer_followup(&mut self, followup: PendingFollowup) {
        let name = followup
            .game_name
            .clone()
            .unwrap_or_else(|| format!("App {}", followup.app_id));
        let mut modal = Modal::confirm(
            t("modals.followup.title"),
            tf("modals.followup.body", &[("name", &name)]),
            t("modals.followup.resume"),
            t("modals.followup.later"),
            false,
            Action::FollowupResume,
        );
        if let Modal::Confirm(c) = &mut modal {
            c.on_no = Some(Action::FollowupLater);
            c.check = Some((t("modals.followup.dontAsk"), false));
        }
        self.followup = Some(followup);
        self.emit("followup", Some(serde_json::json!({ "action": "offered" })));
        self.queue_modal(modal);
    }

    pub(super) fn followup_dont_ask(&self) -> bool {
        matches!(&self.modal, Some(Modal::Confirm(c))
            if c.on_yes == Action::FollowupResume
                && c.check.as_ref().is_some_and(|(_, on)| *on))
    }

    pub(super) fn clear_followup_file(&mut self, download_dir: &str) {
        let dir = self.data_dir.clone();
        let game = download_dir.to_string();
        self.spawn(async move {
            smd_core::services::followup::remove(&dir, &game).await;
            apply(|_| {})
        });
    }

    pub(super) fn resume_followup(&mut self, followup: PendingFollowup) {
        self.page = Page::Wizard;
        self.wiz.result_dir = Some(followup.download_dir.clone());
        self.wiz.game_name = followup.game_name;
        self.wiz.header_image = followup.header_image;
        self.wiz.search_app_id = Some(followup.app_id);
        let dir = followup.download_dir;
        self.spawn(async move {
            let r = smd_core::ops::emulator::scan_game_dir(&dir).await;
            apply(move |app| {
                app.emulator_available = matches!(&r, Ok(v) if !v.is_empty());
                if app.shortcut_supported {
                    app.go_to_shortcut_step();
                } else if app.steam_install.is_some() {
                    app.go_to_steam_step();
                } else if app.emulator_available {
                    app.go_to_emulator_step();
                }
            })
        });
    }

    pub(super) fn shutdown_now(&mut self) {
        self.shutdown_deadline = None;
        self.shutdown_modal_body(t("modals.shutdown.running"));
        let followup = self.pending_followup();
        self.emit("shutdown_after", Some(serde_json::json!({ "action": "powered_off", "followup": followup.is_some() })));
        let data = self.data_dir.clone();
        let tel = self.telemetry.clone();
        self.spawn(async move {
            let saved = match &followup {
                Some(f) => smd_core::services::followup::save(&data, f).await.is_ok(),
                None => false,
            };
            if let Some(tel) = tel {
                let _ = tokio::time::timeout(Duration::from_secs(3), tel.end_session("shutdown")).await;
            }
            let r = tokio::task::spawn_blocking(smd_core::ops::system::power_off)
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            if let (Err(_), true, Some(f)) = (&r, saved, &followup) {
                smd_core::services::followup::remove(&data, &f.download_dir).await;
            }
            apply(move |app| {
                if let Err(e) = r {
                    app.emit("shutdown_after", Some(serde_json::json!({ "action": "failed" })));
                    app.shutdown_after = false;
                    if matches!(&app.modal, Some(Modal::Confirm(c)) if c.on_yes == Action::ShutdownNow) {
                        app.close_modal();
                    }
                    app.toast(Tone::Error, tf("modals.shutdown.failed", &[("message", &e)]));
                }
            })
        });
    }

    pub(super) fn on_cancelled(&mut self, msg: &Value) {
        let text = match s(msg, "step").as_deref() {
            Some("cancelled_kept") => t("progress.cancelledKept"),
            Some("cancelled_cleanup") => t("progress.cancelledCleanup"),
            _ if msg.get("message").is_some() => crate::i18n::event_text(msg),
            _ => t("progress.cancelledCleanup"),
        };
        if let Some(p) = self.wiz.progress.as_mut() {
            p.overall = 0.0;
            p.status = t("progress.cancelledStatus");
            p.speed = None;
            p.eta = None;
        }
        self.log(LogKind::Error, format!("\n{}", text));
        let mut props = msg["diag"].as_object().cloned().unwrap_or_default();
        props.insert("success".into(), false.into());
        props.insert("outcome".into(), "cancelled".into());
        props.insert("via".into(), "button".into());
        if let Some(p) = self.wiz.progress.as_mut() {
            props.insert("duration_bucket".into(), smd_core::services::diag::duration_bucket(p.started.elapsed().as_secs()).into());
            if let Some(reason) = p.cancel_reason.take() {
                props.insert("cancel_reason".into(), reason.into());
            }
        }
        self.emit("download_completed", Some(Value::Object(props)));
        self.finish_download(false, text);
        self.queue_after(crate::app::queue::QueueOutcome::Cancelled);
    }

    pub(in crate::app) fn finish_download(&mut self, success: bool, message: String) {
        self.wiz.job_id = None;
        if let Some(p) = self.wiz.progress.as_mut() {
            if p.finished.is_some() {
                return;
            }
            p.finished = Some(Finished {
                success,
                message,
                tone: if success { Tone::Success } else { Tone::Error },
                advice: None,
                feedback: false,
            });
            p.cancelling = false;
        }
        self.focus = Some(Fid::new("progress.next"));
    }
}
