//! Activity, usage, context bar, and keyboard hints displayed at the bottom of the TUI.

use crate::{spinner::Spinner, theme::Theme};
use nonius_core::ContextMeter;
use nonius_protocol::event::TokenUsage;
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

const WIDE_MIN_WIDTH: usize = 100;
const MEDIUM_MIN_WIDTH: usize = 70;
const WIDE_BAR_WIDTH: usize = 8;
const MEDIUM_BAR_WIDTH: usize = 6;
const NARROW_BAR_WIDTH: usize = 4;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryState {
    pub attempt: u8,
    pub max_attempts: u8,
    pub seconds_left: u64,
}

#[derive(Clone, Debug, Default)]
pub struct StatusBar {
    activity: Activity,
    usage: TokenUsage,
    context_meter: Option<ContextMeter>,
    cost_usd: Option<f64>,
    mcp_count: usize,
    subagent_count: usize,
    trust_modal_active: bool,
    retry: Option<RetryState>,
    fallback_model: Option<String>,
}

/// Renders a compact unicode block progress bar (`█` filled, `░` empty).
pub fn context_bar(used: u32, capacity: u32, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if capacity == 0 {
        return "░".repeat(width);
    }
    let clamped = u128::from(used.min(capacity));
    let cap = u128::from(capacity);
    let w = u128::try_from(width).unwrap_or(u128::MAX);
    let filled_u128 = (clamped * w + cap / 2) / cap;
    let filled = usize::try_from(filled_u128).unwrap_or(width).min(width);
    let empty = width.saturating_sub(filled);
    let mut bar = String::with_capacity(width * '█'.len_utf8());
    for _ in 0..filled {
        bar.push('█');
    }
    for _ in 0..empty {
        bar.push('░');
    }
    bar
}

fn context_used(meter: ContextMeter) -> u32 {
    meter
        .history
        .saturating_add(meter.draft)
        .saturating_add(meter.skills)
        .saturating_add(meter.files)
}

fn context_bar_style(used: u32, capacity: u32, theme: &Theme) -> Style {
    if capacity == 0 {
        return theme.muted;
    }
    let used_u64 = u64::from(used);
    let cap_u64 = u64::from(capacity);
    if used_u64 * 100 >= cap_u64 * 90 {
        Style::default().fg(Color::Red)
    } else if used_u64 * 100 >= cap_u64 * 75 {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::Green)
    }
}

fn format_cost(cost: f64) -> String {
    if cost < 0.1 {
        format!("${cost:.4}")
    } else {
        format!("${cost:.2}")
    }
}

