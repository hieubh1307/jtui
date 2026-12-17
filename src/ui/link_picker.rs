//! Rich-text link picker modal overlay (`f` on Detail / `:link`).

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::app::LinkPickerOverlay;
use crate::doc::links::escape_control_chars;
use crate::ui::layout::{clear_modal_area, fit_to_width, text_input_spans, truncate_to_width};
use crate::ui::palette::centered_modal_rect;
use crate::ui::theme::Theme;

/// Renders the centered rich-text link picker modal overlay above the active screen.
///
/// Pure view function: performs no I/O and escapes all untrusted control characters before drawing.
pub fn render_link_picker_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &LinkPickerOverlay,
    comments_loading: bool,
    theme: &Theme,
) {
    if area.width < 24 || area.height < 9 {
        return;
    }

    let modal_area = centered_modal_rect(area, 96, 22, 36, 10);
    clear_modal_area(frame, modal_area, theme);

    let safe_key = escape_control_chars(&overlay.issue_key);
    let right_title = if comments_loading {
        format!(
            " {}/{} · loading comments… · Esc close ",
            overlay.filtered_indices.len(),
            overlay.links.len()
        )
    } else {
        format!(
            " {}/{} · Esc close ",
            overlay.filtered_indices.len(),
            overlay.links.len()
        )
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title_top(
            Line::from(Span::styled(
                format!(" Open Link · {safe_key} "),
                theme.accent,
            ))
            .left_aligned(),
        )
        .title_top(Line::from(Span::styled(right_title, theme.muted)).right_aligned());

    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    if inner.width < 12 || inner.height < 6 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };
    let width = usize::from(padded.width);
    let has_summary = !overlay.issue_summary.trim().is_empty();
    let summary_rows = u16::from(has_summary);
    let summary_div_rows = u16::from(has_summary);

    let sections = Layout::vertical([
        Constraint::Length(summary_rows),     // Issue summary
        Constraint::Length(summary_div_rows), // Divider
        Constraint::Length(1),                // Fuzzy filter input
        Constraint::Length(1),                // Divider
        Constraint::Min(2),                   // Matching links list
        Constraint::Length(1),                // Divider
        Constraint::Length(1),                // Full selected URL preview
        Constraint::Length(1),                // Action hints
    ])
    .split(padded);

    let rule = "─".repeat(width);

    if has_summary {
        let safe_summary = escape_control_chars(&overlay.issue_summary);
        frame.render_widget(
            Paragraph::new(Span::styled(
                truncate_to_width(&safe_summary, width),
                theme.text.add_modifier(Modifier::BOLD),
            )),
            sections[0],
        );
        frame.render_widget(
            Paragraph::new(Span::styled(rule.clone(), theme.border)),
            sections[1],
        );
    }

    let filter_line = if overlay.query.is_empty() {
        Line::from(vec![
            Span::styled("/ ", theme.accent),
            Span::styled("Filter links…", theme.muted),
            Span::styled("█", theme.accent),
        ])
    } else {
        let text_style = theme.text.add_modifier(Modifier::BOLD);
        let mut spans = vec![Span::styled("/ ", theme.accent)];
        let (input_spans, _) = text_input_spans(
            &overlay.query,
            width.saturating_sub(2),
            text_style,
            text_style,
            text_style,
        );
        spans.extend(input_spans);
        Line::from(spans)
    };
    frame.render_widget(Paragraph::new(filter_line), sections[2]);

    frame.render_widget(
        Paragraph::new(Span::styled(rule.clone(), theme.border)),
        sections[3],
    );

    render_link_rows(frame, sections[4], overlay, width, theme);

    frame.render_widget(
        Paragraph::new(Span::styled(rule, theme.border)),
        sections[5],
    );

    render_selected_preview(frame, sections[6], overlay, width, theme);
    render_hints_line(frame, sections[7], width, theme);
}

