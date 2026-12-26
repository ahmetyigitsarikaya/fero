//! Persistent stdio LSP client manager and capability-based `LspToolProvider`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fero_protocol::CapabilityTag;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::error::{CoreError, Result};
use crate::process_util::{
    assign_child_to_job, configure_hidden_tokio_command, set_clean_current_dir_tokio,
    WindowsJobObject,
};
use crate::tool_platform::{ToolProvider, ToolSpec};
use crate::tools::{resolve_workspace_path, strip_windows_verbatim_prefix, ToolOutput};

use super::lsp::{decode_lsp_frame, encode_lsp_frame, parse_publish_diagnostics, LspServerSpec};
use super::DiagnosticItem;

/// Timeout for the initial LSP `initialize` handshake.
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(10);

/// Timeout for standard LSP navigation/hover requests.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Timeout for graceful LSP `shutdown` requests.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

/// Map of in-flight JSON-RPC request IDs to their response channels.
type PendingLspMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>;

/// Live cache of `textDocument/publishDiagnostics` keyed by normalized file URI.
type DiagnosticsCache = Arc<Mutex<HashMap<String, Vec<DiagnosticItem>>>>;

/// Tracked open documents keyed by file URI.
type OpenDocsMap = Arc<Mutex<HashMap<String, OpenDocumentState>>>;

/// Key uniquely identifying a cached LSP server process (server preset name + clean workspace root).
type ServerKey = (String, PathBuf);

/// Map of active persistent LSP server sessions.
type ServerPool = Arc<Mutex<HashMap<ServerKey, Arc<LspSession>>>>;

/// Tracked version and content digest for a document opened in an LSP server.
#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenDocumentState {
    version: i32,
    content_hash: [u8; 32],
}

/// Normalized 1-based source location returned by LSP navigation queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspLocation {
    pub path: String,
    pub line: usize,
    pub column: usize,
}

/// Persistent background LSP server session communicating over stdio JSON-RPC frames.
struct LspSession {
    spec: LspServerSpec,
    writer_tx: mpsc::UnboundedSender<Vec<u8>>,
    pending: PendingLspMap,
    diagnostics: DiagnosticsCache,
    open_docs: OpenDocsMap,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    child: Mutex<Option<tokio::process::Child>>,
    _job: Option<WindowsJobObject>,
    reader_task: Mutex<Option<JoinHandle<()>>>,
    writer_task: Mutex<Option<JoinHandle<()>>>,
}

impl LspSession {
    /// Spawn a persistent LSP server process and complete the `initialize` / `initialized` handshake.
    async fn start(spec: LspServerSpec, workspace: &Path) -> Result<Arc<Self>> {
        let binary_path = which::which(&spec.binary).map_err(|err| {
            CoreError::Transport(format!("LSP binary '{}' not found: {err}", spec.binary))
        })?;
        let clean_workspace = strip_windows_verbatim_prefix(workspace);

        let mut cmd = tokio::process::Command::new(binary_path);
        cmd.args(&spec.args);
        configure_hidden_tokio_command(&mut cmd);
        set_clean_current_dir_tokio(&mut cmd, &clean_workspace);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        let mut child = cmd.spawn().map_err(|err| {
            CoreError::Transport(format!("failed to spawn LSP '{}': {err}", spec.name))
        })?;
        let job = assign_child_to_job(&child);

        let stdin = child.stdin.take().ok_or_else(|| {
            CoreError::Transport(format!("LSP '{}' missing piped stdin", spec.name))
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            CoreError::Transport(format!("LSP '{}' missing piped stdout", spec.name))
        })?;

        let (writer_tx, writer_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let pending: PendingLspMap = Arc::new(Mutex::new(HashMap::new()));
        let diagnostics: DiagnosticsCache = Arc::new(Mutex::new(HashMap::new()));
        let open_docs: OpenDocsMap = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));

        let writer_alive = Arc::clone(&alive);
        let writer_name = spec.name.clone();
        let writer_task = tokio::spawn(async move {
            run_writer_loop(stdin, writer_rx, writer_alive, &writer_name).await;
        });

        let reader_pending = Arc::clone(&pending);
        let reader_diagnostics = Arc::clone(&diagnostics);
        let reader_alive = Arc::clone(&alive);
        let reader_writer_tx = writer_tx.clone();
        let reader_name = spec.name.clone();
        let reader_task = tokio::spawn(async move {
            run_reader_loop(
                stdout,
                reader_pending,
                reader_diagnostics,
                reader_writer_tx,
                reader_alive,
                &reader_name,
            )
            .await;
        });

