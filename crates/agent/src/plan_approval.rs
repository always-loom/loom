//! Meminta persetujuan eksplisit sebelum agent meninggalkan mode plan.

use loom_protocol::op::Approval;
use loom_runtime::TurnContext;

const MAX_PLAN_SUMMARY_CHARS: usize = 4_000;

pub async fn request_plan_approval(context: &TurnContext, plan: &str) -> Approval {
    let summary = plan
        .chars()
        .take(MAX_PLAN_SUMMARY_CHARS)
        .collect::<String>();
    let summary = format!("Setujui rencana ini untuk dilanjutkan dalam mode build?\n\n{summary}");
    context
        .approvals
        .request(
            &context.events,
            &context.cancel,
            &format!("plan-{}", context.turn_id),
            "plan",
            &summary,
        )
        .await
}
