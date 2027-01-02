//! Shared domain models and `yard-agent` companion protocol types.
//!
//! Kept intentionally dependency-light so `yard-agent` can cross-compile to a
//! small static Linux `musl` binary without pulling in UI or VT crates.

use serde::{Deserialize, Serialize};

pub mod programs;
pub mod tab_sync;

/// Companion protocol version negotiated between `yard-backend` and `yard-agent`.
pub const AGENT_PROTOCOL_VERSION: u32 = 6;

/// `PingInfo::features` capability: `yard-agent --watch` streams transcript deltas.
pub const FEATURE_TRANSCRIPT_WATCH: &str = "transcript_watch";
/// `PingInfo::features` capability: `read_image_thumbnail` returns resized previews.
pub const FEATURE_IMAGE_THUMBNAIL: &str = "image_thumbnail";
/// `PingInfo::features` capability: `write_uploaded_file` stores uploaded binary images.
pub const FEATURE_UPLOAD_BYTES: &str = "upload_bytes";

/// Canonical identifier for a host machine (`"local"`, `"vps"`, `"wsl:ubuntu"`, ...).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostId(pub String);

impl HostId {
    pub const LOCAL: &'static str = "local";

    pub fn local() -> Self {
        Self(Self::LOCAL.to_owned())
    }

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_local(&self) -> bool {
        self.0 == Self::LOCAL
    }
}

/// Host-qualified path so business models never mix local and remote `PathBuf`s.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkspaceUri {
    pub host: HostId,
    pub path: String,
}

impl WorkspaceUri {
    pub fn local(path: impl Into<String>) -> Self {
        Self {
            host: HostId::local(),
            path: path.into(),
        }
    }

    pub fn remote(host: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            host: HostId::new(host),
            path: path.into(),
        }
    }

    pub fn display(&self) -> String {
        if self.host.is_local() {
            self.path.clone()
        } else {
            format!("{}:{}", self.host.0, self.path)
        }
    }
}

/// Polymorphic pane payload reserved for Phase 1 (`Terminal`) and Phase 2
/// (`Editor`, `Diff`, `Preview`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PaneKind {
    Terminal { address: String },
    Editor { uri: WorkspaceUri },
    Diff { uri: WorkspaceUri, base: String },
    Preview { uri: WorkspaceUri },
}

/// Intent emitted when clicking `path:line:col` inside a terminal pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenLocationIntent {
    pub uri: WorkspaceUri,
    pub line: Option<u32>,
    pub col: Option<u32>,
}

/// Directory entry returned by `yard-backend` / `yard-agent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

/// A drive (Windows) or filesystem root (POSIX) offered by the directory browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveEntry {
    /// Display name: `"C:"` on Windows, `"/"` on POSIX hosts.
    pub name: String,
    /// `"fixed" | "removable" | "network" | "cdrom" | "ram" | "unknown" | "root"`.
    pub kind: String,
    /// Volume label when known.
    #[serde(default)]
    pub label: String,
    /// Whether the volume is mounted and readable (empty card readers, etc. are not).
    #[serde(default)]
    pub ready: bool,
}

/// Handshake metadata reported by `yard-agent` on `Ping`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PingInfo {
    pub protocol_version: u32,
    pub agent_version: String,
    pub os: String,
    pub arch: String,
    pub hostname: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
}

/// Text file content and lossless round-trip metadata (`read_file_meta`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileContentMeta {
    pub content: String,
    pub eol: String,
    pub encoding: String,
    pub bom: bool,
    pub truncated: bool,
    pub size: u64,
}

/// Raw binary file payload encoded as standard base64 (`read_file_bytes`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileBytesMeta {
    pub content_base64: String,
    pub size: u64,
    pub truncated: bool,
}

/// Resized thumbnail preview returned by `read_image_thumbnail`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageThumbnailMeta {
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub orig_width: u32,
    pub orig_height: u32,
    pub orig_size: u64,
    pub content_base64: String,
}