        let session = Arc::new(Self {
            spec,
            writer_tx,
            pending,
            diagnostics,
            open_docs,
            next_id: AtomicU64::new(1),
            alive,
            child: Mutex::new(Some(child)),
            _job: job,
            reader_task: Mutex::new(Some(reader_task)),
            writer_task: Mutex::new(Some(writer_task)),
        });

        if let Err(err) = session.initialize(&clean_workspace).await {
            session.shutdown().await;
            return Err(err);
        }

        Ok(session)
    }

    /// Return whether the background LSP server is still running.
    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Perform the LSP `initialize` request + `initialized` notification handshake.
    async fn initialize(&self, clean_workspace: &Path) -> Result<()> {
        let root_uri = path_to_file_uri(clean_workspace);
        let workspace_name = clean_workspace
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace");

        let params = json!({
            "processId": std::process::id(),
            "rootUri": root_uri,
            "rootPath": clean_workspace.to_string_lossy(),
            "capabilities": {
                "textDocument": {
                    "definition": { "linkSupport": true },
                    "references": {},
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "publishDiagnostics": {}
                }
            },
            "workspaceFolders": [{
                "uri": root_uri,
                "name": workspace_name
            }]
        });

        let _ = self
            .send_request("initialize", params, INITIALIZE_TIMEOUT)
            .await?;
        self.send_notification("initialized", json!({}))?;
        Ok(())
    }

    /// Send a JSON-RPC request and await its matched response with a timeout.
    async fn send_request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        if !self.is_alive() {
            return Err(CoreError::Transport(format!(
                "LSP '{}' is not running",
                self.spec.name
            )));
        }

        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut map = lock_unpoisoned(&self.pending);
            map.insert(id, tx);
        }

        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let frame = encode_lsp_frame(&msg);

        if self.writer_tx.send(frame).is_err() {
            let mut map = lock_unpoisoned(&self.pending);
            map.remove(&id);
            self.alive.store(false, Ordering::Release);
            return Err(CoreError::Transport(format!(
                "LSP '{}' stdin channel closed",
                self.spec.name
            )));
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(CoreError::Transport(format!(
                "LSP '{}' response channel closed for '{}'",
                self.spec.name, method
            ))),
            Err(_) => {
                let mut map = lock_unpoisoned(&self.pending);
                map.remove(&id);
                Err(CoreError::Transport(format!(
                    "LSP '{}' timed out after {}s on '{}'",
                    self.spec.name,
                    timeout.as_secs(),
                    method
                )))
            }
        }
    }

    /// Send a JSON-RPC notification without expecting a response.
    fn send_notification(&self, method: &str, params: Value) -> Result<()> {
        if !self.is_alive() {
            return Err(CoreError::Transport(format!(
                "LSP '{}' is not running",
                self.spec.name
            )));
        }
        let msg = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        let frame = encode_lsp_frame(&msg);
        self.writer_tx.send(frame).map_err(|_| {
            self.alive.store(false, Ordering::Release);
            CoreError::Transport(format!("LSP '{}' stdin channel closed", self.spec.name))
        })
    }

    /// Ensure `abs_path` is opened in the LSP server and synchronized with its latest content.
    async fn sync_document(&self, abs_path: &Path, ext: &str) -> Result<String> {
        let content = tokio::fs::read_to_string(abs_path).await?;
        let uri = path_to_file_uri(abs_path);
        let content_hash = sha256_digest(content.as_bytes());
        let language_id = language_id_for_extension(ext, &self.spec);

        enum SyncAction {
            Open { version: i32 },
            Change { version: i32 },
            None,
        }

        let action = {
            let mut docs = lock_unpoisoned(&self.open_docs);
            match docs.get_mut(&uri) {
                None => {
                    docs.insert(
                        uri.clone(),
                        OpenDocumentState {
                            version: 1,
                            content_hash,
                        },
                    );
                    SyncAction::Open { version: 1 }
                }
                Some(state) if state.content_hash != content_hash => {
                    state.version = state.version.saturating_add(1);
                    state.content_hash = content_hash;
                    SyncAction::Change {
                        version: state.version,
                    }
                }
                Some(_) => SyncAction::None,
            }
        };

        match action {
            SyncAction::Open { version } => {
                self.send_notification(
                    "textDocument/didOpen",
                    json!({
                        "textDocument": {
                            "uri": uri,
                            "languageId": language_id,
                            "version": version,
                            "text": content
                        }
                    }),
                )?;
            }
            SyncAction::Change { version } => {
                self.send_notification(
                    "textDocument/didChange",
                    json!({
                        "textDocument": {
                            "uri": uri,
                            "version": version
                        },
                        "contentChanges": [{ "text": content }]
                    }),
                )?;
            }
            SyncAction::None => {}
        }

        Ok(uri)
    }

    /// Return cached `textDocument/publishDiagnostics` entries for `uri_key`.
    fn cached_diagnostics_for_key(&self, uri_key: &str) -> Option<Vec<DiagnosticItem>> {
        let cache = lock_unpoisoned(&self.diagnostics);
        cache.get(uri_key).cloned()
    }

    /// Gracefully shut down the LSP server and terminate its background tasks/process.
    async fn shutdown(&self) {
        if self.is_alive() {
            let _ = self
                .send_request("shutdown", Value::Null, SHUTDOWN_TIMEOUT)
                .await;
            let _ = self.send_notification("exit", Value::Null);
        }
        self.alive.store(false, Ordering::Release);

        let reader_handle = lock_unpoisoned(&self.reader_task).take();
        if let Some(handle) = reader_handle {
            handle.abort();
        }
        let writer_handle = lock_unpoisoned(&self.writer_task).take();
        if let Some(handle) = writer_handle {
            handle.abort();
        }

        let mut child_guard = lock_unpoisoned(&self.child);
        if let Some(ref mut child) = *child_guard {
            let _ = child.start_kill();
        }
        *child_guard = None;
    }
}

