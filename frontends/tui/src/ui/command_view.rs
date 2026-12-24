//! Structured formatters and renderers for built-in TUI slash commands.

#[cfg(test)]
use ratatui::style::{Color, Modifier, Style};
#[cfg(test)]
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[cfg(test)]
use crate::theme::Theme;

/// Width threshold at or above which `/help` renders sections in a 2-column grid.
pub const HELP_TWO_COLUMN_MIN_WIDTH: usize = 96;

/// Canonical display order for tool categories.
const TOOL_CATEGORY_ORDER: [&str; 6] = [
    "Files",
    "Search",
    "Exec / Process",
    "Agent / Memory",
    "Media / Data",
    "Other",
];

struct HelpEntry {
    command: &'static str,
    description: &'static str,
}

struct HelpSection {
    title: &'static str,
    entries: &'static [HelpEntry],
}

const HELP_SECTIONS: [HelpSection; 4] = [
    HelpSection {
        title: "Navigation",
        entries: &[
            HelpEntry {
                command: "/cd",
                description: "Change directory inside workspace",
            },
            HelpEntry {
                command: "/workspace",
                description: "Switch to another workspace",
            },
            HelpEntry {
                command: "/diff",
                description: "Show uncommitted git changes",
            },
            HelpEntry {
                command: "/attachments",
                description: "Inspect queued attachments",
            },
            HelpEntry {
                command: "/paste-image",
                description: "Paste image from clipboard",
            },
        ],
    },
    HelpSection {
        title: "Session",
        entries: &[
            HelpEntry {
                command: "/resume",
                description: "Resume a saved session",
            },
            HelpEntry {
                command: "/fork",
                description: "Branch from a saved message",
            },
            HelpEntry {
                command: "/import",
                description: "Open a session from JSON",
            },
            HelpEntry {
                command: "/export",
                description: "Export session to JSON",
            },
            HelpEntry {
                command: "/clear",
                description: "Start a fresh conversation",
            },
            HelpEntry {
                command: "/undo",
                description: "Undo the last turn",
            },
            HelpEntry {
                command: "/rewind",
                description: "Rewind to an earlier turn",
            },
            HelpEntry {
                command: "/copy",
                description: "Copy last assistant response",
            },
            HelpEntry {
                command: "/save-copy",
                description: "Save session transcript copy",
            },
        ],
    },
    HelpSection {
        title: "Model & Mode",
        entries: &[
            HelpEntry {
                command: "/mode",
                description: "Cycle or set build/plan mode",
            },
            HelpEntry {
                command: "/model",
                description: "Choose the active model",
            },
            HelpEntry {
                command: "/models",
                description: "List available models",
            },
            HelpEntry {
                command: "/provider",
                description: "List or add model providers",
            },
            HelpEntry {
                command: "/permissions",
                description: "Configure approval prompts",
            },
            HelpEntry {
                command: "/context",
                description: "Show context window estimate",
            },
            HelpEntry {
                command: "/cost",
                description: "Show token usage and cost",
            },
            HelpEntry {
                command: "/usage",
                description: "Show token usage and cost",
            },
        ],
    },
    HelpSection {
        title: "System",
        entries: &[
            HelpEntry {
                command: "/help",
                description: "Show this command reference",
            },
            HelpEntry {
                command: "/doctor",
                description: "Run workspace diagnostics",
            },
            HelpEntry {
                command: "/board",
                description: "Open persistent Kanban task board (/tasks)",
            },
            HelpEntry {
                command: "/tasks",
                description: "Alias for /board",
            },
            HelpEntry {
                command: "/jobs",
                description: "List or manage durable background jobs",
            },
            HelpEntry {
                command: "/tools",
                description: "List available tools",
            },
            HelpEntry {
                command: "/commands",
                description: "List custom slash commands",
            },
            HelpEntry {
                command: "/mcp",
                description: "List MCP servers and tools",
            },
            HelpEntry {
                command: "/plugins",
                description: "List installed plugins",
            },
            HelpEntry {
                command: "/memory",
                description: "List saved workspace memories",
            },
            HelpEntry {
                command: "/exit",
                description: "Quit Nonius",
            },
        ],
    },
];

