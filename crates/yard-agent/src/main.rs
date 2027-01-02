//! Lightweight stdio companion daemon for `neo-yard` remote SSH hosts.
//!
//! Reuses `yard-backend`'s pure-Rust filesystem, search, and Git helpers so
//! remote hosts behave identically to local workspaces without touching
//! `herdr-core`'s PTY stream.

mod watch;

use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use yard_backend::transcript::TailState;
use yard_backend::{files, read_dir_entries, search, transcript};
use yard_core::{
    AGENT_PROTOCOL_VERSION, AgentEnvelope, AgentReply, AgentRequest, AgentResponse, PingInfo,
};

struct CachedTail {
    state: TailState,
    cursor_offset: u64,
    last_used: std::time::Instant,
}

fn handle(
    req: AgentRequest,
    tail_cache: &mut HashMap<String, CachedTail>,
) -> Result<AgentResponse, String> {
    match req {
        AgentRequest::Ping => Ok(AgentResponse::Pong(PingInfo {
            protocol_version: AGENT_PROTOCOL_VERSION,
            agent_version: env!("CARGO_PKG_VERSION").to_owned(),
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            hostname: std::env::var("HOSTNAME")
                .or_else(|_| std::env::var("COMPUTERNAME"))
                .ok(),
            features: vec![
                yard_core::FEATURE_TRANSCRIPT_WATCH.to_owned(),
                yard_core::FEATURE_IMAGE_THUMBNAIL.to_owned(),
                yard_core::FEATURE_UPLOAD_BYTES.to_owned(),
            ],
        })),
        AgentRequest::ListDir { path } => Ok(AgentResponse::DirEntries {
            entries: read_dir_entries(&path)?,
        }),
        AgentRequest::ListDrives => Ok(AgentResponse::Drives {
            drives: yard_backend::drives::local_drives(),
        }),
        AgentRequest::ReadFileMeta { path } => {
            Ok(AgentResponse::FileMeta(files::read_file_meta_local(&path)?))
        }
        AgentRequest::ReadFileMetaWithEncoding { path, encoding } => {
            Ok(AgentResponse::FileMeta(
                files::read_file_meta_with_encoding_local(&path, encoding.as_deref())?,
            ))
        }
        AgentRequest::ReadFileBytes { path, max_bytes } => Ok(AgentResponse::FileBytes(
            files::read_file_bytes_local(&path, max_bytes)?,
        )),
        AgentRequest::ReadImageThumbnail { path, max_edge } => Ok(AgentResponse::ImageThumbnail(
            files::read_image_thumbnail_local(&path, max_edge)?,
        )),
        AgentRequest::WriteUploadedFile {
            filename,
            content_base64,
        } => Ok(AgentResponse::UploadedFile(
            files::write_uploaded_file_local(&filename, &content_base64)?,
        )),
        AgentRequest::ReadFileChunk { path, offset, len } => Ok(AgentResponse::FileChunk(
            files::read_file_chunk_local(&path, offset, len)?,
        )),
        AgentRequest::WriteFile {
            path,
            content,
            eol,
            encoding,
            bom,
        } => Ok(AgentResponse::FileSaved(files::write_file_local(
            &path, &content, &eol, &encoding, bom,
        )?)),
        AgentRequest::Search {
            root,
            query,
            case_sensitive,
            use_regex,
            include_glob,
            max_results,
        } => Ok(AgentResponse::SearchResults(search::search_local(
            &root,
            &query,
            case_sensitive,
            use_regex,
            include_glob.as_deref(),
            max_results,
        )?)),
        AgentRequest::GitStatus { path } => Ok(AgentResponse::GitStatus(files::git_status_local(&path))),
        AgentRequest::GitDiffFile {
            repo_path,
            rel_path,
        } => Ok(AgentResponse::GitDiff(files::git_diff_file_local(
            &repo_path, &rel_path,
        )?)),
        AgentRequest::GitBinaryDiffFile {
            repo_path,
            rel_path,
            max_bytes,
        } => Ok(AgentResponse::GitBinaryDiff(
            files::git_diff_binary_file_local(&repo_path, &rel_path, max_bytes)?,
        )),
        AgentRequest::CreateFile { path } => {
            files::create_file_local(&path)?;
            Ok(AgentResponse::Ack)
        }
        AgentRequest::CreateDir { path } => {
            files::create_dir_local(&path)?;
            Ok(AgentResponse::Ack)
        }
        AgentRequest::RenamePath { from, to } => {
            files::rename_path_local(&from, &to)?;
            Ok(AgentResponse::Ack)
        }
        AgentRequest::DeletePath { path } => {
            files::delete_path_local(&path)?;
            Ok(AgentResponse::Ack)
        }
        AgentRequest::GitStage { repo_path, path } => {
            files::git_stage_local(&repo_path, &path)?;
            Ok(AgentResponse::Ack)
        }
        AgentRequest::GitUnstage { repo_path, path } => {
            files::git_unstage_local(&repo_path, &path)?;
            Ok(AgentResponse::Ack)
        }
        AgentRequest::GitDiscard { repo_path, path } => {
            files::git_discard_local(&repo_path, &path)?;
            Ok(AgentResponse::Ack)
        }
        AgentRequest::GitCommit { repo_path, message } => {
            let hash = files::git_commit_local(&repo_path, &message)?;
            Ok(AgentResponse::Committed { hash })
        }
        AgentRequest::TranscriptMatch {
            cwd,
            app_hint,
            pid_hint,
            start_ts_ms,
        } => Ok(AgentResponse::TranscriptCandidates {
            candidates: transcript::match_candidates(
                &cwd,
                app_hint.as_deref(),
                pid_hint,
                start_ts_ms,
            ),
        }),
        AgentRequest::TranscriptTail {
            path,
            cursor,
            max_items,
        } => {
            if !tail_cache.contains_key(&path) && tail_cache.len() >= 16 {
                // LRU eviction instead of wiping all 16 active sessions at once.
                if let Some(oldest_key) = tail_cache
                    .iter()
                    .min_by_key(|(_, v)| v.last_used)
                    .map(|(k, _)| k.clone())
                {
                    tail_cache.remove(&oldest_key);
                }
            }
            let requested_offset = cursor.as_ref().map(|c| c.offset).unwrap_or(0);
            let entry = tail_cache.entry(path.clone()).or_insert_with(|| CachedTail {
                state: TailState::default(),
                cursor_offset: 0,
                last_used: std::time::Instant::now(),
            });
            entry.last_used = std::time::Instant::now();
            if cursor.is_none() || requested_offset == 0 || requested_offset != entry.cursor_offset {
                entry.state.reset();
            }
            let result = transcript::tail_events_with_state(
                &path,
                cursor.as_ref(),
                max_items.unwrap_or(200),
                &mut entry.state,
            )?;
            entry.cursor_offset = result.cursor.offset;
            Ok(AgentResponse::TranscriptTail(result))
        }
    }
}