/// Result returned by `write_uploaded_file`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadedFileMeta {
    pub path: String,
    pub size: u64,
}

/// Paginated raw file chunk for Hex viewer and large-file browsing (`read_file_chunk`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChunkMeta {
    pub offset: u64,
    pub size: u64,
    pub content_base64: String,
    pub eof: bool,
}

/// Save acknowledgement returned by `write_file`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveFileResult {
    pub bytes_written: usize,
    pub eol: String,
    pub encoding: String,
    pub bom: bool,
}

/// Single working-tree entry returned by `git_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitChange {
    pub path: String,
    pub status: String,
    pub staged: bool,
    pub add: u32,
    pub del: u32,
}

/// Branch and working-tree status returned by `git_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusInfo {
    pub branch: String,
    pub dirty: bool,
    pub changes: Vec<GitChange>,
}

/// `HEAD:<rel>` vs working-tree payload returned by `git_diff_file`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitFileDiff {
    pub path: String,
    pub old_value: String,
    pub new_value: String,
    pub old_encoding: String,
    pub new_encoding: String,
    pub old_eol: String,
    pub new_eol: String,
    pub binary: bool,
    pub truncated: bool,
    pub has_head: bool,
    pub exists_working: bool,
}

/// Binary `HEAD:<rel>` vs working-tree payload encoded as standard base64 (`git_diff_binary_file`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitBinaryDiff {
    pub path: String,
    pub old_base64: Option<String>,
    pub new_base64: Option<String>,
    pub old_size: u64,
    pub new_size: u64,
    pub truncated: bool,
    pub has_head: bool,
    pub exists_working: bool,
}

/// Single line hit returned by `search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMatch {
    pub line: usize,
    pub col: usize,
    pub before: String,
    pub hit: String,
    pub after: String,
}

/// Hits grouped by root-relative path using `/` separators.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchFileGroup {
    pub path: String,
    pub matches: Vec<SearchMatch>,
}

/// Response returned by `search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub query: String,
    pub files: Vec<SearchFileGroup>,
    pub total_matches: usize,
    pub files_scanned: usize,
    pub truncated: bool,
    pub duration_ms: u64,
}

/// Execution status of a normalized transcript tool call.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    #[default]
    Running,
    Done,
    Error,
}

/// One normalized conversation event read from an agent's native `.jsonl` log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ChatItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub ts_ms: Option<u64>,
    #[serde(default)]
    pub kind: ChatItemKind,
}

/// Payload of a [`ChatItem`], normalized across Claude Code and Codex CLI logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatItemKind {
    UserMessage {
        #[serde(default)]
        text: String,
        #[serde(default)]
        attachments: Vec<String>,
    },
    AssistantText {
        #[serde(default)]
        markdown: String,
        #[serde(default)]
        streaming: bool,
    },
    Thought {
        #[serde(default)]
        text: String,
        #[serde(default)]
        duration_ms: Option<u64>,
    },
    ToolCall {
        #[serde(default)]
        name: String,
        #[serde(default)]
        summary: String,
        #[serde(default)]
        input_preview: Option<String>,
        #[serde(default)]
        output_preview: Option<String>,
        #[serde(default)]
        status: ToolStatus,
        #[serde(default)]
        diff_stats: Option<(u32, u32)>,
        #[serde(default)]
        file_path: Option<String>,
        #[serde(default)]
        diff: Option<String>,
    },
    SystemNote {
        #[serde(default)]
        text: String,
    },
    RawFallback {
        #[serde(default)]
        text: String,
    },
}

impl Default for ChatItemKind {
    fn default() -> Self {
        Self::RawFallback { text: String::new() }
    }
}

/// Native agent log family a transcript candidate belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptSource {
    Claude,
    Codex,
    Pi,
    OpenCode,
    Antigravity,
    #[default]
    Unknown,
}

