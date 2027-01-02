//! Embedded terminal attachment, PTY I/O, paste/compose, and special keys.

use super::*;

impl AppState {
    /// Whether the Agent panel (and its Terminal pane) is currently on screen.
    pub fn terminal_surface_active(&self) -> bool {
        if self.active_tab.get_untracked() == MobileTab::Agent {
            return true;
        }
        if self.runtime_available {
            window().width.0 >= 700.0
        } else {
            false
        }
    }

    /// Detach the current terminal stream and reset terminal UI state. Safe to
    /// call when no attachment exists; invalidates in-flight attaches.
    pub fn close_terminal_session(&self) {
        self.clear_terminal_line_draft();
        self.terminal_attach_gen
            .set(self.terminal_attach_gen.get().wrapping_add(1));
        self.terminal_feed_gen
            .set(self.terminal_feed_gen.get().wrapping_add(1));
        self.terminal_attach_inflight.set(false);
        self.terminal_sync_pending.set(false);
        let target = self.terminal_target.borrow_mut().take();
        let session = self.terminal_session.borrow_mut().take();
        let had_session = session.is_some();
        if let Some(session) = session {
            // UI owns this concrete attachment; detaching it directly avoids
            // racing/replacing a newer attach cached under the same address.
            session.detach();
        }
        self.terminal_paste_mode.borrow_mut().reset();
        self.terminal_clear_pending.set(false);
        self.reset_terminal_failure();
        self.terminal_facts_sent.borrow_mut().take();
        self.terminal_status.set(TerminalStatus::Idle);
        if had_session || target.is_some() {
            self.terminal_reset_seq
                .update(|n| *n = n.wrapping_add(1));
        }
    }

    /// Detach the terminal stream while preserving the rendered screen for a
    /// silent reconnect. Unlike `close_terminal_session`, this never bumps
    /// `terminal_reset_seq`, so the VT emulator keeps its last screen until
    /// the new attachment replays fresh output.
    pub(super) fn suspend_terminal_for_reconnect(&self) {
        self.terminal_attach_gen
            .set(self.terminal_attach_gen.get().wrapping_add(1));
        self.terminal_feed_gen
            .set(self.terminal_feed_gen.get().wrapping_add(1));
        self.terminal_attach_inflight.set(false);
        self.terminal_sync_pending.set(false);
        let target = self.terminal_target.borrow_mut().take();
        let session = self.terminal_session.borrow_mut().take();
        let had_terminal = session.is_some() || target.is_some();
        if let Some(session) = session {
            session.detach();
        }
        // Do NOT reset `terminal_retry_attempts` here: `handle_terminal_stream_loss`
        // calls this before scheduling the retry, and resetting it made every
        // loss retry at the 500ms base delay forever instead of backing off.
        self.terminal_facts_sent.borrow_mut().take();
        if had_terminal {
            self.terminal_status.set(TerminalStatus::Reconnecting);
        }
    }

    pub(super) fn reset_terminal_failure(&self) {
        self.terminal_failed_key.borrow_mut().take();
        self.terminal_retry_at.borrow_mut().take();
        self.terminal_retry_attempts.set(0);
    }

    /// Show the non-blocking reconnect pill instead of a blank connecting
    /// screen when the host is offline/connecting or the network is down.
    fn mark_terminal_reconnecting(&self) {
        if matches!(
            self.terminal_status.get_untracked(),
            TerminalStatus::Idle | TerminalStatus::Connecting
        ) {
            self.terminal_status.set(TerminalStatus::Reconnecting);
        }
    }

