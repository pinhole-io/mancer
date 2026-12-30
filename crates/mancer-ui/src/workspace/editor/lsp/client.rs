//! One running language server process.

use std::io::BufReader;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;

use serde_json::{Value, json};
use tokio::sync::mpsc::{Receiver as EventReceiver, Sender as EventSender, channel};

use super::request::{Capabilities, Pending, Request, RequestError};
use super::servers::ServerSpec;
use super::wire::{Encoding, Published, file_uri, read_message, write_message};

const QUEUE: usize = 64;
const INITIALIZE_ID: i64 = 1;

/// What a server reports to the editor.
#[derive(Debug)]
pub(crate) enum ServerEvent {
    Ready(Capabilities),
    Diagnostics(Published),
    Stopped,
}

/// A language server process. Dropping it kills the process.
pub(crate) struct Client {
    child: Child,
    outbox: SyncSender<Value>,
    pending: Pending,
}

impl Client {
    /// Start `program` in `folder` and begin the LSP handshake.
    pub(crate) fn start(
        spec: &ServerSpec,
        program: &Path,
        folder: &Path,
    ) -> std::io::Result<(Self, EventReceiver<ServerEvent>)> {
        let mut child = Command::new(program)
            .args(spec.args)
            .current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            stop(&mut child);
            return Err(std::io::Error::other("language server has no pipes"));
        };
        let (outbox, queue) = mpsc::sync_channel(QUEUE);
        let (events, receiver) = channel(QUEUE);
        let pending = Pending::new(INITIALIZE_ID + 1);
        let client = Self {
            child,
            outbox,
            pending: pending.clone(),
        };

        let root = file_uri(folder);
        let name = folder
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("workspace");
        let folders = json!([{ "uri": root, "name": name }]);
        let initialize = initialize_request(&root, &folders);

        thread::Builder::new()
            .name("mancer-lsp-write".to_string())
            .spawn(move || write_loop(&mut stdin, &initialize, &queue))?;
        let replies = client.outbox.clone();
        thread::Builder::new()
            .name("mancer-lsp-read".to_string())
            .spawn(move || {
                read_loop(
                    BufReader::new(stdout),
                    &replies,
                    &pending,
                    &events,
                    &folders,
                )
            })?;
        Ok((client, receiver))
    }

    /// Queue a notification. `false` means the server is gone or backed up.
    pub(crate) fn notify(&self, method: &str, params: Value) -> bool {
        self.outbox.try_send(notification(method, params)).is_ok()
    }

    /// Queue a request. Messages queued before it reach the server first.
    pub(super) fn request(&self, method: &str, params: Value) -> Result<Request, RequestError> {
        self.pending.start(&self.outbox, method, params)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.pending.close();
        stop(&mut self.child);
    }
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub(super) fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

fn initialize_request(root: &str, folders: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": INITIALIZE_ID,
        "method": "initialize",
        "params": {
            "processId": std::process::id(),
            "clientInfo": { "name": "mancer" },
            "rootUri": root,
            "workspaceFolders": folders,
            "capabilities": {
                "general": { "positionEncodings": ["utf-8", "utf-16", "utf-32"] },
                "workspace": {
                    "configuration": true,
                    "workspaceFolders": true,
                    "workspaceEdit": { "documentChanges": true }
                },
                "textDocument": {
                    "synchronization": { "didSave": true },
                    "publishDiagnostics": { "versionSupport": true, "dataSupport": true },
                    "completion": {
                        "contextSupport": true,
                        "completionItem": {
                            "snippetSupport": false,
                            "documentationFormat": ["markdown", "plaintext"]
                        }
                    },
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "definition": { "linkSupport": true },
                    "codeAction": {
                        "codeActionLiteralSupport": {
                            "codeActionKind": {
                                "valueSet": ["", "quickfix", "refactor", "refactor.extract",
                                    "refactor.inline", "refactor.rewrite", "source"]
                            }
                        },
                        "isPreferredSupport": true,
                        "dataSupport": true,
                        "resolveSupport": { "properties": ["edit"] }
                    }
                }
            }
        }
    })
}

