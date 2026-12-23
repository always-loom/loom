//! Submit session input and display events in CLI formats.

use clap::ValueEnum;
use crossterm::{
    event::{Event as TerminalEvent, EventStream, KeyCode, KeyEventKind, KeyModifiers},
    terminal::{disable_raw_mode, enable_raw_mode},
};
use futures_util::StreamExt;
use nonius_core::CoreSession;
use nonius_protocol::{
    event::{Event, FinishReason},
    op::{Approval, Op, UserInput},
    NoniusError, Result,
};
use serde_json::{json, Value};
use std::io::{self, IsTerminal, Write};
use tokio::sync::broadcast;

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum OutputFormat {
    Text,
    Json,
    #[value(name = "stream-json")]
    StreamJson,
}

#[derive(Debug, Clone)]
pub struct TurnOutcome {
    pub turn_id: u64,
    pub reason: FinishReason,
    pub text: String,
    pub errors: Vec<String>,
}

impl TurnOutcome {
    pub fn succeeded(&self) -> bool {
        self.reason == FinishReason::Completed
    }

    pub fn requires_new_session(&self) -> bool {
        self.errors.iter().any(|message| {
            message.contains("request was blocked because a credential pattern was detected")
        })
    }
}

pub fn should_auto_approve(yes: bool, allow_tools: &[String], tool_name: &str) -> bool {
    yes || allow_tools.iter().any(|allowed| allowed == tool_name)
}

pub async fn run_turn(
    session: &CoreSession,
    events: &mut broadcast::Receiver<Event>,
    task: &str,
    format: OutputFormat,
) -> Result<TurnOutcome> {
    run_turn_with_policy(session, events, task, format, false, &[]).await
}

pub async fn run_turn_with_policy(
    session: &CoreSession,
    events: &mut broadcast::Receiver<Event>,
    task: &str,
    format: OutputFormat,
    yes: bool,
    allow_tools: &[String],
) -> Result<TurnOutcome> {
    run_op(
        session,
        events,
        Op::UserInput(UserInput::text(task)),
        format,
        yes,
        allow_tools,
    )
    .await
}

/// Run one tool directly, without a model, and display its result.
pub async fn run_tool(
    session: &CoreSession,
    events: &mut broadcast::Receiver<Event>,
    name: &str,
    arguments: &str,
    format: OutputFormat,
) -> Result<TurnOutcome> {
    run_op(
        session,
        events,
        Op::RunTool {
            name: name.into(),
            arguments: arguments.into(),
        },
        format,
        false,
        &[],
    )
    .await
}

