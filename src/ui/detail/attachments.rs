//! Attachments tab renderer with selectable metadata table and image thumbnail preview pane.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table};

use crate::app::media_state::ImageLoadState;
use crate::app::{App, DetailState};
use crate::domain::{Attachment, format_bytes, format_relative_time};
use crate::ui::detail::inline_media::attachments_thumbnail_canvas_for_main;
use crate::ui::layout::{fit_to_width, truncate_to_width};
use crate::ui::theme::Theme;

/// Renders the selectable Attachments tab (table + image thumbnail preview when space allows).
pub fn render_attachments(
    frame: &mut Frame<'_>,
    area: Rect,
    detail: &DetailState,
    app: &App,
    theme: &Theme,
) {
    let attachments = detail
        .issue
        .as_ref()
        .map(|i| i.attachments.as_slice())
        .unwrap_or(&[]);
    let count = attachments.len();

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border)
        .title_top(
            Line::from(Span::styled(
                format!(" Attachments · {} ({count}) ", detail.key),
                theme.accent,
            ))
            .left_aligned(),
        )
        .title_top(
            Line::from(Span::styled(
                " j/k select · Enter/i view · u upload · o open · s save ",
                theme.muted,
            ))
            .right_aligned(),
        );

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height < 2 || inner.width < 12 {
        return;
    }

    let sections = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);

    if attachments.is_empty() {
        let lines = if let Some(err) = &detail.error {
            vec![
                Line::from(Span::styled(
                    truncate_to_width(
                        &format!("  ✗ Failed to load attachments: {err}"),
                        sections[0].width as usize,
                    ),
                    theme.error,
                )),
                Line::from(Span::styled("  Press r to retry.", theme.muted)),
            ]
        } else if detail.loading {
            vec![Line::from(Span::styled(
                format!("  {} Loading attachments…", app.spinner_frame()),
                theme.info,
            ))]
        } else {
            vec![Line::from(Span::styled(
                "  No attachments on this issue. Press u to upload a file.",
                theme.muted,
            ))]
        };
        frame.render_widget(Paragraph::new(lines), sections[0]);
        return;
    }

    let selected = detail.attachment_selected.min(attachments.len() - 1);

    if let Some((thumb_w, thumb_h)) = attachments_thumbnail_canvas_for_main(sections[0]) {
        let cols = Layout::horizontal([
            Constraint::Percentage(62),
            Constraint::Length(1),
            Constraint::Percentage(38),
        ])
        .split(sections[0]);
        render_attachments_table(frame, cols[0], attachments, selected, app, theme);
        if let Some(att) = attachments.get(selected) {
            render_thumbnail_pane(frame, cols[2], att, thumb_w, thumb_h, app, theme);
        }
    } else {
        render_attachments_table(frame, sections[0], attachments, selected, app, theme);
    }

    let footer_hint = if let Some(att) = attachments.get(selected) {
        let action_hint = if att.is_image() {
            "Enter/i full-screen viewer · u upload · o open with OS app · s save to Downloads"
        } else {
            "Enter/o open with OS app · u upload · s save to Downloads"
        };
        let dims = app
            .media
            .image_dimensions(&att.id)
            .map(|(w, h)| format!(" · {w}x{h}"))
            .unwrap_or_default();
        truncate_to_width(
            &format!(
                "  Selected: {} ({}{dims})  │  {action_hint}",
                att.filename,
                format_bytes(att.size_bytes)
            ),
            sections[1].width as usize,
        )
    } else {
        String::new()
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(footer_hint, theme.muted))),
        sections[1],
    );
}

fn render_attachments_table(
    frame: &mut Frame<'_>,
    area: Rect,
    attachments: &[Attachment],
    selected: usize,
    app: &App,
    theme: &Theme,
) {
    let width = area.width as usize;
    let show_author_date = width >= 66;
    let fixed_w = if show_author_date { 54 } else { 34 };
    let name_w = width.saturating_sub(fixed_w).max(14);

    let avail_rows = (area.height as usize).saturating_sub(2).max(1);
    let scroll_start = if selected >= avail_rows {
        (selected + 1)
            .saturating_sub(avail_rows)
            .min(attachments.len().saturating_sub(avail_rows))
    } else {
        0
    };
    let scroll_end = (scroll_start + avail_rows).min(attachments.len());

    let mut header_cells = vec![
        Cell::from("  "),
        Cell::from(Span::styled("#", theme.table_header)),
        Cell::from(Span::styled("FILENAME", theme.table_header)),
        Cell::from(Span::styled("TYPE", theme.table_header)),
        Cell::from(Span::styled("SIZE", theme.table_header)),
    ];
    if show_author_date {
        header_cells.push(Cell::from(Span::styled("AUTHOR", theme.table_header)));
        header_cells.push(Cell::from(Span::styled("UPLOADED", theme.table_header)));
    }
    let header = Row::new(header_cells).height(1).bottom_margin(1);

    let rows = (scroll_start..scroll_end).map(|idx| {
        let att = &attachments[idx];
        let is_sel = idx == selected;
        let marker = if is_sel { " ▸" } else { "  " };
        let kind = if att.is_image() {
            "image"
        } else {
            att.mime_type.as_str()
        };
        let author = att
            .author
            .as_ref()
            .map(|u| format!("@{}", u.short_handle()))
            .unwrap_or_else(|| "-".to_string());
        let age = format_relative_time(att.created.as_deref(), app.now_unix_secs);

        let mut cells = vec![
            Cell::from(Span::styled(marker, theme.accent)),
            Cell::from(Span::styled(format!("{:>2}", idx + 1), theme.muted)),
            Cell::from(Span::styled(
                truncate_to_width(&att.filename, name_w),
                if is_sel {
                    theme.accent
                } else {
                    theme.text.add_modifier(Modifier::BOLD)
                },
            )),
            Cell::from(Span::styled(
                fit_to_width(kind, 12),
                if att.is_image() {
                    theme.info
                } else {
                    theme.muted
                },
            )),
            Cell::from(Span::styled(
                format!("{:>8}", format_bytes(att.size_bytes)),
                if is_sel {
                    theme.selected_row
                } else {
                    theme.text
                },
            )),
        ];
        if show_author_date {
            cells.push(Cell::from(Span::styled(
                fit_to_width(&author, 10),
                theme.muted,
            )));
            cells.push(Cell::from(Span::styled(format!("{age:>8}"), theme.muted)));
        }

        let row = Row::new(cells).height(1);
        if is_sel {
            row.style(theme.selected_row)
        } else {
            row
        }
    });

    let mut constraints = vec![
        Constraint::Length(2),
        Constraint::Length(3),
        Constraint::Min(name_w as u16),
        Constraint::Length(12),
        Constraint::Length(8),
    ];
    if show_author_date {
        constraints.push(Constraint::Length(10));
        constraints.push(Constraint::Length(8));
    }

    let table = Table::new(rows, constraints)
        .header(header)
        .column_spacing(1);
    frame.render_widget(table, area);
}

