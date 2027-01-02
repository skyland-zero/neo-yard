//! Navigation, shared active-session sync, tab actions, and remote session creation.

use super::*;

impl AppState {
    pub fn open_agent(&self, id: &str, mode: PanelMode) {
        let cur = self.active_tab.get_untracked();
        if let Some(main) = MainTab::from_mobile(cur) {
            self.last_main_tab.set(main);
        }
        self.close_terminal_session();
        self.stop_transcript_watch();
        self.clear_terminal_line_draft();
        self.terminal_compose_open.set(false);
        self.detail_drawer_open.set(false);
        self.detail_drawer_item.set(None);
        self.active_agent_id.set(id.to_owned());
        self.panel_mode.set(mode);
        *self.chat_anim_agent.borrow_mut() = id.to_owned();
        self.chat_anim_seen.borrow_mut().clear();
        self.active_tab.set(MobileTab::Agent);
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == id {
                    a.seen_turn = a.turn;
                    if a.status == AgentStatus::Done {
                        a.status = AgentStatus::Idle;
                    }
                }
            }
        });
        self.mark_cache_dirty();
        let is_live = self
            .agents
            .get_untracked()
            .iter()
            .find(|a| a.id == id)
            .is_some_and(|a| a.is_live);
        if is_live {
            self.hydrate_cached_session(id);
            self.refresh_live_agent(id, true);
            self.start_live_poll(id);
            self.start_transcript_watch(id);
            self.resolve_context_window_for_agent(id);
            if mode == PanelMode::Terminal {
                self.request_terminal_sync();
            }
            self.publish_shared_active(id);
        } else {
            self.stop_live_poll();
            self.stop_transcript_watch();
        }
    }

    /// Pick the live session carrying the highest shared `neo-yard.active` stamp.
    pub(super) fn shared_active_candidate(
        &self,
    ) -> Option<(String, String, yard_core::tab_sync::ActiveStamp)> {
        let list = self.agents.with_untracked(|agents| {
            agents
                .iter()
                .filter(|a| a.is_live && !a.stale && a.active_seq > 0)
                .filter_map(|a| {
                    let address = a
                        .terminal_address
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())?;
                    Some((
                        a.id.clone(),
                        address.to_owned(),
                        yard_core::tab_sync::ActiveStamp::new(a.active_seq, a.active_client.clone()),
                    ))
                })
                .collect::<Vec<_>>()
        });
        list.into_iter().max_by(|a, b| {
            (
                a.2.seq,
                a.2.client.as_str(),
                a.1.as_str(),
                a.0.as_str(),
            )
                .cmp(&(
                    b.2.seq,
                    b.2.client.as_str(),
                    b.1.as_str(),
                    b.0.as_str(),
                ))
        })
    }

    /// Publish a local session switch to herdr-core (`neo-yard.active`).
    fn publish_shared_active(&self, agent_id: &str) {
        if self.active_sync.borrow().suppress_publish {
            return;
        }
        let Some(agent) = self.agents.with_untracked(|list| {
            list.iter()
                .find(|a| a.id == agent_id)
                .map(AgentSession::runtime_clone)
        }) else {
            return;
        };
        if !agent.is_live || agent.stale {
            return;
        }
        let Some((host_id, address)) = live_target(&agent) else {
            return;
        };
        let Some(core) = core_io::core() else {
            return;
        };
        let max_seq = self.agents.with_untracked(|list| {
            list.iter().map(|a| a.active_seq).max().unwrap_or(0)
        });
        let pending_seq = self
            .active_sync
            .borrow()
            .pending
            .as_ref()
            .map(|(_, stamp, _)| stamp.seq)
            .unwrap_or(0);
        let seq = max_seq.max(pending_seq).saturating_add(1);
        let stamp = yard_core::tab_sync::ActiveStamp::new(
            seq,
            yard_core::tab_sync::ACTIVE_CLIENT_MOBILE,
        );
        self.active_sync.borrow_mut().pending =
            Some((address.clone(), stamp.clone(), Instant::now()));
        let active_client = stamp.client.clone();
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == agent_id {
                    a.active_seq = seq;
                    a.active_client = active_client.clone();
                }
            }
        });
        let host_work = host_id;
        let addr_work = address.clone();
        let stamp_value = stamp.encode();
        let st = self.clone();
        self.spawn_app(async move {
            let res = blocking(move || -> Result<(), String> {
                let client = core.hc_client_for(Some(&host_work))?;
                client.set_label(
                    &addr_work,
                    yard_core::tab_sync::ACTIVE_LABEL,
                    &stamp_value,
                )?;
                Ok(())
            })
            .await;
            if !matches!(res, Ok(Ok(()))) {
                let mut sync = st.active_sync.borrow_mut();
                if sync
                    .pending
                    .as_ref()
                    .is_some_and(|(a, s, _)| a == &address && s == &stamp)
                {
                    sync.pending = None;
                }
            }
        });
    }

    /// Follow a newer shared active session from another client (desktop or
    /// herdr-app) when the phone's session panel is visible.
    pub(super) fn reconcile_shared_active(&self) {
        let Some((agent_id, address, stamp)) = self.shared_active_candidate() else {
            return;
        };
        {
            let mut sync = self.active_sync.borrow_mut();
            if let Some((pending_addr, pending_stamp, at)) = sync.pending.clone() {
                let candidate_rank = (stamp.seq, stamp.client.as_str());
                let pending_rank = (pending_stamp.seq, pending_stamp.client.as_str());
                if pending_addr == address && candidate_rank >= pending_rank {
                    sync.pending = None;
                    sync.last_remote = Some((address.clone(), stamp.clone()));
                    return;
                }
                if candidate_rank > pending_rank {
                    // Another client's newer write won the race.
                    sync.pending = None;
                } else if at.elapsed() < Duration::from_secs(8) {
                    return;
                } else {
                    sync.pending = None;
                }
            }
            if !self.agent_panel_active() {
                return;
            }
            if sync
                .last_remote
                .as_ref()
                .is_some_and(|(a, s)| a == &address && s == &stamp)
            {
                return;
            }
            if let Some((_, prev)) = &sync.last_remote {
                let prev_rank = (prev.seq, prev.client.as_str());
                let candidate_rank = (stamp.seq, stamp.client.as_str());
                if candidate_rank <= prev_rank {
                    // Ignore fallback to an older label after the newer session closed.
                    sync.last_remote = Some((address.clone(), stamp.clone()));
                    return;
                }
            }
            sync.last_remote = Some((address.clone(), stamp.clone()));
        }
        if self.active_agent_id.get_untracked() == agent_id
            && self.active_tab.get_untracked() == MobileTab::Agent
        {
            return;
        }
        let mode = self.panel_mode.get_untracked();
        self.active_sync.borrow_mut().suppress_publish = true;
        self.open_agent(&agent_id, mode);
        self.active_sync.borrow_mut().suppress_publish = false;
    }

    pub fn exit_agent(&self) {
        if self.runtime_available {
            dismiss_keyboard();
        }
        if !self.agent_always_visible() {
            self.stop_live_poll();
            self.stop_transcript_watch();
            self.close_terminal_session();
            self.terminal_compose_open.set(false);
        }
        self.active_tab.set(self.last_main_tab.get_untracked().to_mobile());
    }

    pub fn switch_main_tab(&self, tab: MainTab) {
        if self.runtime_available {
            dismiss_keyboard();
        }
        // On tablet the AgentPanel stays visible beside the sidebar; switching
        // sidebar tabs must not tear down its poll/terminal stream.
        if !self.agent_always_visible() {
            self.stop_live_poll();
            self.stop_transcript_watch();
            self.close_terminal_session();
            self.terminal_compose_open.set(false);
        }
        if tab != MainTab::Inbox && self.inbox_more_open.get_untracked() {
            self.inbox_more_open.set(false);
        }
        self.last_main_tab.set(tab);
        self.active_tab.set(tab.to_mobile());
    }

    pub fn set_panel_mode(&self, mode: PanelMode) {
        if self.panel_mode.get_untracked() == mode {
            return;
        }
        // Switching between Chat and Terminal must not leave the IME up over
        // the pane that just appeared.
        if self.runtime_available {
            dismiss_keyboard();
        }
        let motion = self.motion_mode.get_untracked();
        if motion_enabled(motion) {
            let tr = LayoutTransition::spring(spring_for(motion, "snappy"));
            animate_layout(LayoutAnimation {
                create: None,
                update: Some(tr),
                delete: None,
            });
        }
        self.panel_mode.set(mode);
        // Refresh on both switches: entering Chat should immediately pick up a
        // transcript file that appeared while the Terminal pane was visible.
        if let Some(agent) = self.active_agent.get_untracked()
            && agent.is_live
        {
            self.refresh_live_agent(&agent.id, false);
        }
        if mode == PanelMode::Terminal {
            self.request_terminal_sync();
        } else {
            self.terminal_compose_open.set(false);
            self.close_terminal_session();
        }
    }


    /// Connected persisted hosts eligible for creating new remote sessions.
    pub fn online_real_machines(&self) -> Vec<Machine> {
        self.machines
            .get_untracked()
            .into_iter()
            .filter(|m| m.saved && m.online && !m.connecting)
            .collect()
    }

    /// Switch to a sibling tab inside the active project while preserving the
    /// current `panel_mode` (Chat stays Chat, Terminal stays Terminal).
    pub fn switch_project_tab(&self, id: &str) {
        if self.active_agent_id.get_untracked() == id
            && self.active_tab.get_untracked() == MobileTab::Agent
        {
            return;
        }
        let mode = self.panel_mode.get_untracked();
        self.open_agent(id, mode);
    }

    /// Copy a live session's herdr-core terminal address to the clipboard.
    pub fn copy_agent_address(&self, id: &str) {
        let Some(agent) = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == id).map(AgentSession::runtime_clone))
        else {
            return;
        };
        let Some((_, address)) = live_target(&agent) else {
            self.show_toast("当前会话没有终端地址");
            return;
        };
        let _ = set_clipboard_text(address);
        self.show_toast("已复制会话地址");
    }

    /// Open the Tab Actions sheet (rename / detach / close+kill) for `id`.
    pub fn open_tab_actions(&self, id: &str) {
        let existing = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == id).map(AgentSession::runtime_clone));
        let Some(agent) = existing else {
            return;
        };
        let initial = agent.custom_tab_title.unwrap_or_default();
        self.tab_action_agent_id.set(id.to_owned());
        self.tab_action_title.set(initial);
        self.tab_action_open.set(true);
    }

    pub fn save_tab_rename(&self) {
        let id = self.tab_action_agent_id.get_untracked();
        let next = self.tab_action_title.get_untracked().trim().to_owned();
        self.apply_tab_rename(&id, &next);
    }

    pub fn reset_tab_rename(&self) {
        let id = self.tab_action_agent_id.get_untracked();
        self.tab_action_title.set(String::new());
        self.apply_tab_rename(&id, "");
    }

    fn apply_tab_rename(&self, id: &str, raw_name: &str) {
        let name = raw_name.trim().to_owned();
        let Some(agent) = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == id).map(AgentSession::runtime_clone))
        else {
            self.tab_action_open.set(false);
            return;
        };
        if !self.session_is_writable(&agent) {
            return;
        }
        let prev_custom = agent.custom_tab_title.clone();
        let prev_title = agent.title.clone();
        let fallback_title = if name.is_empty() {
            agent
                .app_hint
                .as_deref()
                .or(agent.terminal_address.as_deref())
                .unwrap_or("shell")
                .to_owned()
        } else {
            name.clone()
        };
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == id {
                    a.custom_tab_title = (!name.is_empty()).then(|| name.clone());
                    a.title = fallback_title.clone();
                }
            }
        });
        self.tab_action_open.set(false);
        self.mark_cache_dirty();
        let Some((host_id, address)) = live_target(&agent) else {
            self.show_toast(if name.is_empty() {
                "已恢复自动标题"
            } else {
                "已重命名 Tab"
            });
            return;
        };
        let Some(core) = core_io::core() else {
            return;
        };
        let id_owned = id.to_owned();
        let label_value = name.clone();
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_id))?;
            client.set_label(
                &address,
                yard_core::tab_sync::TAB_TITLE_LABEL,
                &label_value,
            )?;
            Ok(())
        };
        let toast_ok = if name.is_empty() {
            "已恢复自动标题并同步"
        } else {
            "已重命名并同步"
        };
        self.run_background(work, move |st, res| match res {
            Ok(()) => st.show_toast(toast_ok),
            Err(err) => {
                st.agents.update(|list| {
                    for a in list.iter_mut() {
                        if a.id == id_owned {
                            a.custom_tab_title = prev_custom.clone();
                            a.title = prev_title.clone();
                        }
                    }
                });
                st.show_toast(format!("同步重命名失败：{err}"));
            }
        });
    }

    /// Close a tab synced with desktop: always sets `neo-yard.tab = "0"`, and
    /// kills the remote process when `kill_process` is true.
    pub fn close_tab_session(&self, id: &str, kill_process: bool) {
        let Some(agent) = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == id).map(AgentSession::runtime_clone))
        else {
            return;
        };
        if !self.session_is_writable(&agent) {
            return;
        }
        let siblings: Vec<AgentSession> = self.agents.with_untracked(|list| {
            project_tabs_for_session(list, &agent)
                .into_iter()
                .filter(|t| t.id != id)
                .collect()
        });
        let was_active = self.active_agent_id.get_untracked() == id;
        let removed_backup = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == id).cloned());
        if was_active {
            self.close_terminal_session();
            self.stop_transcript_watch();
            self.stop_live_poll();
        }
        self.agents.update(|list| list.retain(|a| a.id != id));
        if let Some(host_id) = agent.machine_id.as_deref() {
            let hid = host_id.to_owned();
            self.machines.update(|list| {
                for m in list.iter_mut() {
                    if m.id == hid {
                        m.active_agents = m.active_agents.saturating_sub(1);
                    }
                }
            });
        }
        self.mark_cache_dirty();
        if was_active {
            if let Some(next) = siblings.first() {
                let mode = self.panel_mode.get_untracked();
                self.open_agent(&next.id, mode);
            } else {
                self.exit_agent();
            }
        }

        let Some((host_id, address)) = live_target(&agent) else {
            self.show_toast(if kill_process {
                "已关闭并结束会话"
            } else {
                "已移出 Tab"
            });
            return;
        };
        let Some(core) = core_io::core() else {
            return;
        };
        let host_for_sync = host_id.clone();
        let host_epoch = self.host_epoch(&host_id);
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_id))?;
            let label_res = client.label(
                &address,
                serde_json::json!({
                    yard_core::tab_sync::TAB_LABEL: yard_core::tab_sync::TAB_CLOSED,
                    yard_core::tab_sync::ACTIVE_LABEL: "",
                }),
            );
            if kill_process {
                client.kill(&address)?;
            } else {
                label_res?;
            }
            Ok(())
        };
        let toast_ok = if kill_process {
            "已关闭并结束进程（双端同步）"
        } else {
            "已移出 Tab（后台保留，双端同步）"
        };
        self.run_background(work, move |st, res| match res {
            Ok(()) => st.show_toast(toast_ok),
            Err(err) => {
                if let Some(backup) = removed_backup.clone() {
                    st.agents.update(|list| {
                        if !list.iter().any(|a| a.id == backup.id) {
                            list.insert(0, backup);
                        }
                    });
                }
                if is_ssh_transport_lost_error(&err)
                    && st.epoch_is_current(&host_for_sync, host_epoch)
                {
                    st.handle_host_transport_loss(&host_for_sync, &err, false);
                } else {
                    st.sync_host_sessions_impl(&host_for_sync, false);
                }
                st.show_toast(format!("关闭 Tab 失败：{err}"));
            }
        });
    }

    /// Unique non-empty working directories observed on live sessions for `host_id`.
    pub fn recent_cwds_for_host(&self, host_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        for a in self.agents.get_untracked() {
            if a.is_live && a.machine_id.as_deref() == Some(host_id) {
                for candidate in [a.project_cwd.as_deref(), Some(a.cwd.as_str())]
                    .into_iter()
                    .flatten()
                {
                    let cwd = candidate.trim();
                    if !cwd.is_empty() && !out.iter().any(|existing: &String| existing == cwd) {
                        out.push(cwd.to_owned());
                    }
                }
            }
        }
        out
    }

    /// Open the New Session sheet preselecting the active session's project
    /// `(host_id, project_cwd, project_meta)` so the new tab syncs cleanly into
    /// the same desktop project.
    pub fn open_new_session_for_active_project(&self) {
        let Some(agent) = self.active_agent.get_untracked() else {
            self.open_new_session(None);
            return;
        };
        let cwd = agent
            .project_cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| agent.cwd.trim())
            .to_owned();
        let meta = if !cwd.is_empty() {
            let name = agent
                .project_name
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    cwd.trim_end_matches(['/', '\\'])
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or(&cwd)
                        .to_owned()
                });
            let accent = agent
                .project_accent
                .clone()
                .unwrap_or_else(|| "blue".to_owned());
            Some(yard_core::tab_sync::TabProjectMeta::normalized(
                &cwd,
                &name,
                &agent.project_badge,
                &accent,
            ))
        } else {
            None
        };
        self.open_new_session_with_project(agent.machine_id.as_deref(), &cwd, meta);
    }

    /// Open the New Session sheet preselecting `host_id`, or the active/first
    /// online real host. When no real host is online, guide the user to Add Host.
    pub fn open_new_session(&self, host_id: Option<&str>) {
        self.open_new_session_with_project(host_id, "", None);
    }

    fn open_new_session_with_project(
        &self,
        host_id: Option<&str>,
        preset_cwd: &str,
        preset_meta: Option<yard_core::tab_sync::TabProjectMeta>,
    ) {
        let online = self.online_real_machines();
        if online.is_empty() {
            self.add_host_open.set(true);
            self.show_toast("请先添加并连接一台 SSH 主机");
            return;
        }
        let chosen = host_id
            .and_then(|id| online.iter().find(|m| m.id == id))
            .or_else(|| {
                self.active_agent
                    .get_untracked()
                    .and_then(|a| a.machine_id)
                    .and_then(|mid| online.iter().find(|m| m.id == mid))
            })
            .or_else(|| {
                let prev = self.new_session_host_id.get_untracked();
                online.iter().find(|m| m.id == prev)
            })
            .unwrap_or(&online[0])
            .id
            .clone();
        self.new_session_dir_picker_open.set(false);
        self.new_session_cwd.set(preset_cwd.to_owned());
        self.new_session_project.set(preset_meta);
        self.select_new_session_host(&chosen);
        self.new_session_open.set(true);
    }

    pub fn select_new_session_host(&self, host_id: &str) {
        self.new_session_host_id.set(host_id.to_owned());
        self.probe_host_agents(host_id);
        self.fetch_host_templates(host_id);
    }

    /// Background probe for installed Agent CLIs (`claude`, `codex`, `pi`,
    /// `opencode`, `agy`, ...) on `host_id`.
    pub fn probe_host_agents(&self, host_id: &str) {
        let Some(core) = core_io::core() else {
            return;
        };
        if self.agents_probing_host.get_untracked().as_deref() == Some(host_id) {
            return;
        }
        self.agents_probing_host.set(Some(host_id.to_owned()));
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let host_cleanup = host_id.to_owned();
        let work = move || core.probe_agents(Some(&host_work));
        self.run_background_guarded(
            work,
            move |st| {
                if st.agents_probing_host.get_untracked().as_deref() == Some(host_cleanup.as_str()) {
                    st.agents_probing_host.set(None);
                }
            },
            move |st, res| {
            if st.agents_probing_host.get_untracked().as_deref() == Some(host_apply.as_str()) {
                st.agents_probing_host.set(None);
            }
            match res {
                Ok(list) => {
                    st.detected_agents_by_host.update(|map| {
                        map.insert(host_apply.clone(), list);
                    });
                    st.agents_probe_error_by_host.update(|map| {
                        map.remove(&host_apply);
                    });
                }
                Err(err) => {
                    st.agents_probe_error_by_host.update(|map| {
                        map.insert(host_apply, err);
                    });
                }
            }
            },
        );
    }

    /// Fetch `hc` `templates.list` for `host_id`.
    pub fn fetch_host_templates(&self, host_id: &str) {
        let Some(core) = core_io::core() else {
            return;
        };
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let work = move || core.list_templates(Some(&host_work));
        self.run_background(work, move |st, res| {
            if let Ok(value) = res {
                let items: Vec<(String, String)> = value
                    .get("templates")
                    .and_then(serde_json::Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| {
                                let name = item.get("name")?.as_str()?.trim();
                                if name.is_empty() {
                                    return None;
                                }
                                let desc = item
                                    .get("description")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or_default()
                                    .trim()
                                    .to_owned();
                                Some((name.to_owned(), desc))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                st.templates_by_host.update(|map| {
                    map.insert(host_apply, items);
                });
            }
        });
    }

    /// Create a remote terminal, agent CLI or `hc` template session via `hc terminal.run`.
    #[allow(clippy::too_many_arguments)]
    pub fn create_remote_session(
        &self,
        host_id: &str,
        argv: Vec<String>,
        line: Option<String>,
        cwd: Option<String>,
        name: Option<String>,
        keep: bool,
        display_label: &str,
        open_terminal: bool,
        is_template: bool,
    ) {
        let Some(core) = core_io::core() else {
            self.show_toast("核心不可用，无法创建远端会话");
            return;
        };
        let machine = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id && m.saved && m.online);
        let Some(machine) = machine else {
            self.show_toast("目标主机已离线，请先重连");
            return;
        };
        let machine_name = machine.name.clone();
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let label_owned = display_label.to_owned();
        let is_shell = open_terminal;
        let raw_argv = argv;
        let cwd_spec = cwd.clone().filter(|s| !s.trim().is_empty());
        let name_spec = name.filter(|s| !s.trim().is_empty());
        let argv_for_apply = raw_argv.clone();
        // Resolve owning project metadata so desktop auto-adopts the new tab
        // into the exact same project (and never drops it into the wrong one).
        let project_meta: Option<yard_core::tab_sync::TabProjectMeta> = {
            let preset = self.new_session_project.get_untracked();
            let norm_cwd = cwd_spec
                .as_deref()
                .map(yard_core::tab_sync::project_key_for_compare)
                .unwrap_or_default();
            if let Some(p) = preset
                && !norm_cwd.is_empty()
                && yard_core::tab_sync::project_key_for_compare(&p.cwd) == norm_cwd
            {
                Some(p)
            } else if let Some(ref cwd_val) = cwd_spec {
                self.agents
                    .with_untracked(|list| {
                        list.iter()
                            .find(|a| {
                                a.is_live
                                    && a.machine_id.as_deref() == Some(host_id)
                                    && project_group_key(a).as_deref() == Some(norm_cwd.as_str())
                            })
                            .map(|a| {
                                let name = a
                                    .project_name
                                    .clone()
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or_else(|| {
                                        cwd_val
                                            .trim_end_matches(['/', '\\'])
                                            .rsplit(['/', '\\'])
                                            .next()
                                            .unwrap_or(cwd_val)
                                            .to_owned()
                                    });
                                yard_core::tab_sync::TabProjectMeta::normalized(
                                    cwd_val,
                                    &name,
                                    &a.project_badge,
                                    a.project_accent.as_deref().unwrap_or("blue"),
                                )
                            })
                    })
                    .or_else(|| {
                        let name = cwd_val
                            .trim_end_matches(['/', '\\'])
                            .rsplit(['/', '\\'])
                            .next()
                            .unwrap_or(cwd_val)
                            .to_owned();
                        let code = core_io::project_badge_from_cwd(cwd_val);
                        Some(yard_core::tab_sync::TabProjectMeta::normalized(
                            cwd_val, &name, &code, "blue",
                        ))
                    })
            } else {
                None
            }
        };

        self.show_toast(format!("正在在 {machine_name} 启动 {label_owned}…"));
        let work = move || {
            let is_win = core.is_windows_host(Some(&host_work));
            let launch_argv = if !raw_argv.is_empty()
                && line.is_none()
                && !is_shell
                && !is_template
                && !is_win
            {
                yard_core::programs::remote_launch_posix_argv(&raw_argv)
            } else {
                raw_argv
            };
            let labels = match project_meta {
                Some(meta) => {
                    let space = core.herdr_space_id(Some(&host_work), &meta.cwd, &meta.name);
                    yard_core::tab_sync::with_herdr_space_label(
                        meta.build_labels("mobile", None, name_spec.as_deref(), false),
                        &space,
                    )
                }
                None => serde_json::json!({
                    yard_core::tab_sync::TAB_LABEL: yard_core::tab_sync::TAB_OPEN,
                    yard_core::tab_sync::SOURCE_LABEL: "mobile",
                }),
            };
            let spec = yard_hc::TerminalRunSpec {
                argv: launch_argv,
                line,
                cwd: cwd_spec,
                labels,
                on: None,
                size: Some((88, 34)),
                keep,
                display: None,
                name: name_spec,
                no_parent: true,
            };
            core.create_terminal(Some(&host_work), &spec)
        };
        self.run_background(work, move |st, result| match result {
            Ok(run_val) => {
                let address = run_val
                    .get("address")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                if address.is_empty() {
                    st.show_toast("远端返回空终端地址，请刷新会话重试");
                    return;
                }
                let resolved_cwd = run_val
                    .get("cwd")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .or(cwd)
                    .unwrap_or_default();
                let list_stub = serde_json::json!({ "terminals": [run_val] });
                let mut created =
                    core_io::map_hc_terminal_list(&host_apply, &machine_name, &list_stub);
                let session_id = if let Some(first) = created.pop() {
                    let mut s = first;
                    if !label_owned.is_empty() && s.title.trim().is_empty() {
                        s.title = label_owned.clone();
                    }
                    if !is_shell && s.app_hint.is_none() && !argv_for_apply.is_empty() {
                        s.app_hint = Some(argv_for_apply[0].clone());
                    }
                    if !resolved_cwd.is_empty() && s.cwd.is_empty() {
                        s.cwd = resolved_cwd.clone();
                    }
                    if s.created_at_ms == 0 {
                        s.created_at_ms = now_epoch_ms();
                    }
                    // Allow transcript_match polling to keep retrying as the
                    // freshly spawned agent writes its first .jsonl turn.
                    s.transcript_checked = false;
                    let sid = s.id.clone();
                    st.agents.update(|list| {
                        list.retain(|existing| existing.id != sid);
                        list.insert(0, s);
                    });
                    sid
                } else {
                    let sid = core_io::live_session_id(&host_apply, &address);
                    st.sync_host_sessions(&host_apply);
                    sid
                };
                st.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_apply {
                            m.active_agents = m.active_agents.saturating_add(1);
                        }
                    }
                });
                st.new_session_open.set(false);
                st.open_agent(
                    &session_id,
                    if is_shell {
                        PanelMode::Terminal
                    } else {
                        PanelMode::Chat
                    },
                );
                st.show_toast(format!("已在 {machine_name} 启动 {label_owned}"));
            }
            Err(err) => {
                st.show_toast(format_create_session_error(&err));
                if is_ssh_transport_lost_error(&err) {
                    st.handle_host_transport_loss(&host_apply, &err, false);
                }
            }
        });
    }

}
