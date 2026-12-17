//! Comments tab renderer for stacked issue detail views.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use crate::app::{App, DetailState};
use crate::doc::render::{flatten_blocks, render_doc};
use crate::domain::format_relative_time;
use crate::ui::detail::clamp_scroll;
use crate::ui::theme::Theme;

/// Renders the full scrollable comments timeline for the active detail issue.
pub fn render_comments(
    frame: &mut Frame<'_>,
    area: Rect,
    detail: &DetailState,
    app: &App,
    theme: &Theme,
) {
    let comments = detail.effective_comments();
    let total = detail.effective_comment_count();
    let inner_w = area.width.saturating_sub(4).max(12);
    let inner_h = area.height.saturating_sub(2) as usize;

    let mut lines = Vec::new();
    if comments.is_empty() {
        let msg = if detail.comments_loading || detail.loading {
            "Loading comments…"
        } else {
            "No comments on this issue yet."
        };
        lines.push(Line::from(Span::styled(msg, theme.muted)));
    } else {
        let body_w = inner_w.saturating_sub(2).max(10);
        for (idx, comment) in comments.iter().enumerate() {
            if idx > 0 {
                lines.push(Line::from(Span::styled(
                    "·".repeat(usize::from(inner_w)),
                    theme.border,
                )));
            }

            let (handle, display_name) = match &comment.author {
                Some(u) => (format!("@{}", u.short_handle()), u.display_name.clone()),
                None => ("@unknown".to_string(), "Unknown".to_string()),
            };
            let age = format_relative_time(comment.created.as_deref(), app.now_unix_secs);

            lines.push(Line::from(vec![
                Span::styled("● ", theme.accent),
                Span::styled(handle, theme.accent),
                Span::raw(" "),
                Span::styled(display_name, theme.text.add_modifier(Modifier::BOLD)),
                Span::styled(format!(" · {age} ago"), theme.muted),
            ]));

            if comment.body.is_empty() {
                lines.push(Line::from(Span::styled("  (empty comment)", theme.muted)));
            } else {
                let blocks = render_doc(&comment.body, body_w, theme);
                for bline in flatten_blocks(&blocks) {
                    let mut spans = vec![Span::raw("  ")];
                    spans.extend(bline.spans);
                    lines.push(Line::from(spans));
                }
            }
        }

        lines.push(Line::raw(""));
        let status = if detail.comments_loading {
            "  ─── Loading more comments… ───".to_string()
        } else if detail.comments_next.is_some() {
            format!(
                "  ─── {} of {total} comments shown · scroll down for more ───",
                comments.len()
            )
        } else {
            format!("  ─── {} of {total} comments shown ───", comments.len())
        };
        lines.push(Line::from(Span::styled(status, theme.muted)));
    }

    let scroll = clamp_scroll(detail.comments_scroll, lines.len(), inner_h);
    let title = format!(" Comments Timeline · {} ({total}) ", detail.key);
    let right_title = if lines.len() > inner_h && inner_h > 0 {
        format!(
            " j/k scroll ({}/{}) ",
            scroll + 1,
            lines.len().saturating_sub(inner_h) + 1
        )
    } else {
        " j/k scroll ".to_string()
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border)
        .title_top(Line::from(Span::styled(title, theme.accent)).left_aligned())
        .title_top(Line::from(Span::styled(right_title, theme.muted)).right_aligned());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 2 || inner.height == 0 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };

    let visible: Vec<Line<'static>> = lines
        .into_iter()
        .skip(scroll)
        .take(padded.height as usize)
        .collect();
    frame.render_widget(Paragraph::new(visible), padded);
}
