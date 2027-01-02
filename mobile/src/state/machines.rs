//! SSH host CRUD, public key management, connect/disconnect, and network probes.

use super::*;

impl AppState {
    pub fn copy_pub_key(&self) {
        let key = self.device_pub_key.get_untracked();
        let _ = set_clipboard_text(key);
        self.show_toast("已复制本机 Ed25519 公钥");
    }

    pub fn request_regenerate_pub_key(&self) {
        self.regen_key_confirm_open.set(true);
    }

    pub fn confirm_regenerate_pub_key(&self) {
        self.regen_key_confirm_open.set(false);
        self.regenerate_pub_key();
    }

    pub fn regenerate_pub_key(&self) {
        if let Some(core) = core_io::core() {
            match core.regenerate_key(None) {
                Ok(info) => {
                    self.device_pub_key.set(info.public_key);
                    self.device_fingerprint.set(info.fingerprint);
                    self.show_toast("已重新生成 Ed25519 密钥对");
                }
                Err(err) => self.show_toast(format!("生成密钥失败：{err}")),
            }
        } else {
            self.show_toast("核心不可用：无法重新生成密钥");
        }
    }

    pub fn refresh_machines(&self) {
        let core = core_io::core();
        let old: HashMap<String, Machine> = self
            .machines
            .get_untracked()
            .into_iter()
            .map(|m| (m.id.clone(), m))
            .collect();
        let mut fresh = core_io::machines_with_core(core.as_deref());
        for m in &mut fresh {
            if m.saved
                && let Some(prev) = old.get(&m.id)
                && prev.saved
            {
                *m = prev.clone();
            }
        }
        self.machines.set(fresh);
    }

    pub fn add_host(&self, host: &str, port: u16, user: &str, alias: &str) -> bool {
        let clean_host = host.trim();
        if clean_host.is_empty() {
            self.show_toast("请输入 SSH 地址");
            return false;
        }
        let name = if alias.trim().is_empty() {
            default_host_name(clean_host)
        } else {
            alias.trim().to_owned()
        };
        let port = if port == 0 { 22 } else { port };
        let user = if user.trim().is_empty() {
            "root".to_owned()
        } else {
            user.trim().to_owned()
        };

        if self.core_status.core_available {
            if let Some(core) = core_io::core() {
                let cfg = HostConfig::new("", name.clone(), clean_host, port, user);
                match core.hosts_add(cfg) {
                    Ok(saved) => {
                        self.refresh_machines();
                        self.add_host_open.set(false);
                        let suffix = if self.core_status.persistent {
                            ""
                        } else {
                            " · 内存回退"
                        };
                        let saved_name = if saved.name.is_empty() {
                            saved.host.clone()
                        } else {
                            saved.name.clone()
                        };
                        let saved_id = saved.id.clone();
                        self.show_toast(format!("正在连接 {saved_name}{suffix}…"));
                        self.connect_and_sync_host(&saved_id);
                        return true;
                    }
                    Err(err) => {
                        self.show_toast(format!("添加主机失败：{err}"));
                        return false;
                    }
                }
            }
        }

        // Local preview fallback when the native core is unavailable.
        let n = self.next_seq();
        let id = format!("m-{n}");
        self.machines.update(|list| {
            list.insert(
                0,
                Machine {
                    id,
                    name: name.clone(),
                    host: clean_host.to_owned(),
                    port,
                    user,
                    online: true,
                    hc_version: "0.1.23".into(),
                    hc_outdated: false,
                    hc_updating: false,
                    agent_version: "v3".into(),
                    active_agents: 0,
                    latency_ms: Some(19),
                    last_error: None,
                    last_seen: "在线".into(),
                    fingerprint: "SHA256:t0fU8nEwH0sT3kEy2vEr1fI4eD9pA6x".into(),
                    saved: true,
                    connecting: false,
                    tofu_mismatch: None,
                },
            );
        });
        self.add_host_open.set(false);
        self.show_toast(format!("已添加主机 {name}（本地预览）"));
        true
    }

