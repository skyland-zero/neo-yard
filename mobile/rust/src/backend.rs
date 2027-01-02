//! Thin wrapper around [`yard_backend::StdioAgentBackend`] for mobile hosts.

use crate::ssh::{ChannelIo, SshConnection, DEFAULT_REMOTE_AGENT_COMMAND};
use std::io::{Read, Write};
use std::sync::Arc;
use yard_backend::{HostBackend, StdioAgentBackend};
use yard_core::{
    DirEntry, DriveEntry, FileBytesMeta, FileChunkMeta, FileContentMeta, GitBinaryDiff, GitFileDiff,
    GitStatusInfo, HostId, ImageThumbnailMeta, PingInfo, SaveFileResult, SearchResponse,
    TranscriptCandidate, TranscriptCursor, TranscriptTailResult, UploadedFileMeta,
};

/// Mobile-facing wrapper around a `yard-agent` stdio backend.
pub struct MobileAgentBackend {
    backend: Arc<StdioAgentBackend>,
    channel: Option<ChannelIo>,
    connection_id: Option<u64>,
}

impl MobileAgentBackend {
    /// Attach to a remote `yard-agent` exec channel.
    ///
    /// When `remote_agent_cmd` is `None`, a POSIX command probes `PATH` and the
    /// default install location `$HOME/.local/share/neo-yard/yard-agent`.
    pub fn attach_ssh(
        ssh: &SshConnection,
        remote_agent_cmd: Option<&str>,
    ) -> Result<Self, String> {
        let command = remote_agent_cmd
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
            .unwrap_or(DEFAULT_REMOTE_AGENT_COMMAND);
        let (reader, writer, channel) = ssh.open_exec_io(command)?;
        match StdioAgentBackend::from_io(HostId::new(ssh.host_id()), reader, writer) {
            Ok(backend) => Ok(Self {
                backend: Arc::new(backend),
                channel: Some(channel),
                connection_id: Some(ssh.instance_id()),
            }),
            Err(err) => {
                let status = channel.exit_status();
                let stderr = channel.stderr_text();
                let detail = stderr.trim();
                channel.close();
                if status == Some(127) || detail.contains("yard-agent not found") {
                    return Err(
                        "yard-agent not found on remote host (checked PATH and ~/.local/share/neo-yard/yard-agent)"
                            .to_owned(),
                    );
                }
                Err(err)
            }
        }
    }

    /// Attach using the default probe/launch command.
    pub fn attach_ssh_default(ssh: &SshConnection) -> Result<Self, String> {
        Self::attach_ssh(ssh, None)
    }

    /// Wrap an already constructed backend.
    pub fn from_backend(backend: Arc<StdioAgentBackend>) -> Self {
        Self {
            backend,
            channel: None,
            connection_id: None,
        }
    }