/// Formats `/help` as Markdown text with grouped sections and a shortcut strip.
///
/// Uses a 2-column grid when `width >= 96` and a single-column layout below that.
pub fn format_help(
    submit_key: &str,
    newline_key: &str,
    alt_enter_newline: bool,
    width: usize,
) -> String {
    let effective_width = width.max(20);
    let mut lines = Vec::new();

    if effective_width >= HELP_TWO_COLUMN_MIN_WIDTH {
        let gap = 4;
        let col_width = (effective_width.saturating_sub(gap)) / 2;
        for pair in HELP_SECTIONS.chunks(2) {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            let left = &pair[0];
            let right = pair.get(1);

            let left_heading = format!("## {}", left.title);
            if let Some(right_section) = right {
                let right_heading = format!("## {}", right_section.title);
                lines.push(format!(
                    "{}{}{}",
                    pad_right(&left_heading, col_width),
                    " ".repeat(gap),
                    right_heading
                ));
            } else {
                lines.push(left_heading);
            }

            let left_cmd_w = max_command_width(left.entries);
            let right_cmd_w = right.map_or(0, |s| max_command_width(s.entries));
            let row_count = left.entries.len().max(right.map_or(0, |s| s.entries.len()));

            for idx in 0..row_count {
                let left_cell = left
                    .entries
                    .get(idx)
                    .map(|entry| format_help_entry(entry, left_cmd_w, col_width))
                    .unwrap_or_default();
                if let Some(right_section) = right {
                    let right_cell = right_section
                        .entries
                        .get(idx)
                        .map(|entry| format_help_entry(entry, right_cmd_w, col_width))
                        .unwrap_or_default();
                    if right_cell.is_empty() {
                        lines.push(left_cell);
                    } else {
                        lines.push(format!(
                            "{}{}{}",
                            pad_right(&left_cell, col_width),
                            " ".repeat(gap),
                            right_cell
                        ));
                    }
                } else {
                    lines.push(left_cell);
                }
            }
        }
    } else {
        for (idx, section) in HELP_SECTIONS.iter().enumerate() {
            if idx > 0 {
                lines.push(String::new());
            }
            lines.push(format!("## {}", section.title));
            let cmd_w = max_command_width(section.entries);
            for entry in section.entries {
                lines.push(format_help_entry(entry, cmd_w, effective_width));
            }
        }
    }

    lines.push(String::new());
    lines.push(truncate_display(
        &shortcut_strip(submit_key, newline_key, alt_enter_newline),
        effective_width,
    ));
    lines.push(truncate_display(
        "Custom commands: ~/.nonius/commands or .nonius/commands",
        effective_width,
    ));
    lines.join("\n")
}

