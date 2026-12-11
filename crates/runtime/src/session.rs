//! Session loop: receive `Op`, run one turn at a time, queue input,
//! and cancel through `Op::Interrupt`.
use crate::{
    approval::{ApprovalBroker, QuestionBroker},
    sink::EventSink,
};
use async_trait::async_trait;
use loom_protocol::{
    error::{LoomError, Result},
    event::{Event, FinishReason},
    op::{Op, UserInput},
};
use std::{collections::VecDeque, sync::Arc};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

/// Implemented by the `agent` crate to run one turn (LLM -> tool -> ...).
#[async_trait]
pub trait TurnRunner: Send + Sync + 'static {
    async fn run_turn(&self, ctx: TurnContext, input: UserInput) -> Result<()>;

    /// Jalankan satu tool secara langsung, tanpa model. Runner yang tidak
    /// mendukung pemanggilan langsung mengembalikan error.
    async fn run_tool(&self, ctx: TurnContext, name: String, arguments: String) -> Result<()> {
        let _ = (ctx, name, arguments);
        Err(LoomError::Internal(
            "direct tool invocation is not supported".into(),
        ))
    }

    /// Nyalakan server MCP yang dikonfigurasi. `Ok(true)` bila tidak ada
    /// kegagalan, atau bila tidak ada yang perlu dinyalakan.
    async fn start_mcp(&self, ctx: TurnContext) -> Result<bool> {
        let _ = ctx;
        Ok(true)
    }

    async fn compact(&self, ctx: TurnContext) -> Result<(usize, usize)> {
        let _ = ctx;
        Ok((0, 0))
    }
}

/// Context received by the runner for one turn.
#[derive(Clone)]
pub struct TurnContext {
    pub turn_id: u64,
    pub events: EventSink,
    /// Pass to the LLM stream, shell tool, and subagents; stop when cancelled.
    pub cancel: CancellationToken,
    pub approvals: ApprovalBroker,
    pub questions: QuestionBroker,
}

#[derive(Clone)]
pub struct SessionHandle {
    ops: mpsc::Sender<Op>,
    events: EventSink,
}

impl SessionHandle {
    pub async fn submit(&self, op: Op) -> Result<()> {
        self.ops
            .send(op)
            .await
            .map_err(|_| LoomError::Internal("session has stopped".into()))
    }

    /// Subscribe to events. Call before `submit` to avoid missing any events.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }
}

pub fn spawn_session<R: TurnRunner>(runner: Arc<R>) -> SessionHandle {
    let (ops_tx, ops_rx) = mpsc::channel(64);
    let events = EventSink::new(1024);
    tokio::spawn(run_loop(runner, ops_rx, events.clone()));
    SessionHandle {
        ops: ops_tx,
        events,
    }
}