fn render_thumbnail_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    att: &Attachment,
    thumb_w: u16,
    thumb_h: u16,
    app: &App,
    theme: &Theme,
) {
    let title = if att.is_image() {
        " Thumbnail "
    } else {
        " File Info "
    };
    let proto_label = format!(" {} ", app.media.protocol_label());
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border)
        .title_top(Line::from(Span::styled(title, theme.accent)).left_aligned())
        .title_top(Line::from(Span::styled(proto_label, theme.muted)).right_aligned());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 6 || inner.height < 3 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };

    let parts = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .split(padded);

    let width = padded.width as usize;
    let author = att
        .author
        .as_ref()
        .map(|u| u.display_name.as_str())
        .unwrap_or("-");
    let age = format_relative_time(att.created.as_deref(), app.now_unix_secs);
    let dims = app
        .media
        .image_dimensions(&att.id)
        .map(|(w, h)| format!("{w}x{h} · "))
        .unwrap_or_default();

    let meta_lines = vec![
        Line::from(Span::styled(
            truncate_to_width(&att.filename, width),
            theme.text.add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            truncate_to_width(
                &format!("{dims}{} · {author} ({age})", format_bytes(att.size_bytes)),
                width,
            ),
            theme.muted,
        )),
    ];
    frame.render_widget(Paragraph::new(meta_lines), parts[0]);

    if att.is_image() {
        let canvas = parts[1];
        if !app.media.is_enabled() {
            render_centered_note(
                frame,
                canvas,
                "Image preview off (image_protocol = \"off\")",
                theme.muted,
            );
        } else if let Some(proto) = app.media.thumb_protocol(&att.id, thumb_w, thumb_h) {
            let sz = proto.size();
            let x_off = canvas.width.saturating_sub(sz.width) / 2;
            let y_off = canvas.height.saturating_sub(sz.height) / 2;
            let target = Rect {
                x: canvas.x + x_off,
                y: canvas.y + y_off,
                width: canvas.width.saturating_sub(x_off),
                height: canvas.height.saturating_sub(y_off),
            };
            frame.render_widget(proto.widget(), target);
        } else {
            let (msg, style) = match app.media.image_state(&att.id) {
                Some(ImageLoadState::Failed(err)) => (format!("Error: {err}"), theme.error),
                Some(ImageLoadState::Ready(_)) => ("Encoding thumbnail…".to_string(), theme.info),
                Some(ImageLoadState::Loading) | None => {
                    ("Loading thumbnail…".to_string(), theme.info)
                }
            };
            render_centered_note(frame, canvas, &msg, style);
        }

        let hint_text = if app.media.is_halfblocks() {
            "Enter/i view · o open full · s save"
        } else {
            "Enter/i zoom · o open · s save"
        };
        let hint = truncate_to_width(hint_text, width);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(hint, theme.muted))),
            parts[2],
        );
    } else {
        let details = vec![
            Line::raw(""),
            Line::from(Span::styled(
                truncate_to_width(&format!("MIME: {}", att.mime_type), width),
                theme.text,
            )),
            Line::from(Span::styled(
                truncate_to_width(&format!("Size: {}", format_bytes(att.size_bytes)), width),
                theme.muted,
            )),
        ];
        frame.render_widget(Paragraph::new(details), parts[1]);

        let hint = truncate_to_width("o open app · s save to Downloads", width);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(hint, theme.muted))),
            parts[2],
        );
    }
}

fn render_centered_note(
    frame: &mut Frame<'_>,
    area: Rect,
    text: &str,
    style: ratatui::style::Style,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let y = area.y + area.height / 2;
    let line_area = Rect {
        x: area.x,
        y,
        width: area.width,
        height: 1,
    };
    let fitted = truncate_to_width(text, area.width as usize);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(fitted, style))).alignment(Alignment::Center),
        line_area,
    );
}