/// Renders `/help` as styled `ratatui` lines with headings, colored commands,
/// muted descriptions, and a dimmed shortcut strip.
#[cfg(test)]
pub fn render_help(
    submit_key: &str,
    newline_key: &str,
    alt_enter_newline: bool,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let effective_width = width.max(20);
    let command_style = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let desc_style = theme.notice;
    let strip_style = theme.muted;

    let mut out = Vec::new();

    if effective_width >= HELP_TWO_COLUMN_MIN_WIDTH {
        let gap = 4;
        let col_width = (effective_width.saturating_sub(gap)) / 2;

        for pair in HELP_SECTIONS.chunks(2) {
            if !out.is_empty() {
                out.push(Line::default());
            }
            let left = &pair[0];
            let right = pair.get(1);

            let mut heading_spans = Vec::new();
            let left_title = format!("## {}", left.title);
            heading_spans.push(Span::styled(left_title.clone(), theme.heading));
            if let Some(right_section) = right {
                let pad = col_width.saturating_sub(left_title.width()) + gap;
                heading_spans.push(Span::raw(" ".repeat(pad)));
                heading_spans.push(Span::styled(
                    format!("## {}", right_section.title),
                    theme.heading,
                ));
            }
            out.push(Line::from(heading_spans));

            let left_cmd_w = max_command_width(left.entries);
            let right_cmd_w = right.map_or(0, |s| max_command_width(s.entries));
            let row_count = left.entries.len().max(right.map_or(0, |s| s.entries.len()));

            for idx in 0..row_count {
                let mut spans = Vec::new();
                let left_used = if let Some(entry) = left.entries.get(idx) {
                    push_styled_help_entry(
                        &mut spans,
                        entry,
                        left_cmd_w,
                        col_width,
                        command_style,
                        desc_style,
                    )
                } else {
                    0
                };

                if let Some(right_section) = right {
                    if let Some(entry) = right_section.entries.get(idx) {
                        let pad = col_width.saturating_sub(left_used) + gap;
                        spans.push(Span::raw(" ".repeat(pad)));
                        push_styled_help_entry(
                            &mut spans,
                            entry,
                            right_cmd_w,
                            col_width,
                            command_style,
                            desc_style,
                        );
                    }
                }
                out.push(Line::from(spans));
            }
        }
    } else {
        for (idx, section) in HELP_SECTIONS.iter().enumerate() {
            if idx > 0 {
                out.push(Line::default());
            }
            out.push(Line::from(Span::styled(
                format!("## {}", section.title),
                theme.heading,
            )));
            let cmd_w = max_command_width(section.entries);
            for entry in section.entries {
                let mut spans = Vec::new();
                push_styled_help_entry(
                    &mut spans,
                    entry,
                    cmd_w,
                    effective_width,
                    command_style,
                    desc_style,
                );
                out.push(Line::from(spans));
            }
        }
    }

    out.push(Line::default());
    out.push(Line::from(Span::styled(
        truncate_display(
            &shortcut_strip(submit_key, newline_key, alt_enter_newline),
            effective_width,
        ),
        strip_style,
    )));
    out.push(Line::from(Span::styled(
        truncate_display(
            "Custom commands: ~/.nonius/commands or .nonius/commands",
            effective_width,
        ),
        strip_style,
    )));
    out
}

/// Categorizes a tool name into a logical display group.
pub fn categorize_tool(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let trimmed = lower.trim();

    if contains_any(
        trimmed,
        &[
            "read_file",
            "write_file",
            "edit_file",
            "create_file",
            "delete_file",
            "remove_file",
            "move_file",
            "rename_file",
            "copy_file",
            "list_dir",
            "list_file",
            "patch",
            "apply_patch",
            "mkdir",
            "file_",
            "fs_",
        ],
    ) || matches!(trimmed, "read" | "write" | "edit" | "ls" | "glob")
    {
        return "Files";
    }

    if contains_any(
        trimmed,
        &[
            "search",
            "grep",
            "find",
            "ripgrep",
            "rg",
            "symbol",
            "lookup",
            "web_fetch",
            "fetch_url",
            "browse",
        ],
    ) {
        return "Search";
    }

    if contains_any(
        trimmed,
        &[
            "bash",
            "shell",
            "exec",
            "run_command",
            "command",
            "process",
            "terminal",
            "pty",
            "kill",
            "task",
            "cargo",
            "git",
            "test",
            "build",
        ],
    ) {
        return "Exec / Process";
    }

    if contains_any(
        trimmed,
        &[
            "agent", "subagent", "memory", "remember", "recall", "todo", "plan", "handoff",
            "skill", "mcp", "message",
        ],
    ) {
        return "Agent / Memory";
    }

    if contains_any(
        trimmed,
        &[
            "image",
            "audio",
            "video",
            "media",
            "screenshot",
            "pdf",
            "csv",
            "json",
            "sql",
            "db",
            "database",
            "data",
            "chart",
            "diagram",
            "clipboard",
        ],
    ) {
        return "Media / Data";
    }

    "Other"
}

/// Formats tools grouped by category with optional `<arg>` hint signatures.
pub fn format_tools(items: &[(String, Option<String>)], width: usize) -> String {
    if items.is_empty() {
        return "No tools available.".to_owned();
    }

    let effective_width = width.max(20);
    let grouped = group_tools(items);
    let mut lines = Vec::new();

    for (category, entries) in grouped {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(format!("## {category}"));
        for (name, arg_hint) in entries {
            let line = match arg_hint {
                Some(hint) if !hint.trim().is_empty() => format!("  {name} {hint}"),
                _ => format!("  {name}"),
            };
            lines.push(truncate_display(&line, effective_width));
        }
    }

    lines.join("\n")
}

