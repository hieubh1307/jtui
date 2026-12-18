//! Command palette overlay (`:` / `Ctrl+P`) with fuzzy action and recent-issue search.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::app::{PaletteEntryKind, PaletteOverlay};
use crate::ui::layout::{clear_modal_area, fit_to_width, text_input_spans, truncate_to_width};
use crate::ui::theme::Theme;

/// Renders the centered command palette modal overlay above the active screen.
pub fn render_palette_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    palette: &PaletteOverlay,
    show_cmd_p_hint: bool,
    theme: &Theme,
) {
    if area.width < 24 || area.height < 9 {
        return;
    }

    let modal_area = centered_modal_rect(area, 92, 22, 36, 9);
    clear_modal_area(frame, modal_area, theme);

    let palette_key = if show_cmd_p_hint { "Cmd+P" } else { "Ctrl+P" };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title_top(
            Line::from(Span::styled(
                format!(" Command Palette ({palette_key} / :) "),
                theme.accent,
            ))
            .left_aligned(),
        )
        .title_top(Line::from(Span::styled(" fuzzy match ", theme.muted)).right_aligned());

    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    if inner.width < 12 || inner.height < 5 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };
    let width = usize::from(padded.width);
    let err_rows = u16::from(palette.error.is_some());

    let sections = Layout::vertical([
        Constraint::Length(1),        // Input line (`: query█`)
        Constraint::Length(1),        // Divider
        Constraint::Length(1),        // Section header
        Constraint::Min(1),           // Scrollable matching entries
        Constraint::Length(err_rows), // Optional parse error
        Constraint::Length(1),        // Divider
        Constraint::Length(1),        // Tip line
    ])
    .split(padded);

    render_input_line(frame, sections[0], palette, width, theme);

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[1],
    );

    let first_kind = palette
        .filtered_indices
        .first()
        .and_then(|&idx| palette.entries.get(idx))
        .map(|e| e.kind)
        .unwrap_or(PaletteEntryKind::Action);
    let raw_trimmed = palette.query.as_str().trim_start().trim_start_matches(':');
    let in_profile_completion = crate::app::palette::extract_profile_completion_arg(raw_trimmed)
        .is_some()
        && palette.profile_entries_start < palette.entries.len();
    let header_text = if in_profile_completion {
        "MATCHING PROFILES".to_string()
    } else {
        match (first_kind, &palette.context_key) {
            (PaletteEntryKind::RecentIssue, _) => "RECENT ISSUES".to_string(),
            (PaletteEntryKind::Action, Some(key)) => format!("MATCHING ACTIONS (context: {key})"),
            (PaletteEntryKind::Action, None) => "MATCHING ACTIONS".to_string(),
        }
    };
    let total_entries = if in_profile_completion {
        palette
            .entries
            .len()
            .saturating_sub(palette.profile_entries_start)
    } else {
        palette.profile_entries_start.min(palette.entries.len())
    };
    let count_badge = format!("{}/{}", palette.filtered_indices.len(), total_entries);
    let count_w = UnicodeWidthStr::width(count_badge.as_str());
    let header_max = width.saturating_sub(count_w + 2);
    let clipped_header = truncate_to_width(&header_text, header_max);
    let header_w = UnicodeWidthStr::width(clipped_header.as_str());
    let mut header_spans = vec![Span::styled(clipped_header, theme.table_header)];
    if header_w + count_w < width {
        header_spans.push(Span::raw(" ".repeat(width - header_w - count_w)));
        header_spans.push(Span::styled(count_badge, theme.muted));
    }
    frame.render_widget(Paragraph::new(Line::from(header_spans)), sections[2]);

    render_entries(frame, sections[3], palette, width, theme);

    if let Some(err) = &palette.error
        && sections[4].height > 0
    {
        frame.render_widget(
            Paragraph::new(Span::styled(
                truncate_to_width(&format!("✗ {err}"), width),
                theme.error,
            )),
            sections[4],
        );
    }

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[5],
    );

    let tip = "Tip: Prefix with ':jql ' for arbitrary JQL, or type 'open PROJ-123' from any page.";
    frame.render_widget(
        Paragraph::new(Span::styled(truncate_to_width(tip, width), theme.muted)),
        sections[6],
    );
}

