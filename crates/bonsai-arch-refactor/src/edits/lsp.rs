//! A minimal language-server client: JSON-RPC over stdio, just enough to ask
//! `workspace/willRenameFiles` and read the answer. A server that is missing, slow or
//! confused is an error for the caller to fall back from; the child is always killed.

use super::{hash, EditSource, FileEdit, TextEdit, WorkspaceEdit};
use crate::plan::{Language, MoveOp};
use bonsai_arch_model::RepoModel;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Why a language server gave no edits.
#[derive(Debug)]
pub enum LspError {
    /// The server binary does not exist.
    NotInstalled(String),
    /// A phase ran out of time.
    Timeout(&'static str),
    /// The server's answer was not usable.
    Protocol(String),
    /// The pipe broke or the server exited.
    Io(String),
}

impl std::fmt::Display for LspError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LspError::NotInstalled(c) => write!(f, "language server `{c}` is not installed"),
            LspError::Timeout(phase) => write!(f, "language server timed out ({phase})"),
            LspError::Protocol(why) => write!(f, "language server protocol error: {why}"),
            LspError::Io(why) => write!(f, "language server i/o error: {why}"),
        }
    }
}

/// How to run and how long to wait for a server.
#[derive(Debug, Clone)]
pub struct LspConfig {
    /// Program and arguments.
    pub command: Vec<String>,
    /// Longest wait for `initialize` plus indexing.
    pub ready_timeout: Duration,
    /// Longest wait for the rename answer.
    pub request_timeout: Duration,
}