struct Running {
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

/// Pekerjaan yang menunggu giliran setelah turn/tool yang sedang berjalan.
enum QueuedOp {
    Input(UserInput),
    Tool { name: String, arguments: String },
    StartMcp,
    Compact,
}

async fn run_loop<R: TurnRunner>(runner: Arc<R>, mut ops: mpsc::Receiver<Op>, events: EventSink) {
    let approvals = ApprovalBroker::default();
    let questions = QuestionBroker::default();
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<()>();
    let mut current: Option<Running> = None;
    let mut queue: VecDeque<QueuedOp> = VecDeque::new();
    let mut next_id: u64 = 1;

    loop {
        tokio::select! {
            op = ops.recv() => match op {
                None | Some(Op::Shutdown) => break,
                Some(Op::UserInput(input)) => {
                    if current.is_none() {
                        current = Some(start_turn(&runner, &events, &approvals, &questions, &done_tx, next_id, input));
                        next_id += 1;
                    } else {
                        queue.push_back(QueuedOp::Input(input));
                    }
                }
                Some(Op::RunTool { name, arguments }) => {
                    if current.is_none() {
                        current = Some(start_tool(
                            &runner, &events, &approvals, &questions, &done_tx, next_id, name, arguments,
                        ));
                        next_id += 1;
                    } else {
                        queue.push_back(QueuedOp::Tool { name, arguments });
                    }
                }
                Some(Op::StartMcp) => {
                    if current.is_none() {
                        current = Some(start_mcp(&runner, &events, &approvals, &questions, &done_tx));
                    } else {
                        queue.push_back(QueuedOp::StartMcp);
                    }
                }
                Some(Op::Compact) => {
                    if current.is_none() {
                        current = Some(start_compact(&runner, &events, &approvals, &questions, &done_tx));
                    } else {
                        queue.push_back(QueuedOp::Compact);
                    }
                }
                Some(Op::Interrupt) => {
                    queue.clear();
                    if let Some(r) = &current {
                        r.cancel.cancel();
                    }
                }
                Some(Op::ApprovalDecision { call_id, decision }) => {
                    approvals.resolve(&call_id, decision);
                }
                Some(Op::QuestionResponse { call_id, answer }) => {
                    questions.resolve(&call_id, answer);
                }
            },
            Some(()) = done_rx.recv() => {
                current = None;
                match queue.pop_front() {
                    Some(QueuedOp::Input(input)) => {
                        current = Some(start_turn(&runner, &events, &approvals, &questions, &done_tx, next_id, input));
                        next_id += 1;
                    }
                    Some(QueuedOp::Tool { name, arguments }) => {
                        current = Some(start_tool(
                            &runner, &events, &approvals, &questions, &done_tx, next_id, name, arguments,
                        ));
                        next_id += 1;
                    }
                    Some(QueuedOp::StartMcp) => {
                        current = Some(start_mcp(&runner, &events, &approvals, &questions, &done_tx));
                    }
                    Some(QueuedOp::Compact) => {
                        current = Some(start_compact(&runner, &events, &approvals, &questions, &done_tx));
                    }
                    None => {}
                }
            }
        }
    }

    if let Some(r) = current.take() {
        r.cancel.cancel();
        let _ = r.task.await;
    }
    events.emit(Event::ShutdownComplete);
}

fn start_turn<R: TurnRunner>(
    runner: &Arc<R>,
    events: &EventSink,
    approvals: &ApprovalBroker,
    questions: &QuestionBroker,
    done: &mpsc::UnboundedSender<()>,
    turn_id: u64,
    input: UserInput,
) -> Running {
    let cancel = CancellationToken::new();
    let ctx = TurnContext {
        turn_id,
        events: events.clone(),
        cancel: cancel.clone(),
        approvals: approvals.clone(),
        questions: questions.clone(),
    };
    let runner = Arc::clone(runner);
    let events = events.clone();
    let done = done.clone();
    let token = cancel.clone();

    let task = tokio::spawn(async move {
        events.emit(Event::TurnStarted { turn_id });
        let result = runner.run_turn(ctx, input).await;
        let reason = finish_reason(&events, result, token.is_cancelled());
        events.emit(Event::TurnFinished { turn_id, reason });
        let _ = done.send(());
    });

    Running { cancel, task }
}

#[allow(clippy::too_many_arguments)]
fn start_tool<R: TurnRunner>(
    runner: &Arc<R>,
    events: &EventSink,
    approvals: &ApprovalBroker,
    questions: &QuestionBroker,
    done: &mpsc::UnboundedSender<()>,
    turn_id: u64,
    name: String,
    arguments: String,
) -> Running {
    let cancel = CancellationToken::new();
    let ctx = TurnContext {
        turn_id,
        events: events.clone(),
        cancel: cancel.clone(),
        approvals: approvals.clone(),
        questions: questions.clone(),
    };
    let runner = Arc::clone(runner);
    let events = events.clone();
    let done = done.clone();
    let token = cancel.clone();

    let task = tokio::spawn(async move {
        events.emit(Event::TurnStarted { turn_id });
        let result = runner.run_tool(ctx, name, arguments).await;
        let reason = finish_reason(&events, result, token.is_cancelled());
        events.emit(Event::TurnFinished { turn_id, reason });
        let _ = done.send(());
    });

    Running { cancel, task }
}

fn start_mcp<R: TurnRunner>(
    runner: &Arc<R>,
    events: &EventSink,
    approvals: &ApprovalBroker,
    questions: &QuestionBroker,
    done: &mpsc::UnboundedSender<()>,
) -> Running {
    let cancel = CancellationToken::new();
    // StartMcp bukan turn; turn_id 0 menandai konteks tanpa turn model.
    let ctx = TurnContext {
        turn_id: 0,
        events: events.clone(),
        cancel: cancel.clone(),
        approvals: approvals.clone(),
        questions: questions.clone(),
    };
    let runner = Arc::clone(runner);
    let events = events.clone();
    let done = done.clone();
    let token = cancel.clone();

    let task = tokio::spawn(async move {
        let ok = match runner.start_mcp(ctx).await {
            Ok(ok) => ok && !token.is_cancelled(),
            Err(LoomError::Cancelled) => false,
            Err(error) => {
                events.emit(Event::Error {
                    message: error.to_string(),
                });
                false
            }
        };
        events.emit(Event::McpStartFinished { ok });
        let _ = done.send(());
    });

    Running { cancel, task }
}

fn start_compact<R: TurnRunner>(
    runner: &Arc<R>,
    events: &EventSink,
    approvals: &ApprovalBroker,
    questions: &QuestionBroker,
    done: &mpsc::UnboundedSender<()>,
) -> Running {
    let cancel = CancellationToken::new();
    let ctx = TurnContext {
        turn_id: 0,
        events: events.clone(),
        cancel: cancel.clone(),
        approvals: approvals.clone(),
        questions: questions.clone(),
    };
    let runner = Arc::clone(runner);
    let events = events.clone();
    let done = done.clone();

    let task = tokio::spawn(async move {
        match runner.compact(ctx).await {
            Ok((before, after)) => events.emit(Event::Compacted { before, after }),
            Err(LoomError::Cancelled) => {}
            Err(error) => events.emit(Event::Error {
                message: error.to_string(),
            }),
        }
        let _ = done.send(());
    });

    Running { cancel, task }
}

fn finish_reason(events: &EventSink, result: Result<()>, cancelled: bool) -> FinishReason {
    if cancelled {
        return FinishReason::Interrupted;
    }
    match result {
        Ok(()) => FinishReason::Completed,
        Err(LoomError::Cancelled) => FinishReason::Interrupted,
        Err(error) => {
            events.emit(Event::Error {
                message: error.to_string(),
            });
            FinishReason::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_protocol::op::Approval;
    use std::time::Duration;

    enum Mode {
        Echo,
        WaitForCancel,
        AskApproval,
        Fail,
        RunTool,
        StartMcp,
    }

    struct MockRunner(Mode);

    #[async_trait]
    impl TurnRunner for MockRunner {
        async fn run_turn(&self, ctx: TurnContext, input: UserInput) -> Result<()> {
            match self.0 {
                Mode::Echo => {
                    ctx.events.emit(Event::TextDelta {
                        turn_id: ctx.turn_id,
                        text: input.text,
                    });
                    Ok(())
                }
                Mode::WaitForCancel => {
                    ctx.cancel.cancelled().await;
                    Err(LoomError::Cancelled)
                }
                Mode::AskApproval => {
                    let d = ctx
                        .approvals
                        .request(
                            &ctx.events,
                            &ctx.cancel,
                            "c1",
                            "shell",
                            "rm -rf build",
                            None,
                        )
                        .await;
                    let text = if d == Approval::Deny {
                        "denied"
                    } else {
                        "allowed"
                    };
                    ctx.events.emit(Event::TextDelta {
                        turn_id: ctx.turn_id,
                        text: text.into(),
                    });
                    Ok(())
                }
                Mode::Fail => Err(LoomError::Provider("broken".into())),
                Mode::RunTool | Mode::StartMcp => Ok(()),
            }
        }

        async fn run_tool(&self, ctx: TurnContext, name: String, _arguments: String) -> Result<()> {
            ctx.events.emit(Event::ToolOutput {
                turn_id: ctx.turn_id,
                call_id: "direct".into(),
                text: format!("ran {name}"),
                truncated: false,
            });
            Ok(())
        }

        async fn start_mcp(&self, _ctx: TurnContext) -> Result<bool> {
            Ok(true)
        }
    }

    async fn wait_for(rx: &mut broadcast::Receiver<Event>, pred: impl Fn(&Event) -> bool) -> Event {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let ev = rx.recv().await.expect("channel closed");
                if pred(&ev) {
                    return ev;
                }
            }
        })
        .await
        .expect("timed out waiting for event")
    }

