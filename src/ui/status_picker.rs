//! Multi-select workflow status filter modal overlay (`s` on List / `:status`).

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::app::{StatusPickerOverlay, StatusPickerState, StatusPickerStep};
use crate::doc::links::escape_control_chars;
use crate::domain::{DeploymentType, StatusCategory};
use crate::ui::layout::{clear_modal_area, fit_to_width, text_input_spans, truncate_to_width};
use crate::ui::palette::centered_modal_rect;
use crate::ui::theme::Theme;

/// Renders the centered multi-select workflow status picker modal overlay above the issue list.
///
/// Pure view function: performs no I/O and escapes untrusted text before drawing.
pub fn render_status_picker_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &StatusPickerOverlay,
    deployment: DeploymentType,
    spinner_frame: &str,
    theme: &Theme,
) {
    if area.width < 26 || area.height < 9 {
        return;
    }

    let modal_area = centered_modal_rect(area, 76, 22, 38, 11);
    clear_modal_area(frame, modal_area, theme);

    let left_title = match overlay.project_key.as_deref() {
        Some(proj) if !proj.trim().is_empty() => {
            format!(" Filter by Status · {} ", escape_control_chars(proj.trim()))
        }
        _ => " Filter by Status ".to_string(),
    };
    let right_title = match &overlay.step {
        StatusPickerStep::Pick(picker) => {
            format!(" {} selected · Esc cancel ", picker.checked.len())
        }
        StatusPickerStep::Loading | StatusPickerStep::LoadError(_) => " Esc cancel ".to_string(),
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title_top(Line::from(Span::styled(left_title, theme.accent)).left_aligned())
        .title_top(Line::from(Span::styled(right_title, theme.muted)).right_aligned());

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

    match &overlay.step {
        StatusPickerStep::Loading => {
            let api_ver = if deployment.is_cloud() { "3" } else { "2" };
            let endpoint = match overlay.project_key.as_deref() {
                Some(proj) if !proj.trim().is_empty() => {
                    format!("GET /rest/api/{api_ver}/project/{}/statuses", proj.trim())
                }
                _ => format!("GET /rest/api/{api_ver}/status"),
            };
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(
                        &format!("{spinner_frame} Fetching workflow statuses from Jira…"),
                        width,
                    ),
                    theme.info,
                )),
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(&endpoint, width),
                    theme.muted,
                )),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        StatusPickerStep::LoadError(err) => {
            let safe_err = escape_control_chars(err);
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(&format!("✗ Failed to load statuses: {safe_err}"), width),
                    theme.error,
                )),
                Line::raw(""),
                Line::from(vec![
                    Span::styled("r", theme.keycap),
                    Span::styled(" retry  ·  ", theme.muted),
                    Span::styled("Esc", theme.keycap),
                    Span::styled(" cancel", theme.muted),
                ]),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        StatusPickerStep::Pick(picker) => {
            render_pick_step(frame, padded, overlay, picker, width, theme);
        }
    }
}

