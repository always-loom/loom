//! Shared types: messages, operations (session input), events (session output), and errors.
//!
//! This crate does not depend on any other Nonius crate.
pub mod attachment;
pub mod chat;
pub mod error;
pub mod event;
pub mod message;
pub mod op;

pub use chat::{ChatRequest, StreamEvent, ToolDefinition};
pub use error::{NoniusError, Result};
pub use event::TokenUsage;
pub use message::{ContentBlock, Message, Role};

#[cfg(test)]
mod tests {
    use super::chat::*;
    use super::event::*;
    use super::message::*;
    use super::op::*;

    #[test]
    fn chat_request_round_trip_includes_content_blocks() {
        let request = ChatRequest {
            model: "model-a".into(),
            messages: vec![Message::with_content(
                Role::Assistant,
                vec![
                    ContentBlock::Text {
                        text: "run tool".into(),
                    },
                    ContentBlock::ToolUse {
                        id: "call-1".into(),
                        name: "lookup".into(),
                        input: serde_json::json!({"key": "value"}),
                    },
                ],
            )],
            max_tokens: Some(512),
            temperature: Some(0.2),
            tools: vec![ToolDefinition {
                name: "lookup".into(),
                description: "Search data".into(),
                input_schema: serde_json::json!({"type": "object"}),
            }],
        };
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(serde_json::from_str::<ChatRequest>(&json).unwrap(), request);
    }

    #[test]
    fn op_round_trip_json() {
        let op = Op::UserInput(UserInput::text("hello"));
        let json = serde_json::to_string(&op).unwrap();
        assert!(json.contains("\"type\":\"user_input\""));
        assert_eq!(serde_json::from_str::<Op>(&json).unwrap(), op);

        let op = Op::ApprovalDecision {
            call_id: "c1".into(),
            decision: Approval::AllowForSession,
        };
        let json = serde_json::to_string(&op).unwrap();
        assert_eq!(serde_json::from_str::<Op>(&json).unwrap(), op);

        let op = Op::RunTool {
            name: "read".into(),
            arguments: r#"{"path":"Cargo.toml"}"#.into(),
        };
        let json = serde_json::to_string(&op).unwrap();
        assert!(json.contains("\"type\":\"run_tool\""));
        assert_eq!(serde_json::from_str::<Op>(&json).unwrap(), op);
        assert_eq!(
            serde_json::from_str::<Op>(r#"{"type":"start_mcp"}"#).unwrap(),
            Op::StartMcp
        );
    }

    #[test]
    fn event_round_trip_json() {
        let ev = Event::TurnFinished {
            turn_id: 3,
            reason: FinishReason::Interrupted,
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), ev);

        let ev = Event::ToolOutput {
            turn_id: 4,
            call_id: "direct-4".into(),
            text: "ok".into(),
            truncated: false,
        };
        assert_eq!(
            serde_json::from_str::<Event>(&serde_json::to_string(&ev).unwrap()).unwrap(),
            ev
        );
        assert_eq!(
            serde_json::from_str::<Event>(r#"{"type":"mcp_start_finished","ok":true}"#).unwrap(),
            Event::McpStartFinished { ok: true }
        );
    }

    #[test]
    fn usage_merge_saturates() {
        let mut a = TokenUsage {
            input_tokens: u32::MAX,
            ..Default::default()
        };
        a.merge(&TokenUsage {
            input_tokens: 5,
            output_tokens: 2,
            ..Default::default()
        });
        assert_eq!(a.input_tokens, u32::MAX);
        assert_eq!(a.output_tokens, 2);
    }
}