    /// Build a backend over arbitrary blocking IO (used by tests and adapters).
    pub fn from_io<R, W>(host: HostId, reader: R, writer: W) -> Result<Self, String>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let backend = StdioAgentBackend::from_io(host, reader, writer)?;
        Ok(Self {
            backend: Arc::new(backend),
            channel: None,
            connection_id: None,
        })
    }

    /// Build a backend over blocking IO paired with a [`ChannelIo`] handle.
    pub fn from_io_with_channel<R, W>(
        host: HostId,
        reader: R,
        writer: W,
        channel: ChannelIo,
    ) -> Result<Self, String>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        match StdioAgentBackend::from_io(host, reader, writer) {
            Ok(backend) => Ok(Self {
                backend: Arc::new(backend),
                channel: Some(channel),
                connection_id: None,
            }),
            Err(err) => {
                channel.close();
                Err(err)
            }
        }
    }

    /// Underlying `StdioAgentBackend`.
    pub fn inner(&self) -> &Arc<StdioAgentBackend> {
        &self.backend
    }

    /// Whether the attached SSH exec channel or yard-agent pipe has closed.
    pub fn is_closed(&self) -> bool {
        self.backend.is_closed()
            || self
                .channel
                .as_ref()
                .is_some_and(crate::ssh::ChannelIo::is_closed)
    }

    /// SSH connection instance that owns this backend, if attached over SSH.
    pub fn connection_id(&self) -> Option<u64> {
        self.connection_id
    }

    /// Close the underlying SSH exec channel (if attached over SSH).
    pub fn close(&self) {
        if let Some(channel) = &self.channel {
            channel.close();
        }
    }

    pub fn host_id(&self) -> &HostId {
        self.backend.host_id()
    }

    pub fn ping(&self) -> Result<PingInfo, String> {
        self.backend.ping()
    }

    pub fn list_dir(&self, path: &str) -> Result<Vec<DirEntry>, String> {
        self.backend.list_dir(path)
    }

    pub fn list_drives(&self) -> Result<Vec<DriveEntry>, String> {
        self.backend.list_drives()
    }

    pub fn read_file_meta(&self, path: &str) -> Result<FileContentMeta, String> {
        self.backend.read_file_meta(path)
    }

    pub fn read_file_meta_with_encoding(
        &self,
        path: &str,
        encoding: Option<&str>,
    ) -> Result<FileContentMeta, String> {
        self.backend.read_file_meta_with_encoding(path, encoding)
    }

    pub fn read_file_bytes(&self, path: &str, max_bytes: u64) -> Result<FileBytesMeta, String> {
        self.backend.read_file_bytes(path, max_bytes)
    }

    pub fn read_image_thumbnail(
        &self,
        path: &str,
        max_edge: u32,
    ) -> Result<ImageThumbnailMeta, String> {
        self.backend.read_image_thumbnail(path, max_edge)
    }

    pub fn write_uploaded_file(
        &self,
        filename: &str,
        content_base64: &str,
    ) -> Result<UploadedFileMeta, String> {
        self.backend.write_uploaded_file(filename, content_base64)
    }

    pub fn read_file_chunk(
        &self,
        path: &str,
        offset: u64,
        len: u64,
    ) -> Result<FileChunkMeta, String> {
        self.backend.read_file_chunk(path, offset, len)
    }

    pub fn write_file(
        &self,
        path: &str,
        content: &str,
        eol: &str,
        encoding: &str,
        bom: bool,
    ) -> Result<SaveFileResult, String> {
        self.backend.write_file(path, content, eol, encoding, bom)
    }

    pub fn search(
        &self,
        root: &str,
        query: &str,
        case_sensitive: bool,
        use_regex: bool,
        include_glob: Option<&str>,
        max_results: Option<usize>,
    ) -> Result<SearchResponse, String> {
        self.backend.search(
            root,
            query,
            case_sensitive,
            use_regex,
            include_glob,
            max_results,
        )
    }

    pub fn git_status(&self, path: &str) -> Result<GitStatusInfo, String> {
        self.backend.git_status(path)
    }

    pub fn git_diff_file(&self, repo_path: &str, rel_path: &str) -> Result<GitFileDiff, String> {
        self.backend.git_diff_file(repo_path, rel_path)
    }

    pub fn git_diff_binary_file(
        &self,
        repo_path: &str,
        rel_path: &str,
        max_bytes: u64,
    ) -> Result<GitBinaryDiff, String> {
        self.backend
            .git_diff_binary_file(repo_path, rel_path, max_bytes)
    }

    pub fn create_file(&self, path: &str) -> Result<(), String> {
        self.backend.create_file(path)
    }

    pub fn create_dir(&self, path: &str) -> Result<(), String> {
        self.backend.create_dir(path)
    }

    pub fn rename_path(&self, from: &str, to: &str) -> Result<(), String> {
        self.backend.rename_path(from, to)
    }

    pub fn delete_path(&self, path: &str) -> Result<(), String> {
        self.backend.delete_path(path)
    }

    pub fn git_stage(&self, repo_path: &str, path: &str) -> Result<(), String> {
        self.backend.git_stage(repo_path, path)
    }

    pub fn git_unstage(&self, repo_path: &str, path: &str) -> Result<(), String> {
        self.backend.git_unstage(repo_path, path)
    }

    pub fn git_discard(&self, repo_path: &str, path: &str) -> Result<(), String> {
        self.backend.git_discard(repo_path, path)
    }

    pub fn git_commit(&self, repo_path: &str, message: &str) -> Result<String, String> {
        self.backend.git_commit(repo_path, message)
    }

    /// Ask `yard-agent` for read-only transcript candidates.
    pub fn transcript_match(
        &self,
        cwd: &str,
        app_hint: Option<&str>,
        pid_hint: Option<u32>,
        start_ts_ms: Option<u64>,
    ) -> Result<Vec<TranscriptCandidate>, String> {
        self.backend
            .transcript_match(cwd, app_hint, pid_hint, start_ts_ms)
    }

    /// Incrementally tail a remote transcript file via `yard-agent`.
    pub fn transcript_tail(
        &self,
        path: &str,
        cursor: Option<&TranscriptCursor>,
        max_items: Option<usize>,
    ) -> Result<TranscriptTailResult, String> {
        self.backend.transcript_tail(path, cursor, max_items)
    }
}