fn render_pick_step(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &StatusPickerOverlay,
    picker: &StatusPickerState,
    width: usize,
    theme: &Theme,
) {
    let has_notice = picker.fallback_notice.is_some();
    let sections = Layout::vertical([
        Constraint::Length(u16::from(has_notice)), // Optional fallback notice
        Constraint::Length(1),                     // Fuzzy filter input
        Constraint::Length(1),                     // Divider
        Constraint::Min(2),                        // Status checkbox rows
        Constraint::Length(1),                     // Divider
        Constraint::Length(1),                     // Selected chips summary
        Constraint::Length(1),                     // Action hints
    ])
    .split(area);

    let rule = "─".repeat(width);

    if let Some(notice) = &picker.fallback_notice {
        let safe = escape_control_chars(notice);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width(&format!("⚠ {safe}"), width),
                theme.changed,
            ))),
            sections[0],
        );
    }

    let filter_line = if picker.query.is_empty() {
        Line::from(vec![
            Span::styled("/ ", theme.accent),
            Span::styled("Filter statuses…", theme.muted),
            Span::styled("█", theme.accent),
        ])
    } else {
        let text_style = theme.text.add_modifier(Modifier::BOLD);
        let mut spans = vec![Span::styled("/ ", theme.accent)];
        let (input_spans, _) = text_input_spans(
            &picker.query,
            width.saturating_sub(2),
            text_style,
            text_style,
            text_style,
        );
        spans.extend(input_spans);
        Line::from(spans)
    };
    frame.render_widget(Paragraph::new(filter_line), sections[1]);

    frame.render_widget(
        Paragraph::new(Span::styled(rule.clone(), theme.border)),
        sections[2],
    );

    render_status_rows(frame, sections[3], overlay, picker, width, theme);

    frame.render_widget(
        Paragraph::new(Span::styled(rule, theme.border)),
        sections[4],
    );

    render_selected_bar(frame, sections[5], overlay, picker, width, theme);
    render_hints_line(frame, sections[6], width, theme);
}

#[derive(Debug, Clone, Copy)]
enum DisplayRow {
    GroupHeader(StatusCategory),
    Status { pos: usize, status_idx: usize },
}

fn render_status_rows(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &StatusPickerOverlay,
    picker: &StatusPickerState,
    width: usize,
    theme: &Theme,
) {
    let list_rows = usize::from(area.height);
    if list_rows == 0 {
        return;
    }

    if picker.filtered_indices.is_empty() {
        let msg = if overlay.statuses.is_empty() {
            "No statuses available."
        } else {
            "No statuses matched your filter."
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width(msg, width),
                theme.muted,
            ))),
            area,
        );
        return;
    }

    let grouped = picker.query.trim().is_empty();
    let mut display_rows: Vec<DisplayRow> = Vec::with_capacity(picker.filtered_indices.len() + 5);
    let mut last_cat: Option<StatusCategory> = None;
    let mut selected_display_idx = 0_usize;

    for (pos, &status_idx) in picker.filtered_indices.iter().enumerate() {
        let Some(status) = overlay.statuses.get(status_idx) else {
            continue;
        };
        if grouped && last_cat != Some(status.category) {
            display_rows.push(DisplayRow::GroupHeader(status.category));
            last_cat = Some(status.category);
        }
        if pos == picker.selected {
            selected_display_idx = display_rows.len();
        }
        display_rows.push(DisplayRow::Status { pos, status_idx });
    }

    let mut scroll = window_start(selected_display_idx, display_rows.len(), list_rows);
    // Keep the group header directly above the first item visible when anchored at the top.
    if scroll == 1 && matches!(display_rows.first(), Some(DisplayRow::GroupHeader(_))) {
        scroll = 0;
    }

    let cat_col_w = 12_usize.min(width / 3);
    let name_col_w = width.saturating_sub(2 + 4 + 2 + cat_col_w).max(8);

    let mut lines = Vec::with_capacity(list_rows);
    for row in display_rows.into_iter().skip(scroll).take(list_rows) {
        match row {
            DisplayRow::GroupHeader(cat) => {
                let heading = format!("  {}", cat.group_label().to_ascii_uppercase());
                lines.push(Line::from(Span::styled(
                    truncate_to_width(&heading, width),
                    theme.status_badge(cat),
                )));
            }
            DisplayRow::Status { pos, status_idx } => {
                let Some(status) = overlay.statuses.get(status_idx) else {
                    continue;
                };
                let is_sel = pos == picker.selected;
                let is_checked = picker.checked.contains(&status_idx);
                let marker = if is_sel { "▸ " } else { "  " };
                let check = if is_checked { "[x] " } else { "[ ] " };
                let safe_name = escape_control_chars(&status.name);
                let name_cell = fit_to_width(&safe_name, name_col_w);
                let cat_cell = fit_to_width(status.category.group_label(), cat_col_w);

                let marker_style = if is_sel { theme.accent } else { theme.muted };
                let check_style = if is_checked {
                    theme.accent
                } else if is_sel {
                    theme.selected_row
                } else {
                    theme.muted
                };
                let name_style = if is_sel {
                    theme.selected_row.add_modifier(Modifier::BOLD)
                } else {
                    theme.status_badge(status.category)
                };
                let cat_style = if is_sel {
                    theme.selected_row
                } else {
                    theme.muted
                };

                let line = Line::from(vec![
                    Span::styled(marker, marker_style),
                    Span::styled(check, check_style),
                    Span::styled(name_cell, name_style),
                    Span::styled(
                        "  ",
                        if is_sel {
                            theme.selected_row
                        } else {
                            theme.text
                        },
                    ),
                    Span::styled(cat_cell, cat_style),
                ]);
                lines.push(if is_sel {
                    line.style(theme.selected_row)
                } else {
                    line
                });
            }
        }
    }

    frame.render_widget(Paragraph::new(lines), area);
}