fn spans_width(spans: &[Span<'static>]) -> usize {
    spans.iter().map(|span| span.content.width()).sum()
}

impl StatusBar {
    pub fn set_activity(&mut self, activity: Activity) {
        if matches!(
            activity,
            Activity::Completed | Activity::Failed | Activity::Interrupted
        ) {
            self.retry = None;
        }
        self.activity = activity;
    }

    #[allow(dead_code)]
    pub fn set_retry(&mut self, retry: Option<RetryState>) {
        self.retry = retry;
    }

    #[allow(dead_code)]
    pub fn clear_retry(&mut self) {
        self.retry = None;
    }

    #[allow(dead_code)]
    pub fn retry_label(&self) -> Option<String> {
        self.retry.map(|r| {
            format!(
                "Retrying in {}s ({}/{})...",
                r.seconds_left, r.attempt, r.max_attempts
            )
        })
    }

    pub fn add_usage(&mut self, usage: &TokenUsage) {
        self.usage.merge(usage);
    }

    pub fn set_context_meter(&mut self, meter: Option<ContextMeter>) {
        self.context_meter = meter;
    }

    pub fn set_cost_usd(&mut self, cost: Option<f64>) {
        self.cost_usd = cost;
    }

    pub fn set_mcp_count(&mut self, count: usize) {
        self.mcp_count = count;
    }

    pub fn set_subagent_count(&mut self, count: usize) {
        self.subagent_count = count;
    }

    #[allow(dead_code)]
    pub fn set_fallback_model(&mut self, model: Option<String>) {
        self.fallback_model = model;
    }

    pub fn set_trust_modal_active(&mut self, active: bool) {
        self.trust_modal_active = active;
    }

    pub fn keybinding_hints(&self) -> &'static str {
        if self.trust_modal_active || self.activity == Activity::WaitingForApproval {
            "y allow · n deny · Esc cancel"
        } else if self.activity == Activity::Running {
            "Ctrl+C stop"
        } else {
            "Enter send · ↑/↓ scroll · Ctrl+C quit"
        }
    }

    #[cfg(test)]
    pub fn line(&self, theme: &Theme, spinner: &Spinner) -> Line<'static> {
        self.line_for_width(usize::MAX, theme, spinner)
    }

    pub fn line_for_width(
        &self,
        max_width: usize,
        theme: &Theme,
        spinner: &Spinner,
    ) -> Line<'static> {
        if max_width >= WIDE_MIN_WIDTH {
            self.build_wide_line(theme, spinner)
        } else if max_width >= MEDIUM_MIN_WIDTH {
            self.build_medium_line(max_width, theme, spinner)
        } else {
            self.build_narrow_line(max_width, theme, spinner)
        }
    }

    fn activity_parts(&self, theme: &Theme) -> (&'static str, Style) {
        match self.activity {
            Activity::Ready => ("Ready", theme.muted),
            Activity::Running => ("Working", theme.title),
            Activity::WaitingForApproval => ("Approval required", theme.notice),
            Activity::Completed => ("Completed", theme.user),
            Activity::Interrupted => ("Interrupted", theme.notice),
            Activity::Failed => ("Failed", theme.error),
        }
    }

    fn activity_short_label(&self) -> &'static str {
        match self.activity {
            Activity::Ready => "Ready",
            Activity::Running => "Work",
            Activity::WaitingForApproval => "Approve",
            Activity::Completed => "Done",
            Activity::Interrupted => "Stopped",
            Activity::Failed => "Failed",
        }
    }

    fn push_activity(
        &self,
        spans: &mut Vec<Span<'static>>,
        compact: bool,
        theme: &Theme,
        spinner: &Spinner,
    ) {
        if let Some(retry_label) = self.retry_label() {
            let style = theme.notice;
            if self.activity == Activity::Running {
                spans.push(Span::styled(spinner.frame(), style));
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(retry_label, style));
            return;
        }
        let (full_label, style) = self.activity_parts(theme);
        if self.activity == Activity::Running {
            spans.push(Span::styled(spinner.frame(), style));
            spans.push(Span::raw(" "));
        }
        let label = if compact {
            self.activity_short_label()
        } else {
            full_label
        };
        spans.push(Span::styled(label, style));
        if let Some(model) = &self.fallback_model {
            spans.push(Span::styled(format!("  ↪ {model}"), theme.notice));
        }
    }

    fn push_context(
        &self,
        spans: &mut Vec<Span<'static>>,
        bar_width: usize,
        verbose: bool,
        theme: &Theme,
    ) {
        if let Some(meter) = self.context_meter {
            let used = context_used(meter);
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                context_bar(used, meter.capacity, bar_width),
                context_bar_style(used, meter.capacity, theme),
            ));
            let label = if verbose {
                format!(" {}/{} left", meter.remaining(), meter.capacity)
            } else {
                format!(" {} left", meter.remaining())
            };
            spans.push(Span::styled(label, theme.muted));
            if meter.capacity > 0 {
                let pct = (u64::from(used) * 100) / u64::from(meter.capacity);
                if pct > 80 {
                    let warn_style = if pct >= 90 {
                        Style::default().fg(Color::Red)
                    } else {
                        Style::default().fg(Color::Yellow)
                    };
                    spans.push(Span::styled(format!("  ⚠ ctx {pct}% /compact"), warn_style));
                }
            }
        }
    }

    fn push_optional_metadata(&self, spans: &mut Vec<Span<'static>>, theme: &Theme) {
        if let Some(cost) = self.cost_usd.filter(|cost| cost.is_finite() && *cost > 0.0) {
            spans.push(Span::styled(
                format!("  {}", format_cost(cost)),
                theme.muted,
            ));
        }
        if self.mcp_count > 0 {
            spans.push(Span::styled(
                format!("  mcp:{}", self.mcp_count),
                theme.muted,
            ));
        }
        if self.subagent_count > 0 {
            spans.push(Span::styled(
                format!("  agents:{}", self.subagent_count),
                theme.muted,
            ));
        }
    }

    fn has_cache_usage(&self) -> bool {
        self.usage.cache_read_tokens > 0 || self.usage.cache_write_tokens > 0
    }

    fn build_wide_line(&self, theme: &Theme, spinner: &Spinner) -> Line<'static> {
        let mut spans = Vec::new();
        self.push_activity(&mut spans, false, theme, spinner);
        self.push_context(&mut spans, WIDE_BAR_WIDTH, true, theme);
        spans.push(Span::styled(
            format!(
                "  in {} / out {} tokens",
                self.usage.input_tokens, self.usage.output_tokens
            ),
            theme.muted,
        ));
        if self.has_cache_usage() {
            spans.push(Span::styled(
                format!(
                    "  cache read {} / write {}",
                    self.usage.cache_read_tokens, self.usage.cache_write_tokens
                ),
                theme.muted,
            ));
        }
        self.push_optional_metadata(&mut spans, theme);
        spans.push(Span::styled(
            format!("  {}", self.keybinding_hints()),
            theme.muted,
        ));
        Line::from(spans)
    }

    fn build_medium_line(
        &self,
        max_width: usize,
        theme: &Theme,
        spinner: &Spinner,
    ) -> Line<'static> {
        let candidate = |include_cache: bool, include_tokens: bool, include_meta: bool| {
            let mut spans = Vec::new();
            self.push_activity(&mut spans, false, theme, spinner);
            self.push_context(&mut spans, MEDIUM_BAR_WIDTH, false, theme);
            if include_tokens {
                spans.push(Span::styled(
                    format!(
                        "  in {}/out {}",
                        self.usage.input_tokens, self.usage.output_tokens
                    ),
                    theme.muted,
                ));
            }
            if include_cache && self.has_cache_usage() {
                spans.push(Span::styled(
                    format!(
                        "  cache {}/{}",
                        self.usage.cache_read_tokens, self.usage.cache_write_tokens
                    ),
                    theme.muted,
                ));
            }
            if include_meta {
                self.push_optional_metadata(&mut spans, theme);
            }
            spans.push(Span::styled(
                format!("  {}", self.keybinding_hints()),
                theme.muted,
            ));
            spans
        };

        // Drop cache first if tight, then metadata, then tokens so hints remain visible.
        let attempts = [
            candidate(true, true, true),
            candidate(false, true, true),
            candidate(false, true, false),
            candidate(false, false, false),
        ];
        for spans in attempts {
            if spans_width(&spans) <= max_width {
                return Line::from(spans);
            }
        }
        let mut fallback = Vec::new();
        self.push_activity(&mut fallback, true, theme, spinner);
        fallback.push(Span::styled(
            format!("  {}", self.keybinding_hints()),
            theme.muted,
        ));
        Line::from(fallback)
    }

    fn build_narrow_line(
        &self,
        max_width: usize,
        theme: &Theme,
        spinner: &Spinner,
    ) -> Line<'static> {
        let hints = self.keybinding_hints();
        let mut with_bar = Vec::new();
        self.push_activity(&mut with_bar, true, theme, spinner);
        if let Some(meter) = self.context_meter {
            let used = context_used(meter);
            with_bar.push(Span::raw(" "));
            with_bar.push(Span::styled(
                context_bar(used, meter.capacity, NARROW_BAR_WIDTH),
                context_bar_style(used, meter.capacity, theme),
            ));
        } else {
            with_bar.push(Span::styled(
                format!(" {}/{}", self.usage.input_tokens, self.usage.output_tokens),
                theme.muted,
            ));
        }
        with_bar.push(Span::styled(format!("  {hints}"), theme.muted));
        if spans_width(&with_bar) <= max_width {
            return Line::from(with_bar);
        }

        let mut compact = Vec::new();
        self.push_activity(&mut compact, true, theme, spinner);
        compact.push(Span::styled(format!("  {hints}"), theme.muted));
        Line::from(compact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, layout::Rect, widgets::Paragraph, Terminal};

    fn render_line(line: Line<'static>, width: u16) -> String {
        let backend = TestBackend::new(width, 1);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| {
                frame.render_widget(Paragraph::new(line), Rect::new(0, 0, width, 1));
            })
            .expect("draw status bar");
        let buffer = terminal.backend().buffer();
        (0..width)
            .map(|x| buffer[(x, 0)].symbol().to_owned())
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    #[test]
    fn shows_cache_usage_when_reported() {
        let mut status = StatusBar::default();
        let theme = Theme::default();
        let spinner = Spinner::default();
        assert!(!status.line(&theme, &spinner).to_string().contains("cache"));
        status.add_usage(&TokenUsage {
            cache_read_tokens: 1000,
            cache_write_tokens: 200,
            ..TokenUsage::default()
        });
        assert!(status
            .line(&theme, &spinner)
            .to_string()
            .contains("cache read 1000 / write 200"));
    }

    #[test]
    fn warns_when_context_usage_exceeds_80_percent() {
        let mut status = StatusBar::default();
        let theme = Theme::default();
        let spinner = Spinner::default();

        status.set_context_meter(Some(ContextMeter {
            capacity: 100,
            history: 80,
            ..ContextMeter::default()
        }));
        assert!(!status
            .line(&theme, &spinner)
            .to_string()
            .contains("/compact"));

        status.set_context_meter(Some(ContextMeter {
            capacity: 100,
            history: 85,
            ..ContextMeter::default()
        }));
        let line = status.line(&theme, &spinner).to_string();
        assert!(line.contains("⚠ ctx 85% /compact"));
    }

    #[test]
    fn context_bar_handles_ratios_and_zero_capacity() {
        assert_eq!(context_bar(0, 100, 8), "░░░░░░░░");
        assert_eq!(context_bar(50, 100, 8), "████░░░░");
        assert_eq!(context_bar(100, 100, 8), "████████");
        assert_eq!(context_bar(150, 100, 8), "████████");
        assert_eq!(context_bar(50, 0, 8), "░░░░░░░░");
        assert_eq!(context_bar(50, 100, 0), "");
    }

    #[test]
    fn context_bar_uses_threshold_colors() {
        let theme = Theme::default();
        assert_eq!(context_bar_style(0, 100, &theme).fg, Some(Color::Green));
        assert_eq!(context_bar_style(74, 100, &theme).fg, Some(Color::Green));
        assert_eq!(context_bar_style(75, 100, &theme).fg, Some(Color::Yellow));
        assert_eq!(context_bar_style(89, 100, &theme).fg, Some(Color::Yellow));
        assert_eq!(context_bar_style(90, 100, &theme).fg, Some(Color::Red));
        assert_eq!(context_bar_style(100, 100, &theme).fg, Some(Color::Red));
        assert_eq!(context_bar_style(50, 0, &theme).fg, theme.muted.fg);
    }

    #[test]
    fn optional_metadata_hidden_when_absent_and_shown_when_set() {
        let mut status = StatusBar::default();
        let theme = Theme::default();
        let spinner = Spinner::default();
        let empty = status.line(&theme, &spinner).to_string();
        assert!(!empty.contains('$'));
        assert!(!empty.contains("mcp:"));
        assert!(!empty.contains("agents:"));

        status.set_cost_usd(Some(0.0));
        status.set_mcp_count(0);
        status.set_subagent_count(0);
        let zeroed = status.line(&theme, &spinner).to_string();
        assert!(!zeroed.contains('$'));
        assert!(!zeroed.contains("mcp:"));
        assert!(!zeroed.contains("agents:"));

        status.set_cost_usd(Some(0.0123));
        status.set_mcp_count(2);
        status.set_subagent_count(1);
        let populated = status.line(&theme, &spinner).to_string();
        assert!(populated.contains("$0.0123"));
        assert!(populated.contains("mcp:2"));
        assert!(populated.contains("agents:1"));

        status.set_cost_usd(Some(1.25));
        assert!(status.line(&theme, &spinner).to_string().contains("$1.25"));
    }

    #[test]
    fn dynamic_keybinding_hints_match_state() {
        let mut status = StatusBar::default();
        assert_eq!(
            status.keybinding_hints(),
            "Enter send · ↑/↓ scroll · Ctrl+C quit"
        );

        status.set_activity(Activity::Running);
        assert_eq!(status.keybinding_hints(), "Ctrl+C stop");

        status.set_activity(Activity::WaitingForApproval);
        assert_eq!(status.keybinding_hints(), "y allow · n deny · Esc cancel");

        status.set_activity(Activity::Ready);
        status.set_trust_modal_active(true);
        assert_eq!(status.keybinding_hints(), "y allow · n deny · Esc cancel");
    }

    #[test]
    fn responsive_rendering_wide_vs_narrow() {
        let mut status = StatusBar::default();
        let theme = Theme::default();
        let spinner = Spinner::default();
        status.set_context_meter(Some(ContextMeter {
            capacity: 1000,
            history: 400,
            draft: 100,
            skills: 0,
            files: 0,
            external_files: 0,
        }));
        status.add_usage(&TokenUsage {
            input_tokens: 1200,
            output_tokens: 300,
            cache_read_tokens: 500,
            cache_write_tokens: 100,
            ..TokenUsage::default()
        });
        status.set_cost_usd(Some(0.045));
        status.set_mcp_count(2);
        status.set_subagent_count(1);

        let wide = render_line(status.line_for_width(160, &theme, &spinner), 160);
        assert!(wide.contains("████░░░░"));
        assert!(wide.contains("500/1000 left"));
        assert!(wide.contains("in 1200 / out 300 tokens"));
        assert!(wide.contains("cache read 500 / write 100"));
        assert!(wide.contains("$0.0450"));
        assert!(wide.contains("mcp:2"));
        assert!(wide.contains("agents:1"));
        assert!(wide.contains("Enter send · ↑/↓ scroll · Ctrl+C quit"));

        let medium = render_line(status.line_for_width(85, &theme, &spinner), 85);
        assert!(medium.contains("Ready"));
        assert!(medium.contains("███░░░"));
        assert!(medium.contains("500 left"));
        assert!(!medium.contains("cache"));
        assert!(medium.contains("Enter send · ↑/↓ scroll · Ctrl+C quit"));

        let narrow = render_line(status.line_for_width(60, &theme, &spinner), 60);
        assert!(narrow.contains("Ready"));
        assert!(narrow.contains("██░░"));
        assert!(narrow.contains("Enter send · ↑/↓ scroll · Ctrl+C quit"));
        assert!(!narrow.contains("cache"));
        assert!(!narrow.contains("mcp:"));
    }

    #[test]
    fn retry_countdown_formats_and_resets_on_finish() {
        let mut status = StatusBar::default();
        let theme = Theme::default();
        let spinner = Spinner::default();
        status.add_usage(&TokenUsage {
            input_tokens: 42,
            output_tokens: 17,
            ..TokenUsage::default()
        });
        assert_eq!(status.retry_label(), None);

        status.set_activity(Activity::Running);
        status.set_retry(Some(RetryState {
            attempt: 2,
            max_attempts: 4,
            seconds_left: 5,
        }));
        assert_eq!(
            status.retry_label().as_deref(),
            Some("Retrying in 5s (2/4)...")
        );
        let rendered = status.line(&theme, &spinner).to_string();
        assert!(rendered.contains("Retrying in 5s (2/4)..."));
        assert!(rendered.contains("in 42 / out 17 tokens"));

        status.set_activity(Activity::Completed);
        assert_eq!(status.retry_label(), None);
        assert!(status
            .line(&theme, &spinner)
            .to_string()
            .contains("Completed"));

        for terminal in [Activity::Failed, Activity::Interrupted] {
            status.set_retry(Some(RetryState {
                attempt: 1,
                max_attempts: 3,
                seconds_left: 2,
            }));
            status.set_activity(terminal);
            assert_eq!(status.retry_label(), None);
        }

        status.set_retry(Some(RetryState {
            attempt: 1,
            max_attempts: 2,
            seconds_left: 3,
        }));
        status.clear_retry();
        assert_eq!(status.retry_label(), None);
    }

    #[test]
    fn shows_fallback_model_indicator_when_set() {
        let mut status = StatusBar::default();
        let theme = Theme::default();
        let spinner = Spinner::default();

        assert!(!status.line(&theme, &spinner).to_string().contains('↪'));

        status.set_fallback_model(Some("gpt-4o-mini".to_string()));
        let rendered = status.line(&theme, &spinner).to_string();
        assert!(rendered.contains("↪ gpt-4o-mini"));

        status.set_fallback_model(None);
        assert!(!status.line(&theme, &spinner).to_string().contains('↪'));
    }
}
