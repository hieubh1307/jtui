//! Links & Subtasks tab renderer supporting `Enter` navigation onto the Detail screen stack.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table};

use crate::app::{App, DetailState};
use crate::ui::detail::issue_type_glyph;
use crate::ui::layout::{fit_to_width, truncate_to_width};
use crate::ui::theme::Theme;

/// Renders the selectable Links, Parent & Subtasks tab for the active detail issue.
pub fn render_links(
    frame: &mut Frame<'_>,
    area: Rect,
    detail: &DetailState,
    app: &App,
    theme: &Theme,
) {
    let items = detail.navigable_links();
    let count = items.len();

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border)
        .title_top(
            Line::from(Span::styled(
                format!(" Links & Subtasks · {} ({count}) ", detail.key),
                theme.accent,
            ))
            .left_aligned(),
        )
        .title_top(
            Line::from(Span::styled(" j/k select · Enter open ", theme.muted)).right_aligned(),
        );

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height < 2 || inner.width < 12 {
        return;
    }

    let sections = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);

    if items.is_empty() {
        let lines = if let Some(err) = &detail.error {
            vec![
                Line::from(Span::styled(
                    truncate_to_width(
                        &format!("  ✗ Failed to load linked issues: {err}"),
                        sections[0].width as usize,
                    ),
                    theme.error,
                )),
                Line::from(Span::styled("  Press r to retry.", theme.muted)),
            ]
        } else if detail.loading {
            vec![Line::from(Span::styled(
                format!(
                    "  {} Loading linked issues and subtasks…",
                    app.spinner_frame()
                ),
                theme.info,
            ))]
        } else {
            vec![Line::from(Span::styled(
                "  No parent, subtasks, or linked issues.",
                theme.muted,
            ))]
        };
        frame.render_widget(Paragraph::new(lines), sections[0]);
        return;
    }

    let width = sections[0].width as usize;
    let summary_w = width.saturating_sub(56).max(16);
    let selected = detail.link_selected.min(items.len() - 1);

    let avail_rows = (sections[0].height as usize).saturating_sub(2).max(1);
    let scroll_start = if selected >= avail_rows {
        (selected + 1)
            .saturating_sub(avail_rows)
            .min(items.len().saturating_sub(avail_rows))
    } else {
        0
    };
    let scroll_end = (scroll_start + avail_rows).min(items.len());

    let header = Row::new([
        Cell::from("  "),
        Cell::from(Span::styled("RELATION", theme.table_header)),
        Cell::from(Span::styled("KEY", theme.table_header)),
        Cell::from(Span::styled("TYPE", theme.table_header)),
        Cell::from(Span::styled("STATUS", theme.table_header)),
        Cell::from(Span::styled("SUMMARY", theme.table_header)),
    ])
    .height(1)
    .bottom_margin(1);

    let rows = (scroll_start..scroll_end).map(|idx| {
        let item = &items[idx];
        let is_sel = idx == selected;
        let marker = if is_sel { " ▸" } else { "  " };
        let glyph = issue_type_glyph(&item.target.issue_type);
        let type_label = fit_to_width(&format!("{glyph} {}", item.target.issue_type), 10);

        let row = Row::new([
            Cell::from(Span::styled(marker, theme.accent)),
            Cell::from(Span::styled(fit_to_width(&item.relation, 14), theme.muted)),
            Cell::from(Span::styled(
                fit_to_width(&item.target.key, 11),
                if is_sel {
                    theme.accent
                } else {
                    theme.text.add_modifier(Modifier::BOLD)
                },
            )),
            Cell::from(Span::styled(
                type_label,
                theme.issue_type_style(&item.target.issue_type),
            )),
            Cell::from(Span::styled(
                fit_to_width(&item.target.status, 14),
                theme.status_badge(item.target.status_category),
            )),
            Cell::from(Span::styled(
                truncate_to_width(&item.target.summary, summary_w),
                if is_sel {
                    theme.selected_row
                } else {
                    theme.text
                },
            )),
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
            Constraint::Length(14),
            Constraint::Length(11),
            Constraint::Length(10),
            Constraint::Length(14),
            Constraint::Min(summary_w as u16),
        ],
    )
    .header(header)
    .column_spacing(1);
    frame.render_widget(table, sections[0]);

    let hint = if let Some(sel) = items.get(selected) {
        truncate_to_width(
            &format!(
                "  Row {} of {}  │  Press Enter to open {} ({}) onto the detail stack",
                selected + 1,
                items.len(),
                sel.target.key,
                sel.relation
            ),
            sections[1].width as usize,
        )
    } else {
        String::new()
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(hint, theme.muted))),
        sections[1],
    );
}
