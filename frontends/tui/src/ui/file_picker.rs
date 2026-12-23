#![cfg_attr(not(test), allow(dead_code))]
//! Fuzzy `@file` picker with optional side-by-side safe preview pane.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Wrap};
use ratatui::Frame;

use crate::theme::Theme;

/// Minimum terminal width required to show the side-by-side preview pane.
pub const PREVIEW_MIN_WIDTH: u16 = 100;

/// Maximum file size (bytes) allowed for side preview loading.
pub const PREVIEW_MAX_BYTES: u64 = 64 * 1024;

/// Computes a case-insensitive fuzzy subsequence score for `query` against `path`.
///
/// Empty queries return `Some(0)`. Matches inside the basename (after the last `/`)
/// receive a strong boost, and consecutive character matches receive a bonus.
pub fn fuzzy_file_score(query: &str, path: &str) -> Option<usize> {
    if query.is_empty() {
        return Some(0);
    }

    let q_chars: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if q_chars.is_empty() {
        return Some(0);
    }

    let p_chars: Vec<char> = path.chars().flat_map(char::to_lowercase).collect();
    let basename_start = path
        .rfind('/')
        .map(|idx| path[..=idx].chars().flat_map(char::to_lowercase).count())
        .unwrap_or(0);

    // Prefer scoring against the basename directly when the whole query matches there.
    let basename_score = subsequence_score(&q_chars, &p_chars[basename_start..], true);
    let full_score = subsequence_score(&q_chars, &p_chars, false);

    match (basename_score, full_score) {
        (Some(b), Some(f)) => Some(b.max(f)),
        (Some(b), None) => Some(b),
        (None, Some(f)) => Some(f),
        (None, None) => None,
    }
}

fn subsequence_score(query: &[char], target: &[char], in_basename: bool) -> Option<usize> {
    let mut qi = 0;
    let mut score = if in_basename { 100 } else { 10 };
    let mut consecutive = 0usize;
    let mut prev_match_idx: Option<usize> = None;

    for (ti, &tc) in target.iter().enumerate() {
        if qi < query.len() && tc == query[qi] {
            score += 10;
            if prev_match_idx == Some(ti.saturating_sub(1)) && prev_match_idx.is_some() {
                consecutive += 1;
                score += 8 * consecutive;
            } else {
                consecutive = 0;
            }
            if ti == 0
                || matches!(
                    target.get(ti.saturating_sub(1)),
                    Some('/' | '_' | '-' | '.')
                )
            {
                score += 6;
            }
            prev_match_idx = Some(ti);
            qi += 1;
        }
    }

    if qi == query.len() {
        // Slightly prefer shorter targets on otherwise equal matches.
        score += 20usize.saturating_sub(target.len().min(20));
        Some(score)
    } else {
        None
    }
}

/// Filters and ranks `paths` against `query` in descending score order.
/// Ties preserve original input order.
pub fn rank_files(paths: &[String], query: &str, limit: usize) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }

    let mut scored: Vec<(usize, usize, &String)> = paths
        .iter()
        .enumerate()
        .filter_map(|(idx, path)| fuzzy_file_score(query, path).map(|score| (score, idx, path)))
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, path)| path.clone())
        .collect()
}

/// Safely loads up to `max_lines` of UTF-8 text from `path` for preview rendering.
///
/// Returns `None` if metadata cannot be read, the file exceeds `PREVIEW_MAX_BYTES`,
/// the content contains a NUL byte (binary), or the bytes are not valid UTF-8.
pub fn load_safe_preview(path: &Path, max_lines: usize) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > PREVIEW_MAX_BYTES {
        return None;
    }

    let mut file = File::open(path).ok()?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.by_ref()
        .take(PREVIEW_MAX_BYTES)
        .read_to_end(&mut buf)
        .ok()?;

    if buf.contains(&0) {
        return None;
    }

    let text = String::from_utf8(buf).ok()?;
    let preview = text.lines().take(max_lines).collect::<Vec<_>>().join("\n");
    Some(preview)
}