/// Persistent manager lazily spawning and caching live stdio LSP server processes.
#[derive(Clone, Default)]
pub struct LspManager {
    servers: ServerPool,
}

impl LspManager {
    /// Create a new empty `LspManager`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Query `textDocument/definition` at a 1-based `line` and `column`.
    pub async fn goto_definition(
        &self,
        workspace: &Path,
        rel_path: &str,
        line: usize,
        column: usize,
    ) -> Result<Value> {
        let (abs_path, ext, session) =
            match self.resolve_and_get_session(workspace, rel_path).await? {
                SessionLookup::Ready {
                    abs_path,
                    ext,
                    session,
                } => (abs_path, ext, session),
                SessionLookup::Unavailable { reason } => {
                    return Ok(json!({ "available": false, "reason": reason }));
                }
            };

        let uri = session.sync_document(&abs_path, &ext).await?;
        let params = text_document_position_params(&uri, line, column);
        let raw = session
            .send_request("textDocument/definition", params, REQUEST_TIMEOUT)
            .await?;
        let locations = parse_lsp_locations(&raw, workspace);

        Ok(json!({
            "available": true,
            "server": session.spec.name,
            "locations": locations
        }))
    }

    /// Query `textDocument/references` at a 1-based `line` and `column`.
    pub async fn find_references(
        &self,
        workspace: &Path,
        rel_path: &str,
        line: usize,
        column: usize,
        include_declaration: bool,
    ) -> Result<Value> {
        let (abs_path, ext, session) =
            match self.resolve_and_get_session(workspace, rel_path).await? {
                SessionLookup::Ready {
                    abs_path,
                    ext,
                    session,
                } => (abs_path, ext, session),
                SessionLookup::Unavailable { reason } => {
                    return Ok(json!({ "available": false, "reason": reason }));
                }
            };

        let uri = session.sync_document(&abs_path, &ext).await?;
        let params = json!({
            "textDocument": { "uri": uri },
            "position": {
                "line": line.saturating_sub(1),
                "character": column.saturating_sub(1)
            },
            "context": {
                "includeDeclaration": include_declaration
            }
        });
        let raw = session
            .send_request("textDocument/references", params, REQUEST_TIMEOUT)
            .await?;
        let locations = parse_lsp_locations(&raw, workspace);

        Ok(json!({
            "available": true,
            "server": session.spec.name,
            "locations": locations
        }))
    }

    /// Query `textDocument/hover` at a 1-based `line` and `column`.
    pub async fn hover(
        &self,
        workspace: &Path,
        rel_path: &str,
        line: usize,
        column: usize,
    ) -> Result<Value> {
        let (abs_path, ext, session) =
            match self.resolve_and_get_session(workspace, rel_path).await? {
                SessionLookup::Ready {
                    abs_path,
                    ext,
                    session,
                } => (abs_path, ext, session),
                SessionLookup::Unavailable { reason } => {
                    return Ok(json!({ "available": false, "reason": reason }));
                }
            };

        let uri = session.sync_document(&abs_path, &ext).await?;
        let params = text_document_position_params(&uri, line, column);
        let raw = session
            .send_request("textDocument/hover", params, REQUEST_TIMEOUT)
            .await?;
        let contents = parse_hover_contents(&raw);

        Ok(json!({
            "available": true,
            "server": session.spec.name,
            "contents": contents
        }))
    }