/// The server command for `language`: `[refactor] lsp.<lang>` in `bonsai.toml`, else a default.
pub fn command_for(model: &RepoModel, language: Language) -> Vec<String> {
    let configured = model
        .config
        .refactor
        .as_ref()
        .and_then(|r| r.lsp.get(language.key()));
    let text = match (configured, language) {
        (Some(c), _) => c.as_str(),
        (None, Language::Rust) => "rust-analyzer",
        (None, Language::TypeScript) => "typescript-language-server --stdio",
        (None, Language::Python) => {
            if on_path("basedpyright-langserver") {
                "basedpyright-langserver --stdio"
            } else {
                "pyright-langserver --stdio"
            }
        }
    };
    text.split_whitespace().map(str::to_string).collect()
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

struct Client {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    next_id: i64,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length?];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

impl Client {
    fn spawn(command: &[String], root: &Path) -> Result<Client, LspError> {
        let program = command
            .first()
            .ok_or_else(|| LspError::NotInstalled(String::new()))?;
        let mut child = Command::new(program)
            .args(&command[1..])
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => LspError::NotInstalled(program.clone()),
                _ => LspError::Io(e.to_string()),
            })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| LspError::Io("no stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| LspError::Io("no stdout".into()))?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Some(message) = read_message(&mut reader) {
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        Ok(Client {
            child,
            stdin,
            rx,
            next_id: 0,
        })
    }

    fn send(&mut self, value: &Value) -> Result<(), LspError> {
        let body = value.to_string();
        let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        self.stdin
            .write_all(framed.as_bytes())
            .and_then(|()| self.stdin.flush())
            .map_err(|e| LspError::Io(e.to_string()))
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), LspError> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    /// The next message, answering server requests (which all get a harmless reply).
    fn next(&mut self, deadline: Instant, phase: &'static str) -> Result<Value, LspError> {
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            let message = match self.rx.recv_timeout(wait) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => return Err(LspError::Timeout(phase)),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(LspError::Io("server exited".to_string()))
                }
            };
            if let (Some(id), Some(method)) = (message.get("id"), message.get("method")) {
                let result = match method.as_str() {
                    Some("workspace/configuration") => {
                        let n = message["params"]["items"].as_array().map_or(0, Vec::len);
                        Value::Array(vec![Value::Null; n])
                    }
                    _ => Value::Null,
                };
                self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}))?;
                continue;
            }
            return Ok(message);
        }
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        phase: &'static str,
    ) -> Result<Value, LspError> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let deadline = Instant::now() + timeout;
        loop {
            let m = self.next(deadline, phase)?;
            if m.get("id") == Some(&json!(id)) && m.get("method").is_none() {
                if let Some(e) = m.get("error") {
                    return Err(LspError::Protocol(e.to_string()));
                }
                return Ok(m.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }

    /// Waits until the server says it has finished loading the project.
    fn wait_ready(&mut self, timeout: Duration) -> Result<(), LspError> {
        let deadline = Instant::now() + timeout;
        let mut quiescent: Option<bool> = None;
        let mut active = std::collections::BTreeSet::new();
        let mut last = Instant::now();
        loop {
            let slice = (Instant::now() + Duration::from_millis(500)).min(deadline);
            match self.next(slice, "indexing") {
                Ok(m) => {
                    last = Instant::now();
                    match m.get("method").and_then(Value::as_str) {
                        Some("experimental/serverStatus") => {
                            quiescent = m["params"]["quiescent"].as_bool();
                        }
                        Some("$/progress") => {
                            let token = m["params"]["token"].to_string();
                            match m["params"]["value"]["kind"].as_str() {
                                Some("begin") => {
                                    active.insert(token);
                                }
                                Some("end") => {
                                    active.remove(&token);
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                Err(LspError::Timeout(_)) => {}
                Err(e) => return Err(e),
            }
            if quiescent == Some(true) {
                return Ok(());
            }
            if quiescent.is_none() && active.is_empty() && last.elapsed() >= Duration::from_secs(3)
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(LspError::Timeout("indexing"));
            }
        }
    }

    fn shutdown(&mut self) {
        let _ = self.request("shutdown", Value::Null, Duration::from_secs(2), "shutdown");
        let _ = self.notify("exit", Value::Null);
    }
}

/// Percent-decodes the path of a `file://` URI.
fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(String::from_utf8(out).ok()?))
}

fn path_to_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Converts a server's `WorkspaceEdit` to byte-range edits against the files on disk.
pub fn parse_workspace_edit(
    value: &Value,
    root: &Path,
    command: &str,
) -> Result<Option<WorkspaceEdit>, LspError> {
    if value.is_null() {
        return Ok(None);
    }
    let canon = root
        .canonicalize()
        .map_err(|e| LspError::Io(e.to_string()))?;
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    if let Some(changes) = value.get("documentChanges").and_then(Value::as_array) {
        for c in changes {
            if c.get("kind").is_some() {
                return Err(LspError::Protocol(
                    "resource operations are not supported".into(),
                ));
            }
            let uri = c["textDocument"]["uri"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let edits = c["edits"].as_array().cloned().unwrap_or_default();
            groups.push((uri, edits));
        }
    } else if let Some(map) = value.get("changes").and_then(Value::as_object) {
        for (uri, edits) in map {
            groups.push((uri.clone(), edits.as_array().cloned().unwrap_or_default()));
        }
    }
    let mut files: Vec<FileEdit> = Vec::new();
    for (uri, raw) in groups {
        let path =
            uri_to_path(&uri).ok_or_else(|| LspError::Protocol(format!("bad uri `{uri}`")))?;
        let rel = path
            .strip_prefix(&canon)
            .map_err(|_| LspError::Protocol(format!("edit outside the repository: {uri}")))?
            .to_string_lossy()
            .replace('\\', "/");
        let bytes = std::fs::read(&path).map_err(|e| LspError::Io(format!("{rel}: {e}")))?;
        let text = String::from_utf8(bytes.clone())
            .map_err(|_| LspError::Protocol(format!("{rel} is not UTF-8")))?;
        let mut edits = Vec::new();
        for e in raw {
            let offset = |p: &Value| {
                let line = p["line"].as_u64()? as u32;
                let character = p["character"].as_u64()? as u32;
                super::utf16_to_byte(&text, line, character)
            };
            let (start, end) = (offset(&e["range"]["start"]), offset(&e["range"]["end"]));
            let (Some(start), Some(end)) = (start, end) else {
                return Err(LspError::Protocol(format!("bad range in {rel}")));
            };
            edits.push(TextEdit {
                start,
                end,
                new_text: e["newText"].as_str().unwrap_or_default().to_string(),
            });
        }
        edits.sort_by_key(|e| (e.start, e.end));
        match files.iter_mut().find(|f| f.file == rel) {
            Some(f) => f.edits.extend(edits),
            None => files.push(FileEdit {
                before_hash: hash(&bytes),
                file: rel,
                edits,
            }),
        }
    }
    files.retain(|f| !f.edits.is_empty());
    if files.is_empty() {
        return Ok(None);
    }
    files.sort_by(|a, b| a.file.cmp(&b.file));
    Ok(Some(WorkspaceEdit {
        files,
        source: EditSource::Lsp(command.to_string()),
    }))
}

/// The LSP language id of a TypeScript or JavaScript file.
fn script_language_id(path: &str) -> Option<&'static str> {
    match crate::plan::ext(path) {
        "ts" | "mts" | "cts" => Some("typescript"),
        "tsx" => Some("typescriptreact"),
        "js" | "mjs" | "cjs" => Some("javascript"),
        "jsx" => Some("javascriptreact"),
        _ => None,
    }
}

/// Asks the server how a rename of `op.from` to `op.to` changes the other files. `Ok(None)`:
/// the server has no answer (it returned null), which is how rust-analyzer treats a move
/// to another directory.
pub fn rename_edits(
    config: &LspConfig,
    root: &Path,
    op: &MoveOp,
) -> Result<Option<WorkspaceEdit>, LspError> {
    let canon = root
        .canonicalize()
        .map_err(|e| LspError::Io(e.to_string()))?;
    let mut client = Client::spawn(&config.command, &canon)?;
    let result = (|| {
        client.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": path_to_uri(&canon),
                "workspaceFolders": [{"uri": path_to_uri(&canon), "name": "root"}],
                "capabilities": {
                    "window": {"workDoneProgress": true},
                    "workspace": {
                        "workspaceEdit": {"documentChanges": true},
                        "fileOperations": {"willRename": true},
                        "configuration": true,
                    },
                    "experimental": {"serverStatusNotification": true},
                },
            }),
            config.ready_timeout,
            "initialize",
        )?;
        client.notify("initialized", json!({}))?;
        // tsserver answers only for files of a loaded project, and loads one when a file of
        // it is opened.
        if let Some(language_id) = script_language_id(&op.from) {
            let text = std::fs::read_to_string(canon.join(&op.from))
                .map_err(|e| LspError::Io(format!("{}: {e}", op.from)))?;
            client.notify(
                "textDocument/didOpen",
                json!({"textDocument": {
                    "uri": path_to_uri(&canon.join(&op.from)),
                    "languageId": language_id,
                    "version": 1,
                    "text": text,
                }}),
            )?;
        }
        client.wait_ready(config.ready_timeout)?;
        let answer = client.request(
            "workspace/willRenameFiles",
            json!({"files": [{
                "oldUri": path_to_uri(&canon.join(&op.from)),
                "newUri": path_to_uri(&canon.join(&op.to)),
            }]}),
            config.request_timeout,
            "willRenameFiles",
        )?;
        parse_workspace_edit(&answer, &canon, &config.command.join(" "))
    })();
    client.shutdown();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_round_trip_with_spaces_and_non_ascii() {
        let p = PathBuf::from("/tmp/a b/é.rs");
        let uri = path_to_uri(&p);
        assert_eq!(uri, "file:///tmp/a%20b/%C3%A9.rs");
        assert_eq!(uri_to_path(&uri), Some(p));
    }

    #[test]
    fn edits_convert_from_utf16_positions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("a.rs"), "// 😀é\nmod x;\n").unwrap();
        let edit = json!({"documentChanges": [{
            "textDocument": {"uri": path_to_uri(&root.join("a.rs")), "version": null},
            "edits": [{"range": {"start": {"line": 1, "character": 4},
                                  "end": {"line": 1, "character": 5}}, "newText": "y"}],
        }]});
        let got = parse_workspace_edit(&edit, &root, "ra").unwrap().unwrap();
        let text = std::fs::read_to_string(root.join("a.rs")).unwrap();
        let e = &got.files[0].edits[0];
        assert_eq!(&text[e.start..e.end], "x");
        assert_eq!(
            parse_workspace_edit(&Value::Null, &root, "ra").unwrap(),
            None
        );
        let outside = json!({"changes": {"file:///etc/passwd": []}});
        assert!(parse_workspace_edit(&outside, &root, "ra").is_err());
    }
}