fn render_input_line(
    frame: &mut Frame<'_>,
    area: Rect,
    palette: &PaletteOverlay,
    width: usize,
    theme: &Theme,
) {
    let hint = "type command or :jql ...";
    let hint_w = UnicodeWidthStr::width(hint);
    let show_hint = width > hint_w + 18;
    let prefix = ": ";
    let prefix_w = UnicodeWidthStr::width(prefix);
    let max_input = if show_hint {
        width.saturating_sub(prefix_w + hint_w + 2)
    } else {
        width.saturating_sub(prefix_w)
    };

    let text_style = theme.text.add_modifier(Modifier::BOLD);
    let (input_spans, input_w) = text_input_spans(
        &palette.query,
        max_input,
        text_style,
        text_style,
        text_style,
    );

    let mut spans = vec![Span::styled(prefix, theme.accent)];
    spans.extend(input_spans);

    if show_hint && prefix_w + input_w + hint_w < width {
        spans.push(Span::raw(" ".repeat(width - prefix_w - input_w - hint_w)));
        spans.push(Span::styled(hint, theme.muted));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_entries(
    frame: &mut Frame<'_>,
    area: Rect,
    palette: &PaletteOverlay,
    width: usize,
    theme: &Theme,
) {
    let viewport = usize::from(area.height);
    if viewport == 0 {
        return;
    }

    if palette.filtered_indices.is_empty() {
        let empty = if palette.query.trim().is_empty() {
            "No commands available."
        } else {
            "No matching actions or recent issues — press Enter to run direct command."
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width(empty, width),
                theme.muted,
            ))),
            area,
        );
        return;
    }

    // Build display lines including a sub-section header when transitioning between Actions and Recent Issues.
    let mut display_rows: Vec<(Option<usize>, Line<'static>)> = Vec::new();
    let mut current_kind: Option<PaletteEntryKind> = None;
    let mut selected_display_row = 0_usize;

    for (pos, &entry_idx) in palette.filtered_indices.iter().enumerate() {
        let entry = &palette.entries[entry_idx];
        if let Some(prev_kind) = current_kind
            && prev_kind != entry.kind
        {
            let sub_header = match entry.kind {
                PaletteEntryKind::RecentIssue => "RECENT ISSUES".to_string(),
                PaletteEntryKind::Action => match &palette.context_key {
                    Some(key) => format!("MATCHING ACTIONS (context: {key})"),
                    None => "MATCHING ACTIONS".to_string(),
                },
            };
            display_rows.push((
                None,
                Line::from(Span::styled(sub_header, theme.table_header)),
            ));
        }
        current_kind = Some(entry.kind);

        let is_selected = pos == palette.selected;
        if is_selected {
            selected_display_row = display_rows.len();
        }

        let marker = if is_selected { "▸ " } else { "  " };
        let label_w = (width / 4).clamp(12, 20);
        let shortcut_w = if entry.shortcut.is_empty() {
            0
        } else {
            UnicodeWidthStr::width(entry.shortcut.as_str()).min(18)
        };
        let desc_w =
            width.saturating_sub(2 + label_w + 2 + shortcut_w + usize::from(shortcut_w > 0) * 2);

        let label_text = fit_to_width(&entry.label, label_w);
        let desc_text = fit_to_width(&entry.description, desc_w);

        let (label_style, desc_style) = if is_selected {
            (theme.selected_row, theme.selected_row)
        } else {
            (
                match entry.kind {
                    PaletteEntryKind::Action => theme.accent,
                    PaletteEntryKind::RecentIssue => theme.text.add_modifier(Modifier::BOLD),
                },
                theme.text,
            )
        };

        let mut spans = vec![
            Span::styled(
                marker,
                if is_selected {
                    theme.accent
                } else {
                    theme.muted
                },
            ),
            Span::styled(label_text, label_style),
            Span::styled(
                "  ",
                if is_selected {
                    theme.selected_row
                } else {
                    theme.text
                },
            ),
            Span::styled(desc_text, desc_style),
        ];

        if shortcut_w > 0 {
            let right_style = match entry.status_category {
                Some(cat) => theme.status_badge(cat),
                None => theme.keycap,
            };
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                truncate_to_width(&entry.shortcut, shortcut_w),
                right_style,
            ));
        }

        let line = Line::from(spans);
        let line = if is_selected {
            line.style(theme.selected_row)
        } else {
            line
        };
        display_rows.push((Some(pos), line));
    }

    let total_rows = display_rows.len();
    let scroll_start = if selected_display_row >= viewport {
        (selected_display_row + 1)
            .saturating_sub(viewport)
            .min(total_rows.saturating_sub(viewport))
    } else {
        0
    };

    let visible: Vec<Line<'static>> = display_rows
        .into_iter()
        .skip(scroll_start)
        .take(viewport)
        .map(|(_, line)| line)
        .collect();

    frame.render_widget(Paragraph::new(visible), area);
}

/// Computes a centered modal [`Rect`] clamped safely within `area`.
#[must_use]
pub fn centered_modal_rect(
    area: Rect,
    max_width: u16,
    max_height: u16,
    min_width: u16,
    min_height: u16,
) -> Rect {
    let target_w = area
        .width
        .saturating_sub(4)
        .min(max_width)
        .max(min_width.min(area.width));
    let target_h = area
        .height
        .saturating_sub(2)
        .min(max_height)
        .max(min_height.min(area.height));
    let x = area.x + area.width.saturating_sub(target_w) / 2;
    let y = area.y + area.height.saturating_sub(target_h) / 2;
    Rect {
        x,
        y,
        width: target_w,
        height: target_h,
    }
}
