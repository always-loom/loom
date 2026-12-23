//! Compact single-line header showing brand, version, workspace, git branch,
//! active mode, model name, and trust status.

use std::fs;
use std::path::{Path, PathBuf};

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::theme::Theme;

/// Dynamic application version sourced directly from Cargo package metadata.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Data required to render the top header bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderInfo {
    pub workspace_name: String,
    pub git_branch: Option<String>,
    pub mode_label: String,
    pub model_name: Option<String>,
    pub trusted: bool,
}

/// Returns the folder basename for `workspace`, falling back to its full path string.
pub fn workspace_display_name(workspace: &Path) -> String {
    workspace
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let full = workspace.to_string_lossy();
            if full.is_empty() {
                ".".to_owned()
            } else {
                full.into_owned()
            }
        })
}

/// Reads the active git branch or detached HEAD short SHA directly from `.git/HEAD`
/// without spawning any subprocess.
pub fn read_git_branch(workspace: &Path) -> Option<String> {
    let git_dir = resolve_git_dir(workspace)?;
    let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    parse_git_head(&head)
}

fn resolve_git_dir(workspace: &Path) -> Option<PathBuf> {
    let dot_git = workspace.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if dot_git.is_file() {
        let content = fs::read_to_string(&dot_git).ok()?;
        let target = content.trim().strip_prefix("gitdir:")?.trim();
        if target.is_empty() {
            return None;
        }
        let target_path = Path::new(target);
        let resolved = if target_path.is_absolute() {
            target_path.to_path_buf()
        } else {
            workspace.join(target_path)
        };
        return resolved.is_dir().then_some(resolved);
    }
    None
}

fn parse_git_head(head: &str) -> Option<String> {
    let trimmed = head.trim();
    if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
        return (!branch.is_empty()).then(|| branch.to_owned());
    }
    if trimmed.len() >= 7 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(trimmed[..7].to_owned());
    }
    None
}