impl HostBackend for MobileAgentBackend {
    fn host_id(&self) -> &HostId {
        self.backend.host_id()
    }

    fn ping(&self) -> Result<PingInfo, String> {
        self.backend.ping()
    }

    fn list_dir(&self, path: &str) -> Result<Vec<DirEntry>, String> {
        self.backend.list_dir(path)
    }

    fn read_file_meta(&self, path: &str) -> Result<FileContentMeta, String> {
        self.backend.read_file_meta(path)
    }

    fn read_file_meta_with_encoding(
        &self,
        path: &str,
        encoding: Option<&str>,
    ) -> Result<FileContentMeta, String> {
        self.backend.read_file_meta_with_encoding(path, encoding)
    }

    fn read_file_bytes(&self, path: &str, max_bytes: u64) -> Result<FileBytesMeta, String> {
        self.backend.read_file_bytes(path, max_bytes)
    }

    fn read_image_thumbnail(
        &self,
        path: &str,
        max_edge: u32,
    ) -> Result<ImageThumbnailMeta, String> {
        self.backend.read_image_thumbnail(path, max_edge)
    }

    fn write_uploaded_file(
        &self,
        filename: &str,
        content_base64: &str,
    ) -> Result<UploadedFileMeta, String> {
        self.backend.write_uploaded_file(filename, content_base64)
    }

    fn read_file_chunk(
        &self,
        path: &str,
        offset: u64,
        len: u64,
    ) -> Result<FileChunkMeta, String> {
        self.backend.read_file_chunk(path, offset, len)
    }

    fn write_file(
        &self,
        path: &str,
        content: &str,
        eol: &str,
        encoding: &str,
        bom: bool,
    ) -> Result<SaveFileResult, String> {
        self.backend.write_file(path, content, eol, encoding, bom)
    }

    fn search(
        &self,
        root: &str,
        query: &str,
        case_sensitive: bool,
        use_regex: bool,
        include_glob: Option<&str>,
        max_results: Option<usize>,
    ) -> Result<SearchResponse, String> {
        self.backend.search(
            root,
            query,
            case_sensitive,
            use_regex,
            include_glob,
            max_results,
        )
    }

    fn git_status(&self, path: &str) -> Result<GitStatusInfo, String> {
        self.backend.git_status(path)
    }

    fn git_diff_file(&self, repo_path: &str, rel_path: &str) -> Result<GitFileDiff, String> {
        self.backend.git_diff_file(repo_path, rel_path)
    }

    fn git_diff_binary_file(
        &self,
        repo_path: &str,
        rel_path: &str,
        max_bytes: u64,
    ) -> Result<GitBinaryDiff, String> {
        self.backend
            .git_diff_binary_file(repo_path, rel_path, max_bytes)
    }

    fn create_file(&self, path: &str) -> Result<(), String> {
        self.backend.create_file(path)
    }

    fn create_dir(&self, path: &str) -> Result<(), String> {
        self.backend.create_dir(path)
    }

    fn rename_path(&self, from: &str, to: &str) -> Result<(), String> {
        self.backend.rename_path(from, to)
    }

    fn delete_path(&self, path: &str) -> Result<(), String> {
        self.backend.delete_path(path)
    }

    fn git_stage(&self, repo_path: &str, path: &str) -> Result<(), String> {
        self.backend.git_stage(repo_path, path)
    }

    fn git_unstage(&self, repo_path: &str, path: &str) -> Result<(), String> {
        self.backend.git_unstage(repo_path, path)
    }

    fn git_discard(&self, repo_path: &str, path: &str) -> Result<(), String> {
        self.backend.git_discard(repo_path, path)
    }

    fn git_commit(&self, repo_path: &str, message: &str) -> Result<String, String> {
        self.backend.git_commit(repo_path, message)
    }
}