/// Candidate `.jsonl` transcript discovered from a terminal's cwd/pid/start time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TranscriptCandidate {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub source: TranscriptSource,
    #[serde(default)]
    pub mtime_ms: Option<u64>,
    /// Timestamp of the transcript's own first record (when the agent
    /// conversation started), used to keep same-cwd sessions isolated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_start_ms: Option<u64>,
    #[serde(default)]
    pub score: i32,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub size_bytes: u64,
}

/// Incremental read position for [`crate::TranscriptTailResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TranscriptCursor {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub inode_or_id: Option<String>,
    #[serde(default)]
    pub first_line_hash: Option<String>,
    #[serde(default)]
    pub next_seq: u64,
}

impl TranscriptCursor {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            ..Self::default()
        }
    }
}

/// Latest observed context window usage parsed from an agent's transcript.
///
/// Reflects the active prompt/response size of the latest turn (not cumulative
/// session billing totals). Older `yard-agent` binaries omit this field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ContextUsage {
    #[serde(default)]
    pub used_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts_ms: Option<u64>,
}

impl ContextUsage {
    /// Rounded percentage `0..=100` when `window_tokens` is known and non-zero.
    pub fn percent(&self) -> Option<u8> {
        let window = self.window_tokens.filter(|&w| w > 0)?;
        let pct = (u128::from(self.used_tokens) * 100 + u128::from(window) / 2)
            / u128::from(window);
        Some(pct.min(100) as u8)
    }
}

/// Result of an incremental transcript tail. `truncated_reset` is true when the
/// file was truncated or rotated and `items` restarts from the beginning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TranscriptTailResult {
    #[serde(default)]
    pub items: Vec<ChatItem>,
    #[serde(default)]
    pub cursor: TranscriptCursor,
    #[serde(default)]
    pub truncated_reset: bool,
    #[serde(default)]
    pub source: TranscriptSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<ContextUsage>,
}

/// Line-delimited JSON request envelope sent to `yard-agent` over stdio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEnvelope {
    pub id: u64,
    pub request: AgentRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AgentRequest {
    Ping,
    ListDir {
        path: String,
    },
    ListDrives,
    ReadFileMeta {
        path: String,
    },
    ReadFileMetaWithEncoding {
        path: String,
        encoding: Option<String>,
    },
    ReadFileBytes {
        path: String,
        max_bytes: u64,
    },
    ReadImageThumbnail {
        path: String,
        max_edge: u32,
    },
    WriteUploadedFile {
        filename: String,
        content_base64: String,
    },
    ReadFileChunk {
        path: String,
        offset: u64,
        len: u64,
    },
    WriteFile {
        path: String,
        content: String,
        eol: String,
        encoding: String,
        bom: bool,
    },
    Search {
        root: String,
        query: String,
        case_sensitive: bool,
        use_regex: bool,
        include_glob: Option<String>,
        max_results: Option<usize>,
    },
    GitStatus {
        path: String,
    },
    GitDiffFile {
        repo_path: String,
        rel_path: String,
    },
    GitBinaryDiffFile {
        repo_path: String,
        rel_path: String,
        max_bytes: u64,
    },
    CreateFile {
        path: String,
    },
    CreateDir {
        path: String,
    },
    RenamePath {
        from: String,
        to: String,
    },
    DeletePath {
        path: String,
    },
    GitStage {
        repo_path: String,
        path: String,
    },
    GitUnstage {
        repo_path: String,
        path: String,
    },
    GitDiscard {
        repo_path: String,
        path: String,
    },
    GitCommit {
        repo_path: String,
        message: String,
    },
    #[serde(alias = "transcript.match")]
    TranscriptMatch {
        cwd: String,
        #[serde(default)]
        app_hint: Option<String>,
        #[serde(default)]
        pid_hint: Option<u32>,
        #[serde(default)]
        start_ts_ms: Option<u64>,
    },
    #[serde(alias = "transcript.tail")]
    TranscriptTail {
        path: String,
        #[serde(default)]
        cursor: Option<TranscriptCursor>,
        #[serde(default)]
        max_items: Option<usize>,
    },
}