    /// Opens the rename sheet for a saved host, prefilled with its current name.
    pub fn open_rename_host(&self, id: &str) {
        let Some(m) = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id)
        else {
            return;
        };
        self.rename_host_id.set(m.id);
        self.rename_host_name.set(m.name);
        self.rename_host_host.set(m.host);
        self.rename_host_port.set(m.port.to_string());
        self.rename_host_user.set(m.user);
        self.rename_host_open.set(true);
    }

    /// Persists edited host info (name, SSH host, port, user) to `hosts.json`.
    /// Changing the endpoint drops the old connection/sessions and reconnects.
    pub fn save_host_rename(&self) {
        let id = self.rename_host_id.get_untracked();
        if id.trim().is_empty() {
            self.rename_host_open.set(false);
            return;
        }
        let Some(m) = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id)
        else {
            self.rename_host_open.set(false);
            return;
        };
        let raw_name = self.rename_host_name.get_untracked();
        let raw_host = self.rename_host_host.get_untracked();
        let raw_port = self.rename_host_port.get_untracked();
        let raw_user = self.rename_host_user.get_untracked();
        let host = raw_host.trim().to_owned();
        if host.is_empty() || host.chars().any(char::is_whitespace) {
            self.show_toast("请输入有效的 SSH 地址");
            return;
        }
        let port = match raw_port.trim() {
            "" => 22,
            value => match value.parse::<u16>() {
                Ok(port) if port > 0 => port,
                _ => {
                    self.show_toast("端口必须是 1 到 65535 的整数");
                    return;
                }
            },
        };
        let user = {
            let trimmed = raw_user.trim();
            if trimmed.is_empty() {
                "root".to_owned()
            } else {
                trimmed.to_owned()
            }
        };
        let trimmed_name = raw_name.trim();
        let new_name = if trimmed_name.is_empty() {
            default_host_name(&host)
        } else {
            trimmed_name.to_owned()
        };
        let endpoint_changed = host != m.host || port != m.port || user != m.user;
        let name_changed = new_name != m.name;
        if !endpoint_changed && !name_changed {
            self.rename_host_open.set(false);
            return;
        }
        let old_name = m.name.clone();
        let host_port_changed = host != m.host || port != m.port;
        let fingerprint = if host_port_changed {
            String::new()
        } else {
            m.fingerprint.clone()
        };

        if self.core_status.core_available
            && let Some(core) = core_io::core()
            && let Some(mut cfg) = core.hosts().get(&id)
        {
            cfg.name = new_name.clone();
            cfg.host = host.clone();
            cfg.port = port;
            cfg.user = user.clone();
            if host_port_changed {
                cfg.fingerprint.clear();
                core.clear_windows_host_cache(&id);
            }
            if let Err(err) = core.hosts().update(cfg) {
                self.show_toast(format!("保存主机信息失败：{err}"));
                return;
            }
        }

        let can_reconnect = endpoint_changed
            && m.saved
            && self.core_status.core_available;
        if endpoint_changed {
            self.bump_host_epoch(&id);
            self.event_versions.borrow_mut().remove(&id);
            self.event_loss_handled.borrow_mut().remove(&id);
            self.event_retry_at.borrow_mut().remove(&id);
            self.event_attach_attempts.borrow_mut().remove(&id);
            self.auto_paused.borrow_mut().remove(&id);
            self.remove_live_sessions_for_host(&id);
            if !can_reconnect
                && let Some(core) = core_io::core()
            {
                let id_bg = id.clone();
                if self.runtime_available {
                    self.spawn_app(async move {
                        let _ = blocking(move || core.disconnect_host(Some(&id_bg))).await;
                    });
                } else {
                    let _ = core.disconnect_host(Some(&id_bg));
                }
            }
        }

        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == id {
                    m.name = new_name.clone();
                    m.host = host.clone();
                    m.port = port;
                    m.user = user.clone();
                    if endpoint_changed {
                        m.online = false;
                        m.connecting = false;
                        m.active_agents = 0;
                        m.latency_ms = None;
                        m.tofu_mismatch = None;
                        m.fingerprint = fingerprint.clone();
                        m.last_error = Some("主机信息已修改".to_owned());
                        m.last_seen = "已修改".to_owned();
                    }
                }
            }
        });
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.machine_id.as_deref() == Some(id.as_str()) || a.machine_name == old_name {
                    a.machine_name = new_name.clone();
                }
            }
        });
        self.mark_cache_dirty();
        self.rename_host_open.set(false);
        if can_reconnect {
            self.show_toast(format!("已保存主机信息，正在重连 {new_name}…"));
            self.connect_and_sync_host(&id);
        } else if endpoint_changed {
            self.show_toast(format!("已保存主机信息：{new_name}"));
        } else {
            self.show_toast(format!("已保存主机信息：{new_name}"));
        }
    }

    pub fn delete_host(&self, id: &str) {
        let name = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id)
            .map(|m| m.name)
            .unwrap_or_else(|| id.to_owned());
        let saved = self
            .machines
            .get_untracked()
            .iter()
            .find(|m| m.id == id)
            .is_some_and(|m| m.saved);
        self.bump_host_epoch(id);
        // Pause auto-reconnect and clear retry state synchronously so the
        // supervisor cannot start a new connect during the async delete.
        self.auto_paused.borrow_mut().insert(id.to_owned());
        self.retry_at.borrow_mut().remove(id);
        self.last_sync.borrow_mut().remove(id);
        self.sync_fail_attempts.borrow_mut().remove(id);
        self.event_versions.borrow_mut().remove(id);
        self.event_loss_handled.borrow_mut().remove(id);
        self.event_retry_at.borrow_mut().remove(id);
        self.event_attach_attempts.borrow_mut().remove(id);
        if self.terminal_host_active(id) {
            self.exit_agent_terminal_only();
        }
        if saved && self.core_status.core_available {
            if let Some(core) = core_io::core() {
                let id_owned = id.to_owned();
                let name_for_apply = name.clone();
                let work = move || -> Result<bool, String> {
                    let _ = core.disconnect_host(Some(&id_owned));
                    core.hosts_remove(&id_owned)
                };
                let id_for_apply = id.to_owned();
                self.run_background(work, move |st, result| match result {
                    Ok(_) => {
                        st.remove_live_sessions_for_host(&id_for_apply);
                        st.auto_paused.borrow_mut().remove(&id_for_apply);
                        st.connect_attempts.borrow_mut().remove(&id_for_apply);
                        st.retry_at.borrow_mut().remove(&id_for_apply);
                        st.note_host_offline(&id_for_apply);
                        st.last_sync.borrow_mut().remove(&id_for_apply);
                        st.refresh_machines();
                        st.mark_cache_dirty();
                        st.show_toast(format!("已删除主机 {name_for_apply}"));
                    }
                    Err(err) => {
                        st.show_toast(format!("删除主机失败：{err}"));
                    }
                });
                return;
            }
        }
        self.machines.update(|list| list.retain(|m| m.id != id));
        self.remove_live_sessions_for_host(id);
        self.auto_paused.borrow_mut().remove(id);
        self.connect_attempts.borrow_mut().remove(id);
        self.retry_at.borrow_mut().remove(id);
        self.note_host_offline(id);
        self.clear_host_chat_syncing(id);
        self.last_sync.borrow_mut().remove(id);
        self.mark_cache_dirty();
        self.show_toast(format!("已移除主机 {name}"));
    }


    pub fn open_machine_actions(&self, id: &str) {
        self.machine_action_id.set(id.to_owned());
        self.machine_action_open.set(true);
    }


    pub fn update_machine_hc(&self, _id: &str) {
        // Remote `hc machine update` is not yet wired in `yard-mobile-core`;
        // refuse honestly instead of simulating a fake version upgrade.
        self.show_toast(self.t_untracked("machines.hcUpdateUnsupported"));
    }

    /// Real background SSH connect -> probe -> `terminal.list` sync flow.
    pub fn connect_and_sync_host(&self, host_id: &str) {
        self.connect_and_sync_host_inner(host_id, true);
    }

    pub(super) fn connect_and_sync_host_inner(&self, host_id: &str, announce: bool) {
        // A user-announced connect/reconnect is an explicit fresh intent; auto
        // reconnects may reuse an already-probed live SSH session.
        self.connect_and_sync_host_inner_with_fresh(host_id, announce, announce);
    }

    fn connect_and_sync_host_inner_with_fresh(
        &self,
        host_id: &str,
        announce: bool,
        force_fresh: bool,
    ) {
        let host_id = host_id.trim();
        if host_id.is_empty() {
            return;
        }
        if !self.network_online.get() && self.runtime_available {
            if announce {
                self.show_toast("当前网络已断开，联网后会自动重连");
            }
            return;
        }
        if self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host_id && m.connecting)
        {
            if announce {
                self.show_toast("正在连接中…");
            }
            return;
        }
        let Some(core) = core_io::core() else {
            if announce {
                self.show_toast("核心不可用，无法发起 SSH 连接");
            }
            return;
        };
        let Some(cfg) = core.hosts().get(host_id) else {
            if announce {
                self.show_toast(format!("主机 `{host_id}` 配置不存在"));
            }
            return;
        };
        if announce {
            self.auto_paused.borrow_mut().remove(host_id);
        }
        let machine_name = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id)
            .map(|m| m.name)
            .unwrap_or_else(|| {
                if cfg.name.is_empty() {
                    cfg.host.clone()
                } else {
                    cfg.name.clone()
                }
            });
        let epoch = self.bump_host_epoch(host_id);
        self.event_versions.borrow_mut().remove(host_id);
        self.event_loss_handled.borrow_mut().remove(host_id);
        self.event_retry_at.borrow_mut().remove(host_id);
        self.event_attach_attempts.borrow_mut().remove(host_id);
        if self.terminal_host_active(host_id) {
            let had_terminal = self.terminal_session.borrow().is_some()
                || self.terminal_target.borrow().is_some();
            if had_terminal || self.panel_mode.get_untracked() == PanelMode::Terminal {
                self.suspend_terminal_for_reconnect();
                if self.panel_mode.get_untracked() == PanelMode::Terminal {
                    self.terminal_status.set(TerminalStatus::Reconnecting);
                }
            }
        }
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == host_id {
                    m.connecting = true;
                    m.last_error = None;
                    m.tofu_mismatch = None;
                }
            }
        });
        if announce {
            self.show_toast(format!("正在连接 {machine_name}…"));
        }

        let active_prefetch = if self.agent_panel_active() {
            self.active_agent
                .get_untracked()
                .filter(|agent| {
                    agent.is_live
                        && agent.cache_hydrated
                        && agent
                            .machine_id
                            .as_deref()
                            .is_some_and(|id| id == host_id)
                })
                .and_then(|agent| {
                    let path = agent
                        .transcript_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|p| !p.is_empty())?
                        .to_owned();
                    if self.transcript_path_claimed_by_other(&agent.id, host_id, &path) {
                        return None;
                    }
                    Some(ActiveChatPrefetch {
                        agent_id: agent.id,
                        transcript_path: path,
                        transcript_cursor: agent.transcript_cursor,
                        transcript_started_ms: agent.transcript_started_ms,
                    })
                })
        } else {
            None
        };

        let host_id_owned = host_id.to_owned();
        let name_for_work = machine_name.clone();
        let host_for_work = host_id_owned.clone();
        let work = move || {
            connect_worker(
                core,
                &host_for_work,
                &name_for_work,
                epoch,
                force_fresh,
                active_prefetch,
            )
        };
        let host_for_apply = host_id_owned;
        let name_for_apply = machine_name;
        let host_for_cleanup = host_for_apply.clone();
        self.run_background_guarded(
            work,
            move |st| {
                // The connect worker panicked/cancelled: never leave
                // `connecting` stuck forever, otherwise the supervisor and
                // every manual retry skip this host until the app restarts.
                if !st.epoch_is_current(&host_for_cleanup, epoch) {
                    return;
                }
                if !st
                    .machines
                    .get_untracked()
                    .iter()
                    .any(|m| m.id == host_for_cleanup)
                {
                    return;
                }
                st.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_for_cleanup {
                            m.connecting = false;
                            m.online = false;
                            m.last_error = Some("连接任务异常退出，正在重试…".to_owned());
                        }
                    }
                });
                st.mark_host_sessions_stale(&host_for_cleanup, true);
                st.schedule_reconnect(&host_for_cleanup);
                st.mark_cache_dirty();
            },
            move |st, result| {
                st.apply_connect_result(
                    &host_for_apply,
                    &name_for_apply,
                    epoch,
                    result,
                    announce,
                );
            },
        );
    }

    pub fn reconnect_machine(&self, id: &str) {
        let machine = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id);
        let Some(machine) = machine else {
            return;
        };
        if machine.saved {
            if machine.connecting {
                // Explicit user retry while a connect is in flight: cancel the
                // stuck epoch, reset backoff and start a fresh attempt instead
                // of showing "正在连接中…" and doing nothing.
                self.bump_host_epoch(id);
                self.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == id {
                            m.connecting = false;
                        }
                    }
                });
                self.reset_reconnect(id);
                self.auto_paused.borrow_mut().remove(id);
            }
            self.connect_and_sync_host(id);
            return;
        }
        self.show_toast("请先添加并保存 SSH 主机");
    }

    pub fn disconnect_machine(&self, id: &str) {
        let Some(machine) = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id)
        else {
            return;
        };
        if !machine.saved {
            return;
        }
        let name = machine.name.clone();
        self.bump_host_epoch(id);
        self.event_versions.borrow_mut().remove(id);
        self.event_loss_handled.borrow_mut().remove(id);
        self.event_retry_at.borrow_mut().remove(id);
        self.event_attach_attempts.borrow_mut().remove(id);
        self.note_host_offline(id);
        self.clear_host_chat_syncing(id);
        if self.terminal_host_active(id) {
            self.close_terminal_session();
            self.terminal_status.set(TerminalStatus::Lost);
        }
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == id {
                    m.online = false;
                    m.connecting = false;
                    m.active_agents = 0;
                    m.latency_ms = None;
                    m.last_error = Some("已手动断开连接".to_owned());
                    m.last_seen = "已断开".to_owned();
                }
            }
        });
        if self
            .active_agent
            .get_untracked()
            .and_then(|a| a.machine_id)
            .as_deref()
            == Some(id)
        {
            self.stop_transcript_watch();
        }
        self.transcript_watch_supported.borrow_mut().remove(id);
        self.auto_paused.borrow_mut().insert(id.to_owned());
        self.retry_at.borrow_mut().remove(id);
        self.mark_host_sessions_stale(id, true);
        self.mark_cache_dirty();
        self.show_toast(format!("已断开 {name}"));
        if let Some(core) = core_io::core() {
            let id_owned = id.to_owned();
            self.run_background(
                move || {
                    let _ = core.disconnect_host(Some(&id_owned));
                },
                |_st, _| {},
            );
        }
    }

    /// Forget the stored TOFU fingerprint for a saved host and allow reconnecting.
    pub fn reset_machine_fingerprint(&self, id: &str) {
        let Some(machine) = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id)
        else {
            return;
        };
        let Some(core) = core_io::core() else {
            self.show_toast("核心不可用，无法重置主机指纹");
            return;
        };
        let host = machine.host.clone();
        let port = machine.port;
        let id_owned = id.to_owned();
        let work = move || -> Result<bool, String> {
            let removed = core.tofu_reset(&host, port)?;
            if let Some(mut cfg) = core.hosts().get(&id_owned) {
                cfg.fingerprint.clear();
                let _ = core.hosts().update(cfg);
            }
            Ok(removed)
        };
        let id_for_apply = id.to_owned();
        let name_for_apply = machine.name.clone();
        self.run_background(work, move |st, result| match result {
            Ok(_) => {
                st.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == id_for_apply {
                            m.tofu_mismatch = None;
                            m.last_error = Some("已重置主机指纹，点击「连接」重新验证".to_owned());
                            m.fingerprint = "待重新验证".to_owned();
                        }
                    }
                });
                st.auto_paused.borrow_mut().insert(id_for_apply.clone());
                st.mark_cache_dirty();
                st.show_toast(format!("已重置 {name_for_apply} 的主机指纹，请重新连接"));
            }
            Err(err) => {
                st.show_toast(format!("重置主机指纹失败：{err}"));
            }
        });
    }

    /// Schedule an environment update from the root lifecycle/network effect
    /// off the effect body (signal writes must not happen synchronously there).
    pub fn schedule_environment_update(
        &self,
        lifecycle: Lifecycle,
        online: bool,
        kind: NetworkKind,
        wake: u32,
    ) {
        let st = self.clone();
        if !self.runtime_available {
            st.apply_environment(lifecycle, online, kind, wake);
            return;
        }
        self.spawn_app(async move {
            timer(Duration::from_millis(0)).await;
            st.apply_environment(lifecycle, online, kind, wake);
        });
    }

    pub fn apply_environment(
        &self,
        lifecycle: Lifecycle,
        online: bool,
        kind: NetworkKind,
        wake: u32,
    ) {
        let prev_lifecycle = self.app_lifecycle.replace(lifecycle);
        self.app_active.set(lifecycle == Lifecycle::Active);
        let prev_online = self.network_online.replace(online);
        let prev_kind = self.network_kind.replace(kind);
        let prev_wake = self.last_wake_count.replace(wake);

        if lifecycle == Lifecycle::Background {
            if prev_lifecycle != Lifecycle::Background {
                self.cancel_pending_network_route();
                self.stop_live_poll();
                self.stop_transcript_watch();
                self.clear_all_chat_syncing();
                // Cancel in-flight live refresh guards so resuming can start
                // fresh polls even if an old worker is still blocked on a
                // black-holed socket.
                self.live_inflight.borrow_mut().clear();
                self.live_inflight_seq
                    .set(self.live_inflight_seq.get().wrapping_add(1));
                self.flush_cache_now();
                self.terminal_compose_open.set(false);
                // Preserve the terminal screen across background/foreground so
                // resuming shows the last frame instead of a blank reconnect.
                // Always suspend: this also invalidates an in-flight attach
                // before its callback can start the 60 Hz feed loop.
                self.suspend_terminal_for_reconnect();
                if self.panel_mode.get_untracked() == PanelMode::Terminal {
                    self.terminal_status.set(TerminalStatus::Reconnecting);
                }
                self.detach_all_events();
            }
            return;
        }
        if lifecycle != Lifecycle::Active {
            // Inactive (notification shade / system dialog): do NOT reconnect,
            // probe or cancel pending route changes. Remember network route
            // changes so returning to Active applies them instead of missing
            // the transition because `network_kind` was already overwritten.
            if online && (!prev_online || (prev_kind != NetworkKind::Unknown
                && kind != NetworkKind::Unknown
                && prev_kind != kind))
            {
                self.pending_network_route.set(Some(kind));
            }
            return;
        }
        if !online {
            self.cancel_pending_network_route();
            self.clear_all_chat_syncing();
            self.stop_live_poll();
            self.stop_transcript_watch();
            self.detach_all_events();
            // Stop the 60 Hz terminal feed and mark the terminal reconnecting;
            // keep the last screen instead of burning CPU on a dead socket.
            self.suspend_terminal_for_reconnect();
            if self.panel_mode.get_untracked() == PanelMode::Terminal {
                self.terminal_status.set(TerminalStatus::Reconnecting);
            }
            return;
        }
        let route_changed = prev_online
            && prev_kind != NetworkKind::Unknown
            && kind != NetworkKind::Unknown
            && prev_kind != kind;
        let restored = !prev_online && online;
        let foreground = prev_lifecycle == Lifecycle::Background;
        let woke = wake != prev_wake;
        let pending_route = self.pending_network_route.get();
        let route_pending = route_changed || restored || pending_route.is_some();
        let mut revalidated = false;
        if route_changed {
            self.schedule_network_route_change(kind, NETWORK_ROUTE_DEBOUNCE_MS);
        } else if restored {
            self.schedule_network_route_change(kind, NETWORK_RESTORE_DEBOUNCE_MS);
        } else if let Some(pending) = pending_route {
            self.schedule_network_route_change(pending, NETWORK_ROUTE_DEBOUNCE_MS);
        } else if foreground || woke {
            self.revalidate_after_resume();
            revalidated = true;
        }
        // Resuming from background while in Terminal mode should reattach.
        if foreground {
            // Returning from Android "Install unknown apps" settings: if the
            // user granted permission, launch the already-staged APK right away.
            if matches!(
                self.update_state.get_untracked(),
                UpdateState::PermissionRequired { .. }
            ) && crate::updater::can_request_package_installs()
            {
                self.install_staged_update();
            }
            if self.panel_mode.get_untracked() == PanelMode::Terminal && !route_pending {
                self.reset_terminal_failure();
                self.request_terminal_sync();
            }
            if self.agent_panel_active()
                && let Some(agent) = self.active_agent.get_untracked()
                && agent.is_live
            {
                let awaiting_probe = (revalidated || route_pending)
                    && self.core_status.core_available
                    && core_io::core().is_some();
                if awaiting_probe {
                    // Wait for `apply_host_probe_ok` / `apply_connect_result`
                    // to verify or rebuild the SSH transport before starting
                    // poll/watch, so dead pre-background sockets never clog
                    // `live_inflight` or trigger watch retry cooldowns.
                    if let Some(host_id) = agent.machine_id.as_deref()
                        && self.host_is_online(host_id)
                    {
                        self.mark_chat_syncing(&agent.id);
                    }
                } else {
                    self.start_live_poll(&agent.id);
                    self.start_transcript_watch(&agent.id);
                }
            }
        } else if prev_lifecycle != Lifecycle::Active && !route_pending {
            // Inactive -> Active: resume chat streaming that may have been
            // stopped while offline, without a reconnect/probe flash. When a
            // route change is pending, wait for the probe/connect to restore
            // poll/watch on the new route instead of touching the old socket.
            if self.agent_panel_active()
                && let Some(agent) = self.active_agent.get_untracked()
                && agent.is_live
            {
                self.start_live_poll(&agent.id);
                if self.transcript_watch_handle.borrow().is_none() {
                    self.start_transcript_watch(&agent.id);
                }
            }
        }
    }

    fn detach_all_events(&self) {
        self.event_versions.borrow_mut().clear();
        self.event_loss_handled.borrow_mut().clear();
        self.event_retry_at.borrow_mut().clear();
        self.event_attach_attempts.borrow_mut().clear();
        if let Some(core) = core_io::core() {
            for host in self.host_epochs.borrow().keys().cloned().collect::<Vec<_>>() {
                core.events_detach(Some(&host));
            }
        }
    }

    fn schedule_network_route_change(&self, kind: NetworkKind, delay_ms: u64) {
        let route_gen = self.network_route_gen.get().wrapping_add(1);
        self.network_route_gen.set(route_gen);
        self.pending_network_route.set(Some(kind));
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(delay_ms)).await;
            if st.network_route_gen.get() != route_gen
                || st.app_lifecycle.get() != Lifecycle::Active
                || !st.network_online.get()
                || st.network_kind.get() != kind
            {
                return;
            }
            st.apply_pending_network_route_change(kind, route_gen);
        });
    }

    fn cancel_pending_network_route(&self) {
        self.network_route_gen
            .set(self.network_route_gen.get().wrapping_add(1));
        self.pending_network_route.set(None);
    }

    /// Test helper: apply a debounced route change immediately.
    #[cfg(test)]
    pub(super) fn flush_pending_network_route_change(&self) {
        let Some(kind) = self.pending_network_route.get() else {
            return;
        };
        let route_gen = self.network_route_gen.get();
        if !self.network_online.get() {
            self.pending_network_route.set(None);
            return;
        }
        self.apply_pending_network_route_change(kind, route_gen);
    }

    fn apply_pending_network_route_change(&self, kind: NetworkKind, route_gen: u64) {
        if self.network_route_gen.get() != route_gen {
            return;
        }
        // Consume this generation so a duplicate timer can never re-run it.
        self.network_route_gen
            .set(route_gen.wrapping_add(1));
        self.pending_network_route.set(None);
        if !self.network_online.get() || self.network_kind.get() != kind {
            return;
        }
        let hosts: Vec<(String, bool, bool)> = self
            .machines
            .get_untracked()
            .into_iter()
            .filter(|m| m.saved && !self.auto_paused.borrow().contains(&m.id))
            .map(|m| (m.id, m.online, m.connecting))
            .collect();
        if hosts.is_empty() {
            return;
        }
        if !self.core_status.core_available || core_io::core().is_none() {
            self.reconnect_all_after_network_change();
            return;
        }
        for (id, online, connecting) in hosts {
            if online && !connecting {
                // Keep the SSH session when it still answers on the new route.
                self.probe_host_after_network_change(&id);
            } else if connecting {
                // An in-flight connect used the old route; restart it fresh.
                self.reconnect_host_for_network_change(&id);
            } else {
                self.reset_reconnect(&id);
                self.connect_and_sync_host_inner(&id, false);
            }
        }
    }

    fn probe_host_after_network_change(&self, host_id: &str) {
        self.probe_host_after_network_change_attempt(host_id, 0);
    }

    fn probe_host_after_network_change_attempt(&self, host_id: &str, attempt: u32) {
        if !self.core_status.core_available {
            self.reconnect_host_for_network_change(host_id);
            return;
        }
        let Some(core) = core_io::core() else {
            self.reconnect_host_for_network_change(host_id);
            return;
        };
        if !core.is_host_connected(host_id) {
            self.reconnect_host_for_network_change(host_id);
            return;
        }
        if !self.liveness_inflight.borrow_mut().insert(host_id.to_owned()) {
            return;
        }
        let epoch = self.host_epoch(host_id);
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
                    Err((HostFailureKind::Transport, _err)) => {
                        st.reconnect_host_for_network_change(&host_apply);
                    }
                    Err((HostFailureKind::Channel, err)) => {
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
                                        retry_st.probe_host_after_network_change_attempt(
                                            &retry_host,
                                            next_attempt,
                                        );
                                    }
                                });
                            } else {
                                st.probe_host_after_network_change_attempt(
                                    &host_apply,
                                    next_attempt,
                                );
                            }
                        } else {
                            let ssh_alive = core_io::core().is_some_and(|core| {
                                core.ping_host_transport(&host_apply, Duration::from_secs(3))
                                    .is_ok()
                            });
                            if ssh_alive {
                                st.apply_host_probe_ok(&host_apply, epoch);
                            } else {
                                let _ = err;
                                st.reconnect_host_for_network_change(&host_apply);
                            }
                        }
                    }
                }
            },
        );
    }

    fn prepare_host_reconnect_for_network_change(&self, id: &str) {
        self.bump_host_epoch(id);
        self.event_versions.borrow_mut().remove(id);
        self.event_loss_handled.borrow_mut().remove(id);
        self.event_retry_at.borrow_mut().remove(id);
        self.event_attach_attempts.borrow_mut().remove(id);
        self.reset_reconnect(id);
        self.note_host_offline(id);
        self.clear_host_chat_syncing(id);
        if self.terminal_host_active(id) {
            let had_terminal = self.terminal_session.borrow().is_some()
                || self.terminal_target.borrow().is_some();
            if had_terminal || self.panel_mode.get_untracked() == PanelMode::Terminal {
                self.suspend_terminal_for_reconnect();
                if self.panel_mode.get_untracked() == PanelMode::Terminal {
                    self.terminal_status.set(TerminalStatus::Reconnecting);
                }
            }
        }
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == id {
                    m.online = false;
                    m.connecting = false;
                    m.active_agents = 0;
                    m.latency_ms = None;
                    m.last_error = Some("网络已切换，正在重连…".to_owned());
                }
            }
        });
        self.mark_host_sessions_stale(id, true);
        self.mark_cache_dirty();
    }

    fn reconnect_host_for_network_change(&self, id: &str) {
        self.prepare_host_reconnect_for_network_change(id);
        self.connect_and_sync_host_inner_with_fresh(id, false, true);
    }

    fn reconnect_all_after_network_change(&self) {
        self.cancel_pending_network_route();
        let hosts: Vec<String> = self
            .machines
            .get_untracked()
            .into_iter()
            .filter(|m| m.saved && !self.auto_paused.borrow().contains(&m.id))
            .map(|m| m.id)
            .collect();
        if hosts.is_empty() {
            return;
        }
        for id in &hosts {
            self.prepare_host_reconnect_for_network_change(id);
        }
        for id in hosts {
            self.connect_and_sync_host_inner_with_fresh(&id, false, true);
        }
    }

}
