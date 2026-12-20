//! Compact collapsible post-edit diagnostics card (`cargo check --message-format=short`).

#![allow(dead_code)]

use crate::theme::Theme;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use std::{path::Path, process::Command};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticItem {
    pub severity: DiagnosticSeverity,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiagnosticsCardState {
    pub items: Vec<DiagnosticItem>,
    pub expanded: bool,
}

impl DiagnosticsCardState {
    pub fn new(items: Vec<DiagnosticItem>) -> Self {
        Self {
            items,
            expanded: false,
        }
    }

    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    pub fn counts(&self) -> (usize, usize) {
        let errors = self
            .items
            .iter()
            .filter(|item| item.severity == DiagnosticSeverity::Error)
            .count();
        let warnings = self
            .items
            .iter()
            .filter(|item| item.severity == DiagnosticSeverity::Warning)
            .count();
        (errors, warnings)
    }

    pub fn render_lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        let (errors, warnings) = self.counts();
        let marker = if self.expanded { "▾" } else { "▸" };
        let (badge, style) = if errors > 0 {
            (
                format!("{marker} ✗ diagnostics: {errors} err, {warnings} warn"),
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            )
        } else if warnings > 0 {
            (
                format!("{marker} ⚠ diagnostics: 0 err, {warnings} warn"),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            (
                format!("{marker} ✓ diagnostics: clean"),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            )
        };

        let mut lines = vec![Line::from(Span::styled(badge, style))];
        if self.expanded {
            for item in &self.items {
                let item_style = match item.severity {
                    DiagnosticSeverity::Error => theme.error,
                    DiagnosticSeverity::Warning => Style::default().fg(Color::Yellow),
                };
                lines.push(Line::from(vec![
                    Span::styled("  ", theme.muted),
                    Span::styled(item.message.clone(), item_style),
                ]));
            }
        }
        lines
    }
}

pub fn parse_cargo_short_output(output: &str) -> Vec<DiagnosticItem> {
    output
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.contains(": error:") || trimmed.contains(": error[") {
                Some(DiagnosticItem {
                    severity: DiagnosticSeverity::Error,
                    message: trimmed.to_owned(),
                })
            } else if trimmed.contains(": warning:") {
                Some(DiagnosticItem {
                    severity: DiagnosticSeverity::Warning,
                    message: trimmed.to_owned(),
                })
            } else {
                None
            }
        })
        .collect()
}

pub fn run_post_edit_check(workspace: &Path) -> Option<DiagnosticsCardState> {
    if !workspace.join("Cargo.toml").is_file() {
        return None;
    }
    let output = Command::new("cargo")
        .args(["check", "--message-format=short"])
        .current_dir(workspace)
        .output()
        .ok()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    Some(DiagnosticsCardState::new(parse_cargo_short_output(&stderr)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cargo_short_errors_and_warnings() {
        let sample = "\
src/lib.rs:10:5: error[E0425]: cannot find value `foo`
src/lib.rs:20:1: warning: unused variable `bar`
info: unrelated line
";
        let items = parse_cargo_short_output(sample);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].severity, DiagnosticSeverity::Error);
        assert_eq!(items[1].severity, DiagnosticSeverity::Warning);
    }

    #[test]
    fn renders_collapsed_and_expanded_card() {
        let mut card = DiagnosticsCardState::new(vec![DiagnosticItem {
            severity: DiagnosticSeverity::Warning,
            message: "src/main.rs:3:1: warning: dead_code".into(),
        }]);
        let theme = Theme::default();

        let collapsed = card.render_lines(&theme);
        assert_eq!(collapsed.len(), 1);
        assert!(collapsed[0].to_string().contains("0 err, 1 warn"));

        card.toggle();
        let expanded = card.render_lines(&theme);
        assert_eq!(expanded.len(), 2);
        assert!(expanded[1].to_string().contains("dead_code"));
    }

    #[test]
    fn clean_diagnostics_card_shows_ok() {
        let card = DiagnosticsCardState::new(Vec::new());
        let lines = card.render_lines(&Theme::default());
        assert!(lines[0].to_string().contains("clean"));
    }
}
