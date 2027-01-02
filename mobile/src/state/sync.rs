//! Cache hydration, reconnect backoff, live refresh, transcript watch, and event streams.

use super::*;

impl AppState {
    pub(super) fn remove_live_sessions_for_host(&self, host_id: &str) {
        self.event_versions.borrow_mut().remove(host_id);
        self.event_loss_handled.borrow_mut().remove(host_id);
        self.note_host_offline(host_id);
        let mut removed: Vec<String> = Vec::new();
        self.agents.update(|list| {
            list.retain(|a| {
                let keep = !(a.is_live && a.machine_id.as_deref() == Some(host_id));
                if !keep {
                    removed.push(a.id.clone());
                }
                keep
            });
        });
        if self.terminal_host_active(host_id) {
            self.exit_agent_terminal_only();
        }
        if removed.is_empty() {
            return;
        }
        let removed_set: HashSet<String> = removed.iter().cloned().collect();
        if removed_set.contains(&self.active_agent_id.get_untracked()) {
            self.stop_live_poll();
            self.stop_transcript_watch();
            self.active_agent_id.set(String::new());
        }
        self.live_inflight
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        self.syncing_chat_agents.update(|set| {
            set.retain(|id| !removed_set.contains(id));
        });
        self.syncing_chat_gen
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        self.dirty_sessions
            .borrow_mut()
            .retain(|id| !removed_set.contains(id));
        self.hydrating_sessions
            .borrow_mut()
            .retain(|id| !removed_set.contains(id));
        self.transcript_read_failures
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        self.live_match_retry
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        self.live_match_attempts
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        self.transcript_activity_seen
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        if let Some(dir) = self.data_dir.clone() {
            if self.runtime_available {
                self.spawn_app(async move {
                    let _ = blocking(move || cache::remove_session_blobs(&dir, &removed)).await;
                });
            } else {
                cache::remove_session_blobs(&dir, &removed);
            }
        }
    }

    /// Close just the terminal/compose state without touching navigation.
    pub(super) fn exit_agent_terminal_only(&self) {
        self.close_terminal_session();
        self.terminal_compose_open.set(false);
    }

    pub(super) fn mark_cache_dirty(&self) {
        self.cache_index_dirty.set(true);
    }

    pub(super) fn mark_session_dirty(&self, agent_id: &str) {
        self.dirty_sessions
            .borrow_mut()
            .insert(agent_id.to_owned());
    }

