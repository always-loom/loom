//! Runtime sesi: antrean Op masuk, siaran Event keluar, pembatalan, approval.
//!
//! Kontrak antara core dan semua frontend (TUI, exec, server, ACP):
//! `spawn_session(runner)` -> `SessionHandle` dengan `submit(Op)` dan `subscribe()`.
mod approval;
mod session;
mod sink;

pub use approval::ApprovalBroker;
pub use session::{spawn_session, SessionHandle, TurnContext, TurnRunner};
pub use sink::EventSink;
pub use tokio_util::sync::CancellationToken;