    /// Return the latest cached `textDocument/publishDiagnostics` items for `rel_path`.
    pub async fn cached_diagnostics(
        &self,
        workspace: &Path,
        rel_path: &str,
    ) -> Vec<DiagnosticItem> {
        let abs_path = resolve_workspace_path(workspace, rel_path)
            .unwrap_or_else(|_| strip_windows_verbatim_prefix(&workspace.join(rel_path)));
        let uri_key = normalize_uri_key(&path_to_file_uri(&abs_path));

        let sessions: Vec<Arc<LspSession>> = {
            let pool = lock_unpoisoned(&self.servers);
            pool.values().cloned().collect()
        };

        for session in sessions {
            if let Some(items) = session.cached_diagnostics_for_key(&uri_key) {
                return items;
            }
        }
        Vec::new()
    }

    /// Gracefully shut down and remove all cached LSP server sessions.
    pub async fn shutdown_all(&self) {
        let sessions: Vec<Arc<LspSession>> = {
            let mut pool = lock_unpoisoned(&self.servers);
            pool.drain().map(|(_, session)| session).collect()
        };

        for session in sessions {
            session.shutdown().await;
        }
    }

    /// Resolve `rel_path` inside `workspace` and obtain (or lazily spawn) its matching LSP session.
    async fn resolve_and_get_session(
        &self,
        workspace: &Path,
        rel_path: &str,
    ) -> Result<SessionLookup> {
        let abs_path = resolve_workspace_path(workspace, rel_path)?;
        let ext = abs_path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();

        if ext.is_empty() {
            return Ok(SessionLookup::Unavailable {
                reason: format!("File '{}' has no extension for LSP lookup", rel_path),
            });
        }

        let Some(spec) = LspServerSpec::for_extension(&ext) else {
            return Ok(SessionLookup::Unavailable {
                reason: format!("No LSP server configured for extension '.{}'", ext),
            });
        };

        if !spec.is_available() {
            return Ok(SessionLookup::Unavailable {
                reason: format!(
                    "LSP server binary '{}' is not installed or not on PATH",
                    spec.binary
                ),
            });
        }

        let ws_canon_raw = workspace
            .canonicalize()
            .unwrap_or_else(|_| workspace.to_path_buf());
        let clean_workspace = strip_windows_verbatim_prefix(&ws_canon_raw);
        let key: ServerKey = (spec.name.clone(), clean_workspace.clone());

        let existing = {
            let pool = lock_unpoisoned(&self.servers);
            pool.get(&key).cloned()
        };
        if let Some(session) = existing {
            if session.is_alive() {
                return Ok(SessionLookup::Ready {
                    abs_path,
                    ext,
                    session,
                });
            }
        }

        let started = LspSession::start(spec, &clean_workspace).await?;
        let (active, duplicate) = {
            let mut pool = lock_unpoisoned(&self.servers);
            if let Some(prev) = pool.get(&key) {
                if prev.is_alive() {
                    (Arc::clone(prev), Some(started))
                } else {
                    pool.insert(key, Arc::clone(&started));
                    (started, None)
                }
            } else {
                pool.insert(key, Arc::clone(&started));
                (started, None)
            }
        };

        if let Some(dup) = duplicate {
            dup.shutdown().await;
        }

        Ok(SessionLookup::Ready {
            abs_path,
            ext,
            session: active,
        })
    }
}

enum SessionLookup {
    Ready {
        abs_path: PathBuf,
        ext: String,
        session: Arc<LspSession>,
    },
    Unavailable {
        reason: String,
    },
}

/// Capability-based `ToolProvider` exposing live LSP navigation and hover tools.
pub struct LspToolProvider {
    manager: LspManager,
}

impl LspToolProvider {
    /// Create a new `LspToolProvider` backed by `manager`.
    pub fn new(manager: LspManager) -> Self {
        Self { manager }
    }