impl Drop for MobileAgentBackend {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::ChannelIo;
    use serde_json::Value;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("build test runtime")
    }

    #[test]
    fn mobile_agent_backend_transcript_and_files_over_channel_io() {
        let runtime = test_runtime();
        let (client_stream, server_stream) = tokio::io::duplex(64 * 1024);
        let (reader, writer, io) = ChannelIo::from_stream(client_stream, runtime.handle());

        let server_task = runtime.spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_stream);
            let mut lines = BufReader::new(read_half).lines();
            while let Some(line) = lines.next_line().await.expect("next agent line") {
                let envelope: yard_core::AgentEnvelope =
                    serde_json::from_str(&line).expect("agent envelope");
                let response = match envelope.request {
                    yard_core::AgentRequest::Ping => {
                        yard_core::AgentResponse::Pong(yard_core::PingInfo {
                            protocol_version: yard_core::AGENT_PROTOCOL_VERSION,
                            agent_version: "0.2.0-test".into(),
                            os: "linux".into(),
                            arch: "x86_64".into(),
                            hostname: Some("duplex".into()),
                            features: vec![],
                        })
                    }
                    yard_core::AgentRequest::TranscriptMatch { cwd, .. } => {
                        yard_core::AgentResponse::TranscriptCandidates {
                            candidates: vec![yard_core::TranscriptCandidate {
                                path: format!("{cwd}/.claude/projects/demo/session.jsonl"),
                                source: yard_core::TranscriptSource::Claude,
                                mtime_ms: Some(1_700_000_000_000),
                                session_start_ms: Some(1_700_000_000_000),
                                score: 100,
                                reason: "test".into(),
                                size_bytes: 42,
                            }],
                        }
                    }
                    yard_core::AgentRequest::TranscriptTail { path, .. } => {
                        yard_core::AgentResponse::TranscriptTail(
                            yard_core::TranscriptTailResult {
                                items: vec![yard_core::ChatItem {
                                    id: "claude:1".into(),
                                    seq: 1,
                                    ts_ms: Some(1_700_000_000_000),
                                    kind: yard_core::ChatItemKind::AssistantText {
                                        markdown: "hello".into(),
                                        streaming: false,
                                    },
                                }],
                                cursor: yard_core::TranscriptCursor {
                                    path: path.clone(),
                                    offset: 128,
                                    inode_or_id: Some("id-1".into()),
                                    first_line_hash: Some("hash".into()),
                                    next_seq: 2,
                                },
                                truncated_reset: false,
                                source: yard_core::TranscriptSource::Claude,
                                context_usage: None,
                            },
                        )
                    }
                    yard_core::AgentRequest::ListDir { path } => {
                        yard_core::AgentResponse::DirEntries {
                            entries: vec![yard_core::DirEntry {
                                name: "file.txt".into(),
                                path: format!("{path}/file.txt"),
                                is_dir: false,
                                size: 3,
                            }],
                        }
                    }
                    other => panic!("unexpected agent request: {other:?}"),
                };
                let reply = yard_core::AgentReply {
                    id: envelope.id,
                    result: Ok(response),
                };
                let wire = format!("{}\n", serde_json::to_string(&reply).unwrap());
                write_half.write_all(wire.as_bytes()).await.unwrap();
                write_half.flush().await.unwrap();
            }
        });

        let backend = MobileAgentBackend::from_io_with_channel(
            HostId::new("duplex"),
            reader,
            writer,
            io.clone(),
        )
        .expect("from_io handshake");
        assert_eq!(backend.ping().expect("ping").agent_version, "0.2.0-test");

        let candidates = backend
            .transcript_match("/home/u/app", Some("claude"), Some(42), Some(1_700_000_000_000))
            .expect("transcript match");
        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates[0].path,
            "/home/u/app/.claude/projects/demo/session.jsonl"
        );

        let tail = backend
            .transcript_tail("/tmp/session.jsonl", None, Some(10))
            .expect("transcript tail");
        assert_eq!(tail.items.len(), 1);
        assert_eq!(tail.cursor.next_seq, 2);
        assert_eq!(tail.source, yard_core::TranscriptSource::Claude);

        let entries = backend.list_dir("/home/u/app").expect("list_dir");
        assert_eq!(entries[0].name, "file.txt");

        // Ensure serialized chat items are compatible with the TS schema.
        let value = serde_json::to_value(&tail.items[0]).expect("serialize chat item");
        assert!(value.get("kind").is_some());
        let _: Value = value;

        backend.close();
        io.close();
        drop(backend);
        runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(2), server_task)
                .await
                .expect("agent wrapper server task should finish")
                .expect("agent wrapper server task join");
        });
    }

    #[test]
    fn mobile_agent_backend_implements_host_backend_trait() {
        fn assert_host_backend<T: HostBackend>() {}
        assert_host_backend::<MobileAgentBackend>();
    }
}
