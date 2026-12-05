//! Activity, usage, and keyboard hints displayed at the bottom of the TUI.

use crate::{spinner::Spinner, theme::Theme};
use loom_protocol::event::TokenUsage;
use ratatui::{
    style::Style,
    text::{Line, Span},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Activity {
    #[default]
    Ready,
    Running,
    WaitingForApproval,
    Completed,
    Interrupted,
    Failed,
}

#[derive(Clone, Debug, Default)]
pub struct StatusBar {
    activity: Activity,
    usage: TokenUsage,
}

impl StatusBar {
    pub fn set_activity(&mut self, activity: Activity) {
        self.activity = activity;
    }

    pub fn add_usage(&mut self, usage: &TokenUsage) {
        self.usage.merge(usage);
    }

    pub fn line(&self, theme: &Theme, spinner: &Spinner) -> Line<'static> {
        let (label, style): (&str, Style) = match self.activity {
            Activity::Ready => ("Ready", theme.muted),
            Activity::Running => ("Working", theme.title),
            Activity::WaitingForApproval => ("Approval required", theme.notice),
            Activity::Completed => ("Completed", theme.user),
            Activity::Interrupted => ("Interrupted", theme.notice),
            Activity::Failed => ("Failed", theme.error),
        };
        let mut spans = Vec::new();
        if self.activity == Activity::Running {
            spans.push(Span::styled(spinner.frame(), style));
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(label, style));
        spans.push(Span::styled(
            format!(
                "  in {} / out {} tokens",
                self.usage.input_tokens, self.usage.output_tokens
            ),
            theme.muted,
        ));
        let hints = if self.activity == Activity::WaitingForApproval {
            "  y allow · s allow for session · n deny"
        } else {
            "  Enter send · ↑/↓ scroll · Ctrl+C interrupt · Esc quit"
        };
        spans.push(Span::styled(hints, theme.muted));
        Line::from(spans)
    }
}
