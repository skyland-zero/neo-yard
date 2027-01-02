//! Drafts, fold state, model catalog, sending messages, approvals, and queues.

use super::*;

impl AppState {
    pub fn toggle_pin_agent(&self, id: &str) {
        let Some(agent) = self
            .agents
            .get_untracked()
            .into_iter()
            .find(|a| a.id == id)
        else {
            return;
        };
        if !self.session_is_writable(&agent) {
            return;
        }
        let new_pinned = !agent.pinned;
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == id {
                    a.pinned = new_pinned;
                }
            }
        });
        self.mark_cache_dirty();
        let Some((host_id, address)) = live_target(&agent) else {
            return;
        };
        let Some(core) = core_io::core() else {
            self.show_toast(if new_pinned { "已置顶" } else { "已取消置顶" });
            return;
        };
        let id_owned = id.to_owned();
        let host_for_err = host_id.clone();
        let host_epoch = self.host_epoch(&host_id);
        let label_value = if new_pinned { "1" } else { "" };
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_id))?;
            client.set_label(&address, "herdr.pinned", label_value)?;
            Ok(())
        };
        let toast_text = if new_pinned {
            "已置顶（herdr.pinned）"
        } else {
            "已取消置顶（herdr.pinned）"
        };
        self.run_background(work, move |st, result| match result {
            Ok(()) => st.show_toast(toast_text),
            Err(err) => {
                st.agents.update(|list| {
                    for a in list.iter_mut() {
                        if a.id == id_owned {
                            a.pinned = !new_pinned;
                        }
                    }
                });
                st.show_toast(format!("同步置顶失败：{err}"));
                if is_ssh_transport_lost_error(&err)
                    && st.epoch_is_current(&host_for_err, host_epoch)
                {
                    st.handle_host_transport_loss(&host_for_err, &err, false);
                }
            }
        });
    }

    pub fn mark_agent_unread(&self, id: &str) {
        let Some(agent) = self
            .agents
            .get_untracked()
            .into_iter()
            .find(|a| a.id == id)
        else {
            return;
        };
        if !self.session_is_writable(&agent) {
            return;
        }
        let previous_status = agent.status;
        let previous_seen = agent.seen_turn;
        let seen_value = agent.turn.saturating_sub(1);
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == id {
                    a.status = AgentStatus::Done;
                    a.seen_turn = a.turn.saturating_sub(1);
                }
            }
        });
        self.mark_cache_dirty();
        let Some((host_id, address)) = live_target(&agent) else {
            self.show_toast("已标记为未读（herdr.seen）");
            return;
        };
        let Some(core) = core_io::core() else {
            self.show_toast("已标记为未读（herdr.seen）");
            return;
        };
        let id_owned = id.to_owned();
        let host_for_err = host_id.clone();
        let host_epoch = self.host_epoch(&host_id);
        let seen_label = seen_value.to_string();
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_id))?;
            client.set_label(&address, "herdr.seen", &seen_label)?;
            Ok(())
        };
        self.run_background(work, move |st, result| match result {
            Ok(()) => st.show_toast("已标记为未读（herdr.seen）"),
            Err(err) => {
                st.agents.update(|list| {
                    for a in list.iter_mut() {
                        if a.id == id_owned {
                            a.status = previous_status;
                            a.seen_turn = previous_seen;
                        }
                    }
                });
                st.show_toast(format!("同步已读失败：{err}"));
                if is_ssh_transport_lost_error(&err)
                    && st.epoch_is_current(&host_for_err, host_epoch)
                {
                    st.handle_host_transport_loss(&host_for_err, &err, false);
                }
            }
        });
    }

    fn session_scoped_key(&self, id: &str) -> String {
        let agent = self.active_agent_id.get();
        if agent.is_empty() {
            id.to_owned()
        } else {
            format!("{agent}\u{1f}{id}")
        }
    }

    fn session_scoped_key_untracked(&self, id: &str) -> String {
        let agent = self.active_agent_id.get_untracked();
        if agent.is_empty() {
            id.to_owned()
        } else {
            format!("{agent}\u{1f}{id}")
        }
    }

    pub fn thought_is_open(&self, id: &str, default_open: bool) -> bool {
        let key = self.session_scoped_key(id);
        self.thought_overrides
            .with(|map| map.get(&key).copied().unwrap_or(default_open))
    }

    pub fn thought_is_open_untracked(&self, id: &str, default_open: bool) -> bool {
        let key = self.session_scoped_key_untracked(id);
        self.thought_overrides
            .with_untracked(|map| map.get(&key).copied().unwrap_or(default_open))
    }

    pub fn toggle_thought(&self, id: &str, default_open: bool) {
        let key = self.session_scoped_key_untracked(id);
        self.thought_overrides.update(|map| {
            let open = map.get(&key).copied().unwrap_or(default_open);
            map.insert(key, !open);
        });
    }

    pub fn minimal_group_is_open(&self, key: &str) -> bool {
        let key = self.session_scoped_key(key);
        self.minimal_expanded_groups.with(|set| set.contains(&key))
    }

    pub fn minimal_group_is_open_untracked(&self, key: &str) -> bool {
        let key = self.session_scoped_key_untracked(key);
        self.minimal_expanded_groups
            .with_untracked(|set| set.contains(&key))
    }

    pub fn toggle_minimal_group(&self, key: &str) {
        let key = self.session_scoped_key_untracked(key);
        self.minimal_expanded_groups.update(|set| {
            if !set.remove(&key) {
                set.insert(key);
            }
        });
    }

    /// Chat compose draft for a specific session (isolated per session).
    pub fn compose_draft_for(&self, agent_id: &str) -> String {
        self.compose_drafts
            .get()
            .get(agent_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Reactive Chat compose draft for the currently active session.
    pub fn active_compose_draft(&self) -> String {
        let id = self.active_agent_id.get();
        self.compose_drafts
            .get()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn active_compose_draft_now(&self) -> String {
        let id = self.active_agent_id.get_untracked();
        self.compose_drafts
            .get_untracked()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_active_compose_draft(&self, text: &str) {
        let id = self.active_agent_id.get_untracked();
        if id.is_empty() {
            return;
        }
        let text = text.to_owned();
        self.compose_drafts.update(|map| {
            if text.is_empty() {
                map.remove(&id);
            } else {
                map.insert(id.clone(), text);
            }
        });
    }

    pub fn set_compose_draft_for(&self, agent_id: &str, text: &str) {
        if agent_id.is_empty() {
            return;
        }
        let text = text.to_owned();
        self.compose_drafts.update(|map| {
            if text.is_empty() {
                map.remove(agent_id);
            } else {
                map.insert(agent_id.to_owned(), text);
            }
        });
    }

    pub fn clear_compose_draft_for(&self, agent_id: &str) {
        self.compose_drafts.update(|map| {
            map.remove(agent_id);
        });
    }

    /// Terminal compose draft for a specific session (isolated per session).
    pub fn terminal_compose_draft_for(&self, agent_id: &str) -> String {
        self.terminal_compose_drafts
            .get()
            .get(agent_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn active_terminal_compose_draft(&self) -> String {
        let id = self.active_agent_id.get();
        self.terminal_compose_drafts
            .get()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn active_terminal_compose_draft_now(&self) -> String {
        let id = self.active_agent_id.get_untracked();
        self.terminal_compose_drafts
            .get_untracked()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_active_terminal_compose_draft(&self, text: &str) {
        let id = self.active_agent_id.get_untracked();
        if id.is_empty() {
            return;
        }
        let text = text.to_owned();
        self.terminal_compose_drafts.update(|map| {
            if text.is_empty() {
                map.remove(&id);
            } else {
                map.insert(id.clone(), text);
            }
        });
    }

    pub fn clear_terminal_compose_draft_for(&self, agent_id: &str) {
        self.terminal_compose_drafts.update(|map| {
            map.remove(agent_id);
        });
    }

    pub fn open_diff_file(&self, file_id: &str) {
        self.detail_drawer_open.set(false);
        self.active_diff_file_id.set(file_id.to_owned());
        self.code_mode.set(CodeMode::Diff);
        self.active_tab.set(MobileTab::Code);
    }

    /// Open a tool call (`Edit` / `Bash` / `Read` / ...) inside the right-side
    /// session detail drawer without leaving the conversation page.
    pub fn open_detail_tool(
        &self,
        id: String,
        name: String,
        summary: String,
        output: String,
        status: ToolStatus,
        diff_stats: Option<(u32, u32)>,
        file_id: Option<String>,
        diff: Option<String>,
        prefer_diff: bool,
    ) {
        let norm_path = |raw: &str| {
            raw.replace('\\', "/")
                .trim()
                .trim_start_matches("./")
                .to_owned()
        };
        let matched_file_id = file_id.as_ref().and_then(|fid| {
            let target = norm_path(fid);
            self.changed_files.get_untracked().into_iter().find(|f| {
                if f.id == *fid {
                    return true;
                }
                let fp = norm_path(&f.path);
                fp == target || (!target.is_empty() && target.ends_with(&format!("/{fp}")))
            })
        }).map(|f| f.id);
        let has_file = matched_file_id.is_some();
        let has_inline_diff = diff.as_deref().is_some_and(|d| !d.trim().is_empty());
        let has_fallback_diff = crate::ui::detail_drawer::extract_diff_from_tool_payload(&output)
            .is_some();
        let has_any_diff = has_file || has_inline_diff || has_fallback_diff;
        let tab = if has_any_diff && prefer_diff {
            ToolDetailTab::Diff
        } else {
            ToolDetailTab::Output
        };
        if let Some(ref fid) = matched_file_id {
            self.active_diff_file_id.set(fid.clone());
        }
        self.detail_drawer_item.set(Some(ToolDetailItem {
            id,
            name,
            summary,
            output,
            status,
            diff_stats,
            file_id: matched_file_id.or(file_id),
            diff,
            tab,
        }));
        self.detail_drawer_open.set(true);
    }

    pub fn set_detail_tab(&self, tab: ToolDetailTab) {
        self.detail_drawer_item.update(|opt| {
            if let Some(item) = opt {
                item.tab = tab;
            }
        });
    }

    pub fn close_detail_drawer(&self) {
        self.detail_drawer_open.set(false);
    }

    pub fn open_context_sheet(&self) {
        let active = self.active_agent_id.get_untracked();
        if !active.is_empty() {
            self.resolve_context_window_for_agent(&active);
        }
        self.context_sheet_open.set(true);
    }

    /// Open the model sheet and start loading the active CLI's model catalog
    /// (cached per session; a failed load retries on the next open).
    pub fn open_model_switch(&self) {
        self.context_sheet_open.set(false);
        self.model_switch_open.set(true);
        self.load_model_list(false);
    }

    /// Force a fresh read-only model catalog query for the active CLI.
    pub fn refresh_model_list(&self) {
        self.load_model_list(true);
    }

    fn load_model_list(&self, force: bool) {
        let Some(agent) = self.active_agent.get_untracked() else {
            self.model_list.set(ModelListState::default());
            return;
        };
        if !agent.is_live || AgentCliKind::from_hint(agent.app_hint.as_deref()).is_none() {
            self.model_list.set(ModelListState::default());
            return;
        }
        self.load_model_list_for(&agent, force);
    }

    fn load_model_list_for(&self, agent: &AgentSession, force: bool) {
        let Some(kind) = AgentCliKind::from_hint(agent.app_hint.as_deref()) else {
            return;
        };
        if agent.stale {
            self.model_list.set(ModelListState {
                agent_id: agent.id.clone(),
                kind: Some(kind),
                loading: false,
                loaded: true,
                models: Vec::new(),
                error: Some("主机离线，正在显示缓存内容，重连后可切换模型".to_owned()),
            });
            return;
        }

        let existing = self.model_list.get_untracked();
        let same_session = existing.agent_id == agent.id && existing.kind == Some(kind);
        // Claude Code has no documented list command: its picker is the source
        // of truth, and these official aliases are static shortcuts.
        let Some(command) = kind.models_command() else {
            if force
                || !same_session
                || !existing.loaded
                || existing.models.is_empty()
            {
                let models = claude_alias_models();
                self.model_list.set(ModelListState {
                    agent_id: agent.id.clone(),
                    kind: Some(kind),
                    loading: false,
                    loaded: true,
                    models,
                    error: None,
                });
            }
            return;
        };

        if !force
            && same_session
            && (existing.loading || (existing.loaded && existing.error.is_none()))
        {
            return;
        }

        let generation = self.model_list_gen.get().wrapping_add(1);
        self.model_list_gen.set(generation);
        let agent_id = agent.id.clone();
        let keep_models = if same_session {
            existing.models
        } else {
            Vec::new()
        };
        self.model_list.set(ModelListState {
            agent_id: agent_id.clone(),
            kind: Some(kind),
            loading: true,
            loaded: false,
            models: keep_models,
            error: None,
        });

        let Some(core) = core_io::core() else {
            self.model_list.set(ModelListState {
                agent_id,
                kind: Some(kind),
                loading: false,
                loaded: true,
                models: Vec::new(),
                error: Some("核心不可用，无法读取模型列表".to_owned()),
            });
            return;
        };
        let Some((host_id, _address)) = live_target(agent) else {
            self.model_list.set(ModelListState {
                agent_id,
                kind: Some(kind),
                loading: false,
                loaded: true,
                models: Vec::new(),
                error: Some("当前会话未连接到远端终端".to_owned()),
            });
            return;
        };

        let argv: Vec<String> = command.iter().map(|part| (*part).to_owned()).collect();
        let command_label = command.join(" ");
        let argv_for_work = argv.clone();
        let core_for_work = core;
        let host_for_work = host_id.clone();
        let host_for_apply = host_id;
        let agent_for_apply = agent_id;
        let work = move || -> Result<Vec<AgentModelOption>, String> {
            let output = core_for_work.capture_agent_cli(Some(&host_for_work), &argv_for_work)?;
            let models = parse_agent_models(kind, &output);
            if models.is_empty() {
                Err(format!("{command_label} 未返回可用模型"))
            } else {
                Ok(models)
            }
        };
        self.run_background(work, move |st, result| {
            if st.model_list_gen.get() != generation {
                return;
            }
            match result {
                Ok(models) => {
                    let mode = st.motion_mode.get_untracked();
                    if motion_enabled(mode) {
                        animate_layout(LayoutAnimation {
                            create: None,
                            update: Some(LayoutTransition::spring(spring_for(mode, "gentle"))),
                            delete: None,
                        });
                    }
                    st.model_catalogs
                        .borrow_mut()
                        .insert(model_catalog_key(&host_for_apply, kind), models.clone());
                    st.apply_model_catalog_to_agents(&host_for_apply, kind, &models);
                    st.model_list.set(ModelListState {
                        agent_id: agent_for_apply,
                        kind: Some(kind),
                        loading: false,
                        loaded: true,
                        models,
                        error: None,
                    });
                }
                Err(err) => {
                    st.model_list.set(ModelListState {
                        agent_id: agent_for_apply,
                        kind: Some(kind),
                        loading: false,
                        loaded: true,
                        models: Vec::new(),
                        error: Some(err),
                    });
                }
            }
        });
    }

    /// Apply a freshly loaded model catalog to any live sessions on `host_id`
    /// whose transcript reported a model but no context window.
    fn apply_model_catalog_to_agents(
        &self,
        host_id: &str,
        kind: AgentCliKind,
        models: &[AgentModelOption],
    ) {
        let has_match = self.agents.with_untracked(|list| {
            list.iter().any(|agent| {
                agent.is_live
                    && agent.machine_id.as_deref() == Some(host_id)
                    && AgentCliKind::from_hint(agent.app_hint.as_deref()) == Some(kind)
                    && agent.context_usage.as_ref().is_some_and(|usage| {
                        usage.used_tokens > 0
                            && usage.window_tokens.is_none()
                            && usage
                                .model
                                .as_deref()
                                .and_then(|model| resolve_model_context_window(models, model))
                                .is_some()
                    })
            })
        });
        if !has_match {
            return;
        }
        let mut changed_ids = Vec::new();
        self.agents.update(|list| {
            for agent in list.iter_mut() {
                if !agent.is_live
                    || agent.machine_id.as_deref() != Some(host_id)
                    || AgentCliKind::from_hint(agent.app_hint.as_deref()) != Some(kind)
                {
                    continue;
                }
                let Some(usage) = agent.context_usage.as_mut() else {
                    continue;
                };
                if usage.used_tokens == 0 || usage.window_tokens.is_some() {
                    continue;
                }
                let Some(model) = usage.model.as_deref() else {
                    continue;
                };
                let Some(window) = resolve_model_context_window(models, model) else {
                    continue;
                };
                usage.window_tokens = Some(window);
                changed_ids.push(agent.id.clone());
            }
        });
        if !changed_ids.is_empty() {
            self.mark_cache_dirty();
        }
    }

    fn set_agent_context_window(&self, agent_id: &str, window_tokens: u64) {
        let needs = self.agents.with_untracked(|list| {
            list.iter().any(|agent| {
                agent.id == agent_id
                    && agent.context_usage.as_ref().is_some_and(|usage| {
                        usage.used_tokens > 0 && usage.window_tokens.is_none()
                    })
            })
        });
        if !needs {
            return;
        }
        let mut changed = false;
        self.agents.update(|list| {
            for agent in list.iter_mut() {
                if agent.id != agent_id {
                    continue;
                }
                if let Some(usage) = agent.context_usage.as_mut()
                    && usage.used_tokens > 0
                    && usage.window_tokens.is_none()
                {
                    usage.window_tokens = Some(window_tokens);
                    changed = true;
                }
            }
        });
        if changed {
            self.mark_cache_dirty();
        }
    }

    /// Resolve a missing context-window percentage from the cached CLI model
    /// catalog, probing the catalog once per host/model when needed.
    pub(super) fn resolve_context_window_for_agent(&self, agent_id: &str) {
        let Some(agent) = self.agents.with_untracked(|list| {
            list.iter()
                .find(|agent| agent.id == agent_id)
                .map(AgentSession::runtime_clone)
        }) else {
            return;
        };
        if !agent.is_live || agent.stale {
            return;
        }
        let Some(usage) = agent.context_usage.as_ref() else {
            return;
        };
        if usage.used_tokens == 0 || usage.window_tokens.is_some() {
            return;
        }
        let Some(model) = usage
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
        else {
            return;
        };
        let Some(kind) = AgentCliKind::from_hint(agent.app_hint.as_deref()) else {
            return;
        };
        let Some(host_id) = agent.machine_id.clone() else {
            return;
        };
        let key = model_catalog_key(&host_id, kind);
        if let Some(models) = self.model_catalogs.borrow().get(&key).cloned() {
            if let Some(window) = resolve_model_context_window(&models, model) {
                self.set_agent_context_window(agent_id, window);
            }
            return;
        }
        if self.active_agent_id.get_untracked() != agent_id {
            return;
        }
        if kind.models_command().is_none()
            || !self.runtime_available
            || core_io::core().is_none()
            || !self.host_is_online(&host_id)
        {
            return;
        }
        let attempt_key = format!("{host_id}\u{1f}{}", model.to_ascii_lowercase());
        {
            let mut attempts = self.model_window_attempts.borrow_mut();
            let now = Instant::now();
            if attempts
                .get(&attempt_key)
                .is_some_and(|at| now.duration_since(*at) < Duration::from_millis(MODEL_WINDOW_RETRY_MS))
            {
                return;
            }
            attempts.insert(attempt_key, now);
        }
        self.load_model_list_for(&agent, false);
    }

    pub(super) fn host_is_online(&self, host_id: &str) -> bool {
        self.machines.with_untracked(|list| {
            list.iter()
                .any(|m| m.id == host_id && m.online && !m.connecting)
        })
    }

    /// Cached sessions from an offline host stay browsable but must not accept
    /// write actions until the supervisor reconnects.
    pub(super) fn session_is_writable(&self, target: &AgentSession) -> bool {
        if !target.is_live {
            return true;
        }
        let online = target
            .machine_id
            .as_deref()
            .is_some_and(|host_id| self.host_is_online(host_id));
        if online && !target.stale {
            true
        } else {
            self.show_toast("主机离线，正在显示缓存内容，重连后可操作");
            false
        }
    }

    /// Send an official Agent CLI slash command (for example `/model` or
    /// `/models`) to the active live terminal via `terminal.send`.
    ///
    /// Deliberately non-invasive: only slash commands are accepted, and no
    /// agent config, transcript, or chat state is modified. Switches to the
    /// Terminal pane immediately so pickers/confirmations are visible.
    pub fn send_cli_slash_command(&self, command: &str) -> bool {
        self.send_cli_slash_command_opts(command, true)
    }

    /// Same as [`Self::send_cli_slash_command`], optionally staying in Chat
    /// mode (for background actions such as `/compact` or `/clear`).
    pub fn send_cli_slash_command_opts(&self, command: &str, reveal_terminal: bool) -> bool {
        let command = command.trim();
        if !command.starts_with('/') || command.chars().any(|c| c.is_control()) {
            return false;
        }
        let Some(target) = self.active_agent.get_untracked() else {
            self.show_toast("当前没有活动会话");
            return false;
        };
        if !self.session_is_writable(&target) {
            return false;
        }
        let Some((host_id, address)) = live_target(&target) else {
            self.show_toast("当前会话未连接到远端终端");
            return false;
        };
        let Some(core) = core_io::core() else {
            self.show_toast("核心不可用，无法发送 CLI 命令");
            return false;
        };
        let command_owned = command.to_owned();
        let command_for_work = command_owned.clone();
        let host_for_err = host_id.clone();
        let host_epoch = self.host_epoch(&host_id);
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_id))?;
            client.send(&address, &command_for_work)?;
            Ok(())
        };
        self.model_switch_open.set(false);
        self.context_sheet_open.set(false);
        if reveal_terminal {
            self.set_panel_mode(PanelMode::Terminal);
            self.show_toast(format!("已发送 CLI 命令：{command_owned}"));
        } else {
            self.show_toast(format!("已发送 {command_owned}，可切到终端查看进度"));
        }
        self.run_background(work, move |st, result| {
            if let Err(err) = result {
                st.show_toast(format!("发送 CLI 命令失败：{err}"));
                if is_ssh_transport_lost_error(&err)
                    && st.epoch_is_current(&host_for_err, host_epoch)
                {
                    st.handle_host_transport_loss(&host_for_err, &err, false);
                }
            }
        });
        true
    }

    pub fn send_message(&self, text: &str) {
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        self.send_message_to(target, text, true);
    }

    /// Immediate send (idle turn start, or "引导" steer while working).
    pub fn send_message_to(&self, target: AgentSession, text: &str, clear_draft: bool) {
        let pending = if clear_draft {
            self.pending_chat_images.get_untracked()
        } else {
            Vec::new()
        };
        let trimmed = text.trim();
        if trimmed.is_empty() && pending.is_empty() {
            return;
        }
        if !self.session_is_writable(&target) {
            return;
        }
        if self.uploading_chat_images.get_untracked() {
            return;
        }
        if !pending.is_empty() {
            let Some((host_id, address)) = live_target(&target) else {
                self.show_toast("当前会话未连接到远端主机");
                return;
            };
            let Some(core) = core_io::core() else {
                self.show_toast("核心不可用，无法上传图片");
                return;
            };
            let cached_caps = self.host_image_caps.borrow().get(&host_id).copied();
            let draft_text = trimmed.to_owned();
            let target_id = target.id.clone();
            let upload_items: Vec<(String, String)> = pending
                .iter()
                .map(|img| (img.filename.clone(), img.content_base64.clone()))
                .collect();
            self.uploading_chat_images.set(true);
            self.show_toast(self.t_untracked("image.uploading"));
            let host_up = host_id.clone();
            let host_epoch = self.host_epoch(&host_id);
            let st_clear = self.clone();
            let _ = address;
            self.run_background_guarded(
                move || -> Result<(Option<(bool, bool)>, Result<Vec<String>, String>), String> {
                    let caps = match cached_caps {
                        Some(c) => c,
                        None => core.image_capabilities(Some(&host_up))?,
                    };
                    if !caps.1 {
                        return Ok((Some(caps), Err("__UNSUPPORTED_UPLOAD__".to_owned())));
                    }
                    let mut paths = Vec::with_capacity(upload_items.len());
                    for (name, b64) in upload_items {
                        match core.write_uploaded_file(Some(&host_up), &name, &b64) {
                            Ok(meta) => paths.push(meta.path),
                            Err(err) => return Ok((Some(caps), Err(err))),
                        }
                    }
                    Ok((Some(caps), Ok(paths)))
                },
                move |st| {
                    st.uploading_chat_images.set(false);
                },
                move |st, res| {
                    st.uploading_chat_images.set(false);
                    if !st.epoch_is_current(&host_id, host_epoch) {
                        return;
                    }
                    let (caps, upload_res) = match res {
                        Ok(pair) => pair,
                        Err(err) => {
                            st.show_toast(st.tf_untracked("image.uploadFailed", &[("err", &err)]));
                            return;
                        }
                    };
                    if let Some(c) = caps {
                        st.host_image_caps.borrow_mut().insert(host_id.clone(), c);
                    }
                    match upload_res {
                        Ok(remote_paths) => {
                            let composed = crate::images::append_uploaded_images_to_prompt(
                                &draft_text,
                                &remote_paths,
                            );
                            st_clear.clear_pending_chat_images();
                            if let Some(fresh) = st
                                .agents
                                .get_untracked()
                                .into_iter()
                                .find(|a| a.id == target_id)
                            {
                                st.send_message_to(fresh, &composed, clear_draft);
                            } else {
                                st.show_toast(st.tf_untracked(
                                    "image.uploadFailed",
                                    &[("err", "session closed")],
                                ));
                            }
                        }
                        Err(err) if err == "__UNSUPPORTED_UPLOAD__" => {
                            st.show_toast(st.t_untracked("image.uploadUnsupported"));
                        }
                        Err(err) => {
                            st.show_toast(st.tf_untracked("image.uploadFailed", &[("err", &err)]));
                        }
                    }
                },
            );
            return;
        }
        let n = self.next_seq();
        let msg_id = format!("u-{n}");
        let reply_id = format!("r-{}", n + 1);
        let target_id = target.id.clone();
        let trimmed_owned = trimmed.to_owned();
        // Optimistic user messages use the phone's local timezone (same as
        // transcript timestamps), not UTC.
        let time = chrono::Local::now().format("%H:%M").to_string();
        let previous_status = target.status;
        let previous_summary = target.summary.clone();
        let previous_updated = target.updated_at.clone();
        let previous_activity = target.last_activity_ms;

        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == target_id {
                    a.status = AgentStatus::Working;
                    a.summary = "正在处理你的指令…".into();
                    a.updated_at = "now".into();
                    a.last_activity_ms = now_epoch_ms();
                    a.chat.push(ChatItem::User {
                        id: msg_id.clone(),
                        text: trimmed_owned.clone(),
                        time: time.clone(),
                    });
                    a.terminal.push(TermLine {
                        text: format!("> {trimmed_owned}"),
                        tone: TermTone::Blue,
                    });
                }
            }
        });
        if target.is_live {
            self.mark_session_dirty(&target_id);
            self.mark_cache_dirty();
        }
        if clear_draft {
            self.clear_compose_draft_for(&target_id);
        }
        if self.active_agent_id.get_untracked() == target_id {
            self.chat_scroll_to_end_seq.update(|n| *n = n.wrapping_add(1));
        }

        if let Some((host_id, address)) = live_target(&target) {
            let Some(core) = core_io::core() else {
                self.agents.update(|list| {
                    for a in list.iter_mut() {
                        if a.id == target_id {
                            a.status = previous_status;
                            a.summary = previous_summary.clone();
                            a.updated_at = previous_updated.clone();
                            a.last_activity_ms = previous_activity;
                        }
                    }
                });
                self.show_toast("核心不可用，无法发送到远端会话");
                return;
            };
            let text_to_send = trimmed_owned.clone();
            let id_for_apply = target_id.clone();
            let host_for_err = host_id.clone();
            let host_epoch = self.host_epoch(&host_id);
            let work = move || -> Result<(), String> {
                let client = core.hc_client_for(Some(&host_id))?;
                client.send(&address, &text_to_send)?;
                Ok(())
            };
            self.run_background(work, move |st, result| match result {
                Ok(()) => {
                    st.agents.update(|list| {
                        for a in list.iter_mut() {
                            if a.id == id_for_apply {
                                a.summary = "已发送，等待 Agent 响应…".into();
                                a.updated_at = "now".into();
                                a.last_activity_ms = now_epoch_ms();
                            }
                        }
                    });
                    st.mark_cache_dirty();
                    st.refresh_live_agent(&id_for_apply, false);
                }
                Err(err) => {
                    let err_note_id = format!("err-{n}");
                    st.agents.update(|list| {
                        for a in list.iter_mut() {
                            if a.id == id_for_apply {
                                a.status = previous_status;
                                a.summary = previous_summary.clone();
                                a.updated_at = previous_updated.clone();
                                a.last_activity_ms = previous_activity;
                                a.chat.push(ChatItem::SystemNote {
                                    id: err_note_id.clone(),
                                    text: format!("发送失败：{err}"),
                                });
                            }
                        }
                    });
                    st.mark_session_dirty(&id_for_apply);
                    st.mark_cache_dirty();
                    st.show_toast(format!("发送失败：{err}"));
                    if is_ssh_transport_lost_error(&err)
                        && st.epoch_is_current(&host_for_err, host_epoch)
                    {
                        st.handle_host_transport_loss(&host_for_err, &err, false);
                    }
                }
            });
            return;
        }

        // Non-live session guard (production only creates live hc sessions).
        if !self.runtime_available {
            return;
        }
        let _ = (target_id, reply_id);
        self.show_toast("当前会话未连接到远端主机");
        return;
    }

    /// Sends the composer draft using the resolved working-state behavior.
    /// `alternate` is the long-press action (the opposite of the setting).
    pub fn submit_composer(&self, text: &str, alternate: bool) {
        let trimmed = text.trim();
        let has_images = !self.pending_chat_images.with_untracked(Vec::is_empty);
        if trimmed.is_empty() && !has_images {
            return;
        }
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        if !self.session_is_writable(&target) {
            return;
        }
        let display = {
            let machines = self.machines.get_untracked();
            let machine = crate::session_status::machine_for_agent(&machines, &target);
            crate::session_status::resolve(&target, machine)
        };
        if display == SessionDisplayState::Working && !has_images {
            let mode = self.compose_send_mode.get_untracked();
            let action = if alternate { mode.alternate() } else { mode };
            match action {
                ComposeSendMode::Queue => {
                    let prompt_id = format!("q-{}", self.next_seq());
                    self.queued_prompts.update(|map| {
                        map.entry(target.id.clone()).or_default().push(QueuedPrompt {
                            id: prompt_id,
                            text: trimmed.to_owned(),
                        });
                    });
                    self.clear_compose_draft_for(&target.id);
                    self.show_toast("已加入排队，当前回合结束后自动发送");
                }
                ComposeSendMode::Steer => {
                    self.send_message_to(target, trimmed, true);
                }
            }
        } else {
            self.send_message_to(target, trimmed, true);
        }
        // The agent's answer is what the user reads next, not the composer:
        // hide the IME so the transcript takes the full screen. Tapping the
        // input again reopens it.
        dismiss_ime_if_visible();
    }

    pub fn remove_queued_prompt(&self, agent_id: &str, prompt_id: &str) {
        let mut map = self.queued_prompts.get_untracked();
        if let Some(list) = map.get_mut(agent_id) {
            list.retain(|p| p.id != prompt_id);
            if list.is_empty() {
                map.remove(agent_id);
            }
        }
        self.queued_prompts.set(map);
    }

    /// Sends one queued prompt immediately (steer while working, or normal send
    /// when the turn already ended).
    pub fn send_queued_prompt_now(&self, agent_id: &str, prompt_id: &str) {
        let mut map = self.queued_prompts.get_untracked();
        let mut text: Option<String> = None;
        if let Some(list) = map.get_mut(agent_id) {
            if let Some(pos) = list.iter().position(|p| p.id == prompt_id) {
                text = Some(list.remove(pos).text);
            }
            if list.is_empty() {
                map.remove(agent_id);
            }
        }
        self.queued_prompts.set(map);
        let Some(text) = text else {
            return;
        };
        let Some(target) = self
            .agents
            .get_untracked()
            .into_iter()
            .find(|a| a.id == agent_id)
        else {
            return;
        };
        self.send_message_to(target, &text, false);
        dismiss_ime_if_visible();
    }

    /// Dispatches the next queued prompt for sessions on `host_id` that have
    /// finished their current turn (Done / Idle). Blocked sessions wait for
    /// approval; offline/reconnecting sessions wait for reconnect.
    pub(super) fn dispatch_queued_prompts(&self, host_id: &str) {
        let mut map = self.queued_prompts.get_untracked();
        if map.is_empty() {
            return;
        }
        let agents = self.agents.get_untracked();
        let machines = self.machines.get_untracked();
        let mut next: Vec<(AgentSession, String)> = Vec::new();
        let now = Instant::now();
        let mut dispatch_at = self.queue_dispatch_at.borrow_mut();
        for agent in agents
            .iter()
            .filter(|a| a.machine_id.as_deref() == Some(host_id))
        {
            let machine = crate::session_status::machine_for_agent(&machines, agent);
            let display = crate::session_status::resolve(agent, machine);
            if !matches!(
                display,
                SessionDisplayState::Done | SessionDisplayState::Idle
            ) {
                continue;
            }
            if dispatch_at
                .get(&agent.id)
                .is_some_and(|at| now.duration_since(*at) < Duration::from_secs(3))
            {
                continue;
            }
            if let Some(list) = map.get_mut(&agent.id) {
                if !list.is_empty() {
                    let prompt = list.remove(0);
                    dispatch_at.insert(agent.id.clone(), now);
                    next.push((agent.clone(), prompt.text));
                }
            }
        }
        drop(dispatch_at);
        map.retain(|_, v| !v.is_empty());
        if next.is_empty() {
            return;
        }
        self.queued_prompts.set(map);
        for (agent, text) in next {
            self.send_message_to(agent, &text, false);
        }
    }

    /// Stops the active agent turn (`terminal.interrupt`, falling back to
    /// ctrl+c). Keeps queued follow-ups; they dispatch after the turn ends.
    pub fn stop_active_agent(&self) {
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        if !self.session_is_writable(&target) {
            return;
        }
        let target_id = target.id.clone();
        if let Some((host_id, address)) = live_target(&target) {
            let Some(core) = core_io::core() else {
                self.show_toast("核心不可用，无法停止任务");
                return;
            };
            self.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == target_id {
                        a.summary = "已请求停止…".to_owned();
                        a.updated_at = "now".to_owned();
                        a.last_activity_ms = now_epoch_ms();
                    }
                }
            });
            self.mark_cache_dirty();
            self.show_toast("已请求停止当前任务");
            let host_epoch = self.host_epoch(&host_id);
            let id_for_apply = target_id.clone();
            let host_for_err = host_id.clone();
            let work = move || -> Result<(), String> {
                let client = core.hc_client_for(Some(&host_id))?;
                match client.interrupt(&address) {
                    Ok(_) => Ok(()),
                    Err(err) => client
                        .keys_name(&address, "ctrl+c")
                        .map(|_| ())
                        .map_err(|fallback| {
                            format!("{err}; 兜底 ctrl+c 失败：{fallback}")
                        }),
                }
            };
            self.run_background(work, move |st, result| match result {
                Ok(()) => {
                    st.show_toast("已停止");
                    st.refresh_live_agent(&id_for_apply, false);
                }
                Err(err) => {
                    st.show_toast(format!("停止失败：{err}"));
                    if is_ssh_transport_lost_error(&err)
                        && st.epoch_is_current(&host_for_err, host_epoch)
                    {
                        st.handle_host_transport_loss(&host_for_err, &err, false);
                    }
                }
            });
            return;
        }
        // Demo / preview session.
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == target_id {
                    a.status = AgentStatus::Idle;
                    a.summary = "已停止".to_owned();
                    a.updated_at = "now".to_owned();
                    a.last_activity_ms = now_epoch_ms();
                }
            }
        });
        self.show_toast("已停止");
    }

    pub fn respond_approval(&self, allow: bool) {
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        if !self.session_is_writable(&target) {
            return;
        }
        let previous_status = target.status;
        let previous_summary = target.summary.clone();
        let previous_updated = target.updated_at.clone();
        let previous_activity = target.last_activity_ms;
        let previous_prompt = target.blocked_prompt.clone();
        let target_id = target.id.clone();

        if let Some((host_id, address)) = live_target(&target) {
            self.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == target_id {
                        a.status = if allow {
                            AgentStatus::Working
                        } else {
                            AgentStatus::Idle
                        };
                        a.blocked_prompt = None;
                        a.summary = if allow {
                            "已允许执行，正在继续…".into()
                        } else {
                            "已拒绝操作".into()
                        };
                        a.updated_at = "now".into();
                        a.last_activity_ms = now_epoch_ms();
                    }
                }
            });
            self.mark_cache_dirty();
            let Some(core) = core_io::core() else {
                self.agents.update(|list| {
                    for a in list.iter_mut() {
                        if a.id == target_id {
                            a.status = previous_status;
                            a.summary = previous_summary.clone();
                            a.updated_at = previous_updated.clone();
                            a.last_activity_ms = previous_activity;
                            a.blocked_prompt = previous_prompt.clone();
                        }
                    }
                });
                self.show_toast("核心不可用，无法发送审批");
                return;
            };
            let id_for_apply = target_id.clone();
            let host_for_err = host_id.clone();
            let host_epoch = self.host_epoch(&host_id);
            let work = move || -> Result<(), String> {
                let client = core.hc_client_for(Some(&host_id))?;
                client.keys_then_enter(&address, if allow { "y" } else { "n" })?;
                Ok(())
            };
            self.run_background(work, move |st, result| match result {
                Ok(()) => {
                    st.show_toast(if allow {
                        "已发送允许 (y)"
                    } else {
                        "已发送拒绝 (n)"
                    });
                    st.refresh_live_agent(&id_for_apply, false);
                }
                Err(err) => {
                    st.agents.update(|list| {
                        for a in list.iter_mut() {
                            if a.id == id_for_apply {
                                a.status = previous_status;
                                a.summary = previous_summary.clone();
                                a.updated_at = previous_updated.clone();
                                a.last_activity_ms = previous_activity;
                                a.blocked_prompt = previous_prompt.clone();
                            }
                        }
                    });
                    st.show_toast(format!("发送审批失败：{err}"));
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
        let n = self.next_seq();
        let text = if allow {
            "已通过 hc terminal.keys 发送 `y` + Enter，正在执行 `git push origin main`…".to_owned()
        } else {
            "已通过 hc terminal.keys 发送 `n` + Enter，已取消操作。".to_owned()
        };
        let term_text = if allow {
            "y -> git push origin main ... ok".to_owned()
        } else {
            "n -> cancelled".to_owned()
        };
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == target_id {
                    a.status = if allow {
                        AgentStatus::Working
                    } else {
                        AgentStatus::Idle
                    };
                    a.blocked_prompt = None;
                    a.summary = if allow {
                        "已允许执行，正在继续…".into()
                    } else {
                        "已拒绝操作".into()
                    };
                    a.updated_at = "now".into();
                    a.last_activity_ms = now_epoch_ms();
                    a.chat.push(ChatItem::Assistant {
                        id: format!("ap-{n}"),
                        text: text.clone(),
                    });
                    a.terminal.push(TermLine {
                        text: term_text.clone(),
                        tone: if allow { TermTone::Green } else { TermTone::Amber },
                    });
                }
            }
        });
        self.show_toast(if allow {
            "已发送允许 (y)"
        } else {
            "已发送拒绝 (n)"
        });
    }

}