/// Renders the fuzzy `@file` picker, adding a side-by-side preview pane when
/// `area.width >= PREVIEW_MIN_WIDTH`.
pub fn render_file_picker_with_preview(
    frame: &mut Frame,
    area: Rect,
    query: &str,
    items: &[String],
    selected: usize,
    preview: Option<&str>,
    theme: &Theme,
) {
    frame.render_widget(Clear, area);

    let (list_area, preview_area) = if area.width >= PREVIEW_MIN_WIDTH {
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(area);
        (chunks[0], Some(chunks[1]))
    } else {
        (area, None)
    };

    let list_title = if query.is_empty() {
        " Files (@) ".to_string()
    } else {
        format!(" Files (@{query}) ")
    };
    let list_block = Block::default()
        .title(Span::styled(list_title, theme.title))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused);

    let visible_rows = list_area.height.saturating_sub(2) as usize;
    let scroll = if visible_rows > 0 && selected >= visible_rows {
        selected + 1 - visible_rows
    } else {
        0
    };

    let list_items: Vec<ListItem> = items
        .iter()
        .enumerate()
        .skip(scroll)
        .take(visible_rows.max(1))
        .map(|(idx, path)| {
            let is_selected = idx == selected;
            let prefix = if is_selected { "> " } else { "  " };
            let style = if is_selected {
                theme.title.add_modifier(Modifier::REVERSED)
            } else {
                theme.path_file
            };
            ListItem::new(Line::from(Span::styled(format!("{prefix}{path}"), style)))
        })
        .collect();

    let list = List::new(list_items).block(list_block);
    frame.render_widget(list, list_area);

    if let Some(p_area) = preview_area {
        let preview_title = items
            .get(selected)
            .map(|p| format!(" Preview: {p} "))
            .unwrap_or_else(|| " Preview ".to_string());
        let preview_block = Block::default()
            .title(Span::styled(preview_title, theme.title))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme.border);

        let body = preview.unwrap_or("No preview available.");
        let paragraph = Paragraph::new(body)
            .style(theme.notice)
            .wrap(Wrap { trim: false })
            .block(preview_block);
        frame.render_widget(paragraph, p_area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_path(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("nonius_file_picker_{name}_{nanos}"))
    }

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn fuzzy_ranking_handles_spaces_and_unicode_paths() {
        let paths = vec![
            "docs/readme.md".to_owned(),
            "dir with spaces/café résumé.rs".to_owned(),
        ];
        let ranked = rank_files(&paths, "café", 5);
        assert_eq!(ranked, vec!["dir with spaces/café résumé.rs".to_owned()]);

        let dir = std::env::temp_dir().join(format!("nonius-fp-unicode-{}", std::process::id()));
        let nested = dir.join("dir with spaces");
        std::fs::create_dir_all(&nested).unwrap();
        let file = nested.join("café résumé.rs");
        std::fs::write(&file, "fn café() {}\n").unwrap();
        let preview = load_safe_preview(&file, 10).unwrap();
        assert!(preview.contains("fn café()"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_ranking_boosts_filename_matches() {
        let paths = vec![
            "config/nested/other.rs".to_string(),
            "src/ui/config.rs".to_string(),
            "README.md".to_string(),
        ];

        assert_eq!(fuzzy_file_score("", "README.md"), Some(0));
        let ranked = rank_files(&paths, "config", 10);
        assert_eq!(ranked.first().map(String::as_str), Some("src/ui/config.rs"));
        assert!(ranked.contains(&"config/nested/other.rs".to_string()));
        assert!(!ranked.contains(&"README.md".to_string()));
    }

    #[test]
    fn load_safe_preview_skips_binary_and_oversized() {
        let ok_path = unique_temp_path("ok.txt");
        let bin_path = unique_temp_path("bin.dat");
        let big_path = unique_temp_path("big.txt");

        fs::write(&ok_path, "line1\nline2\nline3\n").unwrap();
        let mut bin = File::create(&bin_path).unwrap();
        bin.write_all(b"abc\0def").unwrap();
        drop(bin);
        fs::write(&big_path, vec![b'a'; (PREVIEW_MAX_BYTES + 1) as usize]).unwrap();

        assert_eq!(
            load_safe_preview(&ok_path, 2).as_deref(),
            Some("line1\nline2")
        );
        assert_eq!(load_safe_preview(&bin_path, 10), None);
        assert_eq!(load_safe_preview(&big_path, 10), None);

        let _ = fs::remove_file(ok_path);
        let _ = fs::remove_file(bin_path);
        let _ = fs::remove_file(big_path);
    }

    #[test]
    fn render_wide_shows_preview_and_narrow_hides_it() {
        let theme = Theme::default();
        let items = vec!["src/main.rs".to_string(), "src/lib.rs".to_string()];

        let mut wide = Terminal::new(TestBackend::new(120, 12)).unwrap();
        wide.draw(|f| {
            let area = f.area();
            render_file_picker_with_preview(
                f,
                area,
                "main",
                &items,
                0,
                Some("fn main() { println!(\"hi\"); }"),
                &theme,
            );
        })
        .unwrap();
        let wide_text = buffer_text(&wide);
        assert!(wide_text.contains("Preview: src/main.rs"));
        assert!(wide_text.contains("fn main()"));

        let mut narrow = Terminal::new(TestBackend::new(80, 12)).unwrap();
        narrow
            .draw(|f| {
                let area = f.area();
                render_file_picker_with_preview(
                    f,
                    area,
                    "main",
                    &items,
                    0,
                    Some("fn main() { println!(\"hi\"); }"),
                    &theme,
                );
            })
            .unwrap();
        let narrow_text = buffer_text(&narrow);
        assert!(narrow_text.contains("src/main.rs"));
        assert!(!narrow_text.contains("Preview: src/main.rs"));
        assert!(!narrow_text.contains("fn main()"));
    }
}
