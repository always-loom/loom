//! Event broadcast channel for multiple subscribers (TUI, logs, server, ...).
use nonius_protocol::event::Event;
use std::sync::Arc;
use tokio::sync::broadcast;

type Observer = Arc<dyn Fn(&Event) + Send + Sync>;

#[derive(Clone)]
pub struct EventSink {
    tx: broadcast::Sender<Event>,
    observer: Option<Observer>,
}

impl EventSink {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self { tx, observer: None }
    }

    pub fn with_observer(mut self, observer: impl Fn(&Event) + Send + Sync + 'static) -> Self {
        self.observer = Some(Arc::new(observer));
        self
    }

    /// Send an event. This is a no-op if there are no subscribers.
    pub fn emit(&self, event: Event) {
        if let Some(observer) = &self.observer {
            observer(&event);
        }
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}
