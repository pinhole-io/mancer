//! Language server client for editor diagnostics and code features.

mod actions;
mod catalog;
mod client;
mod completion;
mod definition;
mod document;
mod hover;
mod install;
mod request;
mod servers;
mod wire;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use mancer_protocol::{valid_host_folder, valid_workspace_path};
use serde_json::{Value, json};
use tokio::sync::mpsc::Receiver;

pub(crate) use catalog::Release;
use client::Client;
pub(crate) use client::ServerEvent;
pub(crate) use definition::{Jump, Target};
pub(crate) use document::{Attachment, Features, SharedServers, attach};
pub(crate) use hover::{HoverDoc, ShowHover};
pub(crate) use install::{InstallError, install, servers_dir};
pub(crate) use request::Capabilities;
use servers::{ServerSpec, installed, language_id, offer};
#[cfg(test)]
pub(crate) use wire::Encoding;
pub(crate) use wire::Published;
use wire::file_uri;

/// One server process serves one folder.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ServerKey {
    folder: String,
    pub(crate) program: &'static str,
}

/// What the status bar shows for a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServerState {
    /// No installed server handles this file.
    Unavailable,
    /// Language servers are off in the settings.
    Off,
    Starting(&'static str),
    Running(&'static str),
    Failed(&'static str),
}

enum Process {
    Starting(Client),
    Running(Client, Rc<Capabilities>),
    Failed,
}

struct Document {
    key: ServerKey,
    path: PathBuf,
    language_id: &'static str,
    version: i64,
    text: String,
    open: bool,
    /// The server has the text of `version`.
    sent: bool,
    /// Diagnostics the server sent for `version`.
    diagnostics: Vec<Value>,
}

/// A newly started server and its event stream.
pub(crate) struct Started {
    pub(crate) key: ServerKey,
    pub(crate) events: Receiver<ServerEvent>,
}

/// Language servers for the open files.
#[derive(Default)]
pub(crate) struct Servers {
    enabled: bool,
    found: HashMap<(String, &'static str), Option<(&'static ServerSpec, PathBuf)>>,
    processes: HashMap<ServerKey, Process>,
    documents: HashMap<String, Document>,
}

impl Servers {
    /// Look up the installed server for `language` once per folder.
    pub(crate) fn discover(&mut self, folder: &str, language: &'static str) {
        if !valid_host_folder(folder) {
            return;
        }
        self.found
            .entry((folder.to_string(), language))
            .or_insert_with(|| installed(language, Path::new(folder)));
    }

    /// The server to offer for download in `folder`.
    pub(crate) fn offer(&self, folder: &str, language: &'static str) -> Option<&'static Release> {
        if !self.enabled {
            return None;
        }
        let found = self.found.get(&(folder.to_string(), language))?;
        offer(language, found.as_ref().map(|(spec, _)| *spec))
    }

    /// Forget earlier lookups so the next discovery sees a new install.
    pub(crate) fn rediscover(&mut self) {
        self.found.clear();
        self.processes
            .retain(|_, process| !matches!(process, Process::Failed));
    }

    fn spec(
        &self,
        folder: &str,
        language: &'static str,
    ) -> Option<&(&'static ServerSpec, PathBuf)> {
        self.found.get(&(folder.to_string(), language))?.as_ref()
    }

    fn key(&self, folder: &str, language: &'static str) -> Option<ServerKey> {
        let (spec, _) = self.spec(folder, language)?;
        Some(ServerKey {
            folder: folder.to_string(),
            program: spec.program,
        })
    }

    pub(crate) fn state(&self, folder: &str, language: &'static str) -> ServerState {
        let Some(key) = self.key(folder, language) else {
            return ServerState::Unavailable;
        };
        if !self.enabled {
            return ServerState::Off;
        }
        match self.processes.get(&key) {
            Some(Process::Running(..)) => ServerState::Running(key.program),
            Some(Process::Failed) => ServerState::Failed(key.program),
            Some(Process::Starting(_)) | None => ServerState::Starting(key.program),
        }
    }

    /// Turn language servers on or off. Off stops every server.
    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.processes.clear();
            self.documents.clear();
        }
    }

    /// Forget a stopped server so the next sync starts it again.
    pub(crate) fn retry(&mut self, folder: &str, language: &'static str) {
        if let Some(key) = self.key(folder, language)
            && matches!(self.processes.get(&key), Some(Process::Failed))
        {
            self.processes.remove(&key);
        }
    }

    /// Send the current text of a file. Starts its server when servers are on.
    pub(crate) fn sync(
        &mut self,
        folder: &str,
        path: &str,
        language: &'static str,
        text: String,
    ) -> Option<Started> {
        if !self.enabled || !valid_workspace_path(path) {
            return None;
        }
        let (spec, program) = self.spec(folder, language)?.clone();
        let key = ServerKey {
            folder: folder.to_string(),
            program: spec.program,
        };
        let mut started = None;
        if !self.processes.contains_key(&key) {
            let root = Path::new(folder);
            let started_client = Client::start(spec, &program, root);
            match started_client {
                Ok((client, events)) => {
                    self.processes
                        .insert(key.clone(), Process::Starting(client));
                    started = Some(Started {
                        key: key.clone(),
                        events,
                    });
                }
                Err(_) => {
                    self.processes.insert(key.clone(), Process::Failed);
                }
            }
        }
        if self
            .documents
            .get(path)
            .is_some_and(|document| document.key != key)
        {
            self.close(path);
        }
        let Some(process) = self.processes.get(&key) else {
            return started;
        };
        if matches!(process, Process::Failed) {
            return started;
        }
        let document = self
            .documents
            .entry(path.to_string())
            .or_insert_with(|| Document {
                key: key.clone(),
                path: Path::new(folder).join(path),
                language_id: language_id(language, path),
                version: 0,
                text: String::new(),
                open: false,
                sent: false,
                diagnostics: Vec::new(),
            });
        if document.version > 0 && document.text == text {
            if let Process::Running(client, _) = process
                && !document.sent
            {
                document.send(client);
            }
            return started;
        }
        document.change(text);
        if let Process::Running(client, _) = process {
            document.send(client);
        }
        started
    }

    /// Mark a server ready and open its waiting documents.
    pub(crate) fn ready(&mut self, key: &ServerKey, capabilities: Capabilities) {
        let Some(process) = self.processes.remove(key) else {
            return;
        };
        let Process::Starting(client) = process else {
            self.processes.insert(key.clone(), process);
            return;
        };
        for document in self.documents.values_mut().filter(|d| &d.key == key) {
            document.send(&client);
        }
        self.processes
            .insert(key.clone(), Process::Running(client, Rc::new(capabilities)));
    }

    /// Record a stopped server. Returns the files it served.
    pub(crate) fn stopped(&mut self, key: &ServerKey) -> Vec<String> {
        if !self.processes.contains_key(key) {
            return Vec::new();
        }
        self.processes.insert(key.clone(), Process::Failed);
        let files: Vec<String> = self
            .documents
            .iter()
            .filter(|(_, document)| &document.key == key)
            .map(|(path, _)| path.clone())
            .collect();
        for file in &files {
            self.documents.remove(file);
        }
        files
    }

    /// Keep the diagnostics of a document for later code action requests.
    pub(crate) fn remember(&mut self, key: &ServerKey, published: &Published) {
        if let Some(document) = self
            .documents
            .values_mut()
            .find(|document| &document.key == key && document.path == published.path)
        {
            document.diagnostics = published.raw().to_vec();
        }
    }

    /// The open file that `published` describes, with the text the server saw.
    pub(crate) fn target(&self, key: &ServerKey, published: &Published) -> Option<(&str, &str)> {
        let (path, document) = self
            .documents
            .iter()
            .find(|(_, document)| &document.key == key && document.path == published.path)?;
        if published
            .version
            .is_some_and(|version| version != document.version)
        {
            return None;
        }
        Some((path.as_str(), document.text.as_str()))
    }

    pub(crate) fn is_live(&self, key: &ServerKey) -> bool {
        matches!(
            self.processes.get(key),
            Some(Process::Starting(_) | Process::Running(..))
        )
    }

    pub(crate) fn saved(&self, path: &str) {
        let Some(document) = self.documents.get(path) else {
            return;
        };
        if let Some(Process::Running(client, _)) = self.processes.get(&document.key)
            && document.open
        {
            client.notify(
                "textDocument/didSave",
                json!({ "textDocument": { "uri": file_uri(&document.path) } }),
            );
        }
    }

    /// Close a document. The last document of a server stops that server.
    pub(crate) fn close(&mut self, path: &str) {
        let Some(document) = self.documents.remove(path) else {
            return;
        };
        if !self
            .documents
            .values()
            .any(|other| other.key == document.key)
        {
            self.processes.remove(&document.key);
            return;
        }
        if let Some(Process::Running(client, _)) = self.processes.get(&document.key)
            && document.open
        {
            client.notify(
                "textDocument/didClose",
                json!({ "textDocument": { "uri": file_uri(&document.path) } }),
            );
        }
    }
}

impl Document {
    fn change(&mut self, text: String) {
        self.version += 1;
        self.text = text;
        self.sent = false;
        self.diagnostics.clear();
    }

    /// Queue the current text. `false` means the server did not get it.
    fn send(&mut self, client: &Client) -> bool {
        let uri = file_uri(&self.path);
        if self.open {
            self.sent = client.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": self.version },
                    "contentChanges": [{ "text": self.text }]
                }),
            );
            self.sent
        } else {
            self.open = client.notify(
                "textDocument/didOpen",
                json!({
                    "textDocument": {
                        "uri": uri,
                        "languageId": self.language_id,
                        "version": self.version,
                        "text": self.text
                    }
                }),
            );
            self.sent = self.open;
            self.sent
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