    /// Return the static list of LSP tool specifications (`CapabilityTag::CodeSearch`).
    pub fn tool_specs() -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "lsp_goto_definition".to_string(),
                description:
                    "Resolve symbol definition locations using a persistent Language Server (1-based line and column)."
                        .to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Workspace-relative path to the source file."
                        },
                        "line": {
                            "type": "integer",
                            "minimum": 1,
                            "description": "1-based line number of the symbol."
                        },
                        "column": {
                            "type": "integer",
                            "minimum": 1,
                            "description": "1-based column number of the symbol."
                        }
                    },
                    "required": ["path", "line", "column"]
                }),
                capability: CapabilityTag::CodeSearch,
            },
            ToolSpec {
                name: "lsp_find_references".to_string(),
                description:
                    "Find all workspace references to a symbol using a persistent Language Server (1-based line and column)."
                        .to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Workspace-relative path to the source file."
                        },
                        "line": {
                            "type": "integer",
                            "minimum": 1,
                            "description": "1-based line number of the symbol."
                        },
                        "column": {
                            "type": "integer",
                            "minimum": 1,
                            "description": "1-based column number of the symbol."
                        },
                        "include_declaration": {
                            "type": "boolean",
                            "description": "Whether to include the symbol declaration in results (default: true)."
                        }
                    },
                    "required": ["path", "line", "column"]
                }),
                capability: CapabilityTag::CodeSearch,
            },
            ToolSpec {
                name: "lsp_hover".to_string(),
                description:
                    "Retrieve type signature and documentation hover text for a symbol using a persistent Language Server (1-based line and column)."
                        .to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Workspace-relative path to the source file."
                        },
                        "line": {
                            "type": "integer",
                            "minimum": 1,
                            "description": "1-based line number of the symbol."
                        },
                        "column": {
                            "type": "integer",
                            "minimum": 1,
                            "description": "1-based column number of the symbol."
                        }
                    },
                    "required": ["path", "line", "column"]
                }),
                capability: CapabilityTag::CodeSearch,
            },
        ]
    }
}

#[async_trait::async_trait]
impl ToolProvider for LspToolProvider {
    fn capability(&self) -> CapabilityTag {
        CapabilityTag::CodeSearch
    }

    fn specs(&self) -> Vec<ToolSpec> {
        Self::tool_specs()
    }

    async fn execute(&self, tool_name: &str, args: &Value, workspace: &Path) -> Result<ToolOutput> {
        let path = required_str_arg(args, "path")?;
        let line = required_usize_arg(args, "line")?;
        let column = required_usize_arg(args, "column")?;

        let value = match tool_name {
            "lsp_goto_definition" => {
                self.manager
                    .goto_definition(workspace, path, line, column)
                    .await?
            }
            "lsp_find_references" => {
                let include_declaration = args
                    .get("include_declaration")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                self.manager
                    .find_references(workspace, path, line, column, include_declaration)
                    .await?
            }
            "lsp_hover" => self.manager.hover(workspace, path, line, column).await?,
            _ => return Err(CoreError::CapabilityNotFound(tool_name.to_string())),
        };

        Ok(ToolOutput { ok: true, value })
    }
}

async fn run_writer_loop(
    mut stdin: tokio::process::ChildStdin,
    mut rx: mpsc::UnboundedReceiver<Vec<u8>>,
    alive: Arc<AtomicBool>,
    server_name: &str,
) {
    while let Some(frame) = rx.recv().await {
        if let Err(err) = stdin.write_all(&frame).await {
            warn!(server = %server_name, error = %err, "LSP stdin write failed");
            break;
        }
        if let Err(err) = stdin.flush().await {
            warn!(server = %server_name, error = %err, "LSP stdin flush failed");
            break;
        }
    }
    alive.store(false, Ordering::Release);
}

async fn run_reader_loop(
    mut stdout: tokio::process::ChildStdout,
    pending: PendingLspMap,
    diagnostics: DiagnosticsCache,
    writer_tx: mpsc::UnboundedSender<Vec<u8>>,
    alive: Arc<AtomicBool>,
    server_name: &str,
) {
    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];

    loop {
        match stdout.read(&mut chunk).await {
            Ok(0) => {
                debug!(server = %server_name, "LSP stdout reached EOF");
                break;
            }
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                while let Some((msg, consumed)) = decode_lsp_frame(&buf) {
                    buf.drain(..consumed);
                    handle_incoming_message(&msg, &pending, &diagnostics, &writer_tx);
                }
            }
            Err(err) => {
                warn!(server = %server_name, error = %err, "LSP stdout read error");
                break;
            }
        }
    }

    alive.store(false, Ordering::Release);
    let remaining: Vec<oneshot::Sender<Result<Value>>> = {
        let mut map = lock_unpoisoned(&pending);
        map.drain().map(|(_, tx)| tx).collect()
    };
    for tx in remaining {
        let _ = tx.send(Err(CoreError::Transport(format!(
            "LSP '{}' exited before responding",
            server_name
        ))));
    }
}