/// Builds the responsive single-line header for the given terminal width.
pub fn header_line(info: &HeaderInfo, width: usize, theme: &Theme) -> Line<'static> {
    if width == 0 {
        return Line::default();
    }

    let version_text = format!(" v{APP_VERSION}");
    let mode_text = info.mode_label.trim();
    let mode_style = mode_badge_style(mode_text, theme);
    let trust_label = if info.trusted { "Trusted" } else { "Untrusted" };
    let trust_style = trust_badge_style(info.trusted, theme);
    let model_clean = info
        .model_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Step 1: Full layout (brand + version + workspace + branch | mode + model + trust).
    let left_full = build_left_spans(
        true,
        &info.workspace_name,
        info.git_branch.as_deref(),
        theme,
        &version_text,
    );
    let right_full = build_right_spans(
        mode_text,
        mode_style,
        model_clean,
        trust_label,
        trust_style,
        "  ",
        theme,
    );
    if let Some(line) = try_join(&left_full, &right_full, width, 2) {
        return line;
    }

    // Step 2: Drop git branch.
    let left_no_branch = build_left_spans(true, &info.workspace_name, None, theme, &version_text);
    if let Some(line) = try_join(&left_no_branch, &right_full, width, 2) {
        return line;
    }

    // Step 3: Truncate model name (keeping at least 8 columns before dropping it).
    if let Some(model) = model_clean {
        let model_w = UnicodeWidthStr::width(model);
        let right_no_model_wide = build_right_spans(
            mode_text,
            mode_style,
            None,
            trust_label,
            trust_style,
            "  ",
            theme,
        );
        let left_w = spans_width(&left_no_branch);
        let base_right_w = spans_width(&right_no_model_wide);
        let sep_overhead = 2; // "  " before model
        let min_gap = 2;
        if left_w + min_gap + base_right_w + sep_overhead + 8 <= width {
            let max_model_w = (width - left_w - min_gap - base_right_w - sep_overhead).min(model_w);
            let truncated = truncate_with_ellipsis(model, max_model_w);
            let right_trunc = build_right_spans(
                mode_text,
                mode_style,
                Some(&truncated),
                trust_label,
                trust_style,
                "  ",
                theme,
            );
            if let Some(line) = try_join(&left_no_branch, &right_trunc, width, min_gap) {
                return line;
            }
        }
    }

    // Step 4: Drop model name.
    let right_no_model = build_right_spans(
        mode_text,
        mode_style,
        None,
        trust_label,
        trust_style,
        "  ",
        theme,
    );
    if let Some(line) = try_join(&left_no_branch, &right_no_model, width, 2) {
        return line;
    }

    // Step 5: Tighten spacing.
    let right_tight = build_right_spans(
        mode_text,
        mode_style,
        None,
        trust_label,
        trust_style,
        " ",
        theme,
    );
    if let Some(line) = try_join(&left_no_branch, &right_tight, width, 1) {
        return line;
    }

    // Step 6: Truncate workspace name while preserving brand + version + badges.
    let right_w = spans_width(&right_tight);
    let prefix = build_brand_spans(true, theme, &version_text);
    let sep = " · ";
    let prefix_w = spans_width(&prefix) + UnicodeWidthStr::width(sep);
    if prefix_w + 4 + 1 + right_w <= width {
        let avail_ws = width - prefix_w - 1 - right_w;
        let ws_trunc = truncate_with_ellipsis(&info.workspace_name, avail_ws);
        let left_trunc = build_left_spans(true, &ws_trunc, None, theme, &version_text);
        if let Some(line) = try_join(&left_trunc, &right_tight, width, 1) {
            return line;
        }
    }

    // Step 7: Drop version, keep brand + optional truncated workspace + tight badges.
    let brand_only = build_brand_spans(false, theme, &version_text);
    let brand_w = spans_width(&brand_only);
    let sep_w = UnicodeWidthStr::width(sep);
    if brand_w + sep_w + 4 + 1 + right_w <= width {
        let avail_ws = width - brand_w - sep_w - 1 - right_w;
        let ws_trunc = truncate_with_ellipsis(&info.workspace_name, avail_ws);
        let left_min = build_left_spans(false, &ws_trunc, None, theme, &version_text);
        if let Some(line) = try_join(&left_min, &right_tight, width, 1) {
            return line;
        }
    }
    if let Some(line) = try_join(&brand_only, &right_tight, width, 1) {
        return line;
    }

    // Step 8: Ultra-narrow fallback — clip spans cleanly to `width`.
    let mut fallback = brand_only;
    fallback.push(Span::raw(" "));
    fallback.extend(right_tight);
    clip_spans(fallback, width)
}

/// Renders the single-line header into `area`.
pub fn render_header(frame: &mut Frame, area: Rect, info: &HeaderInfo, theme: &Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let line = header_line(info, area.width as usize, theme);
    let header_area = Rect::new(area.x, area.y, area.width, 1);
    frame.render_widget(Paragraph::new(line), header_area);
}

fn build_brand_spans(
    include_version: bool,
    theme: &Theme,
    version_text: &str,
) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled("Nonius".to_owned(), theme.title)];
    if include_version {
        spans.push(Span::styled(version_text.to_owned(), theme.muted));
    }
    spans
}

fn build_left_spans(
    include_version: bool,
    workspace_name: &str,
    git_branch: Option<&str>,
    theme: &Theme,
    version_text: &str,
) -> Vec<Span<'static>> {
    let mut spans = build_brand_spans(include_version, theme, version_text);
    if !workspace_name.is_empty() {
        spans.push(Span::styled(" · ".to_owned(), theme.muted));
        spans.push(Span::styled(workspace_name.to_owned(), theme.assistant));
    }
    if let Some(branch) = git_branch.map(str::trim).filter(|b| !b.is_empty()) {
        spans.push(Span::styled(
            format!(" ({branch})"),
            Style::default().fg(Color::Cyan),
        ));
    }
    spans
}

