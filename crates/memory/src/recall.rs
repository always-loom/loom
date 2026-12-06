//! Ambil catatan terbaru dengan batas tetap untuk prompt.

use crate::store::MemoryStore;
use loom_protocol::{LoomError, Result};
use tokio_util::sync::CancellationToken;

const RECALL_LIMIT: u32 = 8;

pub async fn recall(store: MemoryStore, cancel: &CancellationToken) -> Result<Vec<String>> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(LoomError::Cancelled),
        result = tokio::task::spawn_blocking(move || {
            store.latest(RECALL_LIMIT).map(|notes| notes.into_iter().map(|note| note.text).collect())
        }) => result.map_err(|_| LoomError::Internal("memory recall task failed".into()))?,
    }
}
