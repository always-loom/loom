//! Request explicit approval before the agent leaves plan mode.

use nonius_protocol::op::Approval;
use nonius_runtime::TurnContext;

const MAX_PLAN_SUMMARY_CHARS: usize = 4_000;

pub async fn request_plan_approval(context: &TurnContext, plan: &str) -> Approval {
    let summary = plan
        .chars()
        .take(MAX_PLAN_SUMMARY_CHARS)
        .collect::<String>();
    let summary = format!("Approve this plan to continue in build mode?\n\n{summary}");
    context
        .approvals
        .request(
            &context.events,
            &context.cancel,
            &format!("plan-{}", context.turn_id),
            "plan",
            &summary,
            None,
        )
        .await
}
