//! Broker approval: tool meminta izin, frontend menjawab lewat `Op::ApprovalDecision`.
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
    /// Minta izin dan tunggu jawaban. Jika turn dibatalkan, hasilnya `Deny`.
    pub async fn request(
        &self,
        sink: &EventSink,
        cancel: &CancellationToken,
        call_id: &str,
        tool: &str,
        summary: &str,
    ) -> Approval {
        let (tx, rx) = oneshot::channel();
        self.lock().insert(call_id.to_string(), tx);
        sink.emit(Event::ApprovalRequested {
            call_id: call_id.to_string(),
            tool: tool.to_string(),
            summary: summary.to_string(),
        });
        let decision = tokio::select! {
            d = rx => d.unwrap_or(Approval::Deny),
            _ = cancel.cancelled() => Approval::Deny,
        };
        self.lock().remove(call_id);
        decision
    }

    /// Dipanggil saat `Op::ApprovalDecision` tiba. `false` bila tidak ada yang menunggu.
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