    fn apply_hydrated_session(&self, agent_id: &str, blob: Option<cache::SessionBlob>) {
        let Some(mut agent) = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == agent_id).cloned())
        else {
            return;
        };
        if !agent.is_live {
            return;
        }
        // If live sync already replaced this session (truncated_reset / path
        // switch / conflict), ignore the late cache blob so old conversations
        // are never resurrected.
        if agent.cache_hydrated {
            return;
        }
        let mut should_mark_dirty = false;
        let mut needs_live_refetch = false;
        agent.cache_hydrated = true;

        match blob {
            Some(blob) => {
                let path_mismatch = blob.transcript_path.is_some()
                    && agent.transcript_path.is_some()
                    && blob.transcript_path != agent.transcript_path;
                if path_mismatch {
                    // Blob came from a different transcript file than the
                    // session's current binding; discard it and ensure we have
                    // a live fetch if chat is empty.
                    if agent.chat.is_empty() && agent.transcript_cursor.is_some() {
                        agent.transcript_cursor = None;
                        needs_live_refetch = true;
                    }
                } else {
                    if !blob.chat.is_empty() {
                        let had_live_items = !agent.chat.is_empty();
                        let mut merged = merge_cached_chat(blob.chat, &agent.chat);
                        trim_live_chat(&mut merged);
                        if agent.chat != merged {
                            agent.chat = merged;
                            // Only re-persist if live items were merged on top
                            // of the cached blob; pure hydration needs no write.
                            should_mark_dirty = had_live_items;
                        }
                    } else if agent.chat.is_empty() && agent.transcript_cursor.is_some() {
                        agent.transcript_cursor = None;
                        needs_live_refetch = true;
                    }
                    // If the blob recorded a cursor earlier than the index
                    // cursor while we had no newer live items, adopt the blob's
                    // cursor so we never skip unread items between blob & index.
                    if !should_mark_dirty
                        && let Some(blob_cursor) = blob.transcript_cursor
                        && agent.transcript_cursor.as_ref().is_none_or(|cur| {
                            cur.path == blob_cursor.path && blob_cursor.offset < cur.offset
                        })
                    {
                        agent.transcript_cursor = Some(blob_cursor);
                        needs_live_refetch = true;
                    }
                    let placeholder = agent.terminal.is_empty()
                        || (agent.terminal.len() == 1
                            && agent.terminal[0].text.starts_with("已连接远端终端 "));
                    if placeholder && !blob.terminal.is_empty() && agent.terminal != blob.terminal {
                        agent.terminal = blob.terminal;
                    }
                }
            }
            None => {
                // Missing/corrupt blob: never keep an EOF cursor over an empty
                // chat or the user would be stuck with a blank transcript.
                if agent.chat.is_empty() && agent.transcript_cursor.is_some() {
                    agent.transcript_cursor = None;
                    needs_live_refetch = true;
                }
            }
        }
        self.agents.update(|list| {
            if let Some(slot) = list.iter_mut().find(|a| a.id == agent_id) {
                *slot = agent;
            }
        });
        if should_mark_dirty {
            self.mark_session_dirty(agent_id);
        }
        if needs_live_refetch {
            self.mark_cache_dirty();
            self.refresh_live_agent(agent_id, false);
        }
    }

    /// Lazy-load the cached chat/terminal blob for a session whose metadata
    /// came from the lightweight index at startup.
    pub fn hydrate_cached_session(&self, agent_id: &str) {
        let Some((is_live, cache_hydrated)) = self.agents.with_untracked(|list| {
            list.iter()
                .find(|a| a.id == agent_id)
                .map(|a| (a.is_live, a.cache_hydrated))
        }) else {
            return;
        };
        if !is_live || cache_hydrated {
            return;
        }
        let Some(dir) = self.data_dir.clone() else {
            self.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == agent_id {
                        a.cache_hydrated = true;
                    }
                }
            });
            return;
        };
        if !self
            .hydrating_sessions
            .borrow_mut()
            .insert(agent_id.to_owned())
        {
            return;
        }
        let id_owned = agent_id.to_owned();
        if !self.runtime_available {
            let blob = cache::load_session_blob(&dir, &id_owned);
            self.hydrating_sessions.borrow_mut().remove(&id_owned);
            self.apply_hydrated_session(&id_owned, blob);
            return;
        }
        let st = self.clone();
        let id_for_work = id_owned.clone();
        let id_for_apply = id_owned;
        self.spawn_app(async move {
            let loaded = blocking(move || cache::load_session_blob(&dir, &id_for_work)).await;
            st.hydrating_sessions.borrow_mut().remove(&id_for_apply);
            match loaded {
                Ok(blob) => st.apply_hydrated_session(&id_for_apply, blob),
                Err(_) => st.apply_hydrated_session(&id_for_apply, None),
            }
        });
    }

    pub(super) fn mark_host_sessions_stale(&self, host_id: &str, stale: bool) {
        let any_changed = self.agents.with_untracked(|list| {
            list.iter().any(|agent| {
                agent.is_live
                    && agent.machine_id.as_deref() == Some(host_id)
                    && agent.stale != stale
            })
        });
        if !any_changed {
            return;
        }
        self.agents.update(|list| {
            for agent in list.iter_mut() {
                if agent.is_live && agent.machine_id.as_deref() == Some(host_id) {
                    agent.stale = stale;
                }
            }
        });
    }

    pub(super) fn reset_reconnect(&self, host_id: &str) {
        self.connect_attempts.borrow_mut().remove(host_id);
        self.retry_at.borrow_mut().remove(host_id);
    }

    fn clear_sync_backoff(&self, host_id: &str) {
        self.sync_fail_attempts.borrow_mut().remove(host_id);
        self.retry_at.borrow_mut().remove(host_id);
    }

    /// Schedule the next channel-level session sync retry with exponential
    /// backoff (prevents a 1 Hz reconnect/reset storm while the host stays up).
    fn schedule_sync_retry(&self, host_id: &str) {
        let attempt = {
            let mut map = self.sync_fail_attempts.borrow_mut();
            let entry = map.entry(host_id.to_owned()).or_insert(0);
            let attempt = *entry;
            *entry = entry.saturating_add(1);
            attempt
        };
        let delay = backoff_delay_jittered(attempt.min(SOFT_RETRY_ATTEMPT_CAP), host_seed(host_id));
        self.retry_at
            .borrow_mut()
            .insert(host_id.to_owned(), Instant::now() + delay);
        self.last_sync.borrow_mut().remove(host_id);
    }

    /// Whether `agent_id` is actively catching up on fresh transcript deltas
    /// right after foreground resume or host reconnection.
    pub fn is_chat_syncing(&self, agent_id: &str) -> bool {
        self.syncing_chat_agents.with(|set| set.contains(agent_id))
    }

    pub(super) fn mark_chat_syncing(&self, agent_id: &str) {
        let token = {
            let mut gens = self.syncing_chat_gen.borrow_mut();
            let next = gens.get(agent_id).copied().unwrap_or(0).wrapping_add(1);
            gens.insert(agent_id.to_owned(), next);
            next
        };
        let already = self
            .syncing_chat_agents
            .with_untracked(|set| set.contains(agent_id));
        if !already {
            self.syncing_chat_agents.update(|set| {
                set.insert(agent_id.to_owned());
            });
        }
        if self.runtime_available {
            let st = self.clone();
            let id = agent_id.to_owned();
            self.spawn_app(async move {
                timer(Duration::from_secs(6)).await;
                let current = st.syncing_chat_gen.borrow().get(&id).copied();
                if current == Some(token) {
                    st.clear_chat_syncing(&id);
                }
            });
        }
    }

    fn clear_chat_syncing(&self, agent_id: &str) {
        {
            let mut gens = self.syncing_chat_gen.borrow_mut();
            if let Some(entry) = gens.get_mut(agent_id) {
                *entry = entry.wrapping_add(1);
            }
        }
        let present = self
            .syncing_chat_agents
            .with_untracked(|set| set.contains(agent_id));
        if present {
            self.syncing_chat_agents.update(|set| {
                set.remove(agent_id);
            });
        }
    }

    pub(super) fn clear_host_chat_syncing(&self, host_id: &str) {
        let ids: Vec<String> = self.agents.with_untracked(|list| {
            list.iter()
                .filter(|a| a.machine_id.as_deref() == Some(host_id))
                .map(|a| a.id.clone())
                .collect()
        });
        for id in ids {
            self.clear_chat_syncing(&id);
        }
    }

    pub(super) fn clear_all_chat_syncing(&self) {
        for entry in self.syncing_chat_gen.borrow_mut().values_mut() {
            *entry = entry.wrapping_add(1);
        }
        let non_empty = self
            .syncing_chat_agents
            .with_untracked(|set| !set.is_empty());
        if non_empty {
            self.syncing_chat_agents.update(|set| set.clear());
        }
    }

    /// Record that a host is online without resetting reconnect backoff yet.
    /// Flapping links must survive long enough to earn a fresh attempt budget.
    fn note_host_online(&self, host_id: &str) {
        self.online_since
            .borrow_mut()
            .entry(host_id.to_owned())
            .or_insert_with(Instant::now);
    }

    pub(super) fn note_host_offline(&self, host_id: &str) {
        self.online_since.borrow_mut().remove(host_id);
        self.host_image_caps.borrow_mut().remove(host_id);
    }

    pub(super) fn maybe_reset_reconnect_if_stable(&self, host_id: &str) {
        let stable = self
            .online_since
            .borrow()
            .get(host_id)
            .is_some_and(|since| since.elapsed() >= STABLE_ONLINE_WINDOW);
        if stable {
            self.reset_reconnect(host_id);
        }
    }

    pub(super) fn schedule_reconnect(&self, host_id: &str) {
        // While the phone is known offline, don't consume backoff attempts:
        // the network-online transition reconnects immediately.
        if !self.network_online.get() {
            self.retry_at.borrow_mut().remove(host_id);
            return;
        }
        let attempt = {
            let mut attempts = self.connect_attempts.borrow_mut();
            let entry = attempts.entry(host_id.to_owned()).or_insert(0);
            let attempt = *entry;
            *entry = entry.saturating_add(1);
            attempt
        };
        let delay = backoff_delay_jittered(attempt, host_seed(host_id));
        self.retry_at
            .borrow_mut()
            .insert(host_id.to_owned(), Instant::now() + delay);
    }

    /// Mark a host disconnected (keeping cached sessions browsable) and
    /// schedule an automatic reconnect with exponential backoff.
    pub(super) fn handle_host_transport_loss(&self, host_id: &str, err: &str, announce: bool) {
        self.note_host_offline(host_id);
        self.clear_host_chat_syncing(host_id);
        if self
            .active_agent
            .get_untracked()
            .and_then(|a| a.machine_id)
            .as_deref()
            == Some(host_id)
        {
            self.stop_transcript_watch();
        }
        // Keep `transcript_watch_supported` cached across transient disconnects
        // so reconnecting doesn't pay an extra `backend.ping()` round-trip on
        // the `yard-agent` lock before opening the streaming watch channel.
        self.clear_host_watch_retry(host_id);
        let terminal_here = self.terminal_host_active(host_id);
        if terminal_here {
            let had_terminal = self.terminal_session.borrow().is_some()
                || self.terminal_target.borrow().is_some();
            self.suspend_terminal_for_reconnect();
            if had_terminal || self.panel_mode.get_untracked() == PanelMode::Terminal {
                self.terminal_status.set(TerminalStatus::Reconnecting);
            }
        }
        self.bump_host_epoch(host_id);
        self.event_versions.borrow_mut().remove(host_id);
        self.event_loss_handled.borrow_mut().remove(host_id);
        self.event_retry_at.borrow_mut().remove(host_id);
        self.event_attach_attempts.borrow_mut().remove(host_id);
        let machine = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id);
        let can_reconnect = machine
            .as_ref()
            .is_some_and(|m| m.saved)
            && !self.auto_paused.borrow().contains(host_id)
            && !machine.as_ref().is_some_and(|m| m.tofu_mismatch.is_some());
        let brief: String = err.chars().take(80).collect();
        let friendly = if can_reconnect {
            format!("连接已断开，正在自动重连…（{brief}）")
        } else {
            format!("连接已断开（{brief}）")
        };
        self.sync_fail_attempts.borrow_mut().remove(host_id);
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == host_id {
                    m.connecting = false;
                    m.online = false;
                    m.latency_ms = None;
                    m.active_agents = 0;
                    // Preserve `tofu_mismatch`: a paused TOFU failure must not
                    // be silently cleared by an unrelated transport error.
                    m.last_error = Some(friendly.clone());
                }
            }
        });
        self.mark_host_sessions_stale(host_id, true);
        if can_reconnect {
            self.schedule_reconnect(host_id);
        } else if terminal_here && self.panel_mode.get_untracked() == PanelMode::Terminal {
            self.terminal_status.set(TerminalStatus::Lost);
        }
        self.mark_cache_dirty();
        if self.core_status.core_available {
            if let Some(core) = core_io::core() {
                let id_owned = host_id.to_owned();
                let instance_id = core.connection_instance_id(host_id);
                if self.runtime_available {
                    self.spawn_app(async move {
                        let _ = blocking(move || {
                            core.invalidate_host_instance(&id_owned, instance_id)
                        })
                        .await;
                    });
                } else {
                    let _ = core.invalidate_host_instance(host_id, instance_id);
                }
            }
        }
        if announce {
            self.show_toast(format!("主机连接已断开：{err}"));
        }
    }

    pub(super) fn apply_connect_result(
        &self,
        host_id: &str,
        machine_name: &str,
        epoch: u64,
        result: ConnectResult,
        announce: bool,
    ) {
        if !self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host_id)
        {
            // Host was deleted while the worker was connecting: close the
            // exact connection instance it produced so no zombie SSH session
            // stays alive in the pool sending keepalives.
            if let ConnectResult::Connected { connection_id, .. } = &result
                && let Some(core) = core_io::core()
            {
                let host_owned = host_id.to_owned();
                let instance_id = *connection_id;
                if self.runtime_available {
                    self.spawn_app(async move {
                        let _ = blocking(move || {
                            core.invalidate_host_instance(&host_owned, Some(instance_id))
                        })
                        .await;
                    });
                } else {
                    let _ = core.invalidate_host_instance(host_id, Some(instance_id));
                }
            }
            self.remove_live_sessions_for_host(host_id);
            return;
        }
        // Use the latest machine name (the host may have been renamed while
        // the async connect worker was running).
        let machine_name = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id)
            .map(|m| m.name)
            .unwrap_or_else(|| machine_name.to_owned());
        let machine_name = machine_name.as_str();
        if !self.epoch_is_current(host_id, epoch) {
            // A late connect from an older intent must not leave a live SSH
            // session behind; close only that exact instance.
            if let ConnectResult::Connected { connection_id, .. } = &result
                && let Some(core) = core_io::core()
            {
                let host_owned = host_id.to_owned();
                let instance_id = *connection_id;
                if self.runtime_available {
                    self.spawn_app(async move {
                        let _ = blocking(move || {
                            core.invalidate_host_instance(&host_owned, Some(instance_id))
                        })
                        .await;
                    });
                } else {
                    let _ = core.invalidate_host_instance(host_id, Some(instance_id));
                }
            }
            return;
        }
        match result {
            ConnectResult::Connected {
                latency_ms,
                fingerprint,
                connection_id: _,
                sessions,
                sync_error,
                prefetched_chat,
            } => {
                if let Some(err) = sync_error
                    .as_deref()
                    .filter(|err| is_ssh_transport_lost_error(err))
                {
                    let err = err.to_owned();
                    if !fingerprint.is_empty() {
                        self.machines.update(|list| {
                            for m in list.iter_mut() {
                                if m.id == host_id {
                                    m.fingerprint = fingerprint.clone();
                                }
                            }
                        });
                    }
                    self.handle_host_transport_loss(host_id, &err, false);
                    if announce {
                        self.show_toast(format!(
                            "已连接 {machine_name}，但同步会话失败：{err}"
                        ));
                    }
                    return;
                }
                let active_on_host = self
                    .active_agent
                    .get_untracked()
                    .filter(|agent| {
                        agent.is_live
                            && agent
                                .machine_id
                                .as_deref()
                                .is_some_and(|id| id == host_id)
                    })
                    .map(|agent| agent.id);
                let prefetch_covers_active = active_on_host.as_deref().is_some_and(|active_id| {
                    prefetched_chat
                        .as_ref()
                        .is_some_and(|res| res.agent_id == active_id && res.tail.is_some())
                });
                // Mark the active chat as syncing *before* clearing `connecting`
                // and `stale` so the status pill transitions smoothly from
                // "正在重连…" to "正在同步最新消息…" with zero disappear/reappear
                // flicker when a fresh transcript delta is still in flight.
                if sync_error.is_none()
                    && self.agent_panel_active()
                    && !prefetch_covers_active
                    && let Some(active_id) = active_on_host.as_deref()
                {
                    self.mark_chat_syncing(active_id);
                }
                let count = sessions.len() as u32;
                let warning = sync_error.clone();
                self.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_id {
                            m.connecting = false;
                            m.online = true;
                            m.tofu_mismatch = None;
                            m.latency_ms = Some(latency_ms);
                            m.last_error = warning.clone();
                            m.last_seen = "在线".to_owned();
                            if !fingerprint.is_empty() {
                                m.fingerprint = fingerprint.clone();
                            }
                            if sync_error.is_none() {
                                m.active_agents = count;
                            }
                        }
                    }
                });
                if sync_error.is_none() {
                    self.agents.update(|list| {
                        let existing = std::mem::take(list);
                        *list = core_io::merge_live_sessions(
                            existing,
                            host_id,
                            machine_name,
                            sessions,
                        );
                    });
                    self.mark_host_sessions_stale(host_id, false);
                    self.note_host_online(host_id);
                    self.reconcile_active_terminal_after_merge();
                    self.last_sync
                        .borrow_mut()
                        .insert(host_id.to_owned(), Instant::now());
                    self.sync_fail_attempts.borrow_mut().remove(host_id);
                    self.retry_at.borrow_mut().remove(host_id);
                    self.mark_cache_dirty();
                    self.dispatch_queued_prompts(host_id);
                    self.reconcile_shared_active();
                } else {
                    // A channel-level sync failure is recoverable on the same
                    // SSH session; let the supervisor retry with backoff
                    // instead of declaring the whole host offline. The SSH
                    // session is up, so cached sessions must not stay in the
                    // perpetual "正在重连…" stale state.
                    self.note_host_online(host_id);
                    self.mark_host_sessions_stale(host_id, false);
                    self.schedule_sync_retry(host_id);
                    self.mark_cache_dirty();
                }
                self.event_retry_at.borrow_mut().remove(host_id);
                self.event_attach_attempts.borrow_mut().remove(host_id);
                self.event_loss_handled.borrow_mut().remove(host_id);
                self.clear_host_watch_retry(host_id);
                self.start_host_tool_probe(host_id, epoch);
                self.start_event_stream(host_id, epoch);
                self.reset_terminal_failure();
                if self.panel_mode.get_untracked() == PanelMode::Terminal
                    && self.terminal_surface_active()
                    && self
                        .active_agent
                        .get_untracked()
                        .and_then(|agent| live_target(&agent))
                        .is_some_and(|(host, _)| host == host_id)
                {
                    self.request_terminal_sync();
                }
                if let Some(agent) = self.active_agent.get_untracked()
                    && agent
                        .machine_id
                        .as_deref()
                        .is_some_and(|id| id == host_id)
                {
                    let prefetched_for_active = prefetched_chat
                        .filter(|res| res.agent_id == agent.id && res.tail.is_some());
                    if let Some(prefetched) = prefetched_for_active {
                        let empty_tail = prefetched
                            .tail
                            .as_ref()
                            .is_some_and(|t| t.items.is_empty() && !t.truncated_reset);
                        // Apply prefetched delta on the exact frame reconnect
                        // finishes (also clears `syncing_chat` and opens the
                        // streaming watch channel).
                        self.apply_live_refresh(prefetched);
                        if self.agent_panel_active() {
                            self.start_live_poll(&agent.id);
                        }
                        // If the known file had no new lines even though
                        // terminal activity moved forward, quietly check once
                        // for a `/new` transcript file switch in background.
                        if empty_tail {
                            let prev_seen = self
                                .transcript_activity_seen
                                .borrow()
                                .get(&agent.id)
                                .copied()
                                .unwrap_or(0);
                            if agent.last_activity_ms > prev_seen {
                                self.refresh_live_agent(&agent.id, false);
                            }
                        }
                    } else {
                        // Let `refresh_live_agent` take the `yard-agent` lock
                        // first without competing with `transcript_watch`
                        // capability probing; `apply_live_refresh` opens the
                        // watch stream immediately once the first tail lands.
                        self.refresh_live_agent(&agent.id, false);
                        if self.agent_panel_active() {
                            self.start_live_poll(&agent.id);
                        }
                    }
                }
                if announce {
                    if let Some(err) = sync_error {
                        self.show_toast(format!(
                            "已连接 {machine_name}，但同步会话失败：{err}"
                        ));
                    } else {
                        self.show_toast(format!(
                            "已连接 {machine_name} · {count} 个会话 · {latency_ms}ms"
                        ));
                    }
                }
            }
            ConnectResult::TofuMismatch { expected, actual } => {
                self.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_id {
                            m.connecting = false;
                            m.online = false;
                            m.latency_ms = None;
                            m.active_agents = 0;
                            m.last_error = Some("主机指纹已变更，连接被拒绝".to_owned());
                            m.tofu_mismatch = Some((expected.clone(), actual.clone()));
                        }
                    }
                });
                self.auto_paused.borrow_mut().insert(host_id.to_owned());
                self.note_host_offline(host_id);
                self.retry_at.borrow_mut().remove(host_id);
                if self.panel_mode.get_untracked() == PanelMode::Terminal
                    && self.terminal_host_active(host_id)
                {
                    self.terminal_status.set(TerminalStatus::Lost);
                }
                self.mark_host_sessions_stale(host_id, true);
                self.mark_cache_dirty();
                if announce {
                    self.show_toast(format!(
                        "主机指纹已变更，请在主机卡片上重置指纹（{expected} → {actual}）"
                    ));
                }
            }
            ConnectResult::Failed(err) => {
                self.note_host_offline(host_id);
                self.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_id {
                            m.connecting = false;
                            m.online = false;
                            m.latency_ms = None;
                            m.active_agents = 0;
                            m.tofu_mismatch = None;
                            m.last_error = Some(err.clone());
                        }
                    }
                });
                self.mark_host_sessions_stale(host_id, true);
                if is_permanent_connect_error(&err) {
                    self.auto_paused.borrow_mut().insert(host_id.to_owned());
                    self.retry_at.borrow_mut().remove(host_id);
                    if self.panel_mode.get_untracked() == PanelMode::Terminal
                        && self.terminal_host_active(host_id)
                    {
                        self.terminal_status.set(TerminalStatus::Lost);
                    }
                } else {
                    self.schedule_reconnect(host_id);
                }
                self.mark_cache_dirty();
                if announce {
                    self.show_toast(format!("连接 {machine_name} 失败：{err}"));
                }
            }
        }
    }

    /// Optional tool-version probe, delayed slightly after reconnection so it
    /// never contends with the active session's first-frame transcript/terminal
    /// sync on a freshly established SSH link.
    fn start_host_tool_probe(&self, host_id: &str, epoch: u64) {
        if !self.core_status.core_available {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let apply = move |st: &AppState, result: Result<yard_mobile_core::RemoteToolProbe, String>| {
            if !st.epoch_is_current(&host_apply, epoch) {
                return;
            }
            match result {
                Ok(probe) => {
                    let hc_version = clean_tool_version(probe.hc.version.as_deref(), &["hc "]);
                    let agent_version = clean_tool_version(
                        probe.yard_agent.version.as_deref(),
                        &["yard-agent ", "yard_agent "],
                    );
                    let mut agent_version_changed = false;
                    st.machines.update(|list| {
                        for m in list.iter_mut() {
                            if m.id == host_apply {
                                if !hc_version.is_empty() {
                                    m.hc_version = hc_version.clone();
                                }
                                if !agent_version.is_empty() {
                                    if m.agent_version != agent_version {
                                        agent_version_changed = true;
                                    }
                                    m.agent_version = agent_version.clone();
                                }
                            }
                        }
                    });
                    if agent_version_changed {
                        st.transcript_watch_supported
                            .borrow_mut()
                            .remove(&host_apply);
                    }
                    if let Some(core) = core_io::core()
                        && let Some(mut stored) = core.hosts().get(&host_apply)
                    {
                        if !hc_version.is_empty() {
                            stored.hc_version = hc_version;
                        }
                        if !agent_version.is_empty() {
                            stored.agent_version = agent_version;
                        }
                        let _ = core.hosts().update(stored);
                    }
                    st.mark_cache_dirty();
                }
                Err(err) => {
                    if is_ssh_transport_lost_error(&err) {
                        st.handle_host_transport_loss(&host_apply, &err, false);
                    }
                }
            }
        };
        if !self.runtime_available {
            let result = core.probe_host(Some(&host_work));
            apply(self, result);
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(1500)).await;
            if !st.epoch_is_current(&host_work, epoch)
                || st.app_lifecycle.get() != Lifecycle::Active
            {
                return;
            }
            let host_probe = host_work.clone();
            if let Ok(result) = blocking(move || core.probe_host(Some(&host_probe))).await {
                apply(&st, result);
            }
        });
    }

    pub(super) fn apply_host_probe_ok(&self, host_id: &str, epoch: u64) {
        if !self.epoch_is_current(host_id, epoch) {
            return;
        }
        if !self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host_id)
        {
            return;
        }
        self.note_host_online(host_id);
        self.clear_host_watch_retry(host_id);
        self.sync_host_sessions_impl(host_id, false);
        self.start_event_stream(host_id, epoch);
        self.reset_terminal_failure();
        if self.panel_mode.get_untracked() == PanelMode::Terminal
            && self.terminal_surface_active()
            && self.terminal_host_active(host_id)
        {
            self.request_terminal_sync();
        }
        if let Some(agent) = self.active_agent.get_untracked()
            && agent.machine_id.as_deref() == Some(host_id)
        {
            if self.agent_panel_active() && agent.is_live {
                self.mark_chat_syncing(&agent.id);
                self.start_live_poll(&agent.id);
            }
            self.refresh_live_agent(&agent.id, false);
        }
    }

    /// Probe an already-online host after foreground/network changes. A
    /// timeout or channel-level error rebuilds the hc channel and retries;
    /// only a dead SSH transport (verified by an SSH keepalive ping) marks the
    /// whole host offline.
    fn start_revalidate_probe(&self, host_id: &str, epoch: u64, attempt: u32) {
        if !self.core_status.core_available {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        if !self.liveness_inflight.borrow_mut().insert(host_id.to_owned()) {
            return;
        }
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let host_cleanup = host_id.to_owned();
        let core_work = Arc::clone(&core);
        let work = move || -> Result<(), (HostFailureKind, String)> {
            match core_work.hc_call(
                Some(&host_work),
                "server.status",
                serde_json::json!({}),
                Some(Duration::from_secs(4)),
            ) {
                Ok(_) => Ok(()),
                Err(err) => {
                    let kind = classify_host_failure(&core_work, &host_work, &err);
                    Err((kind, err))
                }
            }
        };
        self.run_background_guarded(
            work,
            move |st| {
                st.liveness_inflight.borrow_mut().remove(&host_cleanup);
            },
            move |st, result| {
                st.liveness_inflight.borrow_mut().remove(&host_apply);
                if !st.epoch_is_current(&host_apply, epoch) {
                    return;
                }
                if !st
                    .machines
                    .get_untracked()
                    .iter()
                    .any(|m| m.id == host_apply)
                {
                    return;
                }
                match result {
                    Ok(()) => st.apply_host_probe_ok(&host_apply, epoch),
                    Err((HostFailureKind::Transport, err)) => {
                        st.handle_host_transport_loss(&host_apply, &err, false);
                    }
                    Err((HostFailureKind::Channel, err)) => {
                        // Rebuild the hc channel once per probe cycle, not on
                        // every retry (resetting it tears down healthy event
                        // and terminal streams sharing the connection).
                        if attempt == 0 && let Some(core) = core_io::core() {
                            core.reset_hc_client(&host_apply);
                        }
                        if attempt < REVALIDATE_RETRY_LIMIT {
                            let delay =
                                backoff_delay_jittered(attempt, host_seed(&host_apply));
                            let next_attempt = attempt + 1;
                            let retry_st = st.clone();
                            let retry_host = host_apply.clone();
                            if st.runtime_available {
                                st.spawn_app(async move {
                                    timer(delay).await;
                                    if retry_st.epoch_is_current(&retry_host, epoch)
                                        && retry_st.network_online.get()
                                        && retry_st.app_lifecycle.get() == Lifecycle::Active
                                    {
                                        retry_st.start_revalidate_probe(
                                            &retry_host,
                                            epoch,
                                            next_attempt,
                                        );
                                    }
                                });
                            } else {
                                st.start_revalidate_probe(&host_apply, epoch, next_attempt);
                            }
                        } else {
                            // Stop the unbounded probe loop. If SSH itself is
                            // alive, resume chat/terminal recovery instead of
                            // leaving live_poll/watch blocked forever.
                            let ssh_alive = core_io::core().is_some_and(|core| {
                                core.ping_host_transport(&host_apply, Duration::from_secs(3))
                                    .is_ok()
                            });
                            if ssh_alive {
                                st.apply_host_probe_ok(&host_apply, epoch);
                            } else {
                                st.handle_host_transport_loss(&host_apply, &err, false);
                            }
                        }
                    }
                }
            },
        );
    }

    /// Start a background liveness check plus environment refresh for all
    /// hosts after the app returns to foreground or the network path changes.
    pub(super) fn revalidate_after_resume(&self) {
        if !self.core_status.core_available || core_io::core().is_none() {
            return;
        }
        let now = Instant::now();
        let machines = self.machines.get_untracked();
        for machine in machines {
            if !machine.saved || self.auto_paused.borrow().contains(&machine.id) {
                continue;
            }
            if !self.network_online.get() {
                continue;
            }
            if machine.online && !machine.connecting {
                let host_id = machine.id.clone();
                let epoch = self.host_epoch(&host_id);
                self.start_revalidate_probe(&host_id, epoch, 0);
            } else if !machine.online && !machine.connecting {
                self.retry_at.borrow_mut().remove(&machine.id);
                if self.network_online.get() {
                    self.connect_and_sync_host_inner(&machine.id, false);
                }
            }
        }
        // Re-arm delayed starts whose timers may have fired while suspended.
        self.retry_at.borrow_mut().retain(|_, due| *due > now);
    }

    pub(super) fn apply_live_refresh(&self, result: LiveRefreshResult) {
        if !self.epoch_is_current(&result.host_id, result.host_epoch) {
            return;
        }
        let Some(meta) = self.agents.with_untracked(|list| {
            list.iter()
                .find(|a| a.id == result.agent_id)
                .map(AgentSession::runtime_clone)
        }) else {
            return;
        };
        if !meta.is_live || !meta.cache_hydrated {
            return;
        }
        let incoming_path = result
            .transcript_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty());
        let transcript_conflict = incoming_path.is_some_and(|path| {
            self.agents.with_untracked(|list| {
                list.iter().any(|other| {
                    other.id != result.agent_id
                        && other.is_live
                        && other.machine_id.as_deref() == Some(result.host_id.as_str())
                        && other.transcript_path.as_deref().map(str::trim) == Some(path)
                })
            })
        });
        // Only clone the full session (chat/terminal history) when this
        // refresh can actually mutate transcript content or terminal lines.
        // Idle polls with empty tails stay metadata-only.
        let full_clone_needed = transcript_conflict
            || incoming_path.is_some_and(|path| meta.transcript_path.as_deref() != Some(path))
            || result
                .tail
                .as_ref()
                .is_some_and(|tail| !tail.items.is_empty() || tail.truncated_reset)
            || result.terminal_text.is_some()
            || result.terminal_err.is_some();
        let preserve_content = !full_clone_needed;
        let mut agent = if full_clone_needed {
            self.agents
                .with_untracked(|list| list.iter().find(|a| a.id == result.agent_id).cloned())
                .unwrap_or(meta)
        } else {
            meta
        };
        let host_id = result.host_id.clone();
        let mut changed = false;
        let mut chat_changed = false;
        let mut terminal_changed = false;
        let mut transport_error: Option<String> = None;
        let old_transcript_path = agent.transcript_path.clone();
        let old_transcript_cursor = agent.transcript_cursor.clone();
        let old_transcript_status = agent.transcript_status.clone();
        let old_transcript_checked = agent.transcript_checked;
        let old_transcript_started_ms = agent.transcript_started_ms;
        let old_context_usage = agent.context_usage.clone();
        let mut transcript_binding_changed = false;

        if transcript_conflict {
            // Another live session already owns this transcript. Never share
            // one conversation across two sessions: drop the duplicate binding
            // and let matching retry with the claimed path excluded.
            if agent.transcript_path.is_some() {
                agent.transcript_path = None;
                changed = true;
                transcript_binding_changed = true;
            }
            if agent.transcript_cursor.is_some() {
                agent.transcript_cursor = None;
                changed = true;
            }
            if agent.transcript_started_ms.is_some() {
                agent.transcript_started_ms = None;
                changed = true;
            }
            if agent.context_usage.is_some() {
                agent.context_usage = None;
                changed = true;
            }
            let before = agent.chat.len();
            agent.chat.retain(|item| {
                let id = item.id();
                id.starts_with("u-") || id.starts_with("err-")
            });
            if agent.chat.len() != before {
                chat_changed = true;
                changed = true;
            }
            if agent.transcript_status != TranscriptStatus::Waiting {
                agent.transcript_status = TranscriptStatus::Waiting;
                changed = true;
            }
            if !agent.transcript_checked {
                agent.transcript_checked = true;
                changed = true;
            }
        } else if let Some(path) = &result.transcript_path {
            let path_changed = agent.transcript_path.as_deref() != Some(path.as_str());
            if path_changed {
                let before = agent.chat.len();
                agent.chat.retain(|item| {
                    let id = item.id();
                    id.starts_with("u-") || id.starts_with("err-")
                });
                if agent.chat.len() != before {
                    chat_changed = true;
                }
                agent.transcript_cursor = None;
                agent.context_usage = None;
                agent.transcript_path = Some(path.clone());
                agent.transcript_started_ms = result.transcript_started_ms;
                agent.cache_hydrated = true;
                changed = true;
                transcript_binding_changed = true;
            } else if result.transcript_started_ms.is_some()
                && agent.transcript_started_ms != result.transcript_started_ms
            {
                agent.transcript_started_ms = result.transcript_started_ms;
                changed = true;
            }
            if !agent.transcript_checked {
                agent.transcript_checked = true;
                changed = true;
            }
            if agent.transcript_status != TranscriptStatus::Found {
                agent.transcript_status = TranscriptStatus::Found;
                changed = true;
            }
            if let Some(tail) = &result.tail {
                let accepted = cursor_accepts(
                    agent.transcript_cursor.as_ref(),
                    &tail.cursor,
                    tail.truncated_reset,
                );
                if accepted {
                    let converted: Vec<ChatItem> = core_io::convert_transcript_items(&tail.items);
                    let (chat_diff, chat_mutated) =
                        merge_transcript_items(&mut agent.chat, converted, tail.truncated_reset);
                    changed |= chat_diff;
                    chat_changed |= chat_mutated;
                    if tail.truncated_reset {
                        agent.cache_hydrated = true;
                    }
                    if trim_live_chat(&mut agent.chat) {
                        changed = true;
                        chat_changed = true;
                    }
                    if agent.transcript_cursor.as_ref() != Some(&tail.cursor) {
                        agent.transcript_cursor = Some(tail.cursor.clone());
                        changed = true;
                    }
                    if tail.truncated_reset
                        && tail.context_usage.is_none()
                        && agent.context_usage.is_some()
                    {
                        agent.context_usage = None;
                        changed = true;
                    } else if let Some(usage) = &tail.context_usage
                        && agent.context_usage.as_ref() != Some(usage)
                        && usage_not_older(agent.context_usage.as_ref(), usage)
                    {
                        agent.context_usage = Some(usage.clone());
                        changed = true;
                    }
                }
            }
        }

        if !transcript_conflict && result.tail.is_some() {
            self.reset_transcript_read_failures(&result.agent_id);
            self.live_match_attempts.borrow_mut().remove(&result.agent_id);
        }
        if !transcript_conflict && let Some(failure) = &result.transcript_failure {
            let watch_active = self.transcript_watch_handle.borrow().is_some()
                && self.active_agent_id.get_untracked() == result.agent_id;
            let mut next_status: Option<TranscriptStatus> = None;
            match failure {
                TranscriptFailure::Transport(err) => {
                    if is_ssh_transport_lost_error(err) {
                        transport_error = Some(err.clone());
                        next_status = Some(TranscriptStatus::TransportLost(err.clone()));
                    } else {
                        // A dead hc/yard-agent channel on a live SSH session is
                        // rebuilt on the next poll; keep the last good
                        // transcript and clear any stale read-error strip.
                        if agent.transcript_path.is_some()
                            && matches!(
                                agent.transcript_status,
                                TranscriptStatus::ReadFailed(_)
                                    | TranscriptStatus::Unavailable(_)
                            )
                        {
                            agent.transcript_status = TranscriptStatus::Found;
                            changed = true;
                        }
                        self.reset_transcript_read_failures(&result.agent_id);
                    }
                    // Keep the previously matched path/cursor/usage/chat.
                }
                TranscriptFailure::Unavailable(err) => {
                    if !(watch_active && agent.transcript_path.is_some()) {
                        next_status = Some(TranscriptStatus::Unavailable(err.clone()));
                    }
                }
                TranscriptFailure::NoMatch => {
                    self.reset_transcript_read_failures(&result.agent_id);
                    next_status = Some(TranscriptStatus::Waiting);
                }
                TranscriptFailure::ReadFailed(err) => {
                    let stale_path = is_stale_transcript_error(err);
                    if stale_path && agent.transcript_path.is_some() {
                        // Drop the dead binding so the next poll re-matches a
                        // fresh transcript instead of repeating the same error.
                        agent.transcript_path = None;
                        agent.transcript_cursor = None;
                        agent.transcript_started_ms = None;
                        changed = true;
                        transcript_binding_changed = true;
                        self.reset_transcript_read_failures(&result.agent_id);
                        next_status = Some(TranscriptStatus::Waiting);
                    } else if watch_active && agent.transcript_path.is_some() {
                        // The streaming watch channel is healthy; a polling
                        // RPC hiccup must not flash an error over live chat.
                    } else {
                        let failures = self.bump_transcript_read_failures(&result.agent_id);
                        let keep_last_good = failures <= 2
                            && (agent.transcript_path.is_some()
                                || agent.transcript_status == TranscriptStatus::Found);
                        if !keep_last_good {
                            next_status = Some(TranscriptStatus::ReadFailed(err.clone()));
                        }
                    }
                }
            }
            if let Some(next_status) = next_status
                && agent.transcript_status != next_status
            {
                agent.transcript_status = next_status;
                changed = true;
            }
            if !agent.transcript_checked {
                agent.transcript_checked = true;
                changed = true;
            }
            // Transport/read failures deliberately keep the previously matched
            // transcript path, cursor, context usage and chat history intact.
        }

        if let Some(text) = &result.terminal_text {
            let lines = core_io::terminal_lines_from_text(text);
            if !lines.is_empty() && agent.terminal != lines {
                agent.terminal = lines;
                changed = true;
                terminal_changed = true;
            }
        } else if let Some(err) = &result.terminal_err {
            if is_connection_lost_error(err) {
                if is_ssh_transport_lost_error(err) && transport_error.is_none() {
                    transport_error = Some(err.clone());
                }
            } else {
                let only_placeholder = agent.terminal.len() == 1
                    && agent.terminal[0].text.starts_with("已连接远端终端 ");
                if only_placeholder {
                    let next = vec![TermLine {
                        text: format!("读取远端终端失败：{err}"),
                        tone: TermTone::Red,
                    }];
                    if agent.terminal != next {
                        agent.terminal = next;
                        changed = true;
                        terminal_changed = true;
                    }
                }
            }
        }

        // Skip the signal update entirely when nothing changed: polling the
        // same snapshot must not rebuild the whole AgentPanel/chat every tick.
        if changed {
            if chat_changed
                && self.runtime_available
                && motion_enabled(self.motion_mode.get_untracked())
            {
                let mode = self.motion_mode.get_untracked();
                animate_layout(LayoutAnimation {
                    create: None,
                    update: Some(LayoutTransition::spring(spring_for(mode, "gentle"))),
                    delete: None,
                });
            }
            let metadata_changed = agent.transcript_path != old_transcript_path
                || agent.transcript_cursor != old_transcript_cursor
                || agent.transcript_started_ms != old_transcript_started_ms
                || agent.transcript_status != old_transcript_status
                || agent.transcript_checked != old_transcript_checked
                || agent.context_usage != old_context_usage;
            let id = agent.id.clone();
            let id_for_update = id.clone();
            debug_assert!(
                !preserve_content || (!chat_changed && !terminal_changed),
                "metadata-only refresh must not mutate chat/terminal"
            );
            self.agents.update(|list| {
                if let Some(slot) = list.iter_mut().find(|a| a.id == id_for_update) {
                    if preserve_content {
                        let chat = std::mem::take(&mut slot.chat);
                        let terminal = std::mem::take(&mut slot.terminal);
                        *slot = agent;
                        slot.chat = chat;
                        slot.terminal = terminal;
                    } else {
                        *slot = agent;
                    }
                }
            });
            if metadata_changed {
                self.mark_cache_dirty();
            }
            if chat_changed || terminal_changed {
                self.mark_session_dirty(&id);
            }
        }
        self.clear_chat_syncing(&result.agent_id);
        if self.active_agent_id.get_untracked() == result.agent_id {
            self.resolve_context_window_for_agent(&result.agent_id);
        }
        if transcript_binding_changed
            && self.agent_panel_active()
            && self.active_agent_id.get_untracked() == result.agent_id
        {
            self.stop_transcript_watch();
        }
        if transport_error.is_none()
            && self.app_lifecycle.get() == Lifecycle::Active
            && self.network_online.get()
            && self.agent_panel_active()
            && self.active_agent_id.get_untracked() == result.agent_id
            && self.transcript_watch_handle.borrow().is_none()
        {
            self.start_transcript_watch(&result.agent_id);
        }
        if let Some(err) = transport_error {
            self.handle_host_transport_loss(&host_id, &err, false);
        }
    }

    /// Background refresh for one live session: transcript tail (or match on
    /// first open) with `terminal.read` fallback.
    pub fn refresh_live_agent(&self, agent_id: &str, allow_match: bool) {
        let Some(agent) = self
            .agents
            .with_untracked(|list| {
                list.iter()
                    .find(|a| a.id == agent_id)
                    .map(AgentSession::runtime_clone)
            })
        else {
            return;
        };
        let Some((host_id, _address)) = live_target(&agent) else {
            return;
        };
        // Wait for the cached chat/terminal blob to hydrate before tailing
        // with the index cursor; a pre-hydration delta can advance the cursor
        // past history that hydration is about to discard/reload.
        if !agent.cache_hydrated {
            return;
        }
        // While a host is offline/connecting the session is shown from cache
        // (read-only); don't hammer a dead connection until the supervisor
        // restores it.
        let host_online = self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host_id && m.online && !m.connecting);
        if !host_online || !self.core_status.core_available {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        let host_epoch = self.host_epoch(&host_id);
        let inflight_token = {
            let mut inflight = self.live_inflight.borrow_mut();
            if inflight
                .get(agent_id)
                .is_some_and(|(existing_epoch, _)| *existing_epoch == host_epoch)
            {
                return;
            }
            let token = self.live_inflight_seq.get().wrapping_add(1);
            self.live_inflight_seq.set(token);
            inflight.insert(agent_id.to_owned(), (host_epoch, token));
            token
        };
        // A new agent session may not have written its `.jsonl` file when the
        // first match runs. Retry matching with exponential backoff so a
        // shell/session without a transcript never scans remote dirs hot.
        let mut allow_match = allow_match;
        let mut recheck_match_if_empty = false;
        if allow_match {
            self.live_match_attempts.borrow_mut().remove(agent_id);
        }
        // When a terminal reports fresh activity (turn/status/activity_ms) on
        // a known transcript path, stay tail-first for single-RTT updates and
        // only fall back to remote directory matching if the tail comes back
        // empty (e.g. after `/new` switched files).
        if agent.last_activity_ms > 0 {
            let mut seen = self.transcript_activity_seen.borrow_mut();
            let previous = seen.get(agent_id).copied().unwrap_or(0);
            if agent.last_activity_ms > previous {
                seen.insert(agent_id.to_owned(), agent.last_activity_ms);
                if agent.transcript_path.is_some() {
                    recheck_match_if_empty = true;
                } else {
                    allow_match = true;
                }
            }
        }
        if !allow_match && agent.transcript_path.is_none() && agent.transcript_checked {
            let now = Instant::now();
            let attempt = self
                .live_match_attempts
                .borrow()
                .get(agent_id)
                .copied()
                .unwrap_or(0);
            let delay_secs = (4u64 << attempt.min(4)).min(60);
            let mut retries = self.live_match_retry.borrow_mut();
            let due = retries
                .get(agent_id)
                .is_none_or(|last| now.duration_since(*last) >= Duration::from_secs(delay_secs));
            if due {
                retries.insert(agent_id.to_owned(), now);
                self.live_match_attempts
                    .borrow_mut()
                    .insert(agent_id.to_owned(), attempt.saturating_add(1));
                allow_match = true;
            }
        }
        let claimed_paths: HashSet<String> = self.agents.with_untracked(|list| {
            list.iter()
                .filter(|other| {
                    other.id != agent_id
                        && other.is_live
                        && other.machine_id.as_deref() == agent.machine_id.as_deref()
                })
                .filter_map(|other| {
                    other
                        .transcript_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|path| !path.is_empty())
                        .map(str::to_owned)
                })
                .collect()
        });
        let request = LiveRefreshRequest {
            agent_id: agent_id.to_owned(),
            host_id,
            host_epoch,
            cwd: agent.cwd.clone(),
            app_hint: agent.app_hint.clone(),
            pid_hint: agent.pid_hint,
            start_ts_ms: (agent.created_at_ms > 0).then_some(agent.created_at_ms),
            activity_ts_ms: (agent.last_activity_ms > 0).then_some(agent.last_activity_ms),
            transcript_path: agent.transcript_path.clone(),
            transcript_cursor: agent.transcript_cursor.clone(),
            transcript_started_ms: agent.transcript_started_ms,
            claimed_paths,
            allow_match,
            recheck_match_if_empty,
        };
        let apply_id = agent_id.to_owned();
        if !self.runtime_available {
            let result = live_refresh_worker(core, request);
            {
                let mut inflight = self.live_inflight.borrow_mut();
                if inflight.get(&apply_id) == Some(&(host_epoch, inflight_token)) {
                    inflight.remove(&apply_id);
                }
            }
            self.apply_live_refresh(result);
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            let result = blocking(move || live_refresh_worker(core, request)).await;
            {
                let mut inflight = st.live_inflight.borrow_mut();
                if inflight.get(&apply_id) == Some(&(host_epoch, inflight_token)) {
                    inflight.remove(&apply_id);
                }
            }
            match result {
                Ok(result) => st.apply_live_refresh(result),
                Err(err) => {
                    st.clear_chat_syncing(&apply_id);
                    st.show_toast(format!("刷新远端会话异常：{err}"));
                }
            }
        });
    }

    fn reset_transcript_read_failures(&self, agent_id: &str) {
        self.transcript_read_failures
            .borrow_mut()
            .remove(agent_id);
    }

    pub(super) fn bump_transcript_read_failures(&self, agent_id: &str) -> u32 {
        let mut map = self.transcript_read_failures.borrow_mut();
        let count = map.entry(agent_id.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
        *count
    }

    /// Whether another live session on the same host already owns `path`.
    pub(super) fn transcript_path_claimed_by_other(&self, agent_id: &str, host_id: &str, path: &str) -> bool {
        let path = path.trim();
        self.agents.with_untracked(|list| {
            list.iter().any(|other| {
                other.id != agent_id
                    && other.is_live
                    && other.machine_id.as_deref() == Some(host_id)
                    && other.transcript_path.as_deref().map(str::trim) == Some(path)
            })
        })
    }

    /// Stop the active transcript watch stream (if any).
    pub(super) fn stop_transcript_watch(&self) {
        self.transcript_watch_gen
            .set(self.transcript_watch_gen.get().wrapping_add(1));
        *self.transcript_watch_opening.borrow_mut() = None;
        if let Some(watch) = self.transcript_watch_handle.borrow_mut().take() {
            watch.close();
        }
    }

    /// After a live-session merge, make sure the active session's terminal
    /// binding still exists; a vanished session must not stay stuck in
    /// `Reconnecting` with a dead terminal attachment.
    fn reconcile_active_terminal_after_merge(&self) {
        let active_id = self.active_agent_id.get_untracked();
        if active_id.is_empty() {
            return;
        }
        let target = self.agents.with_untracked(|list| {
            list.iter()
                .find(|agent| agent.id == active_id && agent.is_live)
                .and_then(live_target)
        });
        match target {
            None => {
                if self.terminal_session.borrow().is_some()
                    || self.terminal_target.borrow().is_some()
                {
                    self.suspend_terminal_for_reconnect();
                    self.terminal_status.set(TerminalStatus::Idle);
                }
                self.stop_transcript_watch();
            }
            Some((host, address)) => {
                let current = self.terminal_target.borrow().clone();
                if let Some((cur_host, cur_addr)) = current
                    && (cur_host != host || cur_addr != address)
                {
                    self.close_terminal_session();
                    if self.panel_mode.get_untracked() == PanelMode::Terminal {
                        self.request_terminal_sync();
                    }
                }
            }
        }
    }

    fn clear_host_watch_retry(&self, host_id: &str) {
        let prefix = format!("live:{host_id}:");
        self.transcript_watch_retry_at
            .borrow_mut()
            .retain(|id, _| !id.starts_with(&prefix));
    }

    /// Open a streaming `yard-agent --watch` channel for the active session.
    /// Falls back silently to polling when the remote agent does not support
    /// `transcript_watch`.
    pub(super) fn start_transcript_watch(&self, agent_id: &str) {
        if self.transcript_watch_handle.borrow().is_some() {
            return;
        }
        if self.transcript_watch_opening.borrow().is_some() {
            return;
        }
        if self
            .transcript_watch_retry_at
            .borrow()
            .get(agent_id)
            .is_some_and(|at| Instant::now() < *at)
        {
            return;
        }
        let Some((agent, has_chat)) = self.agents.with_untracked(|list| {
            list.iter()
                .find(|a| a.id == agent_id)
                .map(|a| (a.runtime_clone(), !a.chat.is_empty()))
        }) else {
            return;
        };
        if !agent.is_live || agent.stale || !agent.cache_hydrated {
            return;
        }
        let Some(path) = agent
            .transcript_path
            .clone()
            .filter(|p| !p.trim().is_empty())
        else {
            return;
        };
        let Some(host_id) = agent.machine_id.clone() else {
            return;
        };
        if self.transcript_path_claimed_by_other(agent_id, &host_id, &path) {
            return;
        }
        if !self.host_is_online(&host_id) {
            return;
        }
        let cached_supported = self
            .transcript_watch_supported
            .borrow()
            .get(&host_id)
            .copied();
        if cached_supported == Some(false) {
            return;
        }
        if !self.runtime_available {
            return;
        }
        let generation = self.transcript_watch_gen.get().wrapping_add(1);
        self.transcript_watch_gen.set(generation);
        *self.transcript_watch_opening.borrow_mut() = Some(generation);
        let st = self.clone();
        let id = agent_id.to_owned();
        let host = host_id.clone();
        // Always pass the stored cursor whenever chat already has items:
        // forcing `cursor = None` on a `<= 2MB` file replays from byte 0 with
        // `truncated_reset = false`, scrambling history order and dropping
        // items during `trim_live_chat`. Only omit the cursor when chat is
        // genuinely empty.
        let cursor = if has_chat || !agent.cache_hydrated {
            agent.transcript_cursor.clone()
        } else {
            None
        };
        self.spawn_app(async move {
            let host_work = host.clone();
            let opened = blocking(move || -> Result<Option<std::sync::Arc<MobileTranscriptWatch>>, String> {
                let Some(core) = core_io::core() else {
                    return Ok(None);
                };
                if cached_supported != Some(true) {
                    match core.transcript_watch_capability(Some(&host_work)) {
                        Ok(true) => {}
                        Ok(false) => return Ok(None),
                        Err(err) => return Err(err),
                    }
                }
                core.open_transcript_watch(Some(&host_work), &path, cursor.as_ref(), Some(200))
                    .map(Some)
            })
            .await;
            let watch = match opened {
                Ok(Ok(Some(watch))) => watch,
                Ok(Ok(None)) => {
                    {
                        let mut opening = st.transcript_watch_opening.borrow_mut();
                        if *opening == Some(generation) {
                            *opening = None;
                        }
                    }
                    if st.transcript_watch_gen.get() == generation {
                        st.transcript_watch_supported
                            .borrow_mut()
                            .insert(host, false);
                    }
                    return;
                }
                Ok(Err(_)) | Err(_) => {
                    {
                        let mut opening = st.transcript_watch_opening.borrow_mut();
                        if *opening == Some(generation) {
                            *opening = None;
                        }
                    }
                    if st.transcript_watch_gen.get() == generation {
                        st.transcript_watch_retry_at
                            .borrow_mut()
                            .insert(id, Instant::now() + Duration::from_secs(2));
                    }
                    return;
                }
            };
            {
                let mut opening = st.transcript_watch_opening.borrow_mut();
                if *opening == Some(generation) {
                    *opening = None;
                }
            }
            if st.transcript_watch_gen.get() != generation
                || st.app_lifecycle.get() != Lifecycle::Active
                || !st.network_online.get()
            {
                watch.close();
                return;
            }
            st.transcript_watch_supported
                .borrow_mut()
                .insert(host.clone(), true);
            st.transcript_watch_retry_at.borrow_mut().remove(&id);
            *st.transcript_watch_handle.borrow_mut() = Some(std::sync::Arc::clone(&watch));
            loop {
                // Block on the watch Condvar off the UI thread: 0 idle wakeups
                // per second (vs 33Hz polling) and <1ms latency on new deltas.
                let watch_wait = std::sync::Arc::clone(&watch);
                let Ok((events, closed)) =
                    blocking(move || watch_wait.wait_for_events(Duration::from_millis(500))).await
                else {
                    break;
                };
                if st.transcript_watch_gen.get() != generation {
                    break;
                }
                if st.app_lifecycle.get() != Lifecycle::Active
                    || !st.network_online.get()
                    || !st.agent_panel_active()
                    || st.active_agent_id.get_untracked() != id
                    || !st.host_is_online(&host)
                {
                    break;
                }
                if !events.is_empty() {
                    st.apply_transcript_watch_events(&id, events);
                    if st.transcript_watch_gen.get() != generation {
                        break;
                    }
                }
                if closed {
                    break;
                }
            }
            {
                let mut slot = st.transcript_watch_handle.borrow_mut();
                if slot
                    .as_ref()
                    .is_some_and(|current| std::sync::Arc::ptr_eq(current, &watch))
                {
                    *slot = None;
                }
            }
            watch.close();
            let still_ours = st.transcript_watch_gen.get() == generation;
            if still_ours {
                st.transcript_watch_retry_at
                    .borrow_mut()
                    .insert(id.clone(), Instant::now() + Duration::from_secs(2));
                let active = st.app_lifecycle.get() == Lifecycle::Active
                    && st.network_online.get()
                    && st.agent_panel_active()
                    && st.active_agent_id.get_untracked() == id
                    && st.host_is_online(&host);
                if active {
                    st.refresh_live_agent(&id, false);
                    st.start_live_poll(&id);
                }
            }
        });
    }

    pub(super) fn apply_transcript_watch_events(&self, agent_id: &str, events: Vec<TranscriptWatchEvent>) {
        let mut items: Vec<yard_core::ChatItem> = Vec::new();
        let mut reset = false;
        let mut has_delta = false;
        let mut cursor: Option<TranscriptCursor> = None;
        let mut context_usage: Option<yard_core::ContextUsage> = None;
        let mut has_context = false;
        let mut fatal_or_stale_error: Option<String> = None;
        for event in events {
            match event {
                TranscriptWatchEvent::Delta(tail) => {
                    has_delta = true;
                    if tail.truncated_reset {
                        reset = true;
                        items.clear();
                        context_usage = None;
                        has_context = false;
                    }
                    items.extend(tail.items);
                    cursor = Some(tail.cursor);
                    if let Some(usage) = tail.context_usage {
                        context_usage = Some(usage);
                        has_context = true;
                    }
                }
                TranscriptWatchEvent::Error { message, fatal } => {
                    if fatal || is_stale_transcript_error(&message) {
                        fatal_or_stale_error = Some(message);
                    }
                }
                TranscriptWatchEvent::Heartbeat { .. } => {}
            }
        }
        if let Some(err) = fatal_or_stale_error {
            let stale_path = is_stale_transcript_error(&err);
            self.stop_transcript_watch();
            self.clear_chat_syncing(agent_id);
            if stale_path {
                self.agents.update(|list| {
                    for agent in list.iter_mut() {
                        if agent.id == agent_id {
                            agent.transcript_path = None;
                            agent.transcript_cursor = None;
                            agent.transcript_started_ms = None;
                            agent.transcript_status = TranscriptStatus::Waiting;
                        }
                    }
                });
                self.mark_cache_dirty();
            }
            self.refresh_live_agent(agent_id, true);
            return;
        }
        if has_delta {
            self.reset_transcript_read_failures(agent_id);
            self.clear_chat_syncing(agent_id);
        }
        if !has_delta {
            return;
        }
        let converted = core_io::convert_transcript_items_owned(items);
        let (should_update, structural_change) = self.agents.with_untracked(|list| {
            let Some(agent) = list.iter().find(|a| a.id == agent_id) else {
                return (false, false);
            };
            // Reject late deltas belonging to a different bound transcript path.
            if let Some(cur) = &cursor
                && let Some(bound) = agent.transcript_path.as_deref()
                && !cur.path.is_empty()
                && cur.path != bound
            {
                return (false, false);
            }
            let cursor_ok = cursor
                .as_ref()
                .is_none_or(|cur| cursor_accepts(agent.transcript_cursor.as_ref(), cur, reset));
            if !cursor_ok {
                return (false, false);
            }
            let structural = reset
                || converted.iter().any(|item| {
                    match agent.chat.iter().find(|e| e.id() == item.id()) {
                        None => true,
                        Some(existing) => {
                            !matches!(item, ChatItem::Assistant { .. }) && existing != item
                        }
                    }
                });
            (true, structural)
        });
        if !should_update {
            return;
        }
        if structural_change
            && self.runtime_available
            && motion_enabled(self.motion_mode.get_untracked())
        {
            let mode = self.motion_mode.get_untracked();
            animate_layout(LayoutAnimation {
                create: None,
                update: Some(LayoutTransition::spring(spring_for(mode, "gentle"))),
                delete: None,
            });
        }
        let mut changed = false;
        let mut chat_changed = false;
        let mut converted_opt = Some(converted);
        self.agents.update(|list| {
            for agent in list.iter_mut() {
                if agent.id != agent_id {
                    continue;
                }
                let batch = converted_opt.take().unwrap_or_default();
                let (c, cc) = merge_transcript_items(&mut agent.chat, batch, reset);
                changed |= c;
                chat_changed |= cc;
                if reset {
                    agent.cache_hydrated = true;
                }
                if trim_live_chat(&mut agent.chat) {
                    changed = true;
                    chat_changed = true;
                }
                if let Some(cursor) = &cursor
                    && cursor_accepts(agent.transcript_cursor.as_ref(), cursor, reset)
                    && agent.transcript_cursor.as_ref() != Some(cursor)
                {
                    agent.transcript_cursor = Some(cursor.clone());
                    changed = true;
                }
                if has_context
                    && let Some(usage) = &context_usage
                    && agent.context_usage.as_ref() != Some(usage)
                    && usage_not_older(agent.context_usage.as_ref(), usage)
                {
                    agent.context_usage = Some(usage.clone());
                    changed = true;
                } else if reset && !has_context && agent.context_usage.is_some() {
                    agent.context_usage = None;
                    changed = true;
                }
                if agent.transcript_status != TranscriptStatus::Found {
                    agent.transcript_status = TranscriptStatus::Found;
                    changed = true;
                }
                agent.transcript_checked = true;
                if agent.stale {
                    agent.stale = false;
                    changed = true;
                }
                if chat_changed {
                    let now = now_epoch_ms();
                    agent.updated_at = "now".to_owned();
                    // Throttle activity timestamp bumps during fast streaming
                    // so every 35ms token chunk doesn't invalidate header/inbox
                    // memos at ~28Hz.
                    if now.saturating_sub(agent.last_activity_ms) >= 1_000 {
                        agent.last_activity_ms = now;
                    }
                }
            }
        });
        if changed {
            self.mark_cache_dirty();
        }
        if chat_changed {
            self.mark_session_dirty(agent_id);
        }
        if self.active_agent_id.get_untracked() == agent_id {
            self.resolve_context_window_for_agent(agent_id);
        }
    }

    pub(super) fn start_live_poll(&self, agent_id: &str) {
        let generation = self.live_poll_gen.get().wrapping_add(1);
        self.live_poll_gen.set(generation);
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        let id = agent_id.to_owned();
        self.spawn_app(async move {
            let mut last_watch_version: Option<u64> = None;
            loop {
                // When the streaming watch channel is active, polling is only
                // a slow safety reconciliation. The watch emits a heartbeat
                // every second; while its version keeps changing we skip the
                // RPC entirely so watch and poll never race on the same file.
                let watch = st.transcript_watch_handle.borrow().clone();
                let watch_active = watch.is_some();
                let (working, has_transcript) = st.agents.with_untracked(|list| {
                    list.iter()
                        .find(|a| a.id == id)
                        .map(|a| (a.status == AgentStatus::Working, a.transcript_path.is_some()))
                        .unwrap_or((false, false))
                });
                let delay_ms = if watch_active {
                    5000
                } else if st.panel_mode.get_untracked() == PanelMode::Chat {
                    // Poll fast only when there is a transcript to tail; a
                    // session waiting for its first match backs off instead
                    // of hammering remote RPCs every 250ms.
                    if working && has_transcript {
                        250
                    } else if working {
                        1200
                    } else {
                        1500
                    }
                } else {
                    1200
                };
                timer(Duration::from_millis(delay_ms)).await;
                if st.live_poll_gen.get() != generation {
                    break;
                }
                if st.app_lifecycle.get() == Lifecycle::Background || !st.network_online.get() {
                    break;
                }
                if !st.agent_panel_active() {
                    break;
                }
                if st.active_agent_id.get_untracked() != id {
                    break;
                }
                let still_live = st
                    .agents
                    .with_untracked(|list| list.iter().any(|a| a.id == id && a.is_live));
                if !still_live {
                    break;
                }
                if let Some(watch) = watch {
                    if !watch.is_closed() {
                        let version = watch.version();
                        if last_watch_version != Some(version) {
                            last_watch_version = Some(version);
                            continue;
                        }
                    }
                } else {
                    last_watch_version = None;
                }
                st.refresh_live_agent(&id, false);
            }
        });
    }

    pub(super) fn stop_live_poll(&self) {
        let generation = self.live_poll_gen.get().wrapping_add(1);
        self.live_poll_gen.set(generation);
    }


    fn start_event_stream(&self, host_id: &str, epoch: u64) {
        if !self.runtime_available || self.app_lifecycle.get() != Lifecycle::Active {
            return;
        }
        if !self.epoch_is_current(host_id, epoch) || !self.network_online.get() {
            return;
        }
        if self
            .event_retry_at
            .borrow()
            .get(host_id)
            .is_some_and(|at| Instant::now() < *at)
        {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        if let Some(session) = core.events_session(Some(host_id)) {
            if !session.is_closed() {
                return;
            }
            core.events_detach(Some(host_id));
        }
        if !self
            .events_attach_inflight
            .borrow_mut()
            .insert(host_id.to_owned())
        {
            return;
        }
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let st = self.clone();
        self.spawn_app(async move {
            let res = blocking(
                move || -> Result<Arc<MobileEventSession>, (HostFailureKind, String)> {
                    match core.events_attach(Some(&host_work)) {
                        Ok(session) => Ok(session),
                        Err(err) => {
                            let kind = classify_host_failure(&core, &host_work, &err);
                            Err((kind, err))
                        }
                    }
                },
            )
            .await;
            let res = match res {
                Ok(inner) => inner,
                Err(err) => Err((
                    HostFailureKind::Channel,
                    format!("事件流连接任务失败：{err}"),
                )),
            };
            st.events_attach_inflight
                .borrow_mut()
                .remove(&host_apply);
            if !st.epoch_is_current(&host_apply, epoch)
                || st.app_lifecycle.get() != Lifecycle::Active
            {
                if let Ok(session) = res {
                    session.detach();
                }
                return;
            }
            match res {
                Ok(session) => {
                    st.event_retry_at.borrow_mut().remove(&host_apply);
                    st.event_attach_attempts.borrow_mut().remove(&host_apply);
                    st.apply_event_session(&host_apply, &session);
                }
                Err((HostFailureKind::Transport, err)) => {
                    st.handle_host_transport_loss(&host_apply, &err, false);
                }
                Err((HostFailureKind::Channel, err)) => {
                    // The SSH session is alive; only the hc/event channel
                    // failed. Rebuild the hc channel and keep retrying with
                    // capped backoff instead of tearing down the whole host.
                    let attempt = {
                        let mut attempts = st.event_attach_attempts.borrow_mut();
                        let entry = attempts.entry(host_apply.clone()).or_insert(0);
                        let attempt = *entry;
                        *entry = entry.saturating_add(1);
                        attempt
                    };
                    if attempt >= 1 || is_connection_lost_error(&err) {
                        if let Some(core) = core_io::core() {
                            core.reset_hc_client(&host_apply);
                        }
                    }
                    let delay = backoff_delay_jittered(
                        attempt.min(SOFT_RETRY_ATTEMPT_CAP),
                        host_seed(&host_apply),
                    );
                    st.event_retry_at
                        .borrow_mut()
                        .insert(host_apply, Instant::now() + delay);
                }
            }
        });
    }

    fn apply_event_session(&self, host_id: &str, session: &MobileEventSession) {
        let version = session.version();
        if !self.epoch_is_current(host_id, self.host_epoch(host_id)) {
            return;
        }
        let machine_name = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id)
            .map(|m| m.name)
            .unwrap_or_else(|| host_id.to_owned());
        let terminals = session.live_terminals();
        let live_addresses: HashSet<String> = terminals
            .iter()
            .filter_map(|record| record["address"].as_str().map(str::to_owned))
            .collect();
        let list = serde_json::json!({ "terminals": terminals });
        let incoming = core_io::map_hc_terminal_list(host_id, &machine_name, &list);
        let count = incoming.len() as u32;
        let active_id = self.active_agent_id.get_untracked();
        let active_before = self.agents.with_untracked(|list| {
            list.iter()
                .find(|a| {
                    a.id == active_id && a.machine_id.as_deref() == Some(host_id)
                })
                .map(|a| (a.status, a.turn, a.last_activity_ms))
        });
        self.agents.update(|list| {
            let existing = std::mem::take(list);
            *list = core_io::merge_live_sessions(existing, host_id, &machine_name, incoming);
        });
        let active_changed = active_before.is_some_and(|(status, turn, activity)| {
            self.agents.with_untracked(|list| {
                list.iter()
                    .find(|a| {
                        a.id == active_id && a.machine_id.as_deref() == Some(host_id)
                    })
                    .is_some_and(|a| {
                        a.status != status
                            || a.turn != turn
                            || a.last_activity_ms != activity
                    })
            })
        });
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == host_id && !m.connecting {
                    m.online = true;
                    m.active_agents = count;
                    if m.last_error
                        .as_deref()
                        .is_some_and(|err| {
                            err.starts_with("连接已断开")
                                || err.starts_with("已连接但同步中断")
                                || err.starts_with("网络已切换")
                        })
                    {
                        m.last_error = None;
                    }
                    m.last_seen = "在线".to_owned();
                }
            }
        });
        self.mark_host_sessions_stale(host_id, false);
        self.note_host_online(host_id);
        self.event_loss_handled.borrow_mut().remove(host_id);
        self.event_retry_at.borrow_mut().remove(host_id);
        self.event_attach_attempts.borrow_mut().remove(host_id);
        self.last_sync
            .borrow_mut()
            .insert(host_id.to_owned(), Instant::now());
        self.event_versions
            .borrow_mut()
            .insert(host_id.to_owned(), version);
        self.dispatch_queued_prompts(host_id);
        self.mark_cache_dirty();
        // Desktop input/output changes the terminal's turn/status/activity;
        // when the streaming watch is already open and healthy on this session,
        // avoid hammering remote `transcript_match` + `transcript_tail` on
        // every activity tick (tail-first refresh only runs when no watch is
        // attached).
        let watch_healthy = self
            .transcript_watch_handle
            .borrow()
            .as_ref()
            .is_some_and(|w| !w.is_closed());
        if active_changed && self.agent_panel_active() && !watch_healthy {
            self.refresh_live_agent(&active_id, false);
        }
        if let Some((target_host, address)) = self.terminal_target.borrow().clone()
            && target_host == host_id
            && !live_addresses.contains(&address)
        {
            self.close_terminal_session();
            self.terminal_status
                .set(TerminalStatus::Ended("ended".to_owned()));
        }
        self.reconcile_shared_active();
    }

    fn poll_event_streams(&self) {
        if self.app_lifecycle.get() != Lifecycle::Active || !self.network_online.get() {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        let hosts: Vec<String> = self
            .machines
            .get_untracked()
            .into_iter()
            .filter(|m| {
                m.saved
                    && m.online
                    && !m.connecting
                    && !self.auto_paused.borrow().contains(&m.id)
            })
            .map(|m| m.id)
            .collect();
        for host in hosts {
            let Some(session) = core.events_session(Some(&host)) else {
                if !self.events_attach_inflight.borrow().contains(&host) {
                    let epoch = self.host_epoch(&host);
                    self.start_event_stream(&host, epoch);
                }
                continue;
            };
            match session.state() {
                EventStreamState::Open => {
                    let version = session.version();
                    let applied = self
                        .event_versions
                        .borrow()
                        .get(&host)
                        .copied()
                        .unwrap_or(0);
                    if version != applied {
                        self.apply_event_session(&host, &session);
                    }
                }
                EventStreamState::Detached => {
                    core.events_detach(Some(&host));
                    let epoch = self.host_epoch(&host);
                    self.start_event_stream(&host, epoch);
                }
                EventStreamState::Lost | EventStreamState::Closed { .. } => {
                    if self.events_attach_inflight.borrow().contains(&host) {
                        continue;
                    }
                    let epoch = self.host_epoch(&host);
                    if self.event_loss_handled.borrow().get(&host).copied() == Some(epoch) {
                        continue;
                    }
                    self.event_loss_handled
                        .borrow_mut()
                        .insert(host.clone(), epoch);
                    // Event stream loss is a channel-level failure: drop the
                    // closed stream and retry on the same SSH session first.
                    core.events_detach(Some(&host));
                    self.event_attach_attempts.borrow_mut().remove(&host);
                    let delay = backoff_delay_jittered(0, host_seed(&host));
                    self.event_retry_at
                        .borrow_mut()
                        .insert(host, Instant::now() + delay);
                }
            }
        }
    }

    pub fn start_event_poll(&self) {
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            loop {
                timer(Duration::from_millis(150)).await;
                if st.app_lifecycle.get() != Lifecycle::Active || !st.network_online.get() {
                    continue;
                }
                st.poll_event_streams();
            }
        });
    }

    /// Run once per app process: after the first frame, auto-connect all saved
    /// hosts and start the background session refresh loop. Guarded per
    /// AppState so a recreated view still starts its connection lifecycle.
    pub fn bootstrap_startup(&self) {
        if self.bootstrap_started.replace(true) {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(120)).await;
            st.auto_connect_saved_hosts();
            st.start_event_poll();
            st.start_live_session_sync();
            // Quiet background update check so Settings shows a subtle badge
            // when a new release is out (skipped versions and errors stay silent).
            if cfg!(target_os = "android") {
                timer(Duration::from_secs(4)).await;
                if st.app_lifecycle.get() == Lifecycle::Active {
                    st.check_for_update(true);
                }
            }
        });
    }

    /// Auto-connect every persisted host on startup so its live `herdr-core`
    /// sessions (including terminals opened from the desktop app) are restored
    /// without requiring a manual tap. Already-online or in-flight hosts are
    /// skipped, so this is safe to call repeatedly.
    pub fn auto_connect_saved_hosts(&self) {
        if !self.core_status.core_available || !self.network_online.get() {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        let hosts = core.hosts_list();
        if hosts.is_empty() {
            return;
        }
        let machines = self.machines.get_untracked();
        for cfg in hosts {
            let id = cfg.id.trim();
            if id.is_empty() {
                continue;
            }
            if machines
                .iter()
                .any(|m| m.id == id && (m.online || m.connecting))
            {
                continue;
            }
            if self.auto_paused.borrow().contains(id) {
                continue;
            }
            self.connect_and_sync_host_inner(id, false);
        }
    }

    /// One supervisor tick: reconnect offline hosts when their backoff is due
    /// and refresh online hosts' session lists on a cadence.
    fn supervisor_tick(&self) {
        if !self.network_online.get() || self.app_lifecycle.get() == Lifecycle::Background {
            return;
        }
        let machines = self.machines.get_untracked();
        let now = Instant::now();
        let mut to_sync: Vec<String> = Vec::new();
        let mut to_connect: Vec<String> = Vec::new();
        let mut online_hosts: Vec<String> = Vec::new();
        {
            let paused = self.auto_paused.borrow();
            let retry = self.retry_at.borrow();
            let last_sync = self.last_sync.borrow();
            let inflight = self.sync_inflight.borrow();
            for m in &machines {
                if !m.saved || m.connecting {
                    continue;
                }
                if m.tofu_mismatch.is_some() || paused.contains(&m.id) {
                    continue;
                }
                if m.online {
                    online_hosts.push(m.id.clone());
                    // Events drive live updates; this is only a slow safety
                    // reconciliation in case the event stream fell behind.
                    let due = last_sync
                        .get(&m.id)
                        .is_none_or(|at| now.saturating_duration_since(*at) >= Duration::from_secs(60));
                    let backoff_ok = retry.get(&m.id).is_none_or(|at| now >= *at);
                    if due && backoff_ok && !inflight.contains(&m.id) {
                        to_sync.push(m.id.clone());
                    }
                } else if self.core_status.core_available {
                    let due = retry.get(&m.id).is_none_or(|at| now >= *at);
                    if due {
                        to_connect.push(m.id.clone());
                    }
                }
            }
        }
        for id in online_hosts {
            if !self.online_since.borrow().contains_key(&id) {
                self.note_host_online(&id);
            }
            self.maybe_reset_reconnect_if_stable(&id);
        }
        for id in to_sync {
            self.sync_host_sessions_impl(&id, false);
        }
        for id in to_connect {
            self.connect_and_sync_host_inner(&id, false);
        }
    }

    /// Flush dirty session blobs BEFORE `index.json` (crash-safe ordering: a
    /// crash between writes can never persist an advanced cursor in the index
    /// without its corresponding chat items in the session blob). Unhydrated
    /// sessions keep their pre-hydration cursor in the index until hydrated.
    pub(super) fn flush_cache_now(&self) {
        let Some(dir) = self.data_dir.clone() else {
            self.cache_index_dirty.set(false);
            self.dirty_sessions.borrow_mut().clear();
            return;
        };
        let save_index = self.cache_index_dirty.get();
        let has_dirty_sessions = !self.dirty_sessions.borrow().is_empty();
        if !save_index && !has_dirty_sessions {
            return;
        }
        *self.cache_last_save.borrow_mut() = Instant::now();
        if save_index {
            self.cache_index_dirty.set(false);
        }
        let dirty_ids: Vec<String> = self.dirty_sessions.borrow_mut().drain().collect();
        let dirty_set: HashSet<String> = dirty_ids.iter().cloned().collect();
        let mut deferred_ids: Vec<String> = Vec::new();
        let session_snapshots: Vec<AgentSession> = if dirty_set.is_empty() {
            Vec::new()
        } else {
            self.agents.with_untracked(|list| {
                let mut out = Vec::new();
                for agent in list.iter().filter(|agent| dirty_set.contains(&agent.id)) {
                    if agent.is_live && !agent.cache_hydrated {
                        deferred_ids.push(agent.id.clone());
                    } else {
                        out.push(agent.clone());
                    }
                }
                out
            })
        };
        let machines = if save_index {
            Some(self.machines.get_untracked())
        } else {
            None
        };
        let index_sessions = if save_index {
            Some(self.agents.with_untracked(|list| {
                list.iter()
                    .map(|agent| {
                        let mut meta = agent.metadata_clone();
                        // Never advance an unhydrated session's persisted
                        // cursor in `index.json` while its blob has not been
                        // flushed, preventing permanent gaps across restarts.
                        if meta.is_live && !meta.cache_hydrated && dirty_set.contains(&meta.id) {
                            meta.transcript_cursor = None;
                        }
                        meta
                    })
                    .collect::<Vec<_>>()
            }))
        } else {
            None
        };
        let dirty_ids_for_retry = dirty_ids;
        let work = move || -> Result<(), String> {
            // Write session blobs FIRST, then `index.json` second.
            for session in &session_snapshots {
                cache::save_session_blob(&dir, session)?;
            }
            if let (Some(machines), Some(sessions)) = (machines, index_sessions) {
                cache::save_index(&dir, &machines, &sessions)?;
            }
            Ok(())
        };
        if !self.runtime_available {
            if work().is_err() {
                if save_index {
                    self.cache_index_dirty.set(true);
                }
                self.dirty_sessions.borrow_mut().extend(dirty_ids_for_retry);
            } else if !deferred_ids.is_empty() {
                self.dirty_sessions.borrow_mut().extend(deferred_ids);
            }
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            let result = blocking(work).await;
            if !matches!(result, Ok(Ok(()))) {
                if save_index {
                    st.cache_index_dirty.set(true);
                }
                st.dirty_sessions.borrow_mut().extend(dirty_ids_for_retry);
            } else if !deferred_ids.is_empty() {
                st.dirty_sessions.borrow_mut().extend(deferred_ids);
            }
        });
    }

    /// Background supervisor: keeps online hosts' session lists fresh and
    /// automatically reconnects offline hosts with exponential backoff. Also
    /// flushes the debounced local session cache.
    pub fn start_live_session_sync(&self) {
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            loop {
                timer(Duration::from_secs(1)).await;
                if st.app_lifecycle.get() != Lifecycle::Active {
                    continue;
                }
                if st.network_online.get() {
                    st.supervisor_tick();
                }
                let should_flush = {
                    let last = st.cache_last_save.borrow();
                    (st.cache_index_dirty.get() || !st.dirty_sessions.borrow().is_empty())
                        && last.elapsed() >= Duration::from_secs(5)
                };
                if should_flush {
                    st.flush_cache_now();
                }
            }
        });
    }

    /// Manual refresh entry: resync sessions for all connected real hosts.
    pub fn refresh_live_hosts(&self) {
        let ids: Vec<String> = self
            .machines
            .get_untracked()
            .into_iter()
            .filter(|m| m.saved && m.online && !m.connecting)
            .map(|m| m.id)
            .collect();
        if ids.is_empty() {
            self.show_toast("没有已连接的真实主机");
            return;
        }
        let count = ids.len();
        for id in ids {
            self.sync_host_sessions(&id);
        }
        self.show_toast(format!("正在刷新 {count} 台主机的会话…"));
    }

    /// Background `terminal.list` sync for one connected host.
    pub fn sync_host_sessions(&self, host_id: &str) {
        self.sync_host_sessions_impl(host_id, true);
    }

    pub(super) fn sync_host_sessions_impl(&self, host_id: &str, announce: bool) {
        let Some(core) = core_io::core() else {
            if announce {
                self.show_toast("核心不可用，无法同步会话");
            }
            return;
        };
        if !self
            .sync_inflight
            .borrow_mut()
            .insert(host_id.to_owned())
        {
            return;
        }
        self.last_sync
            .borrow_mut()
            .insert(host_id.to_owned(), Instant::now());
        let epoch = self.host_epoch(host_id);
        let machine_name = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id)
            .map(|m| m.name)
            .unwrap_or_else(|| host_id.to_owned());
        let host_owned = host_id.to_owned();
        let name_for_work = machine_name.clone();
        let host_for_work = host_owned.clone();
        let work = move || -> Result<Vec<AgentSession>, (HostFailureKind, String)> {
            match sync_sessions_blocking(&core, &host_for_work, &name_for_work) {
                Ok(sessions) => Ok(sessions),
                Err(err) => {
                    let kind = classify_host_failure(&core, &host_for_work, &err);
                    Err((kind, err))
                }
            }
        };
        let host_for_apply = host_owned;
        let host_for_cleanup = host_for_apply.clone();
        let name_for_apply = machine_name;
        self.run_background_guarded(
            work,
            move |st| {
                st.sync_inflight.borrow_mut().remove(&host_for_cleanup);
            },
            move |st, result| {
            st.sync_inflight.borrow_mut().remove(&host_for_apply);
            if !st.epoch_is_current(&host_for_apply, epoch) {
                return;
            }
            let machine_exists = st
                .machines
                .get_untracked()
                .iter()
                .any(|m| m.id == host_for_apply);
            if !machine_exists {
                return;
            }
            match result {
                Ok(sessions) => {
                    let count = sessions.len() as u32;
                    st.machines.update(|list| {
                        for m in list.iter_mut() {
                            if m.id == host_for_apply {
                                m.online = true;
                                m.connecting = false;
                                m.active_agents = count;
                                m.last_error = None;
                                m.last_seen = "在线".to_owned();
                            }
                        }
                    });
                    st.agents.update(|list| {
                        let existing = std::mem::take(list);
                        *list = core_io::merge_live_sessions(
                            existing,
                            &host_for_apply,
                            &name_for_apply,
                            sessions,
                        );
                    });
                    st.mark_host_sessions_stale(&host_for_apply, false);
                    st.note_host_online(&host_for_apply);
                    st.reconcile_active_terminal_after_merge();
                    st.last_sync
                        .borrow_mut()
                        .insert(host_for_apply.clone(), Instant::now());
                    st.clear_sync_backoff(&host_for_apply);
                    st.mark_cache_dirty();
                    st.dispatch_queued_prompts(&host_for_apply);
                    st.start_event_stream(&host_for_apply, epoch);
                    st.reconcile_shared_active();
                    if announce {
                        st.show_toast(format!(
                            "已刷新 {name_for_apply} · {count} 个会话"
                        ));
                    }
                }
                Err((HostFailureKind::Transport, err)) => {
                    st.sync_fail_attempts.borrow_mut().remove(&host_for_apply);
                    st.handle_host_transport_loss(&host_for_apply, &err, announce);
                }
                Err((HostFailureKind::Channel, err)) => {
                    // Channel-level/temporary sync failure: keep the SSH host
                    // online. Rebuild the hc channel only on the first
                    // failure (repeated resets kill healthy event/terminal
                    // streams) and retry with exponential backoff instead of
                    // a 1 Hz storm.
                    let first_failure = st
                        .sync_fail_attempts
                        .borrow()
                        .get(&host_for_apply)
                        .copied()
                        .unwrap_or(0)
                        == 0;
                    if first_failure && let Some(core) = core_io::core() {
                        core.reset_hc_client(&host_for_apply);
                    }
                    st.mark_host_sessions_stale(&host_for_apply, false);
                    st.note_host_online(&host_for_apply);
                    st.schedule_sync_retry(&host_for_apply);
                    st.machines.update(|list| {
                        for m in list.iter_mut() {
                            if m.id == host_for_apply {
                                m.last_error = Some(err.clone());
                            }
                        }
                    });
                    st.mark_cache_dirty();
                    if announce {
                        st.show_toast(format!("同步 {name_for_apply} 失败：{err}"));
                    }
                }
            }
            },
        );
    }

}