fn main() {
    if std::env::args().skip(1).any(|arg| arg == "--watch") {
        watch::run();
        return;
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut tail_cache: HashMap<String, CachedTail> = HashMap::new();

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<AgentEnvelope>(&line) {
            Ok(env) => AgentReply {
                id: env.id,
                result: handle(env.request, &mut tail_cache),
            },
            Err(e) => {
                // Preserve the request id when the envelope JSON still has one,
                // so the client does not see an id mismatch and tear down an
                // otherwise healthy connection.
                let id = serde_json::from_str::<serde_json::Value>(&line)
                    .ok()
                    .and_then(|v| v.get("id").and_then(|id| id.as_u64()))
                    .unwrap_or(0);
                AgentReply {
                    id,
                    result: Err(format!("invalid request: {e}")),
                }
            }
        };
        let json = match serde_json::to_string(&reply) {
            Ok(s) => s,
            Err(e) => serde_json::to_string(&AgentReply {
                id: reply.id,
                result: Err(format!("reply serialize error: {e}")),
            })
            .unwrap_or_else(|_| {
                format!("{{\"id\":{},\"result\":{{\"Err\":\"reply serialize error\"}}}}", reply.id)
            }),
        };
        if writeln!(out, "{json}").is_err() || out.flush().is_err() {
            break;
        }
    }
}
