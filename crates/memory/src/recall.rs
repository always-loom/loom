//! Load a bounded set of recent notes for the prompt.

use crate::store::MemoryStore;
use nonius_protocol::{NoniusError, Result};
use tokio_util::sync::CancellationToken;

const RECALL_LIMIT: u32 = 8;

pub async fn recall(store: MemoryStore, cancel: &CancellationToken) -> Result<Vec<String>> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(NoniusError::Cancelled),
        result = tokio::task::spawn_blocking(move || {
            store.latest(RECALL_LIMIT).map(|notes| notes.into_iter().map(|note| note.text).collect())
        }) => result.map_err(|_| NoniusError::Internal("memory recall task failed".into()))?,
    }
}
