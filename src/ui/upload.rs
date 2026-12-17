//! Pure ratatui renderer for the Upload Attachment modal (`u` on Attachments tab / `:upload`).

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::app::UploadAttachmentOverlay;
use crate::domain::format_bytes;
use crate::ui::layout::{
    clear_modal_area, text_input_spans, truncate_tail_to_width, truncate_to_width,
};
use crate::ui::theme::Theme;

/// Renders the centered Upload Attachment modal with path input and live filesystem completion list.
pub fn render_upload_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    upload: &UploadAttachmentOverlay,
    theme: &Theme,
) {
    if area.width < 24 || area.height < 10 {
        return;
    }

    let modal_w = ((u32::from(area.width) * 74) / 100).clamp(48, 88) as u16;
    let modal_w = modal_w.min(area.width.saturating_sub(2)).max(24);
    let modal_h = area.height.saturating_sub(4).clamp(12, 22);
    let modal = centered_rect(area, modal_w, modal_h);

    clear_modal_area(frame, modal, theme);

    let title_left = format!(" Upload Attachment · {} ", upload.issue_key);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title_top(Line::from(Span::styled(title_left, theme.accent)).left_aligned())
        .title_top(
            Line::from(Span::styled(" Tab complete · Enter upload ", theme.muted)).right_aligned(),
        );

    let inner = block.inner(modal);
    frame.render_widget(block, modal);

    if inner.width < 12 || inner.height < 6 {
        return;
    }

    let rows = Layout::vertical([
        Constraint::Length(1), // Path input bar
        Constraint::Length(1), // Rule
        Constraint::Length(1), // Candidates section header
        Constraint::Min(1),    // Candidate list
        Constraint::Length(1), // Rule
        Constraint::Length(1), // Error or tip bar
    ])
    .split(inner);

    render_path_input_line(frame, rows[0], upload, theme);
    render_rule(frame, rows[1], theme);
    render_candidates_header(frame, rows[2], upload, theme);
    render_candidates_list(frame, rows[3], upload, theme);
    render_rule(frame, rows[4], theme);
    render_footer_tip(frame, rows[5], upload, theme);
}

fn render_path_input_line(
    frame: &mut Frame<'_>,
    area: Rect,
    upload: &UploadAttachmentOverlay,
    theme: &Theme,
) {
    let prefix = " Path: ";
    let prefix_w = UnicodeWidthStr::width(prefix);
    let max_input_w = usize::from(area.width).saturating_sub(prefix_w + 1);
    let text_style = theme.text.add_modifier(Modifier::BOLD);
    let (input_spans, _) = text_input_spans(
        &upload.input,
        max_input_w,
        text_style,
        theme.accent,
        text_style,
    );

    let mut spans = vec![Span::styled(prefix, theme.accent)];
    spans.extend(input_spans);
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_candidates_header(
    frame: &mut Frame<'_>,
    area: Rect,
    upload: &UploadAttachmentOverlay,
    theme: &Theme,
) {
    let total_w = usize::from(area.width);
    let left = format!(" MATCHING PATHS ({})", upload.candidates.len());
    let cwd_display = upload.base_dir.display().to_string();
    let right_raw = format!("cwd: {cwd_display} ");
    let left_w = UnicodeWidthStr::width(left.as_str());
    let max_right = total_w.saturating_sub(left_w + 2);
    let right = if max_right >= 12 {
        truncate_tail_to_width(&right_raw, max_right)
    } else {
        String::new()
    };
    let right_w = UnicodeWidthStr::width(right.as_str());

    let mut spans = vec![Span::styled(left, theme.table_header)];
    if !right.is_empty() && left_w + right_w < total_w {
        spans.push(Span::raw(" ".repeat(total_w - left_w - right_w)));
        spans.push(Span::styled(right, theme.muted));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_candidates_list(
    frame: &mut Frame<'_>,
    area: Rect,
    upload: &UploadAttachmentOverlay,
    theme: &Theme,
) {
    let height = usize::from(area.height);
    let width = usize::from(area.width);
    if height == 0 || width < 8 {
        return;
    }

    if upload.candidates.is_empty() {
        let msg = Line::from(Span::styled(
            truncate_to_width(
                "   No matching files or folders. Type an absolute or ~/ path.",
                width,
            ),
            theme.muted,
        ));
        frame.render_widget(Paragraph::new(msg), area);
        return;
    }

    let selected = upload.selected.min(upload.candidates.len() - 1);
    let start = if selected >= height {
        selected + 1 - height
    } else {
        0
    };
    let end = (start + height).min(upload.candidates.len());

    let mut lines = Vec::with_capacity(end - start);
    for (idx, candidate) in upload.candidates.iter().enumerate().take(end).skip(start) {
        let is_sel = idx == selected;
        let marker = if is_sel { " ▸ " } else { "   " };
        let meta_label = if candidate.is_dir {
            "<DIR>".to_string()
        } else {
            candidate.size_bytes.map(format_bytes).unwrap_or_default()
        };
        let meta_w = UnicodeWidthStr::width(meta_label.as_str());
        let name_budget = width.saturating_sub(meta_w + 6).max(8);
        let name_text = truncate_to_width(&candidate.display, name_budget);
        let name_w = UnicodeWidthStr::width(name_text.as_str());
        let gap = width.saturating_sub(3 + name_w + meta_w + 1);

        let name_style = if is_sel {
            theme.selected_row.add_modifier(Modifier::BOLD)
        } else if candidate.is_dir {
            theme.info
        } else {
            theme.text
        };
        let meta_style = if is_sel {
            theme.selected_row
        } else {
            theme.muted
        };
        let marker_style = if is_sel { theme.accent } else { theme.muted };

        let line = Line::from(vec![
            Span::styled(marker, marker_style),
            Span::styled(name_text, name_style),
            Span::styled(
                " ".repeat(gap),
                if is_sel {
                    theme.selected_row
                } else {
                    theme.text
                },
            ),
            Span::styled(meta_label, meta_style),
            Span::styled(
                " ",
                if is_sel {
                    theme.selected_row
                } else {
                    theme.text
                },
            ),
        ]);
        lines.push(if is_sel {
            line.style(theme.selected_row)
        } else {
            line
        });
    }

    frame.render_widget(Paragraph::new(lines), area);
}

fn render_footer_tip(
    frame: &mut Frame<'_>,
    area: Rect,
    upload: &UploadAttachmentOverlay,
    theme: &Theme,
) {
    let width = usize::from(area.width);
    let line = if let Some(err) = &upload.error {
        Line::from(Span::styled(
            truncate_to_width(&format!(" ! {err}"), width),
            theme.error,
        ))
    } else {
        Line::from(Span::styled(
            truncate_to_width(
                " Tip: Tab completes paths · Ctrl+W deletes segment · ~/ expands home · Esc cancel",
                width,
            ),
            theme.muted,
        ))
    };
    frame.render_widget(Paragraph::new(line), area);
}

fn render_rule(frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
    let line = "─".repeat(usize::from(area.width));
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(line, theme.border))),
        area,
    );
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let x = area.x.saturating_add(area.width.saturating_sub(width) / 2);
    let y = area
        .y
        .saturating_add(area.height.saturating_sub(height) / 2);
    Rect {
        x,
        y,
        width: width.min(area.width),
        height: height.min(area.height),
    }
}