/// Line-delimited JSON response envelope emitted by `yard-agent` over stdio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentReply {
    pub id: u64,
    pub result: Result<AgentResponse, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AgentResponse {
    Pong(PingInfo),
    DirEntries { entries: Vec<DirEntry> },
    Drives { drives: Vec<DriveEntry> },
    FileMeta(FileContentMeta),
    FileBytes(FileBytesMeta),
    ImageThumbnail(ImageThumbnailMeta),
    UploadedFile(UploadedFileMeta),
    FileChunk(FileChunkMeta),
    FileSaved(SaveFileResult),
    SearchResults(SearchResponse),
    GitStatus(GitStatusInfo),
    GitDiff(GitFileDiff),
    GitBinaryDiff(GitBinaryDiff),
    Ack,
    Committed { hash: String },
    TranscriptCandidates { candidates: Vec<TranscriptCandidate> },
    TranscriptTail(TranscriptTailResult),
}

/// Control frames accepted by `yard-agent --watch` on stdin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TranscriptWatchRequest {
    Watch {
        path: String,
        #[serde(default)]
        cursor: Option<TranscriptCursor>,
        #[serde(default)]
        max_items: Option<usize>,
    },
    UpdateCursor {
        cursor: TranscriptCursor,
    },
    Unwatch,
    Ping,
}

/// Event frames emitted by `yard-agent --watch` on stdout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TranscriptWatchEvent {
    Delta(TranscriptTailResult),
    Heartbeat { ts_ms: u64 },
    Error {
        message: String,
        #[serde(default)]
        fatal: bool,
    },
}

