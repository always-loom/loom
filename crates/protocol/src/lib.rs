//! Tipe bersama: pesan, Op (masuk ke sesi), Event (keluar dari sesi), error.
//!
//! Crate ini tidak bergantung pada crate loom lain.
pub mod attachment;
pub mod error;
pub mod event;
pub mod message;
pub mod op;

pub use error::{LoomError, Result};

#[cfg(test)]
mod tests {
    use super::event::*;
    use super::op::*;

    #[test]
    fn op_round_trip_json() {
        let op = Op::UserInput(UserInput::text("halo"));
        let json = serde_json::to_string(&op).unwrap();
        assert!(json.contains("\"type\":\"user_input\""));
        assert_eq!(serde_json::from_str::<Op>(&json).unwrap(), op);

        let op = Op::ApprovalDecision {
            call_id: "c1".into(),
            decision: Approval::AllowForSession,
        };
        let json = serde_json::to_string(&op).unwrap();
        assert_eq!(serde_json::from_str::<Op>(&json).unwrap(), op);
    }

    #[test]
    fn event_round_trip_json() {
        let ev = Event::TurnFinished {
            turn_id: 3,
            reason: FinishReason::Interrupted,
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), ev);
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
