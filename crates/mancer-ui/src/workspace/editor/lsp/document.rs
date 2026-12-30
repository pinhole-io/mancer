//! A shared handle to one open document and the providers that use it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, Task};
use gpui_kit::component::Rope;
use gpui_kit::component::input::{Lsp, highlight_characters};
use serde_json::{Value, json};

use super::actions::Actions;
use super::completion::Completion;
use super::definition::{Definition, Navigate};
use super::hover::{Hover, ShowHover};
use super::request::{Capabilities, Request, RequestError, wait};
use super::wire::{Encoding, file_uri};
use super::{Process, ServerKey, Servers};

/// Language servers that the editor and its providers share.
pub(crate) type SharedServers = Rc<RefCell<Servers>>;

/// The code features the user turned on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Features {
    pub(crate) servers: bool,
    pub(crate) completion: bool,
    pub(crate) actions: bool,
    pub(crate) hover: bool,
    pub(crate) definition: bool,
}

/// One open document on a running server.
#[derive(Clone)]
pub(super) struct DocHandle {
    servers: SharedServers,
    pub(super) key: ServerKey,
    pub(super) path: String,
    pub(super) file: PathBuf,
    pub(super) uri: String,
    pub(super) capabilities: Rc<Capabilities>,
}

impl DocHandle {
    pub(super) fn open(servers: &SharedServers, path: &str) -> Option<Self> {
        let shared = servers.borrow();
        let document = shared.documents.get(path)?;
        let Process::Running(_, capabilities) = shared.processes.get(&document.key)? else {
            return None;
        };
        Some(Self {
            servers: servers.clone(),
            key: document.key.clone(),
            path: path.to_string(),
            file: document.path.clone(),
            uri: file_uri(&document.path),
            capabilities: capabilities.clone(),
        })
    }

    pub(super) fn encoding(&self) -> Encoding {
        self.capabilities.encoding
    }

    /// Send `text` to the server when it changed, then queue a request.
    pub(super) fn request(
        &self,
        text: &Rope,
        method: &str,
        params: impl FnOnce(&[Value]) -> Value,
    ) -> Result<Request, RequestError> {
        let mut servers = self.servers.borrow_mut();
        let Servers {
            processes,
            documents,
            ..
        } = &mut *servers;
        let document = documents
            .get_mut(&self.path)
            .filter(|document| document.key == self.key)
            .ok_or(RequestError::Unavailable)?;
        let Some(Process::Running(client, capabilities)) = processes.get(&self.key) else {
            return Err(RequestError::Unavailable);
        };
        // A restarted server has new capabilities and no memory of this handle.
        if !Rc::ptr_eq(capabilities, &self.capabilities) {
            return Err(RequestError::Unavailable);
        }
        if text != document.text.as_str() {
            document.change(text.to_string());
        }
        if !document.sent && !document.send(client) {
            return Err(RequestError::Unavailable);
        }
        client.request(method, params(&document.diagnostics))
    }

    /// Whether the server still holds `text` for this document.
    pub(super) fn holds(&self, text: &Rope) -> bool {
        self.servers
            .borrow()
            .documents
            .get(&self.path)
            .is_some_and(|document| document.key == self.key && text == document.text.as_str())
    }

    /// `TextDocumentPositionParams` for a byte offset.
    pub(super) fn at(&self, text: &Rope, offset: usize) -> Value {
        json!({
            "textDocument": { "uri": self.uri },
            "position": self.encoding().position(text, offset)
        })
    }

    /// Run a request and decode its reply. A failed request gives `empty`.
    pub(super) fn ask<T: 'static>(
        &self,
        request: Result<Request, RequestError>,
        empty: T,
        cx: &App,
        decode: impl FnOnce(Value) -> T + 'static,
    ) -> Task<gpui::Result<T>> {
        let Ok(request) = request else {
            return Task::ready(Ok(empty));
        };
        let reply = wait(request, cx.background_executor().clone());
        cx.spawn(async move |_| Ok(reply.await.map_or(empty, decode)))
    }
}

/// Wait for a request that may not have started.
pub(super) async fn reply(
    request: Result<Request, RequestError>,
    executor: gpui::BackgroundExecutor,
) -> Option<Value> {
    wait(request.ok()?, executor).await.ok()
}

/// Identifies the running server behind the providers of one document.
pub(crate) struct Attachment(Rc<Capabilities>);

impl Attachment {
    pub(crate) fn of(servers: &SharedServers, path: &str, features: Features) -> Option<Self> {
        if !features.servers {
            return None;
        }
        let servers = servers.borrow();
        let document = servers.documents.get(path)?;
        match servers.processes.get(&document.key)? {
            Process::Running(_, capabilities) => Some(Self(capabilities.clone())),
            Process::Starting(_) | Process::Failed => None,
        }
    }
}

impl PartialEq for Attachment {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// Give an editor the providers that are on and that its server supports.
pub(crate) fn attach(
    lsp: &mut Lsp,
    servers: &SharedServers,
    path: &str,
    features: Features,
    navigate: Navigate,
    show_hover: ShowHover,
) {
    lsp.completion_provider = None;
    lsp.code_action_providers.clear();
    lsp.hover_provider = None;
    lsp.definition_provider = None;
    lsp.show_document = None;
    if !features.servers {
        return;
    }
    let Some(doc) = DocHandle::open(servers, path) else {
        return;
    };
    let caps = doc.capabilities.clone();
    if features.completion && caps.completion.is_some() {
        lsp.completion_provider = Some(Rc::new(Completion(doc.clone())));
        lsp.set_completion_highlighter(Rc::new(highlight_characters));
    }
    if features.actions && caps.code_actions {
        lsp.code_action_providers
            .push(Rc::new(Actions::new(doc.clone())));
    }
    if features.hover && caps.hover {
        lsp.hover_provider = Some(Rc::new(Hover {
            doc: doc.clone(),
            show: show_hover,
        }));
    }
    if features.definition && caps.definition {
        let definition = Definition::new(doc);
        lsp.show_document = Some(definition.show_document(navigate));
        lsp.definition_provider = Some(Rc::new(definition));
    }
}