/// Splits a canonical SSH target `[user@]host[:port]` into the OpenSSH
/// destination (`[user@]host`) and an optional port. Accepts bracketed IPv6
/// (`user@[::1]:2222`) and leaves unbracketed IPv6 unparsed (no port).
/// Used by both `ssh` invocations and `hc machine add` targets.
pub fn split_ssh_target(target: &str) -> (String, Option<u16>) {
    let target = target.trim();
    let (user, rest) = match target.rsplit_once('@') {
        Some((u, r)) if !r.is_empty() => (Some(u), r),
        _ => (None, target),
    };
    let dest = |host: &str| match user {
        Some(u) => format!("{u}@{host}"),
        None => host.to_owned(),
    };
    if let Some(inner) = rest.strip_prefix('[') {
        if let Some((host, tail)) = inner.split_once(']') {
            let port = tail
                .strip_prefix(':')
                .and_then(|p| p.parse::<u16>().ok());
            return (dest(&format!("[{host}]")), port);
        }
        return (target.to_owned(), None);
    }
    // Only split `host:port` when the host part is not an unbracketed IPv6
    // literal (which contains multiple colons).
    if rest.matches(':').count() == 1
        && let Some((host, port)) = rest.rsplit_once(':')
        && let Ok(port) = port.parse::<u16>()
        && !host.is_empty()
    {
        return (dest(host), Some(port));
    }
    (target.to_owned(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_ssh_target_handles_user_and_port() {
        assert_eq!(split_ssh_target("workpc"), ("workpc".to_owned(), None));
        assert_eq!(
            split_ssh_target("can@10.0.0.7:2222"),
            ("can@10.0.0.7".to_owned(), Some(2222))
        );
        assert_eq!(
            split_ssh_target("root@[::1]:2200"),
            ("root@[::1]".to_owned(), Some(2200))
        );
        assert_eq!(
            split_ssh_target("fe80::1"),
            ("fe80::1".to_owned(), None)
        );
        assert_eq!(split_ssh_target(""), (String::new(), None));
    }

    #[test]
    fn workspace_uri_and_protocol_roundtrip() {
        let local = WorkspaceUri::local("C:/work/neo-yard/src/lib.rs");
        assert!(local.host.is_local());
        assert_eq!(local.display(), "C:/work/neo-yard/src/lib.rs");

        let remote = WorkspaceUri::remote("vps", "/srv/api/main.go");
        assert_eq!(remote.display(), "vps:/srv/api/main.go");

        let env = AgentEnvelope {
            id: 7,
            request: AgentRequest::ListDir {
                path: "/srv/api".into(),
            },
        };
        let wire = serde_json::to_string(&env).unwrap();
        let decoded: AgentEnvelope = serde_json::from_str(&wire).unwrap();
        assert_eq!(decoded, env);

        let pane = PaneKind::Terminal {
            address: "vps/t7".into(),
        };
        let pj = serde_json::to_string(&pane).unwrap();
        assert!(pj.contains("\"kind\":\"terminal\""));

        // Verify every AgentResponse variant round-trips under internally-tagged serde.
        let responses = vec![
            AgentResponse::Pong(PingInfo {
                protocol_version: AGENT_PROTOCOL_VERSION,
                agent_version: "0.1.0".into(),
                os: "linux".into(),
                arch: "x86_64".into(),
                hostname: Some("gw".into()),
                features: vec![FEATURE_TRANSCRIPT_WATCH.to_owned()],
            }),
            AgentResponse::DirEntries {
                entries: vec![DirEntry {
                    name: "a.rs".into(),
                    path: "/root/a.rs".into(),
                    is_dir: false,
                    size: 12,
                }],
            },
            AgentResponse::Drives {
                drives: vec![DriveEntry {
                    name: "C:".into(),
                    kind: "fixed".into(),
                    label: "Windows".into(),
                    ready: true,
                }],
            },
            AgentResponse::FileMeta(FileContentMeta {
                content: "hi\n".into(),
                eol: "LF".into(),
                encoding: "UTF-8".into(),
                bom: false,
                truncated: false,
                size: 3,
            }),
            AgentResponse::FileBytes(FileBytesMeta {
                content_base64: "iVBORw0KGgo=".into(),
                size: 8,
                truncated: false,
            }),
            AgentResponse::FileChunk(FileChunkMeta {
                offset: 0,
                size: 1024,
                content_base64: "AAAA".into(),
                eof: false,
            }),
            AgentResponse::FileSaved(SaveFileResult {
                bytes_written: 3,
                eol: "LF".into(),
                encoding: "UTF-8".into(),
                bom: false,
            }),
            AgentResponse::SearchResults(SearchResponse {
                query: "hi".into(),
                files: vec![],
                total_matches: 0,
                files_scanned: 1,
                truncated: false,
                duration_ms: 1,
            }),
            AgentResponse::GitStatus(GitStatusInfo {
                branch: "main".into(),
                dirty: false,
                changes: vec![],
            }),
            AgentResponse::GitDiff(GitFileDiff {
                path: "a.rs".into(),
                old_value: String::new(),
                new_value: "hi".into(),
                old_encoding: "UTF-8".into(),
                new_encoding: "UTF-8".into(),
                old_eol: "LF".into(),
                new_eol: "LF".into(),
                binary: false,
                truncated: false,
                has_head: false,
                exists_working: true,
            }),
            AgentResponse::GitBinaryDiff(GitBinaryDiff {
                path: "logo.png".into(),
                old_base64: Some("AAAA".into()),
                new_base64: Some("BBBB".into()),
                old_size: 3,
                new_size: 3,
                truncated: false,
                has_head: true,
                exists_working: true,
            }),
            AgentResponse::Ack,
            AgentResponse::Committed {
                hash: "abc1234".into(),
            },
            AgentResponse::TranscriptCandidates {
                candidates: vec![TranscriptCandidate {
                    path: "/home/u/.claude/projects/-home-u-app/s.jsonl".into(),
                    source: TranscriptSource::Claude,
                    mtime_ms: Some(1_700_000_000_000),
                    session_start_ms: Some(1_700_000_000_000),
                    score: 120,
                    reason: "mtime close to start".into(),
                    size_bytes: 42,
                }],
            },
            AgentResponse::TranscriptTail(TranscriptTailResult {
                items: vec![ChatItem {
                    id: "claude:msg:1".into(),
                    seq: 1,
                    ts_ms: Some(1_700_000_000_000),
                    kind: ChatItemKind::ToolCall {
                        name: "Edit".into(),
                        summary: "src/lib.rs".into(),
                        input_preview: Some("{\"file_path\":\"src/lib.rs\"}".into()),
                        output_preview: None,
                        status: ToolStatus::Running,
                        diff_stats: Some((3, 1)),
                        file_path: Some("src/lib.rs".into()),
                        diff: None,
                    },
                }],
                cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                truncated_reset: false,
                source: TranscriptSource::Claude,
                context_usage: Some(ContextUsage {
                    used_tokens: 84_000,
                    window_tokens: Some(200_000),
                    model: Some("claude-sonnet-4-5".into()),
                    ts_ms: Some(1_700_000_000_000),
                }),
            }),
        ];
        for (idx, resp) in responses.into_iter().enumerate() {
            let reply = AgentReply {
                id: idx as u64 + 1,
                result: Ok(resp),
            };
            let wire = serde_json::to_string(&reply).expect("serialize AgentReply");
            let back: AgentReply = serde_json::from_str(&wire).expect("deserialize AgentReply");
            assert_eq!(back, reply);
        }
    }

    #[test]
    fn transcript_types_lenient_deserialize_and_roundtrip() {
        let bare: ChatItem = serde_json::from_str(r#"{"kind":{"type":"raw_fallback"}}"#)
            .expect("lenient chat item");
        assert_eq!(bare.seq, 0);
        assert_eq!(bare.kind, ChatItemKind::RawFallback { text: String::new() });

        let kind: ChatItemKind = serde_json::from_str(
            r#"{"type":"tool_call","name":"Bash","summary":"ls","status":"done"}"#,
        )
        .expect("lenient tool call");
        assert_eq!(
            kind,
            ChatItemKind::ToolCall {
                name: "Bash".into(),
                summary: "ls".into(),
                input_preview: None,
                output_preview: None,
                status: ToolStatus::Done,
                diff_stats: None,
                file_path: None,
                diff: None,
            }
        );

        let candidate: TranscriptCandidate = serde_json::from_str(r#"{"path":"/tmp/a.jsonl"}"#)
            .expect("lenient candidate");
        assert_eq!(candidate.source, TranscriptSource::Unknown);
        assert_eq!(candidate.score, 0);

        let req = AgentEnvelope {
            id: 9,
            request: AgentRequest::TranscriptTail {
                path: "/tmp/a.jsonl".into(),
                cursor: None,
                max_items: None,
            },
        };
        let wire = serde_json::to_string(&req).unwrap();
        assert!(wire.contains("\"op\":\"transcript_tail\""));
        let back: AgentEnvelope = serde_json::from_str(&wire).unwrap();
        assert_eq!(back, req);

        // Older yard-agent replies omit `context_usage`; verify lenient decode and percent math.
        let legacy: TranscriptTailResult =
            serde_json::from_str(r#"{"items":[],"cursor":{"path":"/tmp/a.jsonl"}}"#)
                .expect("legacy transcript tail");
        assert!(legacy.context_usage.is_none());
        let usage = ContextUsage {
            used_tokens: 84_000,
            window_tokens: Some(200_000),
            model: None,
            ts_ms: None,
        };
        assert_eq!(usage.percent(), Some(42));
        let unknown_window = ContextUsage {
            used_tokens: 84_000,
            window_tokens: None,
            model: None,
            ts_ms: None,
        };
        assert_eq!(unknown_window.percent(), None);
        let capped = ContextUsage {
            used_tokens: 250_000,
            window_tokens: Some(200_000),
            model: None,
            ts_ms: None,
        };
        assert_eq!(capped.percent(), Some(100));
    }
}
