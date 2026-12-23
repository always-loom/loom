//! Pending request brokers: tools request approval or user answers, and the frontend responds via `Op`.
use crate::sink::EventSink;
use nonius_protocol::{event::Event, op::Approval};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

struct PendingBroker<T> {
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<T>>>>,
}

impl<T> Clone for PendingBroker<T> {
    fn clone(&self) -> Self {
        Self {
            pending: Arc::clone(&self.pending),
        }
    }
}

impl<T> Default for PendingBroker<T> {
    fn default() -> Self {
        Self {
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

impl<T> PendingBroker<T> {
    async fn wait(
        &self,
        cancel: &CancellationToken,
        call_id: &str,
        emit: impl FnOnce(),
        default: T,
    ) -> T {
        let (tx, rx) = oneshot::channel();
        self.lock().insert(call_id.to_string(), tx);
        emit();
        let value = tokio::select! {
            v = rx => v.unwrap_or(default),
            _ = cancel.cancelled() => default,
        };
        self.lock().remove(call_id);
        value
    }

    fn resolve(&self, call_id: &str, value: T) -> bool {
        match self.lock().remove(call_id) {
            Some(tx) => tx.send(value).is_ok(),
            None => false,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, oneshot::Sender<T>>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Clone, Default)]
pub struct ApprovalBroker(PendingBroker<Approval>);

impl ApprovalBroker {
    /// Request permission and wait for a decision. If the turn is cancelled, return `Deny`.
    pub async fn request(
        &self,
        sink: &EventSink,
        cancel: &CancellationToken,
        call_id: &str,
        tool: &str,
        summary: &str,
        diff: Option<&str>,
    ) -> Approval {
        self.0
            .wait(
                cancel,
                call_id,
                || {
                    sink.emit(Event::ApprovalRequested {
                        call_id: call_id.to_string(),
                        tool: tool.to_string(),
                        summary: summary.to_string(),
                        diff: diff.map(str::to_owned),
                    });
                },
                Approval::Deny,
            )
            .await
    }

    /// Called when `Op::ApprovalDecision` arrives. Returns `false` if nothing is waiting.
    pub fn resolve(&self, call_id: &str, decision: Approval) -> bool {
        self.0.resolve(call_id, decision)
    }
}

/// Interactive question broker: `ask_question` emits `Event::QuestionRequested` and waits for `Op::QuestionResponse`.
#[derive(Clone, Default)]
pub struct QuestionBroker(PendingBroker<Option<String>>);

impl QuestionBroker {
    /// Ask the user a multiple-choice question. Returns `None` if cancelled.
    pub async fn request(
        &self,
        sink: &EventSink,
        cancel: &CancellationToken,
        call_id: &str,
        question: &str,
        options: Vec<String>,
        allow_custom: bool,
    ) -> Option<String> {
        self.0
            .wait(
                cancel,
                call_id,
                || {
                    sink.emit(Event::QuestionRequested {
                        call_id: call_id.to_string(),
                        question: question.to_string(),
                        options,
                        allow_custom,
                    });
                },
                None,
            )
            .await
    }

    /// Called when `Op::QuestionResponse` arrives. Returns `false` if nothing is waiting.
    pub fn resolve(&self, call_id: &str, answer: Option<String>) -> bool {
        self.0.resolve(call_id, answer)
    }
}