fn render_selected_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &StatusPickerOverlay,
    picker: &StatusPickerState,
    width: usize,
    theme: &Theme,
) {
    let prefix = "Selected: ";
    let mut spans = vec![Span::styled(prefix, theme.muted)];
    let mut used = UnicodeWidthStr::width(prefix);
    let chosen = picker.checked_names(&overlay.statuses);

    if chosen.is_empty() {
        spans.push(Span::styled(
            truncate_to_width("(none — all statuses)", width.saturating_sub(used)),
            theme.muted,
        ));
    } else {
        let total = chosen.len();
        for (idx, name) in chosen.iter().enumerate() {
            let safe = escape_control_chars(name);
            let pill = format!(" {safe} ");
            let pill_w = UnicodeWidthStr::width(pill.as_str());
            let sep_w = if idx > 0 { 1 } else { 0 };
            let remaining = total.saturating_sub(idx);
            let reserve = if remaining > 1 { 7 } else { 0 };
            if used + sep_w + pill_w + reserve > width && idx > 0 {
                spans.push(Span::styled(format!(" (+{remaining})"), theme.muted));
                break;
            }
            if idx > 0 {
                spans.push(Span::raw(" "));
                used += 1;
            }
            let max_pill = width.saturating_sub(used);
            let clipped = truncate_to_width(&pill, max_pill);
            used += UnicodeWidthStr::width(clipped.as_str());
            spans.push(Span::styled(clipped, theme.chip));
        }
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_hints_line(frame: &mut Frame<'_>, area: Rect, width: usize, theme: &Theme) {
    let full = "Space toggle  ·  Enter apply  ·  Ctrl+X clear all  ·  ↑/↓ move  ·  Esc cancel";
    let compact = "Space toggle · Enter apply · Ctrl+X clear · Esc cancel";
    let line = if UnicodeWidthStr::width(full) <= width {
        Line::from(vec![
            Span::styled("Space", theme.keycap),
            Span::styled(" toggle  ·  ", theme.muted),
            Span::styled("Enter", theme.keycap),
            Span::styled(" apply  ·  ", theme.muted),
            Span::styled("Ctrl+X", theme.keycap),
            Span::styled(" clear all  ·  ", theme.muted),
            Span::styled("↑/↓", theme.keycap),
            Span::styled(" move  ·  ", theme.muted),
            Span::styled("Esc", theme.keycap),
            Span::styled(" cancel", theme.muted),
        ])
    } else if UnicodeWidthStr::width(compact) <= width {
        Line::from(vec![
            Span::styled("Space", theme.keycap),
            Span::styled(" toggle · ", theme.muted),
            Span::styled("Enter", theme.keycap),
            Span::styled(" apply · ", theme.muted),
            Span::styled("Ctrl+X", theme.keycap),
            Span::styled(" clear · ", theme.muted),
            Span::styled("Esc", theme.keycap),
            Span::styled(" cancel", theme.muted),
        ])
    } else {
        Line::from(Span::styled(truncate_to_width(compact, width), theme.muted))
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