fn handle_incoming_message(
    msg: &Value,
    pending: &PendingLspMap,
    diagnostics: &DiagnosticsCache,
    writer_tx: &mpsc::UnboundedSender<Vec<u8>>,
) {
    let has_method = msg.get("method").and_then(Value::as_str).is_some();
    let id = msg.get("id");

    // Server-to-client request: acknowledge with null result so the server never stalls.
    if has_method && id.is_some() {
        if let Some(req_id) = id {
            let reply = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": Value::Null
            });
            let _ = writer_tx.send(encode_lsp_frame(&reply));
        }
        return;
    }

    // Response to one of our outgoing requests.
    if !has_method {
        if let Some(req_id) = id.and_then(Value::as_u64) {
            let sender = {
                let mut map = lock_unpoisoned(pending);
                map.remove(&req_id)
            };
            if let Some(tx) = sender {
                let outcome = if let Some(err) = msg.get("error").filter(|v| !v.is_null()) {
                    let message = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown LSP error");
                    Err(CoreError::Transport(format!("LSP error: {message}")))
                } else {
                    Ok(msg.get("result").cloned().unwrap_or(Value::Null))
                };
                let _ = tx.send(outcome);
            }
        }
        return;
    }

    // Server notification: capture `textDocument/publishDiagnostics`.
    if msg.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics") {
        if let Some(uri) = msg
            .get("params")
            .and_then(|p| p.get("uri"))
            .and_then(Value::as_str)
        {
            let items = parse_publish_diagnostics(msg);
            let key = normalize_uri_key(uri);
            let mut cache = lock_unpoisoned(diagnostics);
            cache.insert(key, items);
        }
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn sha256_digest(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn text_document_position_params(uri: &str, line: usize, column: usize) -> Value {
    json!({
        "textDocument": { "uri": uri },
        "position": {
            "line": line.saturating_sub(1),
            "character": column.saturating_sub(1)
        }
    })
}

fn language_id_for_extension<'a>(ext: &str, spec: &'a LspServerSpec) -> &'a str {
    match ext {
        "rs" => "rust",
        "ts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "py" => "python",
        _ => spec
            .language_ids
            .first()
            .map(String::as_str)
            .unwrap_or("plaintext"),
    }
}

fn required_str_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| CoreError::InvalidParams(format!("missing or invalid '{name}' parameter")))
}

fn required_usize_arg(args: &Value, name: &str) -> Result<usize> {
    let raw = args.get(name).and_then(Value::as_u64).ok_or_else(|| {
        CoreError::InvalidParams(format!("missing or invalid '{name}' parameter"))
    })?;
    let val = usize::try_from(raw)
        .map_err(|_| CoreError::InvalidParams(format!("'{name}' value out of range")))?;
    if val == 0 {
        return Err(CoreError::InvalidParams(format!(
            "'{name}' must be a 1-based positive integer"
        )));
    }
    Ok(val)
}

/// Convert a filesystem path into a `file://` URI (supporting Windows drive letters and Unix paths).
pub fn path_to_file_uri(path: &Path) -> String {
    let clean = strip_windows_verbatim_prefix(path);
    let raw = clean.to_string_lossy().replace('\\', "/");
    let encoded = percent_encode_uri_path(&raw);

    let bytes = encoded.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        format!("file:///{encoded}")
    } else if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

/// Convert a `file://` URI into a clean filesystem path string.
pub fn file_uri_to_path(uri: &str) -> String {
    let Some(stripped) = uri.strip_prefix("file://") else {
        return uri.to_string();
    };
    let decoded = percent_decode(stripped);
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        decoded[1..].to_string()
    } else {
        decoded
    }
}

fn normalize_uri_key(uri: &str) -> String {
    let path = file_uri_to_path(uri).replace('\\', "/");
    if cfg!(windows) {
        path.to_ascii_lowercase()
    } else {
        path
    }
}

