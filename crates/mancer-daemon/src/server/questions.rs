//! Waiting text questions from `ask_user`.
//!
//! A question stays until the user answers, cancels, or the waiter drops.
//! Dropping the waiter resolves the question as cancel.

use std::sync::Arc;

use mancer_acp::QuestionAsk;
use mancer_protocol::{
    CODE_NO_PERMISSION, CODE_PARAMS, QuestionAnswer, QuestionList, QuestionRequest, RequestId,
    RequestSource, ServerNotice, SessionId, valid_question_choices, valid_question_prompt,
    valid_question_reply,
};
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::approvals::block_on_safe;
use super::hub::{ConnId, Hub, lock};

/// Blocks the ACP callback until the user answers the text question.
pub(crate) fn ask_question(
    hub: &Arc<Hub>,
    handle: &Handle,
    source: RequestSource,
    ask: QuestionAsk,
) -> QuestionAnswer {
    block_on_safe(handle, hub.request_question_async(source, ask))
}

pub(crate) struct PendingQuestion {
    pub(crate) request: QuestionRequest,
    pub(crate) tx: oneshot::Sender<QuestionAnswer>,
}

struct OpenedQuestion {
    seq: u64,
    rx: oneshot::Receiver<QuestionAnswer>,
}

struct ClearOnDrop {
    hub: Arc<Hub>,
    seq: u64,
    live: bool,
}

impl Drop for ClearOnDrop {
    fn drop(&mut self) {
        if !self.live {
            return;
        }
        let Some(entry) = lock(&self.hub.questions).remove(&self.seq) else {
            return;
        };
        let _ = entry.tx.send(QuestionAnswer::Cancel);
        self.hub.send_event(ServerNotice::QuestionResolved {
            request_id: entry.request.id.clone(),
        });
    }
}

impl Hub {
    pub(crate) fn list_questions(&self) -> QuestionList {
        let guard = lock(&self.questions);
        let questions = guard
            .values()
            .map(|entry| entry.request.clone())
            .collect::<Vec<_>>();
        QuestionList { questions }
    }

    pub(crate) fn answer_question(
        &self,
        conn_id: ConnId,
        id: u64,
        session: &SessionId,
        request_id: &RequestId,
        answer: QuestionAnswer,
    ) {
        if let Err((code, message)) = self.check_session(conn_id, session) {
            self.send_error(conn_id, Some(id), code, message);
            return;
        }
        let pending = {
            let mut guard = lock(&self.questions);
            let found_seq = guard
                .iter()
                .find_map(|(&seq, entry)| (&entry.request.id == request_id).then_some(seq));
            let Some(seq) = found_seq else {
                drop(guard);
                self.send_error(
                    conn_id,
                    Some(id),
                    CODE_NO_PERMISSION,
                    "no question is waiting",
                );
                return;
            };
            if let QuestionAnswer::Text(text) = &answer
                && !valid_question_reply(&guard[&seq].request.choices, text)
            {
                drop(guard);
                self.send_error(conn_id, Some(id), CODE_PARAMS, "invalid question answer");
                return;
            }
            guard.remove(&seq)
        };
        let Some(pending) = pending else {
            self.send_error(
                conn_id,
                Some(id),
                CODE_NO_PERMISSION,
                "no question is waiting",
            );
            return;
        };
        let _ = pending.tx.send(answer);
        self.send_event(ServerNotice::QuestionResolved {
            request_id: request_id.clone(),
        });
        self.send_result(conn_id, id, &serde_json::json!({}));
    }

    /// Waits until the user answers. The card has no expiry.
    pub(crate) async fn request_question_async(
        self: &Arc<Self>,
        source: RequestSource,
        ask: QuestionAsk,
    ) -> QuestionAnswer {
        if !valid_question_prompt(&ask.prompt) {
            return QuestionAnswer::Cancel;
        }
        if !ask.choices.is_empty() && !valid_question_choices(&ask.choices) {
            return QuestionAnswer::Cancel;
        }
        let Some(opened) = self.open_question(source, ask) else {
            return QuestionAnswer::Cancel;
        };
        let seq = opened.seq;
        let mut guard = ClearOnDrop {
            hub: Arc::clone(self),
            seq,
            live: true,
        };
        let resolved = opened.rx.await.unwrap_or(QuestionAnswer::Cancel);
        guard.live = false;
        lock(&self.questions).remove(&seq);
        resolved
    }

    fn open_question(
        self: &Arc<Self>,
        source: RequestSource,
        ask: QuestionAsk,
    ) -> Option<OpenedQuestion> {
        let (seq, request_id) = self.next_request_id()?;
        let request = QuestionRequest {
            id: request_id,
            source,
            prompt: ask.prompt,
            choices: ask.choices,
        };
        let (tx, rx) = oneshot::channel();
        lock(&self.questions).insert(
            seq,
            PendingQuestion {
                request: request.clone(),
                tx,
            },
        );
        self.send_event(ServerNotice::QuestionRequested { request });
        Some(OpenedQuestion { seq, rx })
    }
}