    fn finished(turn: u64, reason: FinishReason) -> impl Fn(&Event) -> bool {
        move |e| matches!(e, Event::TurnFinished { turn_id, reason: r } if *turn_id == turn && *r == reason)
    }

    #[tokio::test]
    async fn normal_turn_completes() {
        let h = spawn_session(Arc::new(MockRunner(Mode::Echo)));
        let mut rx = h.subscribe();
        h.submit(Op::UserInput(UserInput::text("hello")))
            .await
            .unwrap();
        let ev = wait_for(&mut rx, |e| matches!(e, Event::TextDelta { .. })).await;
        assert_eq!(
            ev,
            Event::TextDelta {
                turn_id: 1,
                text: "hello".into()
            }
        );
        wait_for(&mut rx, finished(1, FinishReason::Completed)).await;
    }

    #[tokio::test]
    async fn interrupt_cancels_running_turn() {
        let h = spawn_session(Arc::new(MockRunner(Mode::WaitForCancel)));
        let mut rx = h.subscribe();
        h.submit(Op::UserInput(UserInput::text("old")))
            .await
            .unwrap();
        wait_for(&mut rx, |e| matches!(e, Event::TurnStarted { .. })).await;
        h.submit(Op::Interrupt).await.unwrap();
        wait_for(&mut rx, finished(1, FinishReason::Interrupted)).await;
    }

