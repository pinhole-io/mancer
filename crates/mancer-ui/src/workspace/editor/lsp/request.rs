//! Requests to a language server and the capabilities it reports.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::Duration;

use gpui::BackgroundExecutor;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::client::notification;
use super::wire::Encoding;

const MAX_PENDING: usize = 32;
const MAX_TRIGGERS: usize = 32;
const TIMEOUT: Duration = Duration::from_secs(10);

/// Why a request has no result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RequestError {
    /// The server is gone or its queue is full.
    Unavailable,
    /// Too many requests wait for a reply.
    Busy,
    /// The server answered with an error.
    Refused,
    TimedOut,
}

type Reply = Result<Value, RequestError>;

/// What a server can do for the editor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Capabilities {
    pub(crate) encoding: Encoding,
    /// Trigger characters when the server completes code.
    pub(super) completion: Option<Vec<char>>,
    pub(super) hover: bool,
    pub(super) definition: bool,
    pub(super) code_actions: bool,
    pub(super) resolve_code_actions: bool,
}

impl Capabilities {
    pub(super) fn decode(capabilities: &Value) -> Self {
        let provider = |name: &str| {
            capabilities
                .get(name)
                .filter(|value| value.as_bool() == Some(true) || value.is_object())
        };
        let completion = provider("completionProvider").map(|options| {
            options
                .get("triggerCharacters")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(MAX_TRIGGERS)
                .filter_map(|value| value.as_str()?.chars().next())
                .collect()
        });
        let actions = provider("codeActionProvider");
        Self {
            encoding: Encoding::from_capabilities(capabilities),
            completion,
            hover: provider("hoverProvider").is_some(),
            definition: provider("definitionProvider").is_some(),
            code_actions: actions.is_some(),
            resolve_code_actions: actions
                .and_then(|options| options.get("resolveProvider"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }
}

struct Waiting {
    next: i64,
    closed: bool,
    replies: HashMap<i64, oneshot::Sender<Reply>>,
}

/// Requests that wait for a reply from one server.
#[derive(Clone)]
pub(super) struct Pending(Arc<Mutex<Waiting>>);

impl Pending {
    pub(super) fn new(first: i64) -> Self {
        Self(Arc::new(Mutex::new(Waiting {
            next: first,
            closed: false,
            replies: HashMap::new(),
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub(super) fn start(
        &self,
        outbox: &SyncSender<Value>,
        method: &str,
        params: Value,
    ) -> Result<Request, RequestError> {
        let (sender, reply) = oneshot::channel();
        let mut waiting = self.lock();
        if waiting.closed {
            return Err(RequestError::Unavailable);
        }
        if waiting.replies.len() >= MAX_PENDING {
            return Err(RequestError::Busy);
        }
        let id = waiting.next;
        waiting.next = waiting.next.wrapping_add(1);
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        outbox
            .try_send(message)
            .map_err(|_| RequestError::Unavailable)?;
        waiting.replies.insert(id, sender);
        Ok(Request {
            id,
            reply,
            outbox: outbox.clone(),
            pending: self.clone(),
        })
    }

    /// Deliver a server response. Late responses are dropped.
    pub(super) fn finish(&self, id: i64, message: &mut Value) {
        let Some(sender) = self.lock().replies.remove(&id) else {
            return;
        };
        let reply = if message.get("error").is_some_and(|error| !error.is_null()) {
            Err(RequestError::Refused)
        } else {
            Ok(message
                .get_mut("result")
                .map(Value::take)
                .unwrap_or(Value::Null))
        };
        let _ = sender.send(reply);
    }

    /// Fail every waiting request.
    pub(super) fn close(&self) {
        let mut waiting = self.lock();
        waiting.closed = true;
        waiting.replies.clear();
    }
}

/// One request in flight. Dropping it cancels the request.
pub(super) struct Request {
    id: i64,
    reply: oneshot::Receiver<Reply>,
    outbox: SyncSender<Value>,
    pending: Pending,
}

impl Future for Request {
    type Output = Reply;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Reply> {
        Pin::new(&mut self.reply)
            .poll(cx)
            .map(|reply| reply.unwrap_or(Err(RequestError::Unavailable)))
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        if self.pending.lock().replies.remove(&self.id).is_some() {
            let _ = self
                .outbox
                .try_send(notification("$/cancelRequest", json!({ "id": self.id })));
        }
    }
}

/// Wait for `request` until the timeout passes.
pub(super) async fn wait(mut request: Request, executor: BackgroundExecutor) -> Reply {
    let mut timer = executor.timer(TIMEOUT);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(reply) = Pin::new(&mut request).poll(cx) {
            return Poll::Ready(reply);
        }
        Pin::new(&mut timer)
            .poll(cx)
            .map(|()| Err(RequestError::TimedOut))
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn a_response_reaches_its_request() {
        let pending = Pending::new(2);
        let (outbox, queue) = mpsc::sync_channel(8);
        let mut request = pending.start(&outbox, "x", json!({})).unwrap();
        let sent = queue.recv().unwrap();
        assert_eq!(sent.get("id"), Some(&json!(2)));
        pending.finish(2, &mut json!({ "id": 2, "result": 5 }));
        assert_eq!(request.reply.try_recv().unwrap(), Ok(json!(5)));
        drop(request);
        assert!(queue.try_recv().is_err());
    }

    #[test]
    fn a_dropped_request_is_cancelled() {
        let pending = Pending::new(2);
        let (outbox, queue) = mpsc::sync_channel(8);
        drop(pending.start(&outbox, "x", json!({})).unwrap());
        queue.recv().unwrap();
        let cancel = queue.recv().unwrap();
        assert_eq!(cancel.get("method"), Some(&json!("$/cancelRequest")));
        assert_eq!(cancel.pointer("/params/id"), Some(&json!(2)));
    }

    #[test]
    fn pending_requests_are_limited_and_closed_with_the_server() {
        let pending = Pending::new(2);
        let (outbox, _queue) = mpsc::sync_channel(MAX_PENDING * 2 + 2);
        let mut held: Vec<Request> = (0..MAX_PENDING)
            .map(|_| pending.start(&outbox, "x", json!({})).unwrap())
            .collect();
        assert_eq!(
            pending.start(&outbox, "x", json!({})).err(),
            Some(RequestError::Busy)
        );
        pending.close();
        assert!(held.pop().unwrap().reply.try_recv().is_err());
        assert_eq!(
            pending.start(&outbox, "x", json!({})).err(),
            Some(RequestError::Unavailable)
        );
    }

    #[test]
    fn capabilities_follow_the_server_providers() {
        let caps = Capabilities::decode(&json!({
            "positionEncoding": "utf-8",
            "completionProvider": { "triggerCharacters": [".", ":"] },
            "hoverProvider": true,
            "definitionProvider": false,
            "codeActionProvider": { "resolveProvider": true }
        }));
        assert_eq!(caps.encoding, Encoding::Utf8);
        assert_eq!(caps.completion, Some(vec!['.', ':']));
        assert!(caps.hover && !caps.definition);
        assert!(caps.code_actions && caps.resolve_code_actions);
    }
}
