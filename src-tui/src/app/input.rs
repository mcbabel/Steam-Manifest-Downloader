use super::*;

impl App {
    pub(super) fn on_event(&mut self, ev: Event) {
        match ev {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key),
            Event::Mouse(m) => self.on_mouse(m),
            Event::Paste(text) => self.on_paste(text),
            Event::FocusGained | Event::FocusLost => {
                if let Some(tel) = self.telemetry.clone() {
                    let focused = matches!(ev, Event::FocusGained);
                    tokio::spawn(async move { tel.set_focused(focused).await });
                }
            }
            _ => {}
        }
    }

    fn focused_entry(&self) -> Option<crate::ui::Focusable> {
        let f = self.focus?;
        self.ctx.find(f).cloned()
    }

    pub fn focus_next(&mut self, dir: i32) {
        let list = &self.ctx.focusables;
        if list.is_empty() {
            return;
        }
        let n = list.len() as i32;
        let cur = self
            .focus
            .and_then(|f| list.iter().position(|x| x.fid == f));
        let next = match cur {
            Some(i) => (i as i32 + dir).rem_euclid(n),
            None if dir > 0 => 0,
            None => n - 1,
        };
        self.focus = Some(list[next as usize].fid);
    }

    pub fn focus_input(&mut self, id: InputId) {
        if let Some(f) = self
            .ctx
            .focusables
            .iter()
            .find(|f| matches!(f.kind, Kind::Input(i) if i == id))
        {
            self.focus = Some(f.fid);
        }
    }

    fn on_key(&mut self, key: KeyEvent) {
        let typing = matches!(self.focused_entry().map(|f| f.kind), Some(Kind::Input(_)));
        self.journey.acted = false;
        self.on_key_inner(key);
        self.journey_key(key.code, typing);
    }

    fn on_key_inner(&mut self, key: KeyEvent) {
        if !matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) {
            self.manual_scroll = false;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('q')) {
            self.request_quit();
            return;
        }

        if self.modal.is_none() {
            match key.code {
                KeyCode::F(1) => return self.dispatch(Action::Help),
                KeyCode::F(2) => return self.dispatch(Action::Nav(Page::Wizard)),
                KeyCode::F(3) => return self.dispatch(Action::Nav(Page::History)),
                KeyCode::F(4) => return self.dispatch(Action::Nav(Page::Settings)),
                KeyCode::F(10) => return self.request_quit(),
                _ => {}
            }
        }

        let focused = self.focused_entry();
        if let Some(f) = &focused {
            match &f.kind {
                Kind::Input(id) => {
                    let id = *id;
                    if self.autocomplete_key(id, key) {
                        return;
                    }
                    let outcome = match self.input_mut(id) {
                        Some(input) => input.handle_key(key),
                        None => InputOutcome::Ignored,
                    };
                    match outcome {
                        InputOutcome::Changed => {
                            self.on_input_changed(id);
                            return;
                        }
                        InputOutcome::Moved => return,
                        InputOutcome::Submit => {
                            match self.submit_action(id) {
                                Some(a) => self.dispatch(a),
                                None => self.focus_next(1),
                            }
                            return;
                        }
                        InputOutcome::Ignored => {}
                    }
                }
                Kind::List(id) => {
                    if self.list_key(*id, key) {
                        return;
                    }
                }
                Kind::Button => {}
            }
        }

        match key.code {
            KeyCode::Tab => self.focus_next(1),
            KeyCode::BackTab => self.focus_next(-1),
            KeyCode::Down | KeyCode::Right => self.focus_next(1),
            KeyCode::Up | KeyCode::Left => self.focus_next(-1),
            KeyCode::Enter | KeyCode::Char(' ') => {
                if let Some(a) = focused.and_then(|f| f.action) {
                    self.dispatch(a);
                }
            }
            KeyCode::Esc => self.back(),
            KeyCode::PageDown => self.dispatch(Action::Scroll(ScrollTarget::Page, 10)),
            KeyCode::PageUp => self.dispatch(Action::Scroll(ScrollTarget::Page, -10)),
            KeyCode::Char(c) if !ctrl => self.shortcut_key(c),
            _ => {}
        }
    }

    fn shortcut_key(&mut self, c: char) {
        if let Some(m) = &self.modal {
            if let Some(a) = m.shortcut(c) {
                self.dispatch(a);
            }
            return;
        }
        if c == '?' {
            return self.dispatch(Action::Help);
        }
        match self.page {
            Page::Wizard => match self.wiz.step {
                Step::Select => match c {
                    'a' => self.dispatch(Action::SelectAll),
                    'n' => self.dispatch(Action::DeselectAll),
                    '/' => self.focus_input(InputId::DepotFilter),
                    'd' => self.dispatch(Action::StartDownload),
                    _ => {}
                },
                Step::Progress => match c {
                    'p' => self.dispatch(Action::PauseResume),
                    'c' => self.dispatch(Action::AskCancel),
                    _ => {}
                },
                _ => {}
            },
            Page::History => {
                let sel = self.hist.selected;
                match c {
                    'r' => self.dispatch(Action::HistoryResume(sel)),
                    'd' => self.dispatch(Action::HistoryRedownload(sel)),
                    'u' => self.dispatch(Action::HistoryUpdate(sel)),
                    'v' => self.dispatch(Action::HistoryRepair(sel)),
                    'p' => self.dispatch(Action::HistoryPlay(sel)),
                    'o' => self.dispatch(Action::HistoryOpenFolder(sel)),
                    'e' => self.dispatch(Action::HistoryEditEmu(sel)),
                    'x' => self.dispatch(Action::AskHistoryRemove(sel)),
                    '/' => self.focus_input(InputId::HistoryFilter),
                    _ => {}
                }
            }
            Page::Settings => {
                if c == 's' {
                    self.dispatch(Action::SettingsSave);
                }
            }
        }
    }

    pub(super) fn back(&mut self) {
        if self.modal.is_some() {
            let a = self
                .modal
                .as_ref()
                .and_then(|m| m.cancel_action())
                .unwrap_or(Action::CloseModal);
            return self.dispatch(a);
        }
        if self.wiz.ac.target.is_some() {
            self.wiz.ac = Default::default();
            return;
        }
        match self.page {
            Page::History | Page::Settings => self.dispatch(Action::Nav(Page::Wizard)),
            Page::Wizard => match self.wiz.step {
                Step::Select if self.wiz.auto_start_at.is_some() => {
                    self.dispatch(Action::CancelAutoStart)
                }
                Step::Select => self.dispatch(Action::BackToSource),
                Step::Emulator
                    if self
                        .emu
                        .as_ref()
                        .is_some_and(|e| e.standalone || e.edit_mode) =>
                {
                    self.dispatch(Action::Home)
                }
                _ => {}
            },
        }
    }

    fn submit_action(&self, id: InputId) -> Option<Action> {
        Some(match id {
            InputId::UploadPath => Action::LoadUpload,
            InputId::Search => Action::SearchSubmit,
            InputId::SourceAdd => Action::AddSource,
            InputId::PatchAppId | InputId::PatchDir => Action::PatchStart,
            InputId::SettingsSourceAdd => Action::SettingsAddSource,
            InputId::BrowserPath => Action::BrowserChoose,
            InputId::DepotManifest(i) => Action::FetchLatest(i),
            _ => return None,
        })
    }

    pub fn input_mut(&mut self, id: InputId) -> Option<&mut TextInput> {
        let w = &mut self.wiz;
        Some(match id {
            InputId::UploadPath => &mut w.upload_path,
            InputId::Search => &mut w.search_input,
            InputId::SourceAdd => &mut w.source_add,
            InputId::PatchDir => &mut w.patch_dir,
            InputId::PatchAppId => &mut w.patch_app_id,
            InputId::DepotFilter => &mut w.depot_filter,
            InputId::MhKey => &mut w.mh_key,
            InputId::DownloadDir => &mut w.download_dir,
            InputId::DepotManifest(i) => &mut w.parsed.as_mut()?.depots.get_mut(i)?.custom_manifest,
            InputId::ShortcutExe => &mut w.shortcut_exe,
            InputId::SteamExe => &mut w.steam_exe,
            InputId::SteamName => &mut w.steam_name,
            InputId::SteamLaunch => &mut w.steam_launch,
            InputId::EmuField(i) => self.emu.as_mut()?.fields.get_mut(i)?,
            InputId::EmuControllerFile => &mut self.emu.as_mut()?.controller_file,
            InputId::EmuSettingsSearch => &mut self.emu.as_mut()?.settings_search,
            InputId::EmuExtraZip => &mut self.emu.as_mut()?.extras.zip_path,
            InputId::EmuExtraAsset => &mut self.emu.as_mut()?.extras.asset_path,
            InputId::EmuBroadcasts => &mut self.emu.as_mut()?.extras.broadcasts,
            InputId::EmuModId => &mut self.emu.as_mut()?.extras.mod_id,
            InputId::EmuModPath => &mut self.emu.as_mut()?.extras.mod_path,
            InputId::Setting(i) => self.set.inputs.get_mut(i)?,
            InputId::SettingsSourceAdd => &mut self.set.source_add,
            InputId::HistoryFilter => &mut self.hist.filter,
            InputId::BranchPassword => &mut self.acct.branch_password,
            InputId::BrowserPath => match self.modal.as_mut()? {
                Modal::Browser(fb) => &mut fb.path_input,
                _ => return None,
            },
        })
    }

    fn on_input_changed(&mut self, id: InputId) {
        match id {
            InputId::Search => self.autocomplete_typed(action::AcTarget::Search),
            InputId::PatchAppId => self.autocomplete_typed(action::AcTarget::PatchOnly),
            InputId::DepotFilter => {
                self.wiz.depot_cursor = 0;
                self.wiz.depot_offset = 0;
            }
            InputId::HistoryFilter => {
                self.hist.selected = 0;
                self.hist.offset = 0;
            }
            InputId::Setting(_) => self.set.dirty = true,
            InputId::EmuSettingsSearch => {
                if let Some(e) = self.emu.as_mut() {
                    e.search_changed_at = Some(Instant::now());
                }
            }
            _ => {}
        }
    }

    pub fn list_len(&self, id: ListId) -> usize {
        match id {
            ListId::Repos => self.wiz.repos.len(),
            ListId::Depots => self.wiz.visible_depots().len(),
            ListId::Log => self.wiz.progress.as_ref().map(|p| p.log.len()).unwrap_or(0),
            ListId::DepotProgress => self
                .wiz
                .progress
                .as_ref()
                .map(|p| p.depots.len())
                .unwrap_or(0),
            ListId::History => self.hist.visible().len(),
            ListId::SettingsSources => self.set.draft.depot_sources.len(),
            ListId::Browser => match &self.modal {
                Some(Modal::Browser(fb)) => fb.entries.len(),
                _ => 0,
            },
        }
    }

    fn list_selected_mut(&mut self, id: ListId) -> Option<&mut usize> {
        Some(match id {
            ListId::Repos => &mut self.wiz.repo_selected,
            ListId::Depots => &mut self.wiz.depot_cursor,
            ListId::DepotProgress => &mut self.wiz.progress.as_mut()?.selected_depot,
            ListId::History => &mut self.hist.selected,
            ListId::SettingsSources => &mut self.set.source_selected,
            ListId::Browser => match self.modal.as_mut()? {
                Modal::Browser(fb) => &mut fb.selected,
                _ => return None,
            },
            ListId::Log => return None,
        })
    }

    fn list_key(&mut self, id: ListId, key: KeyEvent) -> bool {
        let len = self.list_len(id);
        if id == ListId::Log {
            let delta = match key.code {
                KeyCode::Up => -1,
                KeyCode::Down => 1,
                KeyCode::PageUp => -10,
                KeyCode::PageDown => 10,
                KeyCode::Home => -1_000_000,
                KeyCode::End => 1_000_000,
                _ => return false,
            };
            self.scroll_log(delta);
            return true;
        }
        let Some(sel) = self.list_selected_mut(id).map(|s| *s) else {
            return false;
        };
        let new = match key.code {
            KeyCode::Up if sel > 0 => sel - 1,
            KeyCode::Up => return false,
            KeyCode::Down if sel + 1 < len => sel + 1,
            KeyCode::Down => return false,
            KeyCode::PageUp => sel.saturating_sub(10),
            KeyCode::PageDown => (sel + 10).min(len.saturating_sub(1)),
            KeyCode::Home => 0,
            KeyCode::End => len.saturating_sub(1),
            KeyCode::Enter if len > 0 => {
                self.dispatch(Action::ListActivate(id, sel));
                return true;
            }
            KeyCode::Char(' ') if len > 0 => {
                self.list_toggle(id, sel);
                return true;
            }
            KeyCode::Backspace if id == ListId::Browser => {
                self.dispatch(Action::BrowserUp);
                return true;
            }
            KeyCode::Delete if id == ListId::SettingsSources => {
                self.dispatch(Action::SettingsRemoveSource(sel));
                return true;
            }
            _ => return false,
        };
        self.dispatch(Action::ListSelect(id, new));
        true
    }

    fn list_toggle(&mut self, id: ListId, idx: usize) {
        match id {
            ListId::Depots => self.dispatch(Action::ToggleDepot(idx)),
            _ => self.dispatch(Action::ListActivate(id, idx)),
        }
    }

    fn list_select(&mut self, id: ListId, idx: usize) {
        if let Some(sel) = self.list_selected_mut(id) {
            *sel = idx;
        }
        if id == ListId::Repos {
            self.wiz.repo_chosen = Some(idx);
        }
    }

    fn list_activate(&mut self, id: ListId, idx: usize) {
        self.list_select(id, idx);
        match id {
            ListId::Repos => self.dispatch(Action::SearchNext),
            ListId::Depots => self.dispatch(Action::ToggleDepot(idx)),
            ListId::History => {
                let a = self.history_default_action(idx);
                self.dispatch(a);
            }
            ListId::SettingsSources => self.dispatch(Action::SettingsRemoveSource(idx)),
            ListId::Browser => self.browser_activate(idx),
            ListId::Log | ListId::DepotProgress => {}
        }
    }

    fn scroll(&mut self, target: ScrollTarget, delta: i32) {
        match target {
            ScrollTarget::List(ListId::Log) => self.scroll_log(delta as i64),
            ScrollTarget::List(id) => {
                let len = self.list_len(id);
                if let Some(sel) = self.list_selected_mut(id) {
                    let n = (*sel as i64 + delta as i64).clamp(0, len.saturating_sub(1) as i64);
                    *sel = n as usize;
                }
            }
            ScrollTarget::Page if self.modal.is_some() => {
                self.modal_scroll = (i32::from(self.modal_scroll) + delta).clamp(0, u16::MAX as i32) as u16;
            }
            ScrollTarget::Page => {
                let off = self.page_scroll_mut();
                *off = (*off as i32 + delta).max(0) as u16;
                self.manual_scroll = true;
            }
        }
    }

    fn page_scroll_mut(&mut self) -> &mut u16 {
        match self.page {
            Page::Settings => &mut self.set.scroll,
            Page::History => &mut self.wiz.post_scroll,
            Page::Wizard => match self.wiz.step {
                Step::Select => &mut self.wiz.select_scroll,
                Step::Emulator => match self.emu.as_mut() {
                    Some(e) => &mut e.scroll,
                    None => &mut self.wiz.post_scroll,
                },
                _ => &mut self.wiz.post_scroll,
            },
        }
    }

    fn on_mouse(&mut self, m: MouseEvent) {
        let pos = Position::new(m.column, m.row);
        match m.kind {
            MouseEventKind::Moved | MouseEventKind::Drag(_) => self.hover = Some(pos),
            MouseEventKind::Down(MouseButton::Left) => {
                self.hover = Some(pos);
                self.manual_scroll = false;
                let double = self
                    .last_click
                    .is_some_and(|(p, at)| p == pos && at.elapsed() < Duration::from_millis(450));
                self.last_click = Some((pos, Instant::now()));
                let hit = self.ctx.hit_at(pos).cloned();
                let Some(hit) = hit else {
                    self.journey_click(pos, None);
                    return;
                };
                if let Some(fid) = hit.fid {
                    self.focus = Some(fid);
                }
                let action = match (double, hit.double) {
                    (true, Some(d)) => d,
                    _ => hit.action,
                };
                self.journey_click(pos, Some(&action));
                self.dispatch(action);
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let delta = if m.kind == MouseEventKind::ScrollDown {
                    3
                } else {
                    -3
                };
                if let Some(target) = self.ctx.scroll_at(pos) {
                    let delta = if matches!(target, ScrollTarget::List(_)) {
                        delta / 3
                    } else {
                        delta
                    };
                    self.dispatch(Action::Scroll(target, delta));
                }
            }
            _ => {}
        }
    }

    fn on_paste(&mut self, text: String) {
        let clean = text
            .trim()
            .trim_matches(|c| c == '\'' || c == '"')
            .to_string();
        let focused = self.focused_entry();
        if let Some(crate::ui::Focusable {
            kind: Kind::Input(id),
            ..
        }) = focused
        {
            if let Some(input) = self.input_mut(id) {
                input.insert_str(&text.replace(['\n', '\r'], " "));
            }
            self.on_input_changed(id);
            return;
        }
        let lower = clean.to_lowercase();
        if self.modal.is_none()
            && self.page == Page::Wizard
            && (lower.ends_with(".lua") || lower.ends_with(".st"))
            && std::path::Path::new(&clean).is_file()
        {
            self.wiz.tab = action::SourceTab::Upload;
            self.wiz.step = Step::Source;
            self.wiz.upload_path.set(clean);
            self.dispatch(Action::LoadUpload);
        }
    }

    pub fn dispatch(&mut self, action: Action) {
        self.journey_action(&action);
        match action {
            Action::Quit => self.request_quit(),
            Action::ForceQuit => {
                self.modal = None;
                self.quit = true;
            }
            Action::Help => self.queue_modal(Modal::Help),
            Action::CloseModal => self.close_modal(),
            Action::RemoteNoticeDismiss(id, level) => {
                self.close_modal();
                if !self.prefs.dismissed_notices.contains(&id) {
                    self.prefs.dismissed_notices.push(id.clone());
                    self.save_prefs();
                }
                self.emit("remote_notice", Some(serde_json::json!({ "action": "dismissed", "id": id, "level": level })));
            }
            Action::Nav(page) => self.navigate(page),
            Action::ListSelect(id, idx) => self.list_select(id, idx),
            Action::ListActivate(id, idx) => self.list_activate(id, idx),
            Action::Scroll(target, delta) => self.scroll(target, delta),
            Action::FocusInput(id, col) => {
                self.focus_input(id);
                if let Some(input) = self.input_mut(id) {
                    input.click(col);
                }
            }
            a => {
                if !self.dispatch_source(&a)
                    && !self.dispatch_select(&a)
                    && !self.dispatch_progress(&a)
                    && !self.dispatch_post(&a)
                    && !self.dispatch_emulator(&a)
                    && !self.dispatch_history(&a)
                    && !self.dispatch_queue(&a)
                    && !self.dispatch_settings(&a)
                    && !self.dispatch_account(&a)
                {
                    self.dispatch_modal(a);
                }
            }
        }
    }

    fn navigate(&mut self, page: Page) {
        if self.page == page {
            return;
        }
        self.page = page;
        self.focus = None;
        match page {
            Page::History => {
                self.emit("history_action", Some(serde_json::json!({ "action": "opened" })));
                self.load_history();
                self.load_queue();
            }
            Page::Settings => {
                let s = self.settings.clone();
                self.set.load(&s, &self.prefs.mh_api_key.clone());
                self.set.status = None;
                self.emit("settings_opened", None);
            }
            Page::Wizard => {}
        }
    }
}