async fn run_op(
    session: &CoreSession,
    events: &mut broadcast::Receiver<Event>,
    op: Op,
    format: OutputFormat,
    yes: bool,
    allow_tools: &[String],
) -> Result<TurnOutcome> {
    let handle = session.handle();
    handle.submit(op).await?;

    let mut turn_id = None;
    let mut reason = None;
    let mut text = String::new();
    let mut errors = Vec::new();
    let mut collected = Vec::new();
    let mut interrupt_sent = false;

    while reason.is_none() {
        let next = tokio::select! {
            event = events.recv() => Next::Event(event),
            signal = tokio::signal::ctrl_c(), if !interrupt_sent => Next::Interrupt(signal),
        };
        let event = match next {
            Next::Interrupt(Ok(())) => {
                interrupt_sent = true;
                interrupt(handle, format).await?;
                continue;
            }
            Next::Interrupt(Err(error)) => {
                return Err(NoniusError::Internal(format!(
                    "failed to install Ctrl+C handler: {error}"
                )));
            }
            Next::Event(Ok(event)) => event,
            Next::Event(Err(broadcast::error::RecvError::Lagged(count))) => {
                return Err(NoniusError::Internal(format!(
                    "frontend missed {count} events; turn output is incomplete"
                )));
            }
            Next::Event(Err(broadcast::error::RecvError::Closed)) => {
                return Err(NoniusError::Internal(
                    "session event channel closed before the turn finished".into(),
                ));
            }
        };

        if format == OutputFormat::StreamJson {
            let value = event_json(&event)?;
            write_json_line(&value)?;
        }
        match &event {
            Event::TurnStarted { turn_id: started } => turn_id = Some(*started),
            Event::TextDelta {
                turn_id: event_turn,
                text: delta,
            } if turn_id == Some(*event_turn) => {
                text.push_str(delta);
                if format == OutputFormat::Text {
                    write_text(delta)?;
                }
            }
            Event::ToolOutput {
                turn_id: event_turn,
                text: output,
                truncated,
                ..
            } if turn_id == Some(*event_turn) => {
                text.push_str(output);
                if *truncated {
                    text.push_str("\n[output truncated]");
                }
                if format == OutputFormat::Text {
                    write_text(output)?;
                    if *truncated {
                        write_text("\n[output truncated]")?;
                    }
                }
            }
            Event::ApprovalRequested {
                call_id,
                tool,
                summary,
                diff,
            } => {
                let decision = if interrupt_sent {
                    Some(Approval::Deny)
                } else if should_auto_approve(yes, allow_tools, tool) {
                    Some(Approval::Allow)
                } else {
                    request_approval(tool, summary, diff.as_deref()).await?
                };
                if let Some(decision) = decision {
                    handle
                        .submit(Op::ApprovalDecision {
                            call_id: call_id.clone(),
                            decision,
                        })
                        .await?;
                } else {
                    interrupt_sent = true;
                    interrupt(handle, format).await?;
                }
            }
            Event::SubagentProgress {
                id,
                description,
                state,
                ..
            } if format == OutputFormat::Text => {
                eprintln!("nonius: {id} · {description} · {state}");
            }
            Event::ProviderFallback {
                from_model,
                to_model,
                provider,
                ..
            } if format == OutputFormat::Text => {
                eprintln!(
                    "nonius: model {from_model} unavailable, using fallback {to_model} ({provider})."
                );
            }
            Event::Error { message } => {
                errors.push(message.clone());
                if format == OutputFormat::Text {
                    eprintln!("\nnonius: {message}");
                }
            }
            Event::TurnFinished {
                turn_id: finished,
                reason: finish_reason,
            } if turn_id == Some(*finished) => reason = Some(*finish_reason),
            _ => {}
        }
        if format == OutputFormat::Json {
            collected.push(event);
        }
    }

    let outcome = TurnOutcome {
        turn_id: turn_id.ok_or_else(|| {
            NoniusError::Internal(
                "TurnStarted event was not received before the turn finished".into(),
            )
        })?,
        reason: reason.ok_or_else(|| NoniusError::Internal("turn has not finished".into()))?,
        text,
        errors,
    };

    match format {
        OutputFormat::Text => {
            write_text("\n")?;
        }
        OutputFormat::Json => write_json_result(session.session_id(), &outcome, &collected)?,
        OutputFormat::StreamJson => {}
    }
    Ok(outcome)
}

enum Next {
    Event(std::result::Result<Event, broadcast::error::RecvError>),
    Interrupt(std::io::Result<()>),
}

async fn interrupt(handle: &nonius_runtime::SessionHandle, format: OutputFormat) -> Result<()> {
    handle.submit(Op::Interrupt).await?;
    if format == OutputFormat::Text {
        eprintln!("\nCancelling turn...");
    }
    Ok(())
}

struct RawApprovalTerminal;

impl Drop for RawApprovalTerminal {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
    }
}

async fn request_approval(
    tool: &str,
    summary: &str,
    diff: Option<&str>,
) -> Result<Option<Approval>> {
    if !io::stdin().is_terminal() {
        eprintln!("Approval for {tool} denied: stdin is not an interactive terminal.");
        return Ok(Some(Approval::Deny));
    }
    eprintln!("{tool}: {summary}");
    if let Some(diff) = diff {
        eprintln!("{diff}");
    }

    enable_raw_mode().map_err(approval_io_error)?;
    let terminal = RawApprovalTerminal;
    eprint!("Allow? [y]es / [s]ession / [n]o: ");
    io::stderr().flush().map_err(approval_io_error)?;
    let decision = read_approval(&mut EventStream::new()).await;
    drop(terminal);
    eprintln!();
    decision
}

