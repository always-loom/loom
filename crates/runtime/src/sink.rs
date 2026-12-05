//! Saluran siaran Event ke banyak pelanggan (TUI, log, server, ...).
use loom_protocol::event::Event;
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct EventSink {
    tx: broadcast::Sender<Event>,
}

impl EventSink {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self { tx }
    }

    /// Kirim event. Tidak apa-apa bila belum ada pelanggan.
    pub fn emit(&self, event: Event) {
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}