/// Renders tools grouped by category with colored tool names and dimmed `<arg>` hints.
#[cfg(test)]
pub fn render_tools(
    items: &[(String, Option<String>)],
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    if items.is_empty() {
        return vec![Line::from(Span::styled(
            "No tools available.".to_owned(),
            theme.muted,
        ))];
    }

    let effective_width = width.max(20);
    let name_style = Style::default()
        .fg(Color::Green)
        .add_modifier(Modifier::BOLD);
    let arg_style = theme.muted;

    let grouped = group_tools(items);
    let mut out = Vec::new();

    for (category, entries) in grouped {
        if !out.is_empty() {
            out.push(Line::default());
        }
        out.push(Line::from(Span::styled(
            format!("## {category}"),
            theme.heading,
        )));
        for (name, arg_hint) in entries {
            let prefix = "  ";
            let mut remaining = effective_width;
            let mut spans = Vec::new();

            let pfx = truncate_display(prefix, remaining);
            remaining = remaining.saturating_sub(pfx.width());
            spans.push(Span::raw(pfx));

            let tool_text = truncate_display(&name, remaining);
            remaining = remaining.saturating_sub(tool_text.width());
            spans.push(Span::styled(tool_text, name_style));

            if let Some(hint) = arg_hint {
                let trimmed = hint.trim();
                if !trimmed.is_empty() && remaining > 1 {
                    let arg_text = truncate_display(&format!(" {trimmed}"), remaining);
                    spans.push(Span::styled(arg_text, arg_style));
                }
            }

            out.push(Line::from(spans));
        }
    }

    out
}

/// Formats doctor diagnostic checks `(name, status, detail)` with aligned status prefixes.
pub fn format_doctor_report(checks: &[(String, String, String)]) -> String {
    if checks.is_empty() {
        return "No diagnostic checks reported.".to_owned();
    }

    let max_name_w = checks
        .iter()
        .map(|(name, _, _)| name.width())
        .max()
        .unwrap_or(0);

    let mut lines = Vec::with_capacity(checks.len());
    for (name, status, detail) in checks {
        let badge = normalize_doctor_badge(status);
        let padded_name = pad_right(name, max_name_w);
        if detail.trim().is_empty() {
            lines.push(format!("[{badge:<5}] {padded_name}"));
        } else {
            lines.push(format!("[{badge:<5}] {padded_name}  {detail}"));
        }
    }
    lines.join("\n")
}

/// Formats a titled key/detail list for built-in slash command outputs.
#[cfg(test)]
pub fn format_command_list(title: &str, items: &[(String, String)], empty_message: &str) -> String {
    if items.is_empty() {
        return format!("## {title}\n{empty_message}");
    }

    let max_key_w = items.iter().map(|(key, _)| key.width()).max().unwrap_or(0);

    let mut lines = Vec::with_capacity(items.len() + 1);
    lines.push(format!("## {title}"));
    for (key, detail) in items {
        if detail.trim().is_empty() {
            lines.push(format!("  {key}"));
        } else {
            lines.push(format!("  {}  {detail}", pad_right(key, max_key_w)));
        }
    }
    lines.join("\n")
}

fn shortcut_strip(submit_key: &str, newline_key: &str, alt_enter_newline: bool) -> String {
    let mut parts = vec![
        format!("{submit_key} submit"),
        format!("{newline_key} newline"),
    ];
    if alt_enter_newline && !newline_key.eq_ignore_ascii_case("alt+enter") {
        parts.push("Alt+Enter newline".to_owned());
    }
    parts.push("Ctrl+V paste".to_owned());
    parts.push("Alt+V image".to_owned());
    parts.push("Shift+drag select".to_owned());
    parts.join(" · ")
}

fn max_command_width(entries: &[HelpEntry]) -> usize {
    entries
        .iter()
        .map(|entry| entry.command.width())
        .max()
        .unwrap_or(0)
}

fn format_help_entry(entry: &HelpEntry, cmd_width: usize, max_width: usize) -> String {
    let raw = format!(
        "  {}  {}",
        pad_right(entry.command, cmd_width),
        entry.description
    );
    truncate_display(&raw, max_width)
}