fn render_link_rows(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &LinkPickerOverlay,
    width: usize,
    theme: &Theme,
) {
    let list_rows = usize::from(area.height);
    if list_rows == 0 {
        return;
    }

    if overlay.filtered_indices.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width("No links match your filter.", width),
                theme.muted,
            ))),
            area,
        );
        return;
    }

    let scroll = window_start(overlay.selected, overlay.filtered_indices.len(), list_rows);
    let visible_slice: Vec<(usize, usize)> = overlay
        .filtered_indices
        .iter()
        .copied()
        .enumerate()
        .skip(scroll)
        .take(list_rows)
        .collect();

    let max_source_w = visible_slice
        .iter()
        .filter_map(|&(_, idx)| overlay.links.get(idx))
        .map(|link| {
            let safe = escape_control_chars(&link.source.label());
            UnicodeWidthStr::width(safe.as_str())
        })
        .max()
        .unwrap_or(11);
    let source_col_w = max_source_w.clamp(11, 22).min(width / 3);
    let avail_body = width.saturating_sub(2 + 2 + source_col_w);

    let mut rows = Vec::with_capacity(visible_slice.len());
    for (pos, link_idx) in visible_slice {
        let Some(link) = overlay.links.get(link_idx) else {
            continue;
        };
        let is_sel = pos == overlay.selected;
        let marker = if is_sel { "▸ " } else { "  " };
        let safe_text = escape_control_chars(&link.text);
        let safe_url = escape_control_chars(&link.url);
        let safe_source = escape_control_chars(&link.source.label());
        let source_cell = fit_to_width(&safe_source, source_col_w);

        let is_bare = safe_text == safe_url;
        let display_label = if link.openable {
            safe_text.clone()
        } else {
            format!("⚠ {safe_text}")
        };

        let marker_style = if is_sel { theme.accent } else { theme.muted };
        let source_style = if is_sel {
            theme.selected_row
        } else {
            theme.muted
        };
        let sep_style = if is_sel {
            theme.selected_row
        } else {
            theme.text
        };

        let mut spans = vec![Span::styled(marker, marker_style)];

        if is_bare {
            let bare_text = if link.openable {
                safe_url
            } else {
                format!("⚠ {safe_url}")
            };
            let url_style = if is_sel {
                theme.selected_row
            } else if link.openable {
                theme.link
            } else {
                theme.error
            };
            spans.push(Span::styled(
                fit_to_width(&bare_text, avail_body),
                url_style,
            ));
        } else {
            let label_w = (avail_body * 36 / 100)
                .clamp(10, 28)
                .min(avail_body.saturating_sub(8));
            let url_w = avail_body.saturating_sub(label_w + 2);
            let label_style = if is_sel {
                theme.selected_row
            } else if link.openable {
                theme.text.add_modifier(Modifier::BOLD)
            } else {
                theme.error
            };
            let url_style = if is_sel {
                theme.selected_row
            } else if link.openable {
                theme.link
            } else {
                theme.error
            };

            if url_w >= 8 {
                spans.push(Span::styled(
                    fit_to_width(&display_label, label_w),
                    label_style,
                ));
                spans.push(Span::styled("  ", sep_style));
                spans.push(Span::styled(fit_to_width(&safe_url, url_w), url_style));
            } else {
                spans.push(Span::styled(
                    fit_to_width(&display_label, avail_body),
                    label_style,
                ));
            }
        }

        spans.push(Span::styled("  ", sep_style));
        spans.push(Span::styled(source_cell, source_style));

        let line = Line::from(spans);
        rows.push(if is_sel {
            line.style(theme.selected_row)
        } else {
            line
        });
    }

    frame.render_widget(Paragraph::new(rows), area);
}

fn render_selected_preview(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &LinkPickerOverlay,
    width: usize,
    theme: &Theme,
) {
    let line = match overlay.selected_link() {
        Some(link) if link.openable => {
            let prefix = "URL: ";
            let safe_url = escape_control_chars(&link.url);
            Line::from(vec![
                Span::styled(prefix, theme.muted),
                Span::styled(
                    truncate_to_width(&safe_url, width.saturating_sub(prefix.len())),
                    theme.link,
                ),
            ])
        }
        Some(link) => {
            let prefix = "⚠ Unsupported URL (refused): ";
            let safe_url = escape_control_chars(&link.url);
            Line::from(vec![
                Span::styled(prefix, theme.error),
                Span::styled(
                    truncate_to_width(
                        &safe_url,
                        width.saturating_sub(UnicodeWidthStr::width(prefix)),
                    ),
                    theme.error,
                ),
            ])
        }
        None => Line::from(Span::styled(
            truncate_to_width("Clear filter with Esc or Ctrl+U to view all links.", width),
            theme.muted,
        )),
    };
    frame.render_widget(Paragraph::new(line), area);
}

fn render_hints_line(frame: &mut Frame<'_>, area: Rect, width: usize, theme: &Theme) {
    let full = "Enter open  ·  Ctrl+Y copy URL  ·  ↑/↓ select  ·  Esc close";
    let line = if UnicodeWidthStr::width(full) <= width {
        Line::from(vec![
            Span::styled("Enter", theme.keycap),
            Span::styled(" open  ·  ", theme.muted),
            Span::styled("Ctrl+Y", theme.keycap),
            Span::styled(" copy URL  ·  ", theme.muted),
            Span::styled("↑/↓", theme.keycap),
            Span::styled(" select  ·  ", theme.muted),
            Span::styled("Esc", theme.keycap),
            Span::styled(" close", theme.muted),
        ])
    } else {
        Line::from(Span::styled(
            truncate_to_width("Enter open · Ctrl+Y copy · Esc close", width),
            theme.muted,
        ))
    };
    frame.render_widget(Paragraph::new(line), area);
}

fn window_start(selected: usize, total: usize, viewport: usize) -> usize {
    if viewport == 0 || total <= viewport {
        return 0;
    }
    if selected >= viewport {
        (selected + 1)
            .saturating_sub(viewport)
            .min(total.saturating_sub(viewport))
    } else {
        0
    }
}