async fn read_approval(events: &mut EventStream) -> Result<Option<Approval>> {
    let mut answer = String::new();
    loop {
        let event = tokio::select! {
            signal = tokio::signal::ctrl_c() => {
                signal.map_err(approval_io_error)?;
                return Ok(None);
            }
            event = events.next() => event.transpose().map_err(approval_io_error)?,
        };
        let Some(event) = event else {
            return Ok(Some(Approval::Deny));
        };
        let TerminalEvent::Key(key) = event else {
            continue;
        };
        if key.kind != KeyEventKind::Press && key.kind != KeyEventKind::Repeat {
            continue;
        }
        match key.code {
            KeyCode::Char('c' | 'C') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Ok(None);
            }
            KeyCode::Enter => {
                return Ok(Some(match answer.trim().to_ascii_lowercase().as_str() {
                    "y" | "yes" => Approval::Allow,
                    "s" | "session" => Approval::AllowForSession,
                    _ => Approval::Deny,
                }));
            }
            KeyCode::Esc => return Ok(Some(Approval::Deny)),
            KeyCode::Backspace if answer.pop().is_some() => eprint!("\x08 \x08"),
            KeyCode::Char(ch) if (ch.is_ascii_alphabetic() || ch == ' ') && answer.len() < 32 => {
                answer.push(ch);
                eprint!("{ch}");
            }
            _ => continue,
        }
        io::stderr().flush().map_err(approval_io_error)?;
    }
}

fn approval_io_error(error: io::Error) -> NoniusError {
    NoniusError::Internal(format!("approval terminal: {error}"))
}

fn write_text(text: &str) -> Result<()> {
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|error| NoniusError::Internal(format!("failed to write output: {error}")))
}

fn write_json_line(value: &Value) -> Result<()> {
    let line = serde_json::to_string(value)
        .map_err(|error| NoniusError::Internal(format!("failed to create JSON: {error}")))?;
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{line}")
        .and_then(|()| stdout.flush())
        .map_err(|error| NoniusError::Internal(format!("failed to write JSON: {error}")))
}

fn write_json_result(session_id: &str, outcome: &TurnOutcome, events: &[Event]) -> Result<()> {
    write_json_line(&json_result(session_id, outcome, events)?)
}

fn json_result(session_id: &str, outcome: &TurnOutcome, events: &[Event]) -> Result<Value> {
    let events = events.iter().map(event_json).collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "session_id": session_id,
        "turn_id": outcome.turn_id,
        "status": finish_reason_name(outcome.reason),
        "text": outcome.text,
        "events": events,
    }))
}

fn event_json(event: &Event) -> Result<Value> {
    serde_json::to_value(event)
        .map_err(|error| NoniusError::Internal(format!("failed to create JSON event: {error}")))
}

fn finish_reason_name(reason: FinishReason) -> &'static str {
    match reason {
        FinishReason::Completed => "completed",
        FinishReason::Interrupted => "interrupted",
        FinishReason::Failed => "failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nonius_protocol::event::TokenUsage;

    #[test]
    fn output_status_and_event_json_are_stable() {
        assert_eq!(finish_reason_name(FinishReason::Interrupted), "interrupted");
        let value = serde_json::to_value(Event::Usage {
            turn_id: 7,
            usage: TokenUsage {
                input_tokens: 3,
                ..TokenUsage::default()
            },
        })
        .unwrap();
        assert_eq!(value["type"], "usage");
        assert_eq!(value["turn_id"], 7);
        assert_eq!(value["usage"]["input_tokens"], 3);
    }

    #[test]
    fn json_result_contains_session_status_text_and_serialized_events() {
        let outcome = TurnOutcome {
            turn_id: 7,
            reason: FinishReason::Completed,
            text: "done".into(),
            errors: Vec::new(),
        };
        let result = json_result(
            "session-1",
            &outcome,
            &[Event::TurnFinished {
                turn_id: 7,
                reason: FinishReason::Completed,
            }],
        )
        .unwrap();
        assert_eq!(result["session_id"], "session-1");
        assert_eq!(result["turn_id"], 7);
        assert_eq!(result["status"], "completed");
        assert_eq!(result["text"], "done");
        assert_eq!(result["events"][0]["type"], "turn_finished");
    }

    #[test]
    fn secret_block_marks_repl_session_for_reset() {
        let outcome = TurnOutcome {
            turn_id: 1,
            reason: FinishReason::Failed,
            text: String::new(),
            errors: vec![
                "provider: request was blocked because a credential pattern was detected".into(),
            ],
        };
        assert!(outcome.requires_new_session());
    }
}