    #[tokio::test]
    async fn approval_allow_and_deny() {
        for (decision, expected) in [(Approval::Allow, "allowed"), (Approval::Deny, "denied")] {
            let h = spawn_session(Arc::new(MockRunner(Mode::AskApproval)));
            let mut rx = h.subscribe();
            h.submit(Op::UserInput(UserInput::text("delete")))
                .await
                .unwrap();
            wait_for(
                &mut rx,
                |e| matches!(e, Event::ApprovalRequested { call_id, .. } if call_id == "c1"),
            )
            .await;
            h.submit(Op::ApprovalDecision {
                call_id: "c1".into(),
                decision,
            })
            .await
            .unwrap();
            let ev = wait_for(&mut rx, |e| matches!(e, Event::TextDelta { .. })).await;
            assert_eq!(
                ev,
                Event::TextDelta {
                    turn_id: 1,
                    text: expected.into()
                }
            );
        }
    }

    #[tokio::test]
    async fn interrupt_while_waiting_approval_denies() {
        let h = spawn_session(Arc::new(MockRunner(Mode::AskApproval)));
        let mut rx = h.subscribe();
        h.submit(Op::UserInput(UserInput::text("delete")))
            .await
            .unwrap();
        wait_for(&mut rx, |e| matches!(e, Event::ApprovalRequested { .. })).await;
        h.submit(Op::Interrupt).await.unwrap();
        wait_for(&mut rx, finished(1, FinishReason::Interrupted)).await;
    }

    #[tokio::test]
    async fn queued_inputs_run_in_order() {
        let h = spawn_session(Arc::new(MockRunner(Mode::Echo)));
        let mut rx = h.subscribe();
        h.submit(Op::UserInput(UserInput::text("one")))
            .await
            .unwrap();
        h.submit(Op::UserInput(UserInput::text("two")))
            .await
            .unwrap();
        wait_for(&mut rx, finished(1, FinishReason::Completed)).await;
        wait_for(&mut rx, finished(2, FinishReason::Completed)).await;
    }

    #[tokio::test]
    async fn runner_error_emits_error_and_failed() {
        let h = spawn_session(Arc::new(MockRunner(Mode::Fail)));
        let mut rx = h.subscribe();
        h.submit(Op::UserInput(UserInput::text("x"))).await.unwrap();
        wait_for(&mut rx, |e| matches!(e, Event::Error { .. })).await;
        wait_for(&mut rx, finished(1, FinishReason::Failed)).await;
    }

    #[tokio::test]
    async fn direct_tool_op_runs_runner_and_finishes_turn() {
        let h = spawn_session(Arc::new(MockRunner(Mode::RunTool)));
        let mut rx = h.subscribe();
        h.submit(Op::RunTool {
            name: "read".into(),
            arguments: "{}".into(),
        })
        .await
        .unwrap();
        wait_for(&mut rx, |e| matches!(e, Event::TurnStarted { .. })).await;
        let output = wait_for(&mut rx, |e| matches!(e, Event::ToolOutput { .. })).await;
        assert_eq!(
            output,
            Event::ToolOutput {
                turn_id: 1,
                call_id: "direct".into(),
                text: "ran read".into(),
                truncated: false,
            }
        );
        wait_for(&mut rx, finished(1, FinishReason::Completed)).await;
    }

    #[tokio::test]
    async fn start_mcp_emits_only_mcp_finished() {
        let h = spawn_session(Arc::new(MockRunner(Mode::StartMcp)));
        let mut rx = h.subscribe();
        h.submit(Op::StartMcp).await.unwrap();
        let ev = wait_for(&mut rx, |e| matches!(e, Event::McpStartFinished { .. })).await;
        assert_eq!(ev, Event::McpStartFinished { ok: true });
        assert!(
            rx.try_recv().is_err(),
            "no turn events expected for MCP startup"
        );
    }

    #[tokio::test]
    async fn shutdown_emits_complete() {
        let h = spawn_session(Arc::new(MockRunner(Mode::Echo)));
        let mut rx = h.subscribe();
        h.submit(Op::Shutdown).await.unwrap();
        wait_for(&mut rx, |e| matches!(e, Event::ShutdownComplete)).await;
    }
}
