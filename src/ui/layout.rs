//! Shared layout and Unicode-width-aware text formatting helpers.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::{Block, Clear};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::TextInput;
use crate::ui::theme::Theme;

/// Clears a modal region and paints the active theme's raised modal surface background when present.
pub fn clear_modal_area(frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
    frame.render_widget(Clear, area);
    if theme.has_explicit_bg() {
        frame.render_widget(Block::default().style(theme.surface), area);
    }
}

/// Truncates `text` to fit within `max_cols` terminal cells, appending `…` when clipped.
///
/// Uses grapheme clusters and `unicode-width` so Vietnamese diacritics, CJK characters,
/// and emoji never split mid-grapheme or overflow column boundaries.
#[must_use]
pub fn truncate_to_width(text: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    let clean = text.replace(['\r', '\n'], " ");
    if UnicodeWidthStr::width(clean.as_str()) <= max_cols {
        return clean;
    }
    if max_cols == 1 {
        return "…".to_string();
    }

    let limit = max_cols - 1;
    let mut out = String::new();
    let mut used = 0_usize;

    for grapheme in clean.graphemes(true) {
        let gw = UnicodeWidthStr::width(grapheme);
        if used + gw > limit {
            break;
        }
        out.push_str(grapheme);
        used += gw;
    }
    out.push('…');
    out
}

/// Keeps the trailing portion of `text` within `max_cols` cells, prefixing `…` when clipped.
///
/// Useful for single-line text inputs so the trailing cursor remains visible.
#[must_use]
pub fn truncate_tail_to_width(text: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    let clean = text.replace(['\r', '\n'], " ");
    if UnicodeWidthStr::width(clean.as_str()) <= max_cols {
        return clean;
    }
    if max_cols == 1 {
        return "…".to_string();
    }

    let limit = max_cols - 1;
    let mut kept: Vec<&str> = Vec::new();
    let mut used = 0_usize;

    for grapheme in clean.graphemes(true).rev() {
        let gw = UnicodeWidthStr::width(grapheme);
        if used + gw > limit {
            break;
        }
        kept.push(grapheme);
        used += gw;
    }
    kept.reverse();

    let mut out = String::from("…");
    for g in kept {
        out.push_str(g);
    }
    out
}

/// Truncates or right-pads `text` with spaces to occupy exactly `cols` terminal cells.
#[must_use]
pub fn fit_to_width(text: &str, cols: usize) -> String {
    let mut out = truncate_to_width(text, cols);
    let current = UnicodeWidthStr::width(out.as_str());
    if current < cols {
        out.push_str(&" ".repeat(cols - current));
    }
    out
}

/// Builds styled [`Span`]s for a focused single-line [`TextInput`] fitted to `max_cols`.
///
/// Draws the cursor at its real grapheme position (highlighting the grapheme under the cursor
/// with [`Modifier::REVERSED`] when inside text, or appending `"█"` at the end) and horizontally
/// scrolls with `"…"` markers whenever the text exceeds `max_cols`.
///
/// Returns `(spans, rendered_display_width)`.
#[must_use]
pub fn text_input_spans(
    input: &TextInput,
    max_cols: usize,
    text_style: Style,
    cursor_end_style: Style,
    ellipsis_style: Style,
) -> (Vec<Span<'static>>, usize) {
    let win = input.window(max_cols);
    let mut spans = Vec::with_capacity(5);
    if win.clipped_left {
        spans.push(Span::styled("…", ellipsis_style));
    }
    if !win.before_cursor.is_empty() {
        spans.push(Span::styled(win.before_cursor.to_string(), text_style));
    }
    if let Some(ch) = win.at_cursor {
        spans.push(Span::styled(
            ch.to_string(),
            text_style.add_modifier(Modifier::REVERSED),
        ));
    } else if win.show_end_cursor {
        spans.push(Span::styled("█", cursor_end_style));
    }
    if !win.after_cursor.is_empty() {
        spans.push(Span::styled(win.after_cursor.to_string(), text_style));
    }
    if win.clipped_right {
        spans.push(Span::styled("…", ellipsis_style));
    }
    (spans, win.total_width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_vietnamese_diacritics_without_exceeding_width() {
        let sample = "Sửa lỗi hiển thị danh sách khi tên dài có dấu";
        let clipped = truncate_to_width(sample, 16);
        assert!(UnicodeWidthStr::width(clipped.as_str()) <= 16);
        assert!(clipped.ends_with('…'));
    }

    #[test]
    fn fit_to_width_pads_short_text_and_clips_long_text() {
        let padded = fit_to_width("PROJ-1", 10);
        assert_eq!(UnicodeWidthStr::width(padded.as_str()), 10);
        assert_eq!(padded, "PROJ-1    ");

        let clipped = fit_to_width("Ready for staging", 10);
        assert_eq!(UnicodeWidthStr::width(clipped.as_str()), 10);
        assert!(clipped.ends_with('…'));
    }

    #[test]
    fn truncate_tail_keeps_cursor_visible() {
        let tail = truncate_tail_to_width("project = PROJ ORDER BY updated DESC█", 16);
        assert!(UnicodeWidthStr::width(tail.as_str()) <= 16);
        assert!(tail.starts_with('…'));
        assert!(tail.ends_with('█'));
    }
}