fn build_right_spans(
    mode_label: &str,
    mode_style: Style,
    model_name: Option<&str>,
    trust_label: &str,
    trust_style: Style,
    sep: &str,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if !mode_label.is_empty() {
        spans.push(Span::styled(format!("[{mode_label}]"), mode_style));
    }
    if let Some(model) = model_name.filter(|m| !m.is_empty()) {
        if !spans.is_empty() {
            spans.push(Span::raw(sep.to_owned()));
        }
        spans.push(Span::styled(model.to_owned(), theme.code));
    }
    if !spans.is_empty() {
        spans.push(Span::raw(sep.to_owned()));
    }
    spans.push(Span::styled(trust_label.to_owned(), trust_style));
    spans
}

fn mode_badge_style(mode_label: &str, theme: &Theme) -> Style {
    let lower = mode_label.to_ascii_lowercase();
    if lower.contains("plan") {
        theme.badge_mode_plan
    } else {
        theme.badge_mode_build
    }
}

fn trust_badge_style(trusted: bool, theme: &Theme) -> Style {
    if trusted {
        theme.badge_trusted
    } else {
        theme.badge_untrusted
    }
}

fn spans_width(spans: &[Span<'_>]) -> usize {
    spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum()
}

fn try_join(
    left: &[Span<'static>],
    right: &[Span<'static>],
    width: usize,
    min_gap: usize,
) -> Option<Line<'static>> {
    let left_w = spans_width(left);
    let right_w = spans_width(right);
    if left_w + min_gap + right_w > width {
        return None;
    }
    let gap = width - left_w - right_w;
    let mut spans = Vec::with_capacity(left.len() + 1 + right.len());
    spans.extend(left.iter().cloned());
    spans.push(Span::raw(" ".repeat(gap)));
    spans.extend(right.iter().cloned());
    Some(Line::from(spans))
}

fn truncate_with_ellipsis(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= max_width {
        return text.to_owned();
    }
    if max_width == 1 {
        return "…".to_owned();
    }
    let target = max_width - 1;
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let ch_w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + ch_w > target {
            break;
        }
        out.push(ch);
        used += ch_w;
    }
    out.push('…');
    out
}

fn clip_spans(spans: Vec<Span<'static>>, max_width: usize) -> Line<'static> {
    let mut out = Vec::new();
    let mut remaining = max_width;
    for span in spans {
        if remaining == 0 {
            break;
        }
        let w = UnicodeWidthStr::width(span.content.as_ref());
        if w <= remaining {
            out.push(span);
            remaining -= w;
        } else {
            let clipped = truncate_with_ellipsis(span.content.as_ref(), remaining);
            if !clipped.is_empty() {
                out.push(Span::styled(clipped, span.style));
            }
            break;
        }
    }
    Line::from(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn sample_info(trusted: bool) -> HeaderInfo {
        HeaderInfo {
            workspace_name: "my-repo".to_owned(),
            git_branch: Some("main".to_owned()),
            mode_label: "Build".to_owned(),
            model_name: Some("claude-sonnet-4".to_owned()),
            trusted,
        }
    }

    fn render_to_string(info: &HeaderInfo, width: u16) -> String {
        let backend = TestBackend::new(width, 1);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let theme = Theme::default();
        terminal
            .draw(|frame| render_header(frame, frame.area(), info, &theme))
            .expect("draw");
        let buf = terminal.backend().buffer();
        (0..width).map(|x| buf[(x, 0)].symbol()).collect::<String>()
    }

    fn line_text(line: &Line<'_>) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn app_version_matches_cargo_pkg_version() {
        assert_eq!(APP_VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn wide_layout_shows_all_fields() {
        let info = sample_info(true);
        let rendered = render_to_string(&info, 120);
        assert!(rendered.contains("Nonius"));
        assert!(rendered.contains(&format!("v{APP_VERSION}")));
        assert!(rendered.contains("my-repo"));
        assert!(rendered.contains("(main)"));
        assert!(rendered.contains("[Build]"));
        assert!(rendered.contains("claude-sonnet-4"));
        assert!(rendered.contains("Trusted"));
        assert_eq!(UnicodeWidthStr::width(rendered.as_str()), 120);
    }

    #[test]
    fn narrow_layouts_render_without_overflow_or_panic() {
        let info = HeaderInfo {
            workspace_name: "very-long-workspace-directory-name".to_owned(),
            git_branch: Some("feature/super-long-branch-name".to_owned()),
            mode_label: "Plan-only".to_owned(),
            model_name: Some("gpt-5-turbo-preview".to_owned()),
            trusted: false,
        };
        for width in [80u16, 60, 40, 20] {
            let line = header_line(&info, width as usize, &Theme::default());
            let text = line_text(&line);
            assert!(
                UnicodeWidthStr::width(text.as_str()) <= width as usize,
                "overflow at width {width}: {text:?}"
            );
            let rendered = render_to_string(&info, width);
            assert_eq!(UnicodeWidthStr::width(rendered.as_str()), width as usize);
            assert!(rendered.contains("Nonius"));
        }
    }

    #[test]
    fn trust_badge_colors_match_state() {
        let theme = Theme::default();
        let trusted_line = header_line(&sample_info(true), 100, &theme);
        let trusted_span = trusted_line
            .spans
            .iter()
            .find(|s| s.content == "Trusted")
            .expect("trusted badge");
        assert_eq!(trusted_span.style, theme.badge_trusted);

        let untrusted_line = header_line(&sample_info(false), 100, &theme);
        let untrusted_span = untrusted_line
            .spans
            .iter()
            .find(|s| s.content == "Untrusted")
            .expect("untrusted badge");
        assert_eq!(untrusted_span.style, theme.badge_untrusted);
    }

    #[test]
    fn mode_badge_styles_use_theme() {
        let theme = Theme::default();

        let build_line = header_line(&sample_info(true), 100, &theme);
        let build_span = build_line
            .spans
            .iter()
            .find(|s| s.content == "[Build]")
            .expect("build badge");
        assert_eq!(build_span.style, theme.badge_mode_build);

        for mode in ["Plan", "Plan-only"] {
            let mut info = sample_info(true);
            info.mode_label = mode.to_owned();
            let plan_line = header_line(&info, 100, &theme);
            let plan_span = plan_line
                .spans
                .iter()
                .find(|s| s.content == format!("[{mode}]"))
                .expect("plan badge");
            assert_eq!(plan_span.style, theme.badge_mode_plan);
        }
    }

    #[test]
    fn parse_git_head_handles_branch_and_detached_sha() {
        assert_eq!(
            parse_git_head("ref: refs/heads/main\n").as_deref(),
            Some("main")
        );
        assert_eq!(
            parse_git_head("ref: refs/heads/feat/tui-header\n").as_deref(),
            Some("feat/tui-header")
        );
        assert_eq!(
            parse_git_head("0123456789abcdef0123456789abcdef01234567\n").as_deref(),
            Some("0123456")
        );
        assert_eq!(parse_git_head("invalid"), None);
    }

    #[test]
    fn workspace_display_name_and_read_git_branch() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("nonius-header-test-{nanos}"));
        let git_dir = root.join(".git");
        fs::create_dir_all(&git_dir).expect("create .git");
        fs::write(git_dir.join("HEAD"), "ref: refs/heads/develop\n").expect("write HEAD");

        assert_eq!(
            workspace_display_name(&root),
            format!("nonius-header-test-{nanos}")
        );
        assert_eq!(read_git_branch(&root).as_deref(), Some("develop"));

        let _ = fs::remove_dir_all(&root);
    }
}