#[cfg(test)]
fn push_styled_help_entry(
    spans: &mut Vec<Span<'static>>,
    entry: &HelpEntry,
    cmd_width: usize,
    max_width: usize,
    command_style: Style,
    desc_style: Style,
) -> usize {
    let mut used = 0;
    let indent = truncate_display("  ", max_width);
    used += indent.width();
    spans.push(Span::raw(indent));

    if used >= max_width {
        return used;
    }

    let padded_cmd = pad_right(entry.command, cmd_width);
    let cmd_text = truncate_display(&padded_cmd, max_width.saturating_sub(used));
    used += cmd_text.width();
    spans.push(Span::styled(cmd_text, command_style));

    if used >= max_width {
        return used;
    }

    let gap = truncate_display("  ", max_width.saturating_sub(used));
    used += gap.width();
    spans.push(Span::raw(gap));

    if used >= max_width {
        return used;
    }

    let desc_text = truncate_display(entry.description, max_width.saturating_sub(used));
    used += desc_text.width();
    spans.push(Span::styled(desc_text, desc_style));
    used
}

type ToolEntry = (String, Option<String>);
type ToolGroup = (&'static str, Vec<ToolEntry>);

fn group_tools(items: &[ToolEntry]) -> Vec<ToolGroup> {
    let mut buckets: Vec<Vec<(String, Option<String>)>> =
        (0..TOOL_CATEGORY_ORDER.len()).map(|_| Vec::new()).collect();

    for (name, hint) in items {
        let cat = categorize_tool(name);
        let idx = TOOL_CATEGORY_ORDER
            .iter()
            .position(|candidate| *candidate == cat)
            .unwrap_or(TOOL_CATEGORY_ORDER.len() - 1);
        buckets[idx].push((name.clone(), hint.clone()));
    }

    TOOL_CATEGORY_ORDER
        .into_iter()
        .zip(buckets)
        .filter_map(|(cat, mut entries)| {
            if entries.is_empty() {
                None
            } else {
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                Some((cat, entries))
            }
        })
        .collect()
}

fn normalize_doctor_badge(status: &str) -> &'static str {
    let lower = status.trim().to_ascii_lowercase();
    match lower.as_str() {
        "ok" | "pass" | "passed" | "healthy" => "OK",
        "warn" | "warning" => "Warn",
        "error" | "err" | "fail" | "failed" => "Error",
        _ => "Info",
    }
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

fn pad_right(text: &str, target_width: usize) -> String {
    let width = text.width();
    if width >= target_width {
        text.to_owned()
    } else {
        format!("{text}{}", " ".repeat(target_width - width))
    }
}

fn truncate_display(text: &str, max_width: usize) -> String {
    if text.width() <= max_width {
        return text.to_owned();
    }
    if max_width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let ch_w = ch.width().unwrap_or(0);
        if used + ch_w > max_width {
            break;
        }
        out.push(ch);
        used += ch_w;
    }
    out
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;
    use ratatui::text::Text;
    use ratatui::widgets::Paragraph;
    use ratatui::Terminal;

    use super::*;

    fn render_lines_to_string(lines: Vec<Line<'static>>, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| {
                frame.render_widget(Paragraph::new(Text::from(lines)), frame.area());
            })
            .expect("draw lines");

        let buffer = terminal.backend().buffer();
        let mut out = Vec::with_capacity(height as usize);
        for y in 0..height {
            let mut row = String::new();
            for x in 0..width {
                row.push_str(buffer[(x, y)].symbol());
            }
            out.push(row.trim_end().to_owned());
        }
        out.join("\n")
    }

    #[test]
    fn render_help_wide_uses_two_columns_and_all_sections() {
        let theme = Theme::default();
        let lines = render_help("Enter", "Shift+Enter", false, 120, &theme);
        let rendered = render_lines_to_string(lines, 120, 40);

        for section in ["Navigation", "Session", "Model & Mode", "System"] {
            assert!(
                rendered.contains(section),
                "missing section {section} in:\n{rendered}"
            );
        }

        // In 2-column layout, Navigation and Session headings share the same row.
        let heading_row = rendered
            .lines()
            .find(|line| line.contains("## Navigation"))
            .expect("navigation heading row");
        assert!(
            heading_row.contains("## Session"),
            "expected 2-column heading row, got: {heading_row}"
        );

        assert!(rendered.contains("Enter submit"));
        assert!(rendered.contains("Shift+Enter newline"));
        assert!(rendered.contains("Ctrl+V paste"));
        assert!(rendered.contains("Alt+V image"));
        assert!(rendered.contains("Shift+drag select"));
    }

    #[test]
    fn render_help_narrow_single_column_no_overflow() {
        let theme = Theme::default();
        let lines = render_help("Enter", "Shift+Enter", false, 80, &theme);

        for line in &lines {
            assert!(
                line.width() <= 80,
                "line exceeded 80 cols ({}): {line:?}",
                line.width()
            );
        }

        let rendered = render_lines_to_string(lines, 80, 50);
        let nav_row = rendered
            .lines()
            .find(|line| line.contains("## Navigation"))
            .expect("navigation heading row");
        assert!(
            !nav_row.contains("## Session"),
            "expected single-column layout at 80 cols, got: {nav_row}"
        );
        for section in ["Navigation", "Session", "Model & Mode", "System"] {
            assert!(rendered.contains(section));
        }
        assert!(rendered.contains("~/.nonius/commands"));
    }

    #[test]
    fn render_tools_groups_categories_and_dims_args_at_120_and_80() {
        let theme = Theme::default();
        let items = vec![
            ("read_file".to_owned(), Some("<path>".to_owned())),
            ("grep_search".to_owned(), Some("<pattern>".to_owned())),
            ("run_command".to_owned(), Some("<cmd>".to_owned())),
            ("spawn_agent".to_owned(), Some("<task>".to_owned())),
            ("inspect_image".to_owned(), Some("<file>".to_owned())),
        ];

        for width in [120u16, 80u16] {
            let lines = render_tools(&items, width as usize, &theme);
            for line in &lines {
                assert!(
                    line.width() <= width as usize,
                    "tool line exceeded {width} cols: {line:?}"
                );
            }

            // Arg hint span should use muted (dimmed) theme style.
            let has_dimmed_arg = lines.iter().any(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("<path>") && span.style == theme.muted)
            });
            assert!(has_dimmed_arg, "expected dimmed <path> arg hint");

            let rendered = render_lines_to_string(lines, width, 30);
            for category in [
                "## Files",
                "## Search",
                "## Exec / Process",
                "## Agent / Memory",
                "## Media / Data",
            ] {
                assert!(
                    rendered.contains(category),
                    "missing category {category} at width {width}:\n{rendered}"
                );
            }
        }
    }

    #[test]
    fn format_doctor_report_uses_clean_status_prefixes() {
        let checks = vec![
            (
                "workspace".to_owned(),
                "ok".to_owned(),
                "writable".to_owned(),
            ),
            (
                "git".to_owned(),
                "warning".to_owned(),
                "dirty tree".to_owned(),
            ),
            (
                "api_key".to_owned(),
                "error".to_owned(),
                "missing token".to_owned(),
            ),
            (
                "images".to_owned(),
                "info".to_owned(),
                "protocol ready".to_owned(),
            ),
        ];

        let report = format_doctor_report(&checks);
        assert!(report.contains("[OK   ] workspace  writable"));
        assert!(report.contains("[Warn ] git        dirty tree"));
        assert!(report.contains("[Error] api_key    missing token"));
        assert!(report.contains("[Info ] images     protocol ready"));
    }

    #[test]
    fn format_command_list_handles_items_and_empty() {
        let empty = format_command_list("Plugins", &[], "No plugins installed.");
        assert_eq!(empty, "## Plugins\nNo plugins installed.");

        let populated = format_command_list(
            "Models",
            &[
                ("gpt-5".to_owned(), "default".to_owned()),
                ("claude-sonnet".to_owned(), "fast".to_owned()),
            ],
            "none",
        );
        assert!(populated.starts_with("## Models\n"));
        assert!(populated.contains("gpt-5          default"));
        assert!(populated.contains("claude-sonnet  fast"));
    }
}