fn percent_encode_uri_path(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'/' | b':'
                    | b'-'
                    | b'_'
                    | b'.'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b'@'
            );
        if keep {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Parse an LSP `Location | Location[] | LocationLink[] | null` payload into 1-based `LspLocation`s.
pub fn parse_lsp_locations(result: &Value, workspace: &Path) -> Vec<LspLocation> {
    match result {
        Value::Null => Vec::new(),
        Value::Array(items) => items
            .iter()
            .filter_map(|item| parse_single_location(item, workspace))
            .collect(),
        Value::Object(_) => parse_single_location(result, workspace)
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_single_location(item: &Value, workspace: &Path) -> Option<LspLocation> {
    // Support both `Location` (`uri` + `range`) and `LocationLink` (`targetUri` + `targetSelectionRange` / `targetRange`).
    let (uri, start) = if let Some(uri) = item.get("uri").and_then(Value::as_str) {
        let start = item.get("range")?.get("start")?;
        (uri, start)
    } else {
        let target_uri = item.get("targetUri").and_then(Value::as_str)?;
        let range = item
            .get("targetSelectionRange")
            .or_else(|| item.get("targetRange"))?;
        let start = range.get("start")?;
        (target_uri, start)
    };

    let line = usize::try_from(start.get("line")?.as_u64()?)
        .ok()?
        .saturating_add(1);
    let column = usize::try_from(start.get("character")?.as_u64()?)
        .ok()?
        .saturating_add(1);
    let path = relativize_uri_path(uri, workspace);

    Some(LspLocation { path, line, column })
}

fn relativize_uri_path(uri: &str, workspace: &Path) -> String {
    let raw_path = file_uri_to_path(uri);
    let clean_ws = strip_windows_verbatim_prefix(
        &workspace
            .canonicalize()
            .unwrap_or_else(|_| workspace.to_path_buf()),
    );
    let ws_norm = clean_ws
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    let path_norm = raw_path.replace('\\', "/");

    let prefix = format!("{ws_norm}/");
    if cfg!(windows) {
        if path_norm
            .to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
        {
            return path_norm[prefix.len()..].to_string();
        }
    } else if let Some(rel) = path_norm.strip_prefix(&prefix) {
        return rel.to_string();
    }

    path_norm
}

/// Extract clean markdown/plaintext hover content from an LSP `Hover | null` response.
pub fn parse_hover_contents(result: &Value) -> Option<String> {
    let contents = result.get("contents")?;
    let text = format_hover_value(contents)?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn format_hover_value(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Object(map) => {
            let val = map.get("value").and_then(Value::as_str)?.trim();
            if val.is_empty() {
                return None;
            }
            if let Some(lang) = map.get("language").and_then(Value::as_str) {
                let lang = lang.trim();
                if !lang.is_empty() {
                    return Some(format!("```{lang}\n{val}\n```"));
                }
            }
            Some(val.to_string())
        }
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().filter_map(format_hover_value).collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join("\n\n"))
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn path_to_file_uri_handles_windows_and_unix_paths() {
        assert_eq!(
            path_to_file_uri(Path::new(r"C:\Users\dev\my project\src\main.rs")),
            "file:///C:/Users/dev/my%20project/src/main.rs"
        );
        assert_eq!(
            path_to_file_uri(Path::new(r"\\?\C:\Users\dev\repo\lib.rs")),
            "file:///C:/Users/dev/repo/lib.rs"
        );
        assert_eq!(
            path_to_file_uri(Path::new("/home/dev/project/src/app.ts")),
            "file:///home/dev/project/src/app.ts"
        );
        assert_eq!(
            file_uri_to_path("file:///C%3A/Users/dev/my%20project/src/main.rs"),
            "C:/Users/dev/my project/src/main.rs"
        );
        assert_eq!(
            file_uri_to_path("file:///home/dev/project/src/app.ts"),
            "/home/dev/project/src/app.ts"
        );
    }

    #[test]
    fn parse_lsp_locations_handles_location_and_location_link_arrays() {
        let workspace = Path::new("/workspace/proj");

        let single_loc = json!({
            "uri": "file:///workspace/proj/src/lib.rs",
            "range": {
                "start": { "line": 14, "character": 3 },
                "end": { "line": 14, "character": 10 }
            }
        });
        let parsed_single = parse_lsp_locations(&single_loc, workspace);
        assert_eq!(
            parsed_single,
            vec![LspLocation {
                path: "src/lib.rs".to_string(),
                line: 15,
                column: 4,
            }]
        );

        let mixed_array = json!([
            {
                "uri": "file:///workspace/proj/src/a.rs",
                "range": {
                    "start": { "line": 0, "character": 0 },
                    "end": { "line": 0, "character": 5 }
                }
            },
            {
                "targetUri": "file:///workspace/proj/src/b.rs",
                "targetRange": {
                    "start": { "line": 20, "character": 0 },
                    "end": { "line": 30, "character": 1 }
                },
                "targetSelectionRange": {
                    "start": { "line": 21, "character": 7 },
                    "end": { "line": 21, "character": 15 }
                }
            }
        ]);
        let parsed_array = parse_lsp_locations(&mixed_array, workspace);
        assert_eq!(
            parsed_array,
            vec![
                LspLocation {
                    path: "src/a.rs".to_string(),
                    line: 1,
                    column: 1,
                },
                LspLocation {
                    path: "src/b.rs".to_string(),
                    line: 22,
                    column: 8,
                },
            ]
        );

        assert!(parse_lsp_locations(&Value::Null, workspace).is_empty());
    }

    #[test]
    fn parse_hover_contents_handles_markup_marked_string_and_array() {
        let markup = json!({
            "contents": {
                "kind": "markdown",
                "value": "```rust\nfn answer() -> usize\n```\nReturns 42."
            }
        });
        assert_eq!(
            parse_hover_contents(&markup).as_deref(),
            Some("```rust\nfn answer() -> usize\n```\nReturns 42.")
        );

        let marked_string = json!({
            "contents": {
                "language": "typescript",
                "value": "const count: number"
            }
        });
        assert_eq!(
            parse_hover_contents(&marked_string).as_deref(),
            Some("```typescript\nconst count: number\n```")
        );

        let array_hover = json!({
            "contents": [
                { "language": "rust", "value": "pub struct Foo" },
                "Documentation for Foo."
            ]
        });
        assert_eq!(
            parse_hover_contents(&array_hover).as_deref(),
            Some("```rust\npub struct Foo\n```\n\nDocumentation for Foo.")
        );

        assert_eq!(parse_hover_contents(&Value::Null), None);
    }

    #[tokio::test]
    async fn unavailable_extension_returns_graceful_unavailable_payload() {
        let dir = TempDir::new().expect("tempdir");
        let file_path = dir.path().join("notes.unknownext");
        std::fs::write(&file_path, "hello world").expect("write file");

        let manager = LspManager::new();
        let def = manager
            .goto_definition(dir.path(), "notes.unknownext", 1, 1)
            .await
            .expect("should return graceful json");
        assert_eq!(def["available"], false);
        assert!(def["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("No LSP server"));

        let refs = manager
            .find_references(dir.path(), "notes.unknownext", 1, 1, true)
            .await
            .expect("should return graceful json");
        assert_eq!(refs["available"], false);

        let hover = manager
            .hover(dir.path(), "notes.unknownext", 1, 1)
            .await
            .expect("should return graceful json");
        assert_eq!(hover["available"], false);
    }

    #[tokio::test]
    async fn lsp_tool_provider_exposes_three_code_search_tools_and_dispatches() {
        let specs = LspToolProvider::tool_specs();
        assert_eq!(specs.len(), 3);
        let names: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["lsp_goto_definition", "lsp_find_references", "lsp_hover"]
        );
        assert!(specs
            .iter()
            .all(|s| s.capability == CapabilityTag::CodeSearch));

        let dir = TempDir::new().expect("tempdir");
        std::fs::write(dir.path().join("readme.unknownext"), "test").expect("write file");

        let provider = LspToolProvider::new(LspManager::new());
        let out = provider
            .execute(
                "lsp_hover",
                &json!({ "path": "readme.unknownext", "line": 1, "column": 1 }),
                dir.path(),
            )
            .await
            .expect("provider execution should succeed");
        assert!(out.ok);
        assert_eq!(out.value["available"], false);
    }

    #[tokio::test]
    async fn incoming_messages_demux_responses_and_cache_publish_diagnostics() {
        let pending: PendingLspMap = Arc::new(Mutex::new(HashMap::new()));
        let diagnostics: DiagnosticsCache = Arc::new(Mutex::new(HashMap::new()));
        let (writer_tx, mut writer_rx) = mpsc::unbounded_channel::<Vec<u8>>();

        let (tx, rx) = oneshot::channel();
        lock_unpoisoned(&pending).insert(42, tx);

        // 1. Response matched by JSON-RPC id
        let response = json!({
            "jsonrpc": "2.0",
            "id": 42,
            "result": { "contents": "fn demo()" }
        });
        handle_incoming_message(&response, &pending, &diagnostics, &writer_tx);
        let received = rx.await.expect("oneshot received").expect("ok result");
        assert_eq!(received["contents"], "fn demo()");

        // 2. publishDiagnostics notification stored in cache
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": "file:///C:/Users/dev/project/src/main.rs",
                "diagnostics": [{
                    "range": {
                        "start": { "line": 3, "character": 2 },
                        "end": { "line": 3, "character": 8 }
                    },
                    "severity": 1,
                    "code": "E0425",
                    "message": "cannot find value `x`"
                }]
            }
        });
        handle_incoming_message(&notif, &pending, &diagnostics, &writer_tx);
        let key = normalize_uri_key("file:///C:/Users/dev/project/src/main.rs");
        let cached = lock_unpoisoned(&diagnostics)
            .get(&key)
            .cloned()
            .unwrap_or_default();
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].line, 4);
        assert_eq!(cached[0].column, 3);
        assert_eq!(cached[0].code.as_deref(), Some("E0425"));

        // 3. Server-to-client request gets acknowledged so server never stalls
        let srv_req = json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "client/registerCapability",
            "params": {}
        });
        handle_incoming_message(&srv_req, &pending, &diagnostics, &writer_tx);
        let frame = writer_rx.recv().await.expect("ack frame sent");
        let (ack, _) = decode_lsp_frame(&frame).expect("valid ack frame");
        assert_eq!(ack["id"], 99);
        assert!(ack["result"].is_null());
    }
}
