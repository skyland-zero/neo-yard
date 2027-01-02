use super::*;
    use nsh_core::element::{Runtime, create_root};

    /// Runs `f` with a live reactive root (NSH signals require one).
    fn with_state<R>(f: impl FnOnce(AppState) -> R) -> R {
        let rt = Runtime::default();
        let _entered = rt.enter();
        let (_owner, state) = create_root(AppState::test_new);
        f(state)
    }

    #[test]
    fn submit_composer_queues_or_steers_while_working() {
        with_state(|s| {
            let agent_id = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.saved)
                .map(|_| ())
                .and_then(|_| s.agents.get_untracked().into_iter().next())
                .map(|a| a.id)
                .unwrap_or_default();
            let id = if agent_id.is_empty() {
                s.agents
                    .get_untracked()
                    .into_iter()
                    .next()
                    .expect("preview agent")
                    .id
            } else {
                agent_id
            };
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == id {
                        a.status = AgentStatus::Working;
                        a.is_live = false;
                    }
                }
            });
            s.set_compose_send_mode(ComposeSendMode::Queue);
            s.set_active_compose_draft("follow up");
            s.submit_composer("follow up", false);
            assert!(s.active_compose_draft_now().is_empty());
            let queued = s
                .queued_prompts
                .get_untracked()
                .get(&id)
                .cloned()
                .unwrap_or_default();
            assert_eq!(queued.len(), 1);
            assert_eq!(queued[0].text, "follow up");
            let chat_len_before = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .map(|a| a.chat.len())
                .unwrap_or(0);

            // Long-press alternate action steers immediately instead of queueing.
            s.set_active_compose_draft("steer now");
            s.submit_composer("steer now", true);
            assert!(s.active_compose_draft_now().is_empty());
            assert_eq!(
                s.queued_prompts
                    .get_untracked()
                    .get(&id)
                    .map(Vec::len)
                    .unwrap_or(0),
                1
            );
            let chat_len_after = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .map(|a| a.chat.len())
                .unwrap_or(0);
            assert_eq!(chat_len_after, chat_len_before + 1);

            let prompt_id = s.queued_prompts.get_untracked()[&id][0].id.clone();
            s.remove_queued_prompt(&id, &prompt_id);
            assert!(s.queued_prompts.get_untracked().is_empty());
        });
    }

    #[test]
    fn rename_host_updates_machine_and_restores_default_when_empty() {
        with_state(|s| {
            let machine = s
                .machines
                .get_untracked()
                .into_iter()
                .next()
                .expect("machine");
            let id = machine.id.clone();
            s.open_rename_host(&id);
            assert!(s.rename_host_open.get_untracked());
            assert_eq!(s.rename_host_name.get_untracked(), machine.name);

            s.rename_host_name.set("开发机".to_owned());
            s.save_host_rename();
            assert!(!s.rename_host_open.get_untracked());
            let updated = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == id)
                .unwrap();
            assert_eq!(updated.name, "开发机");

            s.open_rename_host(&id);
            s.rename_host_name.set(String::new());
            s.save_host_rename();
            let restored = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == id)
                .unwrap();
            assert_eq!(restored.name, default_host_name(&machine.host));
        });
    }

    #[test]
    fn tab_actions_open_prefills_and_renames_demo_tab() {
        with_state(|s| {
            let id = s.agents.get_untracked()[0].id.clone();
            s.open_tab_actions(&id);
            assert!(s.tab_action_open.get_untracked());
            assert_eq!(s.tab_action_agent_id.get_untracked(), id);
            s.tab_action_title.set("我的标签".to_owned());
            s.save_tab_rename();
            assert!(!s.tab_action_open.get_untracked());
            let renamed = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .unwrap();
            assert_eq!(renamed.custom_tab_title.as_deref(), Some("我的标签"));
            assert_eq!(renamed.title, "我的标签");
        });
    }

    #[test]
    fn edit_host_updates_endpoint_and_validates_port() {
        with_state(|s| {
            let machine = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == "workpc")
                .expect("workpc");
            s.open_rename_host(&machine.id);
            assert_eq!(s.rename_host_host.get_untracked(), machine.host);
            assert_eq!(s.rename_host_port.get_untracked(), machine.port.to_string());
            assert_eq!(s.rename_host_user.get_untracked(), machine.user);

            s.rename_host_name.set("新开发机".to_owned());
            s.rename_host_host.set("new.example.com".to_owned());
            s.rename_host_port.set("2222".to_owned());
            s.rename_host_user.set("alice".to_owned());
            s.save_host_rename();
            assert!(!s.rename_host_open.get_untracked());
            let updated = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == "workpc")
                .unwrap();
            assert_eq!(updated.name, "新开发机");
            assert_eq!(updated.host, "new.example.com");
            assert_eq!(updated.port, 2222);
            assert_eq!(updated.user, "alice");

            s.open_rename_host(&machine.id);
            s.rename_host_port.set("0".to_owned());
            s.save_host_rename();
            assert!(s.rename_host_open.get_untracked());
            let unchanged = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == "workpc")
                .unwrap();
            assert_eq!(unchanged.port, 2222);
            s.rename_host_open.set(false);
        });
    }

    #[test]
    fn shared_active_candidate_uses_highest_stamp_and_ignores_demos() {
        with_state(|s| {
            let mut a = s.agents.get_untracked().into_iter().next().unwrap();
            a.id = "live:a".into();
            a.is_live = true;
            a.machine_id = Some("h1".into());
            a.terminal_address = Some("t1".into());
            a.active_seq = 3;
            a.active_client = "desktop".into();
            let mut b = a.clone();
            b.id = "live:b".into();
            b.terminal_address = Some("t2".into());
            b.active_seq = 7;
            b.active_client = "mobile".into();
            let mut demo = a.clone();
            demo.id = "demo".into();
            demo.is_live = false;
            demo.active_seq = 99;
            s.agents.set(vec![a, b, demo]);
            let (id, addr, stamp) = s.shared_active_candidate().unwrap();
            assert_eq!(id, "live:b");
            assert_eq!(addr, "t2");
            assert_eq!(stamp.seq, 7);
            assert_eq!(stamp.client, "mobile");
        });
    }

    #[test]
    fn shared_active_follows_remote_session_only_when_agent_panel_visible() {
        with_state(|s| {
            let mut a = s.agents.get_untracked().into_iter().next().unwrap();
            a.id = "live:a".into();
            a.is_live = true;
            a.machine_id = Some("h1".into());
            a.terminal_address = Some("t1".into());
            a.active_seq = 4;
            a.active_client = "desktop".into();
            s.agents.set(vec![a]);
            // Inbox is visible: do not yank the user into the agent panel.
            s.active_tab.set(MobileTab::Inbox);
            s.reconcile_shared_active();
            assert_eq!(s.active_agent_id.get_untracked(), "a1");

            // Agent panel is visible: follow the shared active session.
            s.active_tab.set(MobileTab::Agent);
            s.reconcile_shared_active();
            assert_eq!(s.active_agent_id.get_untracked(), "live:a");
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Agent);
        });
    }

    #[test]
    fn open_agent_exit_and_last_main_tab_transitions() {
        with_state(|s| {
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Inbox);
            s.switch_main_tab(MainTab::Code);
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Code);
            assert_eq!(s.last_main_tab.get_untracked(), MainTab::Code);

            s.open_agent("a2", PanelMode::Terminal);
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Agent);
            assert_eq!(s.active_agent_id.get_untracked(), "a2");
            assert_eq!(s.panel_mode.get_untracked(), PanelMode::Terminal);
            // Opening a done agent marks it seen and idle.
            let a2 = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == "a2")
                .unwrap();
            assert_eq!(a2.status, AgentStatus::Idle);
            assert_eq!(a2.seen_turn, a2.turn);

            s.exit_agent();
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Code);
            assert_eq!(s.last_main_tab.get_untracked(), MainTab::Code);
        });
    }

    #[test]
    fn drawer_approval_and_filter_state_transitions() {
        with_state(|s| {
            s.open_agent("a1", PanelMode::Chat);
            assert_eq!(
                s.active_agent
                    .get_untracked()
                    .and_then(|a| a.blocked_prompt)
                    .as_deref(),
                Some("执行 git push origin main？")
            );
            s.respond_approval(false);
            let agent = s.active_agent.get_untracked().unwrap();
            assert_eq!(agent.status, AgentStatus::Idle);
            assert!(agent.blocked_prompt.is_none());
            assert_eq!(agent.summary, "已拒绝操作");

            s.drawer_open.set(true);
            assert!(s.drawer_open.get_untracked());
            s.inbox_filter.set(InboxFilter::Done);
            assert_eq!(s.inbox_filter.get_untracked(), InboxFilter::Done);
        });
    }

    #[test]
    fn tool_detail_drawer_stays_in_agent_tab() {
        with_state(|s| {
            s.open_agent("a1", PanelMode::Chat);
            s.open_detail_tool(
                "tool-1".into(),
                "Edit".into(),
                "src/native/hc_updater.rs".into(),
                "updated".into(),
                ToolStatus::Done,
                Some((12, 3)),
                Some("hc_updater".into()),
                None,
                true,
            );
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Agent);
            assert!(s.detail_drawer_open.get_untracked());
            assert_eq!(
                s.detail_drawer_item.get_untracked().unwrap().tab,
                ToolDetailTab::Diff
            );
            s.set_detail_tab(ToolDetailTab::Output);
            assert_eq!(
                s.detail_drawer_item.get_untracked().unwrap().tab,
                ToolDetailTab::Output
            );

            s.open_detail_tool(
                "tool-2".into(),
                "Bash".into(),
                "cargo test".into(),
                "ok".into(),
                ToolStatus::Done,
                None,
                None,
                None,
                false,
            );
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Agent);
            assert_eq!(
                s.detail_drawer_item.get_untracked().unwrap().tab,
                ToolDetailTab::Output
            );
            s.close_detail_drawer();
            assert!(!s.detail_drawer_open.get_untracked());
        });
    }

    #[test]
    fn diff_stage_discard_and_commit_transitions() {
        with_state(|s| {
            assert_eq!(s.active_diff_file.get_untracked().unwrap().id, "hc_updater");
            s.toggle_stage_file("hc_updater");
            let f = s
                .changed_files
                .get_untracked()
                .into_iter()
                .find(|f| f.id == "hc_updater")
                .unwrap();
            assert!(f.staged);

            s.discard_file("overlays");
            assert!(!s
                .changed_files
                .get_untracked()
                .iter()
                .any(|f| f.id == "overlays"));

            assert!(!s.commit_staged("   "));
            assert!(s.commit_staged("feat(mobile): test"));
            assert!(!s.commit_open.get_untracked());
            // Staged files were removed; if all were removed the initial set resets.
            assert!(!s.changed_files.get_untracked().is_empty());
        });
    }

    #[test]
    fn ssh_target_input_parsing_updates_fields() {
        let rt = Runtime::default();
        let _entered = rt.enter();
        let (_owner, (address, port, username)) = create_root(|| {
            (
                signal("vps.example.com".to_owned()),
                signal("22".to_owned()),
                signal("root".to_owned()),
            )
        });
        apply_ssh_target_input(&address, &port, &username, "alice@example.com:2222");
        assert_eq!(address.get_untracked(), "example.com");
        assert_eq!(port.get_untracked(), "2222");
        assert_eq!(username.get_untracked(), "alice");

        let port2 = signal("2200".to_owned());
        apply_ssh_target_input(&address, &port2, &username, "bob@host.example");
        assert_eq!(address.get_untracked(), "host.example");
        assert_eq!(username.get_untracked(), "bob");
        assert_eq!(port2.get_untracked(), "2200");

        apply_ssh_target_input(&address, &port2, &username, "plain.example.com");
        assert_eq!(address.get_untracked(), "plain.example.com");
        assert_eq!(port2.get_untracked(), "2200");
    }

    #[test]
    fn short_pubkey_truncates_and_keeps_comment() {
        let short = short_pubkey(INITIAL_PUBKEY);
        assert!(short.ends_with(" yard@android"));
        assert!(short.starts_with("ssh-ed25519 AAAAC3Nz"));
        assert_eq!(short.chars().filter(|c| *c == '…').count(), 1);
    }

    #[test]
    fn counts_reflect_agents_and_machines() {
        with_state(|s| {
            let c = s.counts.get_untracked();
            assert_eq!(c.all, 5);
            assert_eq!(c.blocked, 1);
            assert_eq!(c.done, 1);
            assert_eq!(c.working, 2);
            assert_eq!(c.archived, 0);
            assert_eq!(c.online_machines, 2);
            assert_eq!(c.offline_machines, 1);
        });
    }

    #[test]
    fn counts_exclude_archived_sessions_and_track_archived_count() {
        with_state(|s| {
            let now = now_epoch_ms();
            let mut list = initial_agents();
            // a1 (Blocked) becomes archived by age (>7d); a3 (Working) becomes
            // archived because it is not a synced tab.
            list[0].last_activity_ms = now.saturating_sub(SESSION_ARCHIVE_AFTER_MS + 60_000);
            list[2].is_synced_tab = false;
            s.agents.set(list);

            let c = s.counts.get_untracked();
            assert_eq!(c.all, 3);
            assert_eq!(c.blocked, 0);
            assert_eq!(c.working, 1);
            assert_eq!(c.done, 1);
            assert_eq!(c.archived, 2);

            s.open_archived_page();
            assert!(s.inbox_more_open.get_untracked());
            s.switch_main_tab(MainTab::Code);
            assert!(!s.inbox_more_open.get_untracked());
        });
    }

    #[test]
    fn inbox_sessions_sort_by_activity_and_archive_after_seven_days() {
        let now = now_epoch_ms();
        let mut agents = initial_agents();
        agents[0].last_activity_ms = now.saturating_sub(60 * 60 * 1000);
        agents[1].last_activity_ms = now.saturating_sub(8 * 24 * 60 * 60 * 1000);
        agents[2].last_activity_ms = now;
        agents[3].last_activity_ms = now.saturating_sub(SESSION_ARCHIVE_AFTER_MS);
        agents[4].last_activity_ms = now.saturating_sub(30 * 24 * 60 * 60 * 1000);
        let (active, archived) = split_sessions_active_archived(agents, now);
        let active_ids: Vec<&str> = active.iter().map(|a| a.id.as_str()).collect();
        let archived_ids: Vec<&str> = archived.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(active_ids, vec!["a3", "a1", "a4"]);
        assert_eq!(archived_ids, vec!["a2", "a5"]);

        with_state(|s| {
            s.show_more_inbox();
            assert_eq!(
                s.inbox_visible_limit.get_untracked(),
                SESSION_PAGE_SIZE * 2
            );
            s.toggle_inbox_more();
            assert!(s.inbox_more_open.get_untracked());
            s.show_more_archived();
            assert_eq!(s.inbox_more_limit.get_untracked(), SESSION_PAGE_SIZE * 2);
            s.set_inbox_filter(InboxFilter::Done);
            assert_eq!(
                s.inbox_visible_limit.get_untracked(),
                SESSION_PAGE_SIZE
            );
            assert!(!s.inbox_more_open.get_untracked());
            assert_eq!(s.inbox_more_limit.get_untracked(), SESSION_PAGE_SIZE);
        });
    }

    #[test]
    fn production_build_starts_empty_without_mock_data() {
        let rt = Runtime::default();
        let _entered = rt.enter();
        let (_owner, s) = create_root(|| {
            let status = CoreStatus {
                core_available: false,
                persistent: false,
                key_path: None,
                storage_label: "test".into(),
                init_error: None,
            };
            AppState::build(
                None,
                status,
                INITIAL_PUBKEY.to_owned(),
                "SHA256:test".to_owned(),
                false,
                None,
            )
        });
        assert!(s.machines.get_untracked().is_empty());
        assert!(s.agents.get_untracked().is_empty());
        assert!(s.changed_files.get_untracked().is_empty());
        let c = s.counts.get_untracked();
        assert_eq!(c.all, 0);
        assert_eq!(c.online_machines, 0);
        assert_eq!(c.offline_machines, 0);
    }

    #[test]
    fn cli_slash_command_rejects_non_slash_and_control_input() {
        with_state(|s| {
            assert!(!s.send_cli_slash_command(""));
            assert!(!s.send_cli_slash_command("hello"));
            assert!(!s.send_cli_slash_command("/model\nrm -rf /"));
            assert!(!s.send_cli_slash_command("/model\r"));
            assert!(!s.send_cli_slash_command_opts("/compact\nrm", false));
            assert!(!s.model_switch_open.get_untracked());
            assert!(!s.context_sheet_open.get_untracked());
        });
    }

    #[test]
    fn model_catalog_resolves_missing_context_window_percentage() {
        use yard_core::ContextUsage;

        with_state(|s| {
            let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
            agent.is_live = true;
            agent.machine_id = Some("vps".into());
            agent.app_hint = Some("pi".into());
            agent.context_usage = Some(ContextUsage {
                used_tokens: 250_000,
                window_tokens: None,
                model: Some("group/dsf4.1".into()),
                ts_ms: Some(1_000),
            });
            let id = agent.id.clone();
            s.agents.set(vec![agent]);
            s.model_catalogs.borrow_mut().insert(
                model_catalog_key("vps", AgentCliKind::Pi),
                vec![AgentModelOption {
                    id: "magpie/group/dsf4.1".into(),
                    label: "group/dsf4.1".into(),
                    detail: "magpie · 1.0M ctx".into(),
                    context_tokens: Some(1_000_000),
                }],
            );
            s.resolve_context_window_for_agent(&id);
            let updated = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|agent| agent.id == id)
                .unwrap();
            let usage = updated.context_usage.expect("usage");
            assert_eq!(usage.window_tokens, Some(1_000_000));
            assert_eq!(usage.percent(), Some(25));
        });
    }

    #[test]
    fn live_agent_refresh_updates_preserves_and_resets_context_usage() {
        use yard_core::{ContextUsage, TranscriptSource};

        with_state(|s| {
            s.motion_mode.set(MotionMode::Off);
            let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
            agent.is_live = true;
            agent.machine_id = Some("vps".into());
            agent.terminal_address = Some("t1".into());
            agent.app_hint = Some("claude".into());
            let id = agent.id.clone();
            s.agents.set(vec![agent]);

            let usage = ContextUsage {
                used_tokens: 84_000,
                window_tokens: Some(200_000),
                model: Some("claude-sonnet-4-5".into()),
                ts_ms: Some(1_000),
            };
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: id.clone(),
                host_id: "vps".into(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: false,
                    source: TranscriptSource::Claude,
                    context_usage: Some(usage.clone()),
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            });
            assert_eq!(
                s.agents.get_untracked()[0].context_usage.as_ref(),
                Some(&usage)
            );

            // Incremental poll without a new usage line keeps the last reading.
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: id.clone(),
                host_id: "vps".into(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: false,
                    source: TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            });
            assert_eq!(
                s.agents.get_untracked()[0].context_usage.as_ref(),
                Some(&usage)
            );

            // Truncated/rotated log clears stale context usage.
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: id.clone(),
                host_id: "vps".into(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: true,
                    source: TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            });
            assert!(s.agents.get_untracked()[0].context_usage.is_none());

            // Switching from context sheet to model sheet closes context sheet.
            s.open_context_sheet();
            assert!(s.context_sheet_open.get_untracked());
            s.open_model_switch();
            assert!(!s.context_sheet_open.get_untracked());
            assert!(s.model_switch_open.get_untracked());
        });
    }

    #[test]
    fn model_switch_loads_claude_aliases_and_reports_pi_without_core() {
        with_state(|s| {
            let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
            agent.is_live = true;
            agent.machine_id = Some("gatewayvm".into());
            agent.terminal_address = Some("t1".into());
            agent.app_hint = Some("claude".into());
            let id = agent.id.clone();
            s.agents.set(vec![agent]);
            s.active_agent_id.set(id);

            s.open_model_switch();
            assert!(s.model_switch_open.get_untracked());
            let state = s.model_list.get_untracked();
            assert_eq!(state.kind, Some(AgentCliKind::Claude));
            assert!(state.loaded && !state.loading && state.error.is_none());
            assert!(state.models.iter().any(|m| m.id == "sonnet"));
            assert!(state.models.iter().any(|m| m.id == "opus"));

            // Without a real core, Pi must show an inline error instead of mock models.
            let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
            agent.app_hint = Some("pi".into());
            s.agents.set(vec![agent]);
            s.open_model_switch();
            let state = s.model_list.get_untracked();
            assert_eq!(state.kind, Some(AgentCliKind::Pi));
            assert!(state.loaded && !state.loading);
            assert!(state.models.is_empty());
            assert!(state.error.as_deref().is_some_and(|err| !err.is_empty()));
        });
    }

    #[test]
    fn transcript_candidate_prefers_cwd_match_and_rejects_unrelated_pi_sessions() {
        use yard_core::{TranscriptCandidate, TranscriptSource};
        let wrong = TranscriptCandidate {
            path: "/root/.pi/agent/sessions/--tmp-a--/new.jsonl".into(),
            source: TranscriptSource::Pi,
            mtime_ms: Some(2),
            session_start_ms: None,
            score: 110,
            reason: "pi sessions dir; app hint matches; modified 5s ago".into(),
            size_bytes: 10,
        };
        let own = TranscriptCandidate {
            path: "/root/.pi/agent/sessions/--tmp-b--/old.jsonl".into(),
            source: TranscriptSource::Pi,
            mtime_ms: Some(1),
            session_start_ms: None,
            score: 105,
            reason: "pi sessions dir; session cwd matches; app hint matches; older session file".into(),
            size_bytes: 10,
        };
        assert_eq!(
            pick_transcript_candidate(&[wrong.clone(), own.clone()], Some("pi"), None, None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(own.path.as_str())
        );
        // A new session with no file of its own must not borrow another
        // directory's recent transcript.
        assert!(pick_transcript_candidate(&[wrong.clone()], Some("pi"), None, None, &HashSet::new()).is_none());
        // A session started after an old same-cwd file must wait for its own
        // transcript instead of attaching the older conversation.
        assert!(pick_transcript_candidate(
            &[own.clone()],
            Some("pi"),
            Some(10_000_000),
            None,
            &HashSet::new()
        )
        .is_none());
        // A fresh same-cwd file created around session start is accepted.
        assert_eq!(
            pick_transcript_candidate(&[own.clone()], Some("pi"), Some(1_500), None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(own.path.as_str())
        );
        // OpenCode cmdline candidates (Linux `/proc` scan) are strong matches
        // even though their reason does not contain "session cwd matches".
        let opencode_cmdline = TranscriptCandidate {
            path: "opencode-db:///home/u/.local/share/opencode/opencode.db#ses_1".into(),
            source: TranscriptSource::OpenCode,
            mtime_ms: None,
            session_start_ms: None,
            score: 1000,
            reason: "opencode cmdline -s ses_1 on pid 42".into(),
            size_bytes: 100,
        };
        assert_eq!(
            pick_transcript_candidate(&[opencode_cmdline.clone()], Some("opencode"), None, None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(opencode_cmdline.path.as_str())
        );
        // Non-cwd-scoped sources (antigravity) still fall back normally.
        let agy = TranscriptCandidate {
            source: TranscriptSource::Antigravity,
            ..wrong
        };
        assert_eq!(
            pick_transcript_candidate(&[agy.clone()], Some("antigravity"), None, None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(agy.path.as_str())
        );
    }

    #[test]
    fn transcript_candidate_follows_active_file_after_pi_session_switch() {
        use yard_core::{TranscriptCandidate, TranscriptSource};
        let make = |name: &str, mtime_ms: u64, score: i32| TranscriptCandidate {
            path: format!("/root/.pi/agent/sessions/--home--/{name}"),
            source: TranscriptSource::Pi,
            mtime_ms: Some(mtime_ms),
            session_start_ms: None,
            score,
            reason: "pi sessions dir; session cwd matches; app hint matches".into(),
            size_bytes: 100,
        };
        let t16_file = make(
            "2026-12-09T14-31-27-661Z_01a25b37.jsonl",
            1_798_784_391_116,
            105,
        );
        let old_t17_file = make(
            "2026-12-09T14-48-31-530Z_01a25b47.jsonl",
            1_796_907_843_872,
            117,
        );
        let active_t17_file = make(
            "2026-12-10T13-04-06-482Z_01a2600d.jsonl",
            1_798_784_303_218,
            105,
        );
        assert_eq!(
            parse_transcript_path_start_ms(&t16_file.path),
            Some(1_796_826_687_661)
        );
        assert_eq!(
            parse_transcript_path_start_ms(&old_t17_file.path),
            Some(1_796_827_711_530)
        );
        assert_eq!(
            parse_transcript_path_start_ms(&active_t17_file.path),
            Some(1_796_907_846_482)
        );
        let all = [
            t16_file.clone(),
            old_t17_file.clone(),
            active_t17_file.clone(),
        ];
        // Terminal t17 was created just before the old 22:48 transcript, then
        // `/new` switched it to the newer file that is still being written.
        // The stale old file must not win just because its start is nearer.
        assert_eq!(
            pick_transcript_candidate(
                &all,
                Some("pi"),
                Some(1_796_827_708_807),
                Some(1_798_784_303_222),
                &HashSet::new(),
            )
            .map(|c| c.path.as_str()),
            Some(active_t17_file.path.as_str())
        );
        // Terminal t16 is actively writing its own file while t17's file is
        // slightly newer; activity proximity + start isolation keeps t16.
        assert_eq!(
            pick_transcript_candidate(
                &all,
                Some("pi"),
                Some(1_796_729_074_917),
                Some(1_798_784_391_116),
                &HashSet::new(),
            )
            .map(|c| c.path.as_str()),
            Some(t16_file.path.as_str())
        );
    }

    #[test]
    fn transcript_candidates_isolate_same_cwd_sessions() {
        use yard_core::{TranscriptCandidate, TranscriptSource};
        let make = |path: &str, started: u64, score: i32| TranscriptCandidate {
            path: path.to_owned(),
            source: TranscriptSource::Claude,
            mtime_ms: Some(9_000_000),
            session_start_ms: Some(started),
            score,
            reason: "claude project dir; session cwd matches; app hint matches".into(),
            size_bytes: 10,
        };
        let a = make("/home/u/.claude/projects/-repo/a.jsonl", 1_000_000, 100);
        let b = make("/home/u/.claude/projects/-repo/b.jsonl", 5_000_000, 140);
        let both = [a.clone(), b.clone()];

        // Session A (started at 1_000_000) picks its own older transcript even
        // though B's file has a higher mtime-based score.
        assert_eq!(
            pick_transcript_candidate(&both, Some("claude"), Some(1_000_500), None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(a.path.as_str())
        );
        // Session B (started later) rejects A's older conversation and picks B.
        assert_eq!(
            pick_transcript_candidate(&both, Some("claude"), Some(5_000_500), None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(b.path.as_str())
        );
        // A path already claimed by another session is never borrowed.
        let mut claimed = HashSet::new();
        claimed.insert(a.path.clone());
        assert_eq!(
            pick_transcript_candidate(&both, Some("claude"), Some(1_000_500), None, &claimed)
                .map(|c| c.path.as_str()),
            Some(b.path.as_str())
        );
        assert!(
            pick_transcript_candidate(&[a.clone()], Some("claude"), Some(1_000_500), None, &claimed)
                .is_none()
        );
    }

    #[test]
    fn new_session_never_borrows_prior_same_agent_history_even_without_hint_or_for_agy() {
        use yard_core::{TranscriptCandidate, TranscriptSource};

        let claude_prev = TranscriptCandidate {
            path: "/home/u/.claude/projects/-repo/prev.jsonl".into(),
            source: TranscriptSource::Claude,
            mtime_ms: Some(1_025_000),
            session_start_ms: Some(1_000_000),
            score: 140,
            reason: "claude project dir; session cwd matches; app hint matches".into(),
            size_bytes: 500,
        };
        // Even 30 seconds after the previous session started (well within the
        // old 120s window), a brand-new session must wait for its own file.
        assert!(pick_transcript_candidate(
            &[claude_prev.clone()],
            Some("claude"),
            Some(1_030_000),
            Some(1_030_000),
            &HashSet::new(),
        )
        .is_none());
        // Even if app_hint is temporarily None (e.g. before OSC 7501 arrives),
        // an older transcript must never leak via the best_any fallback.
        assert!(pick_transcript_candidate(
            &[claude_prev.clone()],
            None,
            Some(1_030_000),
            Some(1_030_000),
            &HashSet::new(),
        )
        .is_none());
        // Unrelated directory cwd-scoped candidate must also be rejected when
        // app_hint is None.
        let other_dir_pi = TranscriptCandidate {
            path: "/home/u/.pi/agent/sessions/--other--/2026-12-09T14-31-27-661Z_a.jsonl".into(),
            source: TranscriptSource::Pi,
            mtime_ms: Some(1_030_500),
            session_start_ms: Some(1_030_100),
            score: 120,
            reason: "pi sessions dir; modified 1s ago".into(),
            size_bytes: 100,
        };
        assert!(pick_transcript_candidate(
            &[other_dir_pi],
            None,
            Some(1_030_000),
            Some(1_030_000),
            &HashSet::new(),
        )
        .is_none());

        // Antigravity (`agy`) newly created sessions must also reject prior
        // conversations created before this terminal started.
        let agy_prev = TranscriptCandidate {
            path: "/home/u/.gemini/antigravity-cli/brain/old-id/.system_generated/logs/transcript.jsonl".into(),
            source: TranscriptSource::Antigravity,
            mtime_ms: Some(1_029_000),
            session_start_ms: Some(1_000_000),
            score: 120,
            reason: "antigravity brain log; app hint matches".into(),
            size_bytes: 500,
        };
        assert!(pick_transcript_candidate(
            &[agy_prev],
            Some("antigravity"),
            Some(1_030_000),
            Some(1_030_000),
            &HashSet::new(),
        )
        .is_none());

        // Local-time Codex rollout filenames (no trailing `Z`) must not be
        // misparsed as UTC (which would shift them +8h into the future in UTC+8).
        assert!(parse_transcript_path_start_ms(
            "/home/u/.codex/sessions/2026/12/30/rollout-2026-12-30T14-31-27-abc.jsonl"
        )
        .is_none());
    }

    #[test]
    fn apply_live_refresh_rejects_transcript_claimed_by_another_session() {
        use yard_core::{ChatItem as CoreItem, ChatItemKind, TranscriptSource};
        with_state(|s| {
            s.motion_mode.set(MotionMode::Off);
            let mut a = s.agents.get_untracked().into_iter().next().unwrap();
            a.id = "live:vps:t1".into();
            a.is_live = true;
            a.machine_id = Some("vps".into());
            a.terminal_address = Some("t1".into());
            a.transcript_path = Some("/tmp/a.jsonl".into());
            a.transcript_started_ms = Some(1_000);
            a.transcript_status = TranscriptStatus::Found;
            a.transcript_checked = true;
            a.chat = vec![ChatItem::Assistant {
                id: "a-1".into(),
                text: "session A".into(),
            }];
            let mut b = a.clone();
            b.id = "live:vps:t2".into();
            b.terminal_address = Some("t2".into());
            b.transcript_path = None;
            b.transcript_started_ms = None;
            b.chat = vec![
                ChatItem::User {
                    id: "u-9".into(),
                    text: "local draft message".into(),
                    time: "10:00".into(),
                },
                ChatItem::Assistant {
                    id: "wrong".into(),
                    text: "leaked from A".into(),
                },
            ];
            s.agents.set(vec![a, b]);

            s.apply_live_refresh(LiveRefreshResult {
                agent_id: "live:vps:t2".into(),
                host_id: "vps".into(),
                host_epoch: 0,
                transcript_path: Some("/tmp/a.jsonl".into()),
                transcript_started_ms: Some(1_000),
                tail: Some(TranscriptTailResult {
                    items: vec![CoreItem {
                        id: "a-1".into(),
                        seq: 1,
                        ts_ms: Some(1_000),
                        kind: ChatItemKind::AssistantText {
                            markdown: "session A".into(),
                            streaming: false,
                        },
                    }],
                    cursor: TranscriptCursor::new("/tmp/a.jsonl"),
                    truncated_reset: false,
                    source: TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            });

            let agents = s.agents.get_untracked();
            let a = agents.iter().find(|a| a.id == "live:vps:t1").unwrap();
            let b = agents.iter().find(|a| a.id == "live:vps:t2").unwrap();
            assert_eq!(a.transcript_path.as_deref(), Some("/tmp/a.jsonl"));
            assert_eq!(a.chat.len(), 1);
            // B loses the duplicate transcript and leaked chat, keeps only
            // its own optimistic local message, and waits for a fresh match.
            assert!(b.transcript_path.is_none());
            assert!(b.transcript_cursor.is_none());
            assert!(b.transcript_started_ms.is_none());
            assert_eq!(b.transcript_status, TranscriptStatus::Waiting);
            assert_eq!(b.chat.len(), 1);
            assert!(matches!(&b.chat[0], ChatItem::User { id, .. } if id == "u-9"));
        });
    }

    #[test]
    fn compose_and_terminal_drafts_are_isolated_per_session() {
        with_state(|s| {
            s.open_agent("a1", PanelMode::Chat);
            s.set_active_compose_draft("draft for a1");
            s.set_active_terminal_compose_draft("term a1");
            s.open_agent("a2", PanelMode::Chat);
            assert_eq!(s.active_compose_draft_now(), "");
            assert_eq!(s.active_terminal_compose_draft_now(), "");
            s.set_active_compose_draft("draft for a2");
            s.set_active_terminal_compose_draft("term a2");

            s.open_agent("a1", PanelMode::Chat);
            assert_eq!(s.active_compose_draft_now(), "draft for a1");
            assert_eq!(s.active_terminal_compose_draft_now(), "term a1");
            s.open_agent("a2", PanelMode::Chat);
            assert_eq!(s.active_compose_draft_now(), "draft for a2");
            assert_eq!(s.active_terminal_compose_draft_now(), "term a2");
        });
    }

    #[test]
    fn terminal_line_draft_tracks_slash_commands_and_controls() {
        let mut draft = String::new();
        advance_terminal_line_draft(&mut draft, "/com");
        assert_eq!(draft, "/com");
        advance_terminal_line_draft(&mut draft, "\x7f");
        assert_eq!(draft, "/co");
        advance_terminal_line_draft(&mut draft, "m");
        assert_eq!(draft, "/com");
        advance_terminal_line_draft(&mut draft, "\r");
        assert!(draft.is_empty());
        advance_terminal_line_draft(&mut draft, "/compact");
        // Cursor movement invalidates the shadow line.
        advance_terminal_line_draft(&mut draft, "\x1b[A");
        assert!(draft.is_empty());
        advance_terminal_line_draft(&mut draft, "abc");
        advance_terminal_line_draft(&mut draft, "\x03");
        assert!(draft.is_empty());
    }

    #[test]
    fn runtime_clone_drops_transcripts_but_keeps_live_metadata() {
        with_state(|s| {
            let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
            agent.is_live = true;
            agent.cache_hydrated = true;
            agent.transcript_status = TranscriptStatus::Found;
            agent.transcript_path = Some("/tmp/s.jsonl".into());
            agent.transcript_started_ms = Some(123);
            let light = agent.runtime_clone();
            assert_eq!(light.id, agent.id);
            assert_eq!(light.status, agent.status);
            assert_eq!(light.transcript_status, TranscriptStatus::Found);
            assert_eq!(light.transcript_path.as_deref(), Some("/tmp/s.jsonl"));
            assert_eq!(light.transcript_started_ms, Some(123));
            assert!(light.cache_hydrated);
            assert!(light.chat.is_empty());
            assert!(light.terminal.is_empty());
        });
    }

    #[test]
    fn metadata_only_refresh_preserves_chat_and_terminal_history() {
        with_state(|s| {
            s.motion_mode.set(MotionMode::Off);
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == agent_id {
                        a.terminal = vec![TermLine {
                            text: "kept terminal".into(),
                            tone: TermTone::Muted,
                        }];
                        a.transcript_started_ms = Some(1_000);
                    }
                }
            });
            // Empty incremental tail: metadata-only path must not wipe history.
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: Some(1_000),
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: false,
                    source: yard_core::TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.chat.len(), 1);
            assert_eq!(agent.chat[0].id(), "a1");
            assert_eq!(agent.terminal.len(), 1);
            assert_eq!(agent.terminal[0].text, "kept terminal");
        });
    }

    #[test]
    fn active_agent_never_falls_back_to_another_session() {
        with_state(|s| {
            assert!(s.active_agent.get_untracked().is_some());
            s.active_agent_id.set(String::new());
            assert!(s.active_agent.get_untracked().is_none());
            s.active_agent_id.set("missing".into());
            assert!(s.active_agent.get_untracked().is_none());
        });
    }

    #[test]
    fn transcript_tail_merges_optimistic_user_and_avoids_noop_updates() {
        let mut chat = vec![ChatItem::User {
            id: "u-7".into(),
            text: "hello".into(),
            time: "13:19".into(),
        }];
        let echoed = vec![
            ChatItem::User {
                id: "pi:user:abc".into(),
                text: "hello".into(),
                time: "13:20".into(),
            },
            ChatItem::Assistant {
                id: "pi:msg:abc:0".into(),
                text: "hi".into(),
            },
        ];
        let (changed, chat_changed) = merge_transcript_items(&mut chat, echoed.clone(), false);
        assert!(changed && chat_changed);
        assert_eq!(chat.len(), 2);
        assert!(matches!(
            &chat[0],
            ChatItem::User { id, time, .. } if id == "pi:user:abc" && time == "13:20"
        ));
        // The same tail again is a no-op (polling must not rebuild the chat).
        let (changed, chat_changed) = merge_transcript_items(&mut chat, echoed, false);
        assert!(!changed && !chat_changed);
        // Repeating the same text on a later turn is NOT swallowed now that
        // the earlier optimistic `u-7` was promoted to `pi:user:abc`.
        let repeat = vec![ChatItem::User {
            id: "pi:user:def".into(),
            text: "hello".into(),
            time: "13:22".into(),
        }];
        let (changed, chat_changed) = merge_transcript_items(&mut chat, repeat, false);
        assert!(changed && chat_changed);
        assert_eq!(chat.len(), 3);
        // An existing item updating in place counts as a chat change.
        let updated = vec![ChatItem::Assistant {
            id: "pi:msg:abc:0".into(),
            text: "hi there".into(),
        }];
        let (changed, chat_changed) = merge_transcript_items(&mut chat, updated, false);
        assert!(changed && chat_changed);
        assert!(matches!(&chat[1], ChatItem::Assistant { text, .. } if text == "hi there"));
        // A tool result update from a stateless server keeps the richer
        // tool-call name, summary, diff_stats, file_id, and diff.
        let mut tools = vec![ChatItem::Tool {
            id: "pi:tool:1".into(),
            name: "Bash".into(),
            summary: "echo done".into(),
            output: Some("echo done".into()),
            status: ToolStatus::Running,
            diff_stats: Some((4, 1)),
            file_id: Some("src/lib.rs".into()),
            diff: Some("+line".into()),
        }];
        let result = vec![ChatItem::Tool {
            id: "pi:tool:1".into(),
            name: "Tool".into(),
            summary: "done".into(),
            output: Some("done".into()),
            status: ToolStatus::Done,
            diff_stats: None,
            file_id: None,
            diff: None,
        }];
        let (changed, chat_changed) = merge_transcript_items(&mut tools, result, false);
        assert!(changed && chat_changed);
        assert!(matches!(
            &tools[0],
            ChatItem::Tool { name, summary, status, diff_stats, file_id, diff, .. }
                if name == "Bash"
                    && summary == "echo done"
                    && *status == ToolStatus::Done
                    && *diff_stats == Some((4, 1))
                    && file_id.as_deref() == Some("src/lib.rs")
                    && diff.as_deref() == Some("+line")
        ));
        // Truncated resets replace the transcript list while keeping un-echoed
        // optimistic `u-*` items.
        chat.push(ChatItem::User {
            id: "u-pending".into(),
            text: "just sent".into(),
            time: "13:23".into(),
        });
        let reset = vec![ChatItem::User {
            id: "pi:user:new".into(),
            text: "fresh".into(),
            time: "13:21".into(),
        }];
        let (changed, chat_changed) = merge_transcript_items(&mut chat, reset.clone(), true);
        assert!(changed && chat_changed);
        assert_eq!(chat.len(), 2);
        assert_eq!(chat[0].id(), "pi:user:new");
        assert_eq!(chat[1].id(), "u-pending");
        let (changed, chat_changed) = merge_transcript_items(&mut chat, reset, true);
        assert!(!changed && !chat_changed);
    }

    #[test]
    fn tofu_mismatch_error_text_parses_expected_and_actual() {
        let err = "SSH handshake with example.com:22 failed: SSH host key mismatch for example.com:22: expected SHA256:old, got SHA256:new; connection rejected (reset TOFU trust explicitly to accept a new key)";
        assert_eq!(
            parse_tofu_mismatch(err),
            Some(("SHA256:old".to_owned(), "SHA256:new".to_owned()))
        );
        let colon = "host key mismatch (expected: SHA256:aaa actual: SHA256:bbb)";
        assert_eq!(
            parse_tofu_mismatch(colon),
            Some(("SHA256:aaa".to_owned(), "SHA256:bbb".to_owned()))
        );
        assert_eq!(parse_tofu_mismatch("connection refused"), None);
        assert_eq!(parse_tofu_mismatch("SSH handshake timed out"), None);
    }

    #[test]
    fn regenerate_pub_key_requires_confirmation() {
        with_state(|s| {
            let before = s.device_pub_key.get_untracked();
            s.request_regenerate_pub_key();
            assert!(s.regen_key_confirm_open.get_untracked());
            assert_eq!(s.device_pub_key.get_untracked(), before);

            s.confirm_regenerate_pub_key();
            assert!(!s.regen_key_confirm_open.get_untracked());
        });
    }

    #[test]
    fn special_keys_map_to_hc_keys_json_syntax() {
        assert_eq!(hc_key_name("Esc", false, false), "escape");
        assert_eq!(hc_key_name("Tab", false, false), "tab");
        assert_eq!(hc_key_name("↑", false, false), "up");
        assert_eq!(hc_key_name("↓", false, false), "down");
        assert_eq!(hc_key_name("←", false, false), "left");
        assert_eq!(hc_key_name("→", false, false), "right");
        assert_eq!(hc_key_name("^C", false, false), "ctrl+c");
        assert_eq!(hc_key_name("c", true, false), "ctrl+c");
        assert_eq!(hc_key_name("Tab", true, false), "ctrl+tab");
        assert_eq!(hc_key_name("Esc", false, true), "alt+escape");
        assert_eq!(hc_key_name("↑", true, true), "ctrl+alt+up");
        assert_eq!(hc_key_name("Ctrl+Alt+↓", false, false), "ctrl+alt+down");
    }

    #[test]
    fn demo_sessions_never_plan_live_core_calls() {
        with_state(|s| {
            let demo_agents = s.agents.get_untracked();
            assert!(demo_agents.iter().all(|agent| !agent.is_live));
            assert!(demo_agents.iter().all(|agent| live_target(agent).is_none()));

            // Demo interactions keep the original mock path and do not touch live state.
            s.open_agent("a1", PanelMode::Chat);
            s.send_message("hello");
            s.respond_approval(false);
            s.send_special_key("Esc");
            s.toggle_pin_agent("a2");
            s.mark_agent_unread("a4");
            let agents = s.agents.get_untracked();
            assert!(agents.iter().all(|agent| !agent.is_live));
            assert!(agents
                .iter()
                .all(|agent| agent.machine_id.is_none() && agent.terminal_address.is_none()));
            let a1 = agents.iter().find(|a| a.id == "a1").unwrap();
            assert!(a1.chat.iter().any(
                |item| matches!(item, ChatItem::User { text, .. } if text == "hello")
            ));
            let a2 = agents.iter().find(|a| a.id == "a2").unwrap();
            assert!(!a2.pinned);
            let a4 = agents.iter().find(|a| a.id == "a4").unwrap();
            assert_eq!(a4.status, AgentStatus::Done);
        });

        // Live sessions do plan real core calls with the host/address pair.
        let list = serde_json::json!({
            "terminals": [{
                "address": "t1",
                "state": "live",
                "cwd": "/home/u/neo-yard",
                "status": { "state": "working" }
            }]
        });
        let live = core_io::map_hc_terminal_list("vps", "VPS", &list);
        assert_eq!(
            live_target(&live[0]),
            Some(("vps".to_owned(), "t1".to_owned()))
        );
    }

    fn seed_online_live_session(s: &AppState, host_id: &str, agent_id: &str) {
        s.motion_mode.set(MotionMode::Off);
        let mut machine = s.machines.get_untracked().into_iter().next().unwrap();
        machine.id = host_id.to_owned();
        machine.saved = true;
        machine.online = true;
        machine.connecting = false;
        s.machines.set(vec![machine]);
        let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
        agent.id = agent_id.to_owned();
        agent.is_live = true;
        agent.machine_id = Some(host_id.to_owned());
        agent.terminal_address = Some("t1".into());
        agent.transcript_path = Some("/tmp/s.jsonl".into());
        agent.transcript_cursor = Some(TranscriptCursor::new("/tmp/s.jsonl"));
        agent.transcript_status = TranscriptStatus::Found;
        agent.transcript_checked = true;
        agent.stale = false;
        agent.chat = vec![ChatItem::Assistant {
            id: "a1".into(),
            text: "cached".into(),
        }];
        s.agents.set(vec![agent]);
    }

    #[test]
    fn transport_failure_keeps_cached_session_and_schedules_reconnect() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::Transport(
                    "SSH connection is closed".into(),
                )),
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("cached session must survive transport loss");
            assert_eq!(agent.transcript_path.as_deref(), Some("/tmp/s.jsonl"));
            assert!(agent.transcript_cursor.is_some());
            assert_eq!(agent.chat.len(), 1);
            assert!(agent.stale);
            assert!(matches!(
                agent.transcript_status,
                TranscriptStatus::TransportLost(_)
            ));
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(!machine.online);
            assert!(s.retry_at.borrow().contains_key(host_id));
        });
    }

    #[test]
    fn channel_transport_failure_keeps_host_online_without_stale_chat() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::Transport(
                    "hc writer closed".into(),
                )),
                terminal_text: None,
                terminal_err: Some("channel closed".into()),
            });
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("session must survive channel failure");
            assert!(!agent.stale);
            assert_eq!(agent.transcript_status, TranscriptStatus::Found);
            assert_eq!(agent.chat.len(), 1);
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(machine.online);
            assert!(!s.retry_at.borrow().contains_key(host_id));
        });
    }

    #[test]
    fn soft_terminal_stream_loss_reattaches_without_host_offline() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_agent_id.set(agent_id.to_owned());
            s.panel_mode.set(PanelMode::Terminal);
            *s.terminal_target.borrow_mut() =
                Some((host_id.to_owned(), "t1".to_owned()));
            let reset_before = s.terminal_reset_seq.get_untracked();

            s.handle_terminal_stream_loss(host_id, "t1", 0);

            assert_eq!(
                s.terminal_status.get_untracked(),
                TerminalStatus::Reconnecting
            );
            assert_eq!(s.terminal_reset_seq.get_untracked(), reset_before);
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(machine.online);
            assert!(!s.retry_at.borrow().contains_key(host_id));
            assert!(s.terminal_failed_key.borrow().is_some());
            assert_eq!(s.terminal_retry_attempts.get(), 1);
            assert!(s.terminal_retry_at.borrow().is_some());
        });
    }

    #[test]
    fn reconnect_attempts_reset_only_after_stable_online_window() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.connect_attempts.borrow_mut().insert(host_id.to_owned(), 3);
            s.apply_connect_result(
                host_id,
                "VPS",
                0,
                ConnectResult::Connected {
                    latency_ms: 5,
                    fingerprint: "fp".into(),
                    connection_id: 1,
                    sessions: Vec::new(),
                    sync_error: None,
                    prefetched_chat: None,
                },
                false,
            );
            // A single successful connect must not immediately reset backoff.
            assert_eq!(
                s.connect_attempts.borrow().get(host_id).copied(),
                Some(3)
            );
            assert!(s.online_since.borrow().contains_key(host_id));
            *s.online_since
                .borrow_mut()
                .get_mut(host_id)
                .expect("online_since") =
                Instant::now() - Duration::from_secs(6);
            s.maybe_reset_reconnect_if_stable(host_id);
            assert!(!s.connect_attempts.borrow().contains_key(host_id));
        });
    }

    #[test]
    fn terminal_transport_loss_suspends_silently_for_reconnect() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_agent_id.set(agent_id.to_owned());
            s.panel_mode.set(PanelMode::Terminal);
            let reset_before = s.terminal_reset_seq.get_untracked();

            s.handle_host_transport_loss(host_id, "终端连接已断开", false);

            assert_eq!(
                s.terminal_status.get_untracked(),
                TerminalStatus::Reconnecting
            );
            // Preserve the last rendered VT screen during reconnect.
            assert_eq!(s.terminal_reset_seq.get_untracked(), reset_before);
            let machine = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == host_id)
                .unwrap();
            assert!(!machine.online);
            assert!(s.retry_at.borrow().contains_key(host_id));
            assert!(!s.auto_paused.borrow().contains(host_id));
        });
    }

    #[test]
    fn offline_host_terminal_entry_uses_reconnecting_state_not_blank_connecting() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_agent_id.set(agent_id.to_owned());
            s.active_tab.set(MobileTab::Agent);
            s.panel_mode.set(PanelMode::Terminal);
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    if m.id == host_id {
                        m.online = false;
                        m.connecting = false;
                    }
                }
            });
            let reset_before = s.terminal_reset_seq.get_untracked();
            s.terminal_status.set(TerminalStatus::Idle);

            s.request_terminal_sync();

            assert_eq!(
                s.terminal_status.get_untracked(),
                TerminalStatus::Reconnecting
            );
            assert_eq!(s.terminal_reset_seq.get_untracked(), reset_before);
        });
    }

    #[test]
    fn backgrounding_terminal_keeps_last_screen_for_silent_reattach() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_agent_id.set(agent_id.to_owned());
            s.panel_mode.set(PanelMode::Terminal);
            *s.terminal_target.borrow_mut() = Some((host_id.to_owned(), "t1".to_owned()));
            let reset_before = s.terminal_reset_seq.get_untracked();

            s.apply_environment(
                nsh_core::platform::Lifecycle::Background,
                true,
                nsh_core::platform::NetworkKind::Unknown,
                0,
            );

            assert_eq!(
                s.terminal_status.get_untracked(),
                TerminalStatus::Reconnecting
            );
            assert_eq!(s.terminal_reset_seq.get_untracked(), reset_before);
            assert!(s.terminal_target.borrow().is_none());
        });
    }

    #[test]
    fn connect_failure_keeps_sessions_as_stale_cache_and_backs_off() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.apply_connect_result(
                host_id,
                "VPS",
                0,
                ConnectResult::Failed("SSH handshake timed out".into()),
                false,
            );
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("cached session must survive connect failure");
            assert!(agent.stale);
            assert_eq!(agent.chat.len(), 1);
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(!machine.online);
            assert!(s.retry_at.borrow().contains_key(host_id));
            assert!(!s.auto_paused.borrow().contains(host_id));

            // A permanent auth rejection pauses auto-retries but keeps cache.
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    m.online = true;
                }
            });
            s.apply_connect_result(
                host_id,
                "VPS",
                0,
                ConnectResult::Failed(
                    "SSH publickey authentication rejected; authorize the device public key on the remote host"
                        .into(),
                ),
                false,
            );
            assert!(s.auto_paused.borrow().contains(host_id));
            assert!(s
                .agents
                .get_untracked()
                .iter()
                .any(|a| a.id == agent_id && a.stale));
        });
    }

    #[test]
    fn transcript_no_match_reports_waiting_and_preserves_chat() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            // Simulate a brand-new session whose .jsonl does not exist yet.
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    a.transcript_path = None;
                    a.transcript_cursor = None;
                    a.transcript_status = TranscriptStatus::Pending;
                    a.transcript_checked = false;
                }
            });
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::NoMatch),
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.transcript_status, TranscriptStatus::Waiting);
            assert!(agent.transcript_checked);
            assert_eq!(agent.chat.len(), 1);
            assert!(!agent.stale);
        });
    }

    #[test]
    fn backend_transcript_errors_are_transient_not_read_failed() {
        assert!(is_transient_transcript_error(
            "yard-agent connection closed"
        ));
        assert!(is_transient_transcript_error(
            "yard-agent RPC timed out after 10s"
        ));
        assert!(is_transient_transcript_error(
            "yard-agent unavailable on host `vps`: yard-agent connection closed"
        ));
        assert!(is_transient_transcript_error(
            "opening SSH channel timed out after 10s"
        ));
        assert!(!is_transient_transcript_error(
            "transcript metadata `/tmp/s.jsonl` failed: sharing violation"
        ));
        assert!(!is_transient_transcript_error(
            "transcript read `/home/u/yard-agent/connection closed.jsonl` failed: sharing violation"
        ));
        assert!(!is_transient_transcript_error(
            "opencode db not found: `/tmp/opencode.db`"
        ));
        assert!(!is_transient_transcript_error(
            "yard-agent unavailable on host `vps`: protocol mismatch"
        ));
    }

    #[test]
    fn transient_channel_error_clears_stale_read_error_without_offline() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == agent_id {
                        a.transcript_status = TranscriptStatus::ReadFailed(
                            "yard-agent connection closed".into(),
                        );
                    }
                }
            });
            s.bump_transcript_read_failures(agent_id);
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::Transport(
                    "yard-agent connection closed".into(),
                )),
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.transcript_status, TranscriptStatus::Found);
            assert_eq!(agent.chat.len(), 1);
            assert!(!s.transcript_read_failures.borrow().contains_key(agent_id));
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(machine.online);
        });
    }

    #[test]
    fn transient_transcript_read_failures_keep_last_good_chat() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);

            let failure = || LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::ReadFailed(
                    "transcript read `/tmp/s.jsonl` failed: sharing violation".into(),
                )),
                terminal_text: None,
                terminal_err: None,
            };

            // First two transient failures keep the last good Found state.
            for _ in 0..2 {
                s.apply_live_refresh(failure());
                let agent = s.agents.get_untracked().into_iter().next().unwrap();
                assert_eq!(agent.transcript_status, TranscriptStatus::Found);
                assert_eq!(agent.chat.len(), 1);
            }
            // Persistent failure surfaces the retry strip.
            s.apply_live_refresh(failure());
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert!(matches!(agent.transcript_status, TranscriptStatus::ReadFailed(_)));
            assert_eq!(agent.chat.len(), 1);

            // A successful tail clears the failure counter.
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: false,
                    source: yard_core::TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.transcript_status, TranscriptStatus::Found);
            assert!(!s.transcript_read_failures.borrow().contains_key(agent_id));
        });
    }

    #[test]
    fn stale_transcript_path_is_dropped_for_rematch_instead_of_erroring() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::ReadFailed(
                    "transcript metadata `/tmp/s.jsonl` failed: No such file or directory".into(),
                )),
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert!(agent.transcript_path.is_none());
            assert!(agent.transcript_cursor.is_none());
            assert_eq!(agent.transcript_status, TranscriptStatus::Waiting);
            assert_eq!(agent.chat.len(), 1);
        });
    }

    #[test]
    fn build_restores_cached_sessions_as_stale_while_host_is_offline() {
        let dir = std::env::temp_dir().join(format!(
            "yard-mobile-state-cache-{}-{}",
            std::process::id(),
            now_epoch_ms()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        // Build a cache file with one saved host and one live session.
        let mut machine = initial_machines().into_iter().next().unwrap();
        machine.id = "vps".into();
        machine.saved = true;
        machine.online = true;
        let mut agents = initial_agents();
        agents[0].is_live = true;
        agents[0].machine_id = Some("vps".into());
        agents[0].terminal_address = Some("t1".into());
        agents[0].chat = vec![ChatItem::Assistant {
            id: "cached".into(),
            text: "hello".into(),
        }];
        agents[0].terminal = vec![TermLine {
            text: "cached terminal".into(),
            tone: TermTone::Muted,
        }];
        let cached_id = agents[0].id.clone();
        cache::save_index(&dir, &[machine.clone()], &agents).expect("save index");
        cache::save_session_blob(&dir, &agents[0]).expect("save session blob");

        let core = MobileCore::in_memory().expect("in-memory core");
        core.hosts_add(HostConfig::new("vps", "VPS", "vps.example.com", 22, "root"))
            .expect("add host");
        let rt = Runtime::default();
        let _entered = rt.enter();
        let (_owner, s) = create_root(|| {
            let status = CoreStatus {
                core_available: true,
                persistent: false,
                key_path: None,
                storage_label: "test".into(),
                init_error: None,
            };
            AppState::build(
                Some(&core),
                status,
                INITIAL_PUBKEY.to_owned(),
                "SHA256:test".to_owned(),
                false,
                Some(dir.clone()),
            )
        });
        let machines = s.machines.get_untracked();
        assert_eq!(machines.len(), 1);
        assert!(!machines[0].online);
        assert_eq!(machines[0].hc_version, "0.1.23");
        assert!(machines[0]
            .last_error
            .as_deref()
            .is_some_and(|err| err.contains("缓存")));
        let restored = s.agents.get_untracked();
        assert_eq!(restored.len(), 1);
        assert!(restored[0].stale);
        assert!(restored[0].is_live);
        assert_eq!(restored[0].id, cached_id);
        // Startup only reads the small index; chat/terminal stay empty until
        // the session is opened and its blob is lazy-loaded.
        assert!(restored[0].chat.is_empty());
        assert!(restored[0].terminal.is_empty());
        assert!(!restored[0].cache_hydrated);
        s.hydrate_cached_session(&cached_id);
        let hydrated = s.agents.get_untracked();
        assert!(hydrated[0].cache_hydrated);
        assert_eq!(hydrated[0].chat.len(), 1);
        assert_eq!(hydrated[0].chat[0].id(), "cached");
        assert_eq!(hydrated[0].terminal.len(), 1);
        assert_eq!(hydrated[0].terminal[0].text, "cached terminal");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_cached_chat_orders_cache_first_and_keeps_newer_versions() {
        let cached = vec![
            ChatItem::User {
                id: "u1".into(),
                text: "old".into(),
                time: "10:00".into(),
            },
            ChatItem::Assistant {
                id: "a1".into(),
                text: "streaming".into(),
            },
        ];
        let current = vec![
            ChatItem::Assistant {
                id: "a1".into(),
                text: "streaming final".into(),
            },
            ChatItem::User {
                id: "u2".into(),
                text: "new".into(),
                time: "10:01".into(),
            },
        ];
        let merged = merge_cached_chat(cached, &current);
        let ids: Vec<&str> = merged.iter().map(ChatItem::id).collect();
        assert_eq!(ids, vec!["u1", "a1", "u2"]);
        assert!(matches!(
            &merged[1],
            ChatItem::Assistant { text, .. } if text == "streaming final"
        ));
    }

    #[test]
    fn live_refresh_marks_only_changed_session_and_metadata_dirty() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    a.cache_hydrated = true;
                }
            });
            s.dirty_sessions.borrow_mut().clear();
            s.cache_index_dirty.set(false);
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: vec![yard_core::ChatItem {
                        id: "new-item".into(),
                        seq: 2,
                        ts_ms: Some(1_000),
                        kind: yard_core::ChatItemKind::AssistantText {
                            markdown: "hi".into(),
                            streaming: false,
                        },
                    }],
                    cursor: {
                        let mut cursor = TranscriptCursor::new("/tmp/s.jsonl");
                        cursor.next_seq = 2;
                        cursor
                    },
                    truncated_reset: false,
                    source: yard_core::TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            });
            assert!(s.dirty_sessions.borrow().contains(agent_id));
            assert!(s.cache_index_dirty.get());
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .unwrap();
            assert_eq!(agent.chat.len(), 2);
        });
    }

    #[test]
    fn stale_cached_session_is_read_only() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    m.online = false;
                }
            });
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    a.stale = true;
                }
            });
            s.active_agent_id.set(agent_id.to_owned());
            s.send_message("should not send");
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.chat.len(), 1);
            assert!(s.toast_msg.get_untracked().is_some());
        });
    }

    #[test]
    fn terminal_latches_map_ctrl_and_alt_bytes() {
        assert_eq!(apply_terminal_latches(b"c", true, false), vec![0x03]);
        assert_eq!(apply_terminal_latches(b"c", false, true), vec![0x1b, b'c']);
        assert_eq!(
            apply_terminal_latches(b"x", true, true),
            vec![0x1b, 0x18]
        );
        assert_eq!(apply_terminal_latches(b"?", true, false), vec![0x7f]);
        assert_eq!(apply_terminal_latches(b"1", true, false), b"1".to_vec());
        assert_eq!(apply_terminal_latches(b"ls", false, false), b"ls".to_vec());
    }

    #[test]
    fn stale_epoch_connect_and_refresh_results_are_ignored() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    m.online = false;
                    m.connecting = true;
                }
            });
            let old_epoch = s.host_epoch(host_id);
            let new_epoch = s.bump_host_epoch(host_id);
            s.apply_connect_result(
                host_id,
                "VPS",
                old_epoch,
                ConnectResult::Connected {
                    latency_ms: 5,
                    fingerprint: "fp".into(),
                    connection_id: 1,
                    sessions: Vec::new(),
                    sync_error: None,
                    prefetched_chat: None,
                },
                false,
            );
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(!machine.online);
            assert!(machine.connecting);

            // A stale live refresh cannot mutate the session either.
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: old_epoch,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::NoMatch),
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.transcript_status, TranscriptStatus::Found);

            s.apply_connect_result(
                host_id,
                "VPS",
                new_epoch,
                ConnectResult::Connected {
                    latency_ms: 5,
                    fingerprint: "fp".into(),
                    connection_id: 1,
                    sessions: Vec::new(),
                    sync_error: None,
                    prefetched_chat: None,
                },
                false,
            );
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(!machine.connecting);
        });
    }

    #[test]
    fn lifecycle_background_and_network_change_bump_epoch_and_go_offline() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.live_poll_gen.set(99);
            s.apply_environment(Lifecycle::Background, true, NetworkKind::Wifi, 0);
            assert_eq!(s.app_lifecycle.get(), Lifecycle::Background);
            assert_ne!(s.live_poll_gen.get(), 99);
            s.apply_environment(Lifecycle::Active, true, NetworkKind::Wifi, 0);
            assert_eq!(s.app_lifecycle.get(), Lifecycle::Active);

            let before = s.host_epoch(host_id);
            s.apply_environment(Lifecycle::Active, true, NetworkKind::Cellular, 0);
            // Route changes are debounced: the host stays online until the
            // pending revalidation actually runs.
            assert_eq!(s.host_epoch(host_id), before);
            assert_eq!(s.pending_network_route.get(), Some(NetworkKind::Cellular));
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(machine.online);
            s.flush_pending_network_route_change();
            assert!(s.host_epoch(host_id) > before);
            assert_eq!(s.pending_network_route.get(), None);
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(!machine.online);
            assert!(machine
                .last_error
                .as_deref()
                .is_some_and(|err| err.contains("网络已切换")));
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert!(agent.stale);
        });
    }

    #[test]
    fn network_route_debounce_cancels_when_network_goes_offline() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.apply_environment(Lifecycle::Active, true, NetworkKind::Wifi, 0);
            s.apply_environment(Lifecycle::Active, true, NetworkKind::Cellular, 0);
            assert_eq!(s.pending_network_route.get(), Some(NetworkKind::Cellular));
            let before = s.host_epoch(host_id);

            s.apply_environment(Lifecycle::Active, false, NetworkKind::Cellular, 0);
            assert_eq!(s.pending_network_route.get(), None);
            s.flush_pending_network_route_change();
            assert_eq!(s.host_epoch(host_id), before);
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(machine.online);
        });
    }

    #[test]
    fn reconnect_prefetched_chat_applies_reply_immediately_without_syncing_gap() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_tab.set(MobileTab::Agent);
            s.active_agent_id.set(agent_id.to_owned());
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    if m.id == host_id {
                        m.connecting = true;
                        m.online = false;
                    }
                }
            });
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == agent_id {
                        a.stale = true;
                        a.chat.clear();
                        a.transcript_path = Some("/tmp/session.jsonl".into());
                        a.transcript_status = TranscriptStatus::Found;
                    }
                }
            });
            let epoch = s.host_epoch(host_id);
            let mut synced_session = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("seeded session");
            synced_session.stale = false;
            synced_session.status = AgentStatus::Done;
            let prefetched = LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: epoch,
                transcript_path: Some("/tmp/session.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: vec![yard_core::ChatItem {
                        id: "a-fresh".into(),
                        seq: 1,
                        ts_ms: Some(5_000),
                        kind: yard_core::ChatItemKind::AssistantText {
                            markdown: "latest reply after background".into(),
                            streaming: false,
                        },
                    }],
                    cursor: TranscriptCursor {
                        path: "/tmp/session.jsonl".into(),
                        offset: 64,
                        ..Default::default()
                    },
                    truncated_reset: false,
                    source: yard_core::TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            };
            s.apply_connect_result(
                host_id,
                "VPS",
                epoch,
                ConnectResult::Connected {
                    latency_ms: 12,
                    fingerprint: "fp".into(),
                    connection_id: 2,
                    sessions: vec![synced_session],
                    sync_error: None,
                    prefetched_chat: Some(prefetched),
                },
                false,
            );
            assert!(!s.is_chat_syncing(agent_id));
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("agent");
            assert!(
                agent
                    .chat
                    .iter()
                    .any(|item| matches!(item, ChatItem::Assistant { id, .. } if id == "a-fresh")),
                "prefetched reply should land on the exact frame reconnect finishes"
            );
        });
    }

    #[test]
    fn reconnect_without_prefetch_bridges_into_syncing_chat_until_delta_arrives() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_tab.set(MobileTab::Agent);
            s.panel_mode.set(PanelMode::Chat);
            s.active_agent_id.set(agent_id.to_owned());
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    if m.id == host_id {
                        m.connecting = true;
                        m.online = false;
                    }
                }
            });
            let epoch = s.host_epoch(host_id);
            let mut synced_session = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("seeded session");
            synced_session.stale = false;
            synced_session.status = AgentStatus::Done;
            s.apply_connect_result(
                host_id,
                "VPS",
                epoch,
                ConnectResult::Connected {
                    latency_ms: 15,
                    fingerprint: "fp".into(),
                    connection_id: 2,
                    sessions: vec![synced_session],
                    sync_error: None,
                    prefetched_chat: None,
                },
                false,
            );
            // Status capsule must smoothly bridge into SyncingChat instead of disappearing.
            assert!(s.is_chat_syncing(agent_id));
            assert_eq!(
                crate::session_status::active_dock_display(&s, PanelMode::Chat),
                Some(SessionDisplayState::SyncingChat)
            );
            assert_ne!(
                crate::session_status::active_dock_display(&s, PanelMode::Terminal),
                Some(SessionDisplayState::SyncingChat)
            );
            // Watch capability cache survives transient transport loss while syncing clears.
            s.transcript_watch_supported
                .borrow_mut()
                .insert(host_id.to_owned(), true);
            s.apply_transcript_watch_events(
                agent_id,
                vec![TranscriptWatchEvent::Delta(TranscriptTailResult {
                    items: vec![],
                    cursor: TranscriptCursor {
                        path: "/tmp/session.jsonl".into(),
                        offset: 64,
                        ..Default::default()
                    },
                    truncated_reset: false,
                    source: yard_core::TranscriptSource::Claude,
                    context_usage: None,
                })],
            );
            assert!(!s.is_chat_syncing(agent_id));
            s.mark_chat_syncing(agent_id);
            s.handle_host_transport_loss(host_id, "connection reset", false);
            assert!(!s.is_chat_syncing(agent_id));
            assert_eq!(
                s.transcript_watch_supported.borrow().get(host_id).copied(),
                Some(true)
            );
        });
    }

    #[test]
    fn bracketed_paste_tracker_handles_split_sequences() {
        let mut tracker = BracketedPasteTracker::default();
        assert!(!tracker.enabled);
        tracker.feed(b"output\x1b[?20");
        assert!(!tracker.enabled);
        tracker.feed(b"04h more");
        assert!(tracker.enabled);
        tracker.feed(b"tail\x1b[?2004l");
        assert!(!tracker.enabled);
        // State survives chunks that carry no new mode change.
        tracker.feed(b"plain output");
        assert!(!tracker.enabled);
        tracker.feed(b"\x1b[?2004h");
        tracker.feed(b"plain output");
        assert!(tracker.enabled);
        tracker.reset();
        assert!(!tracker.enabled);
    }
