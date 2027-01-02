use super::*;
    use nsh_core::element::{Runtime, create_root};

    fn with_state<R>(f: impl FnOnce(AppState) -> R) -> R {
        let rt = Runtime::default();
        let _entered = rt.enter();
        let (_owner, state) = create_root(AppState::test_new);
        f(state)
    }

    #[test]
    fn watch_deltas_merge_update_and_reset_without_losing_cursor() {
        with_state(|s| {
            let id = s
                .agents
                .get_untracked()
                .into_iter()
                .next()
                .expect("agent")
                .id;
            s.active_agent_id.set(id.clone());
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == id {
                        a.is_live = true;
                        a.stale = false;
                        a.cache_hydrated = true;
                        a.chat.clear();
                        a.transcript_path = Some("/tmp/session.jsonl".into());
                        a.transcript_status = TranscriptStatus::Waiting;
                        a.machine_id = Some("host1".into());
                    }
                }
            });
            let cursor = |offset| TranscriptCursor {
                path: "/tmp/session.jsonl".into(),
                offset,
                ..Default::default()
            };
            let delta = |items, offset, reset| TranscriptWatchEvent::Delta(TranscriptTailResult {
                items,
                cursor: cursor(offset),
                truncated_reset: reset,
                source: yard_core::TranscriptSource::Claude,
                context_usage: None,
            });
            s.apply_transcript_watch_events(
                &id,
                vec![delta(
                    vec![
                        yard_core::ChatItem {
                            id: "u1".into(),
                            seq: 1,
                            ts_ms: Some(1_000),
                            kind: yard_core::ChatItemKind::UserMessage {
                                text: "hello".into(),
                                attachments: vec![],
                            },
                        },
                        yard_core::ChatItem {
                            id: "a1".into(),
                            seq: 2,
                            ts_ms: Some(2_000),
                            kind: yard_core::ChatItemKind::AssistantText {
                                markdown: "hi".into(),
                                streaming: true,
                            },
                        },
                    ],
                    10,
                    false,
                )],
            );
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .unwrap();
            assert_eq!(agent.chat.len(), 2);
            assert_eq!(agent.transcript_cursor.as_ref().unwrap().offset, 10);
            assert_eq!(agent.transcript_status, TranscriptStatus::Found);

            // Same item id grows in place.
            s.apply_transcript_watch_events(
                &id,
                vec![delta(
                    vec![yard_core::ChatItem {
                        id: "a1".into(),
                        seq: 3,
                        ts_ms: Some(2_100),
                        kind: yard_core::ChatItemKind::AssistantText {
                            markdown: "hi there".into(),
                            streaming: false,
                        },
                    }],
                    20,
                    false,
                )],
            );
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .unwrap();
            assert_eq!(agent.chat.len(), 2);
            assert!(matches!(&agent.chat[1], ChatItem::Assistant { text, .. } if text == "hi there"));
            assert_eq!(agent.transcript_cursor.as_ref().unwrap().offset, 20);

            // Truncated reset replaces the transcript-derived chat.
            s.apply_transcript_watch_events(
                &id,
                vec![delta(
                    vec![yard_core::ChatItem {
                        id: "u2".into(),
                        seq: 1,
                        ts_ms: Some(3_000),
                        kind: yard_core::ChatItemKind::UserMessage {
                            text: "fresh".into(),
                            attachments: vec![],
                        },
                    }],
                    5,
                    true,
                )],
            );
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .unwrap();
            assert_eq!(agent.chat.len(), 1);
            assert_eq!(agent.transcript_cursor.as_ref().unwrap().offset, 5);
        });
    }