/// The writer holds later messages until the reader queues `initialized`.
fn write_loop(out: &mut impl std::io::Write, initialize: &Value, queue: &Receiver<Value>) {
    if write_message(out, initialize).is_err() {
        return;
    }
    let mut held = Vec::new();
    let mut ready = false;
    while let Ok(message) = queue.recv() {
        if !ready {
            if message.get("method").and_then(Value::as_str) == Some("initialized") {
                ready = true;
                if write_message(out, &message).is_err() {
                    return;
                }
                for earlier in held.drain(..) {
                    if write_message(out, &earlier).is_err() {
                        return;
                    }
                }
            } else if message.get("method").is_none() {
                // Replies to requests the server sent during `initialize`.
                if write_message(out, &message).is_err() {
                    return;
                }
            } else if held.len() < QUEUE {
                held.push(message);
            }
            continue;
        }
        if write_message(out, &message).is_err() {
            return;
        }
    }
}

fn read_loop(
    mut input: impl std::io::BufRead,
    replies: &SyncSender<Value>,
    pending: &Pending,
    events: &EventSender<ServerEvent>,
    folders: &Value,
) {
    let mut encoding = Encoding::default();
    while let Ok(Some(mut message)) = read_message(&mut input) {
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id");
        let params = message.get("params").unwrap_or(&Value::Null);
        let event = match (method, id) {
            (Some(method), Some(id)) => {
                let _ = replies.try_send(reply(method, id, params, folders));
                continue;
            }
            (Some("textDocument/publishDiagnostics"), None) => {
                match Published::decode(params, encoding) {
                    Some(published) => ServerEvent::Diagnostics(published),
                    None => continue,
                }
            }
            (None, Some(id)) if id.as_i64() == Some(INITIALIZE_ID) => {
                let Some(capabilities) = message.pointer("/result/capabilities") else {
                    break;
                };
                let capabilities = Capabilities::decode(capabilities);
                encoding = capabilities.encoding;
                if replies
                    .try_send(notification("initialized", json!({})))
                    .is_err()
                {
                    break;
                }
                ServerEvent::Ready(capabilities)
            }
            (None, Some(id)) => {
                if let Some(id) = id.as_i64() {
                    pending.finish(id, &mut message);
                }
                continue;
            }
            _ => continue,
        };
        if events.blocking_send(event).is_err() {
            return;
        }
    }
    pending.close();
    let _ = events.blocking_send(ServerEvent::Stopped);
}

/// Answer a request from the server. Unknown requests get `MethodNotFound`.
fn reply(method: &str, id: &Value, params: &Value, folders: &Value) -> Value {
    let result = match method {
        "workspace/configuration" => {
            let count = params
                .get("items")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            Value::Array(vec![Value::Null; count.min(256)])
        }
        "workspace/workspaceFolders" => folders.clone(),
        "client/registerCapability"
        | "client/unregisterCapability"
        | "window/workDoneProgress/create"
        | "window/showMessageRequest" => Value::Null,
        _ => {
            return json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "method not found" }
            });
        }
    };
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_requests_get_one_null_per_item() {
        let answer = reply(
            "workspace/configuration",
            &json!(4),
            &json!({ "items": [{}, {}] }),
            &Value::Null,
        );
        assert_eq!(answer.get("result"), Some(&json!([null, null])));
    }

    #[test]
    fn unknown_requests_are_refused() {
        let answer = reply("workspace/applyEdit", &json!(1), &Value::Null, &Value::Null);
        assert_eq!(answer.pointer("/error/code"), Some(&json!(-32601)));
    }

    #[test]
    fn writer_holds_notifications_until_initialized() {
        let (sender, queue) = mpsc::sync_channel(8);
        sender
            .send(notification("textDocument/didOpen", json!({})))
            .unwrap();
        sender.send(notification("initialized", json!({}))).unwrap();
        drop(sender);
        let mut out = Vec::new();
        write_loop(&mut out, &json!({ "id": 1 }), &queue);
        let mut input = out.as_slice();
        read_message(&mut input).unwrap();
        let second = read_message(&mut input).unwrap().unwrap();
        assert_eq!(second.get("method"), Some(&json!("initialized")));
        let third = read_message(&mut input).unwrap().unwrap();
        assert_eq!(third.get("method"), Some(&json!("textDocument/didOpen")));
    }
}
