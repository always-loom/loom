//! Session runtime: incoming operation queue, outgoing event stream, cancellation, and approval.
//!
//! Contract between core and all frontends (TUI, exec, server, ACP):
//! `spawn_session(runner)` -> `SessionHandle` with `submit(Op)` and `subscribe()`.
mod approval;
mod session;
mod sink;

pub use approval::{ApprovalBroker, QuestionBroker};
pub use session::{spawn_session, SessionHandle, TurnContext, TurnRunner};
pub use sink::EventSink;
pub use tokio_util::sync::CancellationToken;