    /// Coalesce attach/detach requests triggered from reactive effects so state
    /// writes happen in a spawned task rather than inside `effect(...)`.
    pub fn request_terminal_sync(&self) {
        if self.terminal_sync_pending.replace(true) {
            return;
        }
        if !self.runtime_available {
            self.terminal_sync_pending.set(false);
            self.ensure_terminal_attached();
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(0)).await;
            st.terminal_sync_pending.set(false);
            st.ensure_terminal_attached();
        });
    }

    /// Attach the active live terminal if Terminal mode is visible and the
    /// target is not already attached.
    pub fn ensure_terminal_attached(&self) {
        if self.app_lifecycle.get() == Lifecycle::Background
            || !self.terminal_surface_active()
            || self.panel_mode.get_untracked() != PanelMode::Terminal
        {
            return;
        }
        let Some(agent) = self.active_agent.get_untracked() else {
            return;
        };
        if !agent.is_live {
            return;
        }
        let Some((host, address)) = live_target(&agent) else {
            return;
        };
        if let Some(session) = self.terminal_session.borrow().clone() {
            let same = self
                .terminal_target
                .borrow()
                .as_ref()
                .is_some_and(|(h, a)| h == &host && a == &address);
            if same {
                match session.state() {
                    TerminalStreamState::Open => {
                        let (cols, rows) = self.terminal_size.get();
                        session.resize(cols, rows);
                        return;
                    }
                    TerminalStreamState::Closed { reason } => {
                        if !matches!(self.terminal_status.get_untracked(), TerminalStatus::Ended(_)) {
                            self.terminal_status.set(TerminalStatus::Ended(reason));
                        }
                        return;
                    }
                    TerminalStreamState::Lost => {
                        self.handle_terminal_stream_loss(
                            &host,
                            &address,
                            self.host_epoch(&host),
                        );
                        return;
                    }
                    TerminalStreamState::Detached => {
                        self.suspend_terminal_for_reconnect();
                    }
                }
            } else {
                self.close_terminal_session();
            }
        }
        if self.terminal_attach_inflight.get() {
            return;
        }
        let key = terminal_session_key(&host, &address);
        if self
            .terminal_failed_key
            .borrow()
            .as_ref()
            .is_some_and(|failed| failed == &key)
        {
            let now = Instant::now();
            let pending = self
                .terminal_retry_at
                .borrow()
                .is_some_and(|at| now < at);
            if pending {
                return;
            }
            self.terminal_failed_key.borrow_mut().take();
            self.terminal_retry_at.borrow_mut().take();
        }
        if !self.network_online.get() {
            self.mark_terminal_reconnecting();
            return;
        }
        let host_online = self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host && m.online && !m.connecting);
        if !host_online {
            self.mark_terminal_reconnecting();
            return;
        }
        if !self.runtime_available {
            return;
        }
        let Some(core) = core_io::core() else {
            self.terminal_status
                .set(TerminalStatus::Error("核心不可用".to_owned()));
            return;
        };
        let host_epoch = self.host_epoch(&host);
        let attach_gen = self.terminal_attach_gen.get().wrapping_add(1);
        self.terminal_attach_gen.set(attach_gen);
        self.terminal_attach_inflight.set(true);
        if self.terminal_status.get_untracked() != TerminalStatus::Reconnecting {
            self.terminal_status.set(TerminalStatus::Connecting);
        }
        let (cols, rows) = self.terminal_size.get();
        let display = self.terminal_display_facts();
        let display_text = display.to_string();
        let host_for = host.clone();
        let address_for = address.clone();
        let st = self.clone();
        self.spawn_app(async move {
            let res = blocking(
                move || -> Result<Arc<MobileTerminalSession>, (HostFailureKind, String)> {
                    match core.terminal_attach(
                        Some(&host_for),
                        &address_for,
                        cols,
                        rows,
                        2000,
                        display,
                    ) {
                        Ok(session) => Ok(session),
                        Err(err) => {
                            let kind = classify_host_failure(&core, &host_for, &err);
                            Err((kind, err))
                        }
                    }
                },
            )
            .await;
            let result = match res {
                Ok(inner) => inner,
                Err(err) => Err((
                    HostFailureKind::Channel,
                    format!("终端连接任务失败：{err}"),
                )),
            };
            if st.terminal_attach_gen.get() != attach_gen
                || !st.epoch_is_current(&host, host_epoch)
            {
                if let Ok(session) = result {
                    session.detach();
                }
                return;
            }
            st.terminal_attach_inflight.set(false);
            match result {
                Ok(session) => {
                    let still_wanted = st.app_lifecycle.get() == Lifecycle::Active
                        && st.network_online.get()
                        && st.terminal_surface_active()
                        && st.panel_mode.get_untracked() == PanelMode::Terminal
                        && st
                            .active_agent
                            .get_untracked()
                            .and_then(|agent| live_target(&agent))
                            .is_some_and(|(h, a)| h == host && a == address);
                    if !still_wanted {
                        session.detach();
                        return;
                    }
                    let (cur_cols, cur_rows) = st.terminal_size.get();
                    if (cur_cols, cur_rows) != (cols, rows) {
                        session.resize(cur_cols, cur_rows);
                    }
                    *st.terminal_target.borrow_mut() = Some((host, address));
                    *st.terminal_session.borrow_mut() = Some(Arc::clone(&session));
                    // Only clear the failure/backoff counter after the stream
                    // stays healthy for a few seconds; a connect-then-drop
                    // flap must keep backing off instead of resetting to 500ms.
                    if st.runtime_available {
                        let reset_st = st.clone();
                        st.spawn_app(async move {
                            timer(Duration::from_secs(5)).await;
                            if reset_st.terminal_attach_gen.get() == attach_gen
                                && reset_st
                                    .terminal_session
                                    .borrow()
                                    .as_ref()
                                    .is_some_and(|session| {
                                        session.state() == TerminalStreamState::Open
                                    })
                            {
                                reset_st.reset_terminal_failure();
                            }
                        });
                    } else {
                        st.reset_terminal_failure();
                    }
                    st.terminal_paste_mode.borrow_mut().reset();
                    *st.terminal_facts_sent.borrow_mut() = Some(display_text);
                    st.terminal_status.set(TerminalStatus::Attached);
                    // Keep the last screen visible until the first replayed
                    // bytes arrive, then clear + paint in one frame.
                    st.terminal_clear_pending.set(true);
                    st.start_terminal_feed(attach_gen, host_epoch, Arc::clone(&session));
                }
                Err((HostFailureKind::Transport, err)) => {
                    st.handle_host_transport_loss(&host, &err, false);
                }
                Err((HostFailureKind::Channel, err)) => {
                    let soft = is_connection_lost_error(&err) || is_timeout_error(&err);
                    let attempts = st.terminal_retry_attempts.get().saturating_add(1);
                    st.terminal_retry_attempts.set(attempts);
                    if soft && attempts >= 2 {
                        if let Some(core) = core_io::core() {
                            core.reset_hc_client(&host);
                        }
                    }
                    st.terminal_failed_key.borrow_mut().replace(key.clone());
                    if soft {
                        st.terminal_status.set(TerminalStatus::Reconnecting);
                    } else {
                        st.terminal_status.set(TerminalStatus::Error(err));
                    }
                    if soft || attempts <= 5 {
                        let delay = backoff_delay_jittered(
                            attempts.saturating_sub(1).min(SOFT_RETRY_ATTEMPT_CAP),
                            host_seed(&host),
                        );
                        st.terminal_retry_at
                            .borrow_mut()
                            .replace(Instant::now() + delay);
                        st.schedule_terminal_retry_timer(
                            host.clone(),
                            key.clone(),
                            host_epoch,
                            attach_gen,
                            delay,
                        );
                    }
                }
            }
        });
    }

    /// User-requested retry after an attach error or lost connection. Also
    /// reconnects the host from here when the SSH session is offline/paused,
    /// so the terminal page is self-sufficient.
    pub fn retry_terminal(&self) {
        self.reset_terminal_failure();
        self.suspend_terminal_for_reconnect();
        let target_host = self
            .active_agent
            .get_untracked()
            .and_then(|agent| live_target(&agent))
            .map(|(host, _)| host);
        if let Some(host) = target_host {
            let machine = self
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == host);
            if let Some(machine) = machine
                && machine.saved
            {
                self.auto_paused.borrow_mut().remove(&host);
                self.reset_reconnect(&host);
                let needs_connect = !machine.online || machine.connecting;
                if machine.connecting {
                    // Force a fresh attempt instead of waiting on a stuck
                    // in-flight connect worker.
                    self.bump_host_epoch(&host);
                    self.machines.update(|list| {
                        for m in list.iter_mut() {
                            if m.id == host {
                                m.connecting = false;
                            }
                        }
                    });
                }
                if needs_connect {
                    self.connect_and_sync_host_inner(&host, true);
                }
            }
        }
        if self.panel_mode.get_untracked() == PanelMode::Terminal {
            self.terminal_status.set(TerminalStatus::Reconnecting);
        }
        self.request_terminal_sync();
    }

    fn schedule_terminal_retry_timer(
        &self,
        host: String,
        key: String,
        host_epoch: u64,
        attach_gen: u64,
        delay: Duration,
    ) {
        if !self.runtime_available {
            return;
        }
        let retry_st = self.clone();
        self.spawn_app(async move {
            timer(delay + Duration::from_millis(20)).await;
            if retry_st.terminal_attach_gen.get() != attach_gen
                || !retry_st.epoch_is_current(&host, host_epoch)
            {
                return;
            }
            if retry_st
                .terminal_failed_key
                .borrow()
                .as_ref()
                .is_none_or(|failed| failed != &key)
            {
                return;
            }
            if retry_st.app_lifecycle.get() != Lifecycle::Active
                || !retry_st.network_online.get()
            {
                return;
            }
            retry_st.terminal_retry_at.borrow_mut().take();
            retry_st.request_terminal_sync();
        });
    }

    /// A terminal stream can die because its hc channel closed while SSH is
    /// still alive. Keep the last VT screen, pause input, and reattach over a
    /// fresh channel before escalating to a host reconnect.
    pub(super) fn handle_terminal_stream_loss(&self, host: &str, address: &str, host_epoch: u64) {
        if !self.epoch_is_current(host, host_epoch) {
            return;
        }
        self.suspend_terminal_for_reconnect();
        let key = terminal_session_key(host, address);
        self.terminal_failed_key.borrow_mut().replace(key.clone());
        let attempts = self.terminal_retry_attempts.get().saturating_add(1);
        self.terminal_retry_attempts.set(attempts);
        let delay = backoff_delay_jittered(
            attempts.saturating_sub(1).min(SOFT_RETRY_ATTEMPT_CAP),
            host_seed(host),
        );
        self.terminal_retry_at
            .borrow_mut()
            .replace(Instant::now() + delay);
        let attach_gen = self.terminal_attach_gen.get();
        self.schedule_terminal_retry_timer(
            host.to_owned(),
            key,
            host_epoch,
            attach_gen,
            delay,
        );
    }

    fn start_terminal_feed(
        &self,
        attach_gen: u64,
        host_epoch: u64,
        session: Arc<MobileTerminalSession>,
    ) {
        if !self.runtime_available {
            return;
        }
        let feed_gen = self.terminal_feed_gen.get().wrapping_add(1);
        self.terminal_feed_gen.set(feed_gen);
        let st = self.clone();
        self.spawn_app(async move {
            loop {
                timer(Duration::from_millis(16)).await;
                if st.terminal_attach_gen.get() != attach_gen
                    || st.terminal_feed_gen.get() != feed_gen
                    || st.app_lifecycle.get() == Lifecycle::Background
                    || !st.network_online.get()
                {
                    break;
                }
                let (pending, state) = session.poll_snapshot();
                if pending > 0 {
                    st.terminal_feed_seq.update(|n| *n = n.wrapping_add(1));
                }
                match state {
                    TerminalStreamState::Open => {}
                    TerminalStreamState::Closed { reason } => {
                        st.terminal_status.set(TerminalStatus::Ended(reason));
                        break;
                    }
                    TerminalStreamState::Lost => {
                        let target = st.terminal_target.borrow().clone();
                        let Some((host, address)) = target else {
                            break;
                        };
                        if st.terminal_attach_gen.get() != attach_gen {
                            break;
                        }
                        if !st.epoch_is_current(&host, host_epoch) {
                            break;
                        }
                        st.handle_terminal_stream_loss(&host, &address, host_epoch);
                        break;
                    }
                    TerminalStreamState::Detached => {
                        if st.terminal_attach_gen.get() == attach_gen
                            && st.epoch_is_current(
                                &st.terminal_target
                                    .borrow()
                                    .as_ref()
                                    .map(|(host, _)| host.clone())
                                    .unwrap_or_default(),
                                host_epoch,
                            )
                        {
                            // Detached externally (e.g. host-level cleanup):
                            // keep the last screen and reattach silently when
                            // the host is still online.
                            st.reset_terminal_failure();
                            let host_online = st
                                .terminal_target
                                .borrow()
                                .as_ref()
                                .is_some_and(|(host, _)| {
                                    st.machines.get_untracked().iter().any(|m| {
                                        m.id == *host && m.online && !m.connecting
                                    })
                                });
                            st.suspend_terminal_for_reconnect();
                            if host_online {
                                st.terminal_status.set(TerminalStatus::Reconnecting);
                                st.request_terminal_sync();
                            } else {
                                st.terminal_status.set(TerminalStatus::Lost);
                            }
                        }
                        break;
                    }
                }
            }
        });
    }

    /// Report the grid size measured by `nsh-base::Terminal::on_resize`.
    pub fn on_terminal_resized(&self, cols: u32, rows: u32) {
        let next = (
            cols.clamp(1, 1000) as u16,
            rows.clamp(1, 500) as u16,
        );
        if self.terminal_size.replace(next) == next {
            return;
        }
        if let Some(session) = self.terminal_session.borrow().as_ref() {
            session.resize(next.0, next.1);
        } else if !self.terminal_attach_inflight.get() {
            self.request_terminal_sync();
        }
    }

    /// Feed user-typed/pasted bytes into the live attachment, applying
    /// Ctrl/Alt latches.
    pub fn send_terminal_input(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let Some(session) = self.terminal_session.borrow().clone() else {
            return;
        };
        let ctrl = self.ctrl_latched.get_untracked();
        let alt = self.alt_latched.get_untracked();
        if !ctrl && !alt {
            self.track_terminal_input(data);
            session.write(data);
            return;
        }
        self.ctrl_latched.set(false);
        self.alt_latched.set(false);
        self.clear_terminal_line_draft();
        let bytes = apply_terminal_latches(data, ctrl, alt);
        session.write(&bytes);
    }

    fn track_terminal_input(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(data);
        let mut draft = self.terminal_line_draft.get_untracked();
        advance_terminal_line_draft(&mut draft, &text);
        if self.terminal_line_draft.get_untracked() != draft {
            self.terminal_line_draft.set(draft);
        }
    }

    pub fn clear_terminal_line_draft(&self) {
        if !self.terminal_line_draft.get_untracked().is_empty() {
            self.terminal_line_draft.set(String::new());
        }
    }

    /// Accept an inline slash-command suggestion in Terminal mode: replace the
    /// tracked `/prefix` (if committed) with the full command, clear the
    /// hidden terminal input so its composition state matches, and keep focus.
    pub fn apply_terminal_suggestion(&self, command: &str, accepts_arg: bool) {
        let command = command.trim();
        if !command.starts_with('/') || command.chars().any(char::is_control) {
            return;
        }
        let Some(session) = self.terminal_session.borrow().clone() else {
            self.show_toast("终端尚未连接");
            return;
        };
        let draft = self.terminal_line_draft.get_untracked();
        let replace = draft.trim_start().starts_with('/')
            && !draft.chars().any(char::is_whitespace);
        let mut bytes = Vec::new();
        if replace {
            bytes.extend(std::iter::repeat_n(0x7f_u8, draft.chars().count()));
        }
        bytes.extend_from_slice(command.as_bytes());
        if accepts_arg {
            bytes.push(b' ');
        }
        session.write(&bytes);
        self.terminal_line_draft.set(String::new());
        self.terminal_clear_input_seq
            .update(|n| *n = n.wrapping_add(1));
        self.terminal_focus_seq.update(|n| *n = n.wrapping_add(1));
    }

    /// Feed emulator-generated query replies (DA/DSR/color queries) directly
    /// as automatic input, never through user latches or user-input framing.
    pub fn send_terminal_automatic_input(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let Some(session) = self.terminal_session.borrow().clone() else {
            return;
        };
        session.write_automatic(data);
    }

    /// Re-send display facts when theme/font changes on an attached terminal.
    pub fn sync_terminal_facts(&self) {
        let Some(session) = self.terminal_session.borrow().clone() else {
            return;
        };
        if session.state() != TerminalStreamState::Open {
            return;
        }
        let facts = self.terminal_display_facts();
        let text = facts.to_string();
        let changed = self
            .terminal_facts_sent
            .borrow()
            .as_deref()
            .is_none_or(|sent| sent != text);
        if changed {
            session.facts(&facts);
            *self.terminal_facts_sent.borrow_mut() = Some(text);
        }
    }

    /// Track DEC mode 2004 from output so paste can wrap when the program asked.
    pub fn observe_terminal_output(&self, bytes: &[u8]) {
        self.terminal_paste_mode.borrow_mut().feed(bytes);
    }

    /// Paste clipboard text into the live terminal (bracketed when enabled).
    pub fn send_terminal_paste(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.clear_terminal_line_draft();
        let Some(session) = self.terminal_session.borrow().clone() else {
            self.show_toast("终端尚未连接");
            return;
        };
        let bracketed = self.terminal_paste_mode.borrow().enabled;
        if bracketed {
            let mut payload = Vec::with_capacity(text.len() + 12);
            payload.extend_from_slice(b"\x1b[200~");
            payload.extend_from_slice(text.as_bytes());
            payload.extend_from_slice(b"\x1b[201~");
            session.write(&payload);
        } else {
            session.write(text.as_bytes());
        }
    }

    /// Read the clipboard off the UI thread and paste it into the terminal.
    pub fn paste_into_terminal(&self) {
        if !self.runtime_available {
            self.show_toast("当前环境无法读取剪贴板");
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            let text = clipboard_text().await;
            if text.is_empty() {
                st.show_toast("剪贴板没有文本");
                return;
            }
            st.send_terminal_paste(&text);
        });
    }

    /// Send the terminal compose sheet as one paste + Enter via `terminal.send`
    /// (the same path Chat uses; herdr-core handles bracketed paste safely).
    pub fn send_terminal_compose(&self, text: &str) {
        let payload = text.trim_end_matches(['\r', '\n']);
        if payload.trim().is_empty() {
            self.show_toast("请输入要发送到终端的内容");
            return;
        }
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        if !self.session_is_writable(&target) {
            return;
        }
        let Some((host_id, address)) = live_target(&target) else {
            self.show_toast("当前会话未连接到远端终端");
            return;
        };
        let Some(core) = core_io::core() else {
            self.show_toast("核心不可用，无法发送到终端");
            return;
        };
        let text_owned = payload.to_owned();
        let draft_for_retry = text_owned.clone();
        let target_id = target.id.clone();
        let host_epoch = self.host_epoch(&host_id);
        let host_for_work = host_id.clone();
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_for_work))?;
            client.send(&address, &text_owned)?;
            Ok(())
        };
        self.terminal_compose_open.set(false);
        self.clear_terminal_compose_draft_for(&target_id);
        self.clear_terminal_line_draft();
        self.terminal_focus_seq
            .update(|n| *n = n.wrapping_add(1));
        self.run_background(work, move |st, result| {
            if let Err(err) = result {
                if is_ssh_transport_lost_error(&err) && st.epoch_is_current(&host_id, host_epoch) {
                    st.handle_host_transport_loss(&host_id, &err, false);
                }
                let draft_retry = draft_for_retry.clone();
                st.terminal_compose_drafts.update(|map| {
                    map.insert(target_id.clone(), draft_retry);
                });
                if st.active_agent_id.get_untracked() == target_id
                    && st.panel_mode.get_untracked() == PanelMode::Terminal
                    && st.terminal_surface_active()
                    && st.app_lifecycle.get() != Lifecycle::Background
                {
                    st.terminal_compose_open.set(true);
                }
                st.show_toast(format!("发送到终端失败：{err}"));
            }
        });
    }

    /// Close the terminal compose sheet and give keyboard focus back to the terminal.
    pub fn close_terminal_compose(&self) {
        if !self.terminal_compose_open.get_untracked() {
            return;
        }
        self.terminal_compose_open.set(false);
        self.terminal_focus_seq
            .update(|n| *n = n.wrapping_add(1));
    }

    fn terminal_display_facts(&self) -> serde_json::Value {
        let p = self.palette.get_untracked();
        let font = self.term_font_size.get_untracked().max(8.0);
        let hex = |color: Hsla| -> String {
            let rgba = color.to_rgb();
            format!(
                "#{:02x}{:02x}{:02x}",
                (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8
            )
        };
        serde_json::json!({
            "fg": hex(p.foreground),
            "bg": hex(p.island),
            "cursor": hex(p.primary),
            "cell": [
                (font * 0.6).round().max(1.0) as u32,
                (font * 1.55).round().max(1.0) as u32,
            ]
        })
    }


    pub fn send_special_key(&self, key: &str) {
        if key == "Ctrl" {
            self.ctrl_latched.update(|v| *v = !*v);
            return;
        }
        if key == "Alt" {
            self.alt_latched.update(|v| *v = !*v);
            return;
        }
        if key == "输入" {
            self.ctrl_latched.set(false);
            self.alt_latched.set(false);
            self.terminal_compose_open.set(true);
            return;
        }
        if key == "粘贴" {
            self.ctrl_latched.set(false);
            self.alt_latched.set(false);
            self.clear_terminal_line_draft();
            self.paste_into_terminal();
            return;
        }
        self.clear_terminal_line_draft();
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        if !self.session_is_writable(&target) {
            return;
        }
        let ctrl = self.ctrl_latched.get_untracked();
        let alt = self.alt_latched.get_untracked();
        let combo = format!(
            "{}{}{key}",
            if ctrl { "Ctrl+" } else { "" },
            if alt { "Alt+" } else { "" }
        );
        self.ctrl_latched.set(false);
        self.alt_latched.set(false);
        let target_id = target.id.clone();

        if let Some((host_id, address)) = live_target(&target) {
            let hc_key = hc_key_name(key, ctrl, alt);
            let interrupt = hc_key == "ctrl+c" || key == "^C";
            let Some(core) = core_io::core() else {
                self.show_toast("核心不可用，无法发送按键");
                return;
            };
            let host_for_err = host_id.clone();
            let host_epoch = self.host_epoch(&host_id);
            let work = move || -> Result<(), String> {
                let client = core.hc_client_for(Some(&host_id))?;
                if interrupt {
                    match client.interrupt(&address) {
                        Ok(_) => Ok(()),
                        Err(err) => client
                            .keys_name(&address, "ctrl+c")
                            .map(|_| ())
                            .map_err(|fallback| {
                                format!("{err}; 兜底 ctrl+c 失败：{fallback}")
                            }),
                    }
                } else {
                    client.keys_name(&address, &hc_key).map(|_| ())
                }
            };
            self.run_background(work, move |st, result| match result {
                Ok(()) => st.show_toast(format!("已发送按键 {combo}")),
                Err(err) => {
                    st.show_toast(format!("发送按键失败：{err}"));
                    if is_ssh_transport_lost_error(&err)
                        && st.epoch_is_current(&host_for_err, host_epoch)
                    {
                        st.handle_host_transport_loss(&host_for_err, &err, false);
                    }
                }
            });
            return;
        }

        // Demo preview session: preserved mock interaction.
        let text = format!("[key] {combo}");
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == target_id {
                    a.terminal.push(TermLine {
                        text: text.clone(),
                        tone: TermTone::Cyan,
                    });
                }
            }
        });
        self.show_toast(format!("已发送按键 {combo}"));
    }

}
