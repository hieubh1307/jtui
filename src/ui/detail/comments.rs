//! Comments tab renderer for stacked issue detail views with lazy inline image overlays.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders};

use crate::app::{App, DetailState};
use crate::ui::detail::clamp_scroll;
use crate::ui::detail::inline_media::{build_scrollable_comments, render_scrollable_content};
use crate::ui::theme::Theme;

/// Renders the full scrollable comments timeline for the active detail issue.
pub fn render_comments(
    frame: &mut Frame<'_>,
    area: Rect,
    detail: &DetailState,
    app: &App,
    theme: &Theme,
) {
    let total = detail.effective_comment_count();
    let inner_w = area.width.saturating_sub(4).max(12);
    let inner_h = area.height.saturating_sub(2) as usize;

    let content = build_scrollable_comments(detail, inner_w, app.now_unix_secs, &app.media, theme);

    let total_lines = content.lines.len();
    let scroll = clamp_scroll(detail.comments_scroll, total_lines, inner_h);
    let title = format!(" Comments Timeline · {} ({total}) ", detail.key);
    let right_title = if total_lines > inner_h && inner_h > 0 {
        format!(
            " j/k scroll ({}/{}) · c comment · i images ",
            scroll + 1,
            total_lines.saturating_sub(inner_h) + 1
        )
    } else {
        " j/k scroll · c comment · i images ".to_string()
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

    render_scrollable_content(frame, padded, &content, scroll, &app.media);
}
