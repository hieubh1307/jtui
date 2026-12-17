//! Attachments tab renderer for stacked issue detail views.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table};

use crate::app::{App, DetailState};
use crate::domain::{format_bytes, format_relative_time};
use crate::ui::layout::{fit_to_width, truncate_to_width};
use crate::ui::theme::Theme;

/// Renders the selectable Attachments tab for the active detail issue.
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
        .title_top(Line::from(Span::styled(" j/k select ", theme.muted)).right_aligned());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height < 2 || inner.width < 12 {
        return;
    }

    let sections = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);

    if attachments.is_empty() {
        let msg = if detail.loading {
            "  Loading attachments…"
        } else {
            "  No attachments on this issue."
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(msg, theme.muted))),
            sections[0],
        );
        return;
    }

    let width = sections[0].width as usize;
    let name_w = width.saturating_sub(56).max(18);
    let selected = detail.attachment_selected.min(attachments.len() - 1);

    let avail_rows = (sections[0].height as usize).saturating_sub(2).max(1);
    let scroll_start = if selected >= avail_rows {
        (selected + 1)
            .saturating_sub(avail_rows)
            .min(attachments.len().saturating_sub(avail_rows))
    } else {
        0
    };
    let scroll_end = (scroll_start + avail_rows).min(attachments.len());

    let header = Row::new([
        Cell::from("  "),
        Cell::from(Span::styled("#", theme.table_header)),
        Cell::from(Span::styled("FILENAME", theme.table_header)),
        Cell::from(Span::styled("TYPE", theme.table_header)),
        Cell::from(Span::styled("SIZE", theme.table_header)),
        Cell::from(Span::styled("AUTHOR", theme.table_header)),
        Cell::from(Span::styled("UPLOADED", theme.table_header)),
    ])
    .height(1)
    .bottom_margin(1);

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

        let row = Row::new([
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
                fit_to_width(kind, 14),
                if att.is_image() {
                    theme.info
                } else {
                    theme.muted
                },
            )),
            Cell::from(Span::styled(
                format!("{:>8}", format_bytes(att.size_bytes)),
                theme.text,
            )),
            Cell::from(Span::styled(fit_to_width(&author, 10), theme.muted)),
            Cell::from(Span::styled(format!("{age:>8}"), theme.muted)),
        ])
        .height(1);

        if is_sel {
            row.style(theme.selected_row)
        } else {
            row
        }
    });

    let table = Table::new(
        rows,
        [
            Constraint::Length(2),
            Constraint::Length(3),
            Constraint::Min(name_w as u16),
            Constraint::Length(14),
            Constraint::Length(8),
            Constraint::Length(10),
            Constraint::Length(8),
        ],
    )
    .header(header)
    .column_spacing(1);
    frame.render_widget(table, sections[0]);

    let footer_hint = if let Some(att) = attachments.get(selected) {
        let img_hint = if att.is_image() {
            "Inline image preview & full-screen viewer arrive in M3"
        } else {
            "OS open & save arrive in M3"
        };
        truncate_to_width(
            &format!(
                "  Selected: {} ({})  │  {img_hint}",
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
