//! Approval broker: tools request permission, and the frontend responds with `Op::ApprovalDecision`.
use crate::sink::EventSink;
use loom_protocol::{event::Event, op::Approval};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
pub struct ApprovalBroker {
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Approval>>>>,
}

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
        let (tx, rx) = oneshot::channel();
        self.lock().insert(call_id.to_string(), tx);
        sink.emit(Event::ApprovalRequested {
            call_id: call_id.to_string(),
            tool: tool.to_string(),
            summary: summary.to_string(),
            diff: diff.map(str::to_owned),
        });
        let decision = tokio::select! {
            d = rx => d.unwrap_or(Approval::Deny),
            _ = cancel.cancelled() => Approval::Deny,
        };
        self.lock().remove(call_id);
        decision
    }

    /// Called when `Op::ApprovalDecision` arrives. Returns `false` if nothing is waiting.
    pub fn resolve(&self, call_id: &str, decision: Approval) -> bool {
        match self.lock().remove(call_id) {
            Some(tx) => tx.send(decision).is_ok(),
            None => false,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, oneshot::Sender<Approval>>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }
}
