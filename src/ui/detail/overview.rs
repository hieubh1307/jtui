//! Overview tab renderer (rich description, recent comments, side summaries) shared with List preview.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, DetailState};
use crate::doc::render::{flatten_blocks, render_doc};
use crate::domain::{Comment, Issue, format_bytes, format_relative_time};
use crate::ui::detail::clamp_scroll;
use crate::ui::layout::truncate_to_width;
use crate::ui::theme::Theme;

/// Minimum width before Overview splits into Description (left) + Attachments/Links sidebar (right).
const TWO_COL_MIN_WIDTH: u16 = 115;

/// Renders the Overview tab matching `docs/design/mockup-B.txt` screen B2.
pub fn render_overview(
    frame: &mut Frame<'_>,
    area: Rect,
    detail: &DetailState,
    app: &App,
    theme: &Theme,
) {
    if area.width >= TWO_COL_MIN_WIDTH {
        let cols = Layout::horizontal([Constraint::Percentage(65), Constraint::Percentage(35)])
            .split(area);
        render_description_pane(frame, cols[0], detail, app, theme);
        render_sidebar(frame, cols[1], detail, app, theme);
    } else {
        render_description_pane(frame, area, detail, app, theme);
    }
}

/// Builds scrollable styled lines for an issue's rich description and recent comments.
///
/// Reused by both [`render_overview`] and the responsive List [`crate::ui::preview`] pane.
#[must_use]
pub fn build_overview_lines(
    issue: &Issue,
    comments: &[Comment],
    width: u16,
    now_unix_secs: i64,
    theme: &Theme,
    max_recent_comments: usize,
) -> Vec<Line<'static>> {
    let content_w = width.max(12);
    let mut lines = Vec::new();

    if issue.description.is_empty() {
        lines.push(Line::from(Span::styled(
            "(No description provided.)",
            theme.muted,
        )));
    } else {
        let blocks = render_doc(&issue.description, content_w, theme);
        lines.extend(flatten_blocks(&blocks));
    }

    let total_comments = issue.comment_count.max(comments.len());
    if total_comments > 0 || !comments.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            "─".repeat(usize::from(content_w)),
            theme.border,
        )));
        lines.push(Line::from(vec![
            Span::styled(format!("RECENT COMMENTS ({total_comments})"), theme.accent),
            Span::styled("  ·  press 2 for full Comments tab", theme.muted),
        ]));

        if comments.is_empty() {
            lines.push(Line::from(Span::styled(
                "  Open Comments tab (key 2) to load comments.",
                theme.muted,
            )));
        } else {
            let start = comments.len().saturating_sub(max_recent_comments);
            let body_w = content_w.saturating_sub(2).max(10);
            for comment in &comments[start..] {
                let handle = comment
                    .author
                    .as_ref()
                    .map(|u| format!("@{}", u.short_handle()))
                    .unwrap_or_else(|| "@unknown".to_string());
                let age = format_relative_time(comment.created.as_deref(), now_unix_secs);

                let body_blocks = render_doc(&comment.body, body_w, theme);
                let body_lines = flatten_blocks(&body_blocks);

                lines.push(Line::from(vec![
                    Span::styled(handle, theme.accent),
                    Span::styled(format!(" {age} ago:"), theme.muted),
                ]));
                for bline in body_lines.into_iter().take(4) {
                    let mut indented = vec![Span::raw("  ")];
                    indented.extend(bline.spans);
                    lines.push(Line::from(indented));
                }
            }
        }
    }

    lines
}

fn render_description_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    detail: &DetailState,
    app: &App,
    theme: &Theme,
) {
    let inner_w = area.width.saturating_sub(4).max(10);
    let inner_h = area.height.saturating_sub(2) as usize;

    let lines = match &detail.issue {
        Some(issue) => {
            let mut body = build_overview_lines(
                issue,
                detail.effective_comments(),
                inner_w,
                app.now_unix_secs,
                theme,
                3,
            );
            if detail.loading && !detail.full_loaded {
                body.push(Line::raw(""));
                body.push(Line::from(Span::styled(
                    "Loading full issue description…",
                    theme.info,
                )));
            }
            body
        }
        None => {
            if let Some(err) = &detail.error {
                vec![Line::from(Span::styled(
                    format!("Failed to load issue {}: {err}", detail.key),
                    theme.error,
                ))]
            } else {
                vec![Line::from(Span::styled(
                    format!("Loading {} from Jira…", detail.key),
                    theme.info,
                ))]
            }
        }
    };

    let scroll = clamp_scroll(detail.overview_scroll, lines.len(), inner_h);
    let scroll_hint = if lines.len() > inner_h && inner_h > 0 {
        format!(
            " j/k scroll ({}/{}) · o browser · y/Y copy ",
            scroll + 1,
            lines.len().saturating_sub(inner_h) + 1
        )
    } else {
        " j/k scroll · o browser · y/Y copy ".to_string()
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border)
        .title_top(
            Line::from(Span::styled(" Description & Activity ", theme.accent)).left_aligned(),
        )
        .title_top(Line::from(Span::styled(scroll_hint, theme.muted)).right_aligned());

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

fn render_sidebar(
    frame: &mut Frame<'_>,
    area: Rect,
    detail: &DetailState,
    app: &App,
    theme: &Theme,
) {
    let rows =
        Layout::vertical([Constraint::Percentage(48), Constraint::Percentage(52)]).split(area);

    render_attachments_summary(frame, rows[0], detail, app, theme);
    render_links_summary(frame, rows[1], detail, theme);
}

fn render_attachments_summary(
    frame: &mut Frame<'_>,
    area: Rect,
    detail: &DetailState,
    app: &App,
    theme: &Theme,
) {
    let count = detail.attachment_count();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border)
        .title_top(
            Line::from(Span::styled(
                format!(" Attachments ({count}) "),
                theme.accent,
            ))
            .left_aligned(),
        )
        .title_top(Line::from(Span::styled(" 3 tab ", theme.muted)).right_aligned());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width < 6 {
        return;
    }

    let width = inner.width.saturating_sub(2) as usize;
    let attachments = detail
        .issue
        .as_ref()
        .map(|i| i.attachments.as_slice())
        .unwrap_or(&[]);

    let mut lines = Vec::new();
    if attachments.is_empty() {
        lines.push(Line::from(Span::styled(" No attachments", theme.muted)));
    } else {
        for (idx, att) in attachments.iter().take(4).enumerate() {
            let prefix = if idx == 0 { " ▸ " } else { "   " };
            let name = truncate_to_width(
                &format!("{}. {}", idx + 1, att.filename),
                width.saturating_sub(3),
            );
            lines.push(Line::from(vec![
                Span::styled(prefix, theme.accent),
                Span::styled(name, theme.text.add_modifier(Modifier::BOLD)),
            ]));

            let kind = if att.is_image() {
                "IMG"
            } else {
                &att.mime_type
            };
            let size = format_bytes(att.size_bytes);
            let author = att
                .author
                .as_ref()
                .map(|u| u.display_name.as_str())
                .unwrap_or("-");
            let age = format_relative_time(att.created.as_deref(), app.now_unix_secs);
            let sub = truncate_to_width(&format!("     {kind} · {size} · {author} ({age})"), width);
            lines.push(Line::from(Span::styled(sub, theme.muted)));
        }
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_links_summary(frame: &mut Frame<'_>, area: Rect, detail: &DetailState, theme: &Theme) {
    let nav_links = detail.navigable_links();
    let count = nav_links.len();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border)
        .title_top(
            Line::from(Span::styled(
                format!(" Subtasks & Linked Issues ({count}) "),
                theme.accent,
            ))
            .left_aligned(),
        )
        .title_top(Line::from(Span::styled(" 4 tab ", theme.muted)).right_aligned());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width < 6 {
        return;
    }

    let width = inner.width.saturating_sub(2) as usize;
    let mut lines = Vec::new();
    if nav_links.is_empty() {
        lines.push(Line::from(Span::styled(
            " No subtasks or links",
            theme.muted,
        )));
    } else {
        for (idx, item) in nav_links.iter().take(4).enumerate() {
            if idx > 0 {
                lines.push(Line::from(Span::styled(
                    format!(" {}", "·".repeat(width.saturating_sub(1))),
                    theme.border,
                )));
            }
            let rel = truncate_to_width(&item.relation, 12);
            let rel_pad = 12_usize.saturating_sub(UnicodeWidthStr::width(rel.as_str()));
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(rel, theme.muted),
                Span::raw(" ".repeat(rel_pad + 1)),
                Span::styled(item.target.key.clone(), theme.accent),
                Span::raw("  "),
                Span::styled(
                    item.target.status.clone(),
                    theme.status_badge(item.target.status_category),
                ),
            ]));
            let sum = truncate_to_width(&format!("   {}", item.target.summary), width);
            lines.push(Line::from(Span::styled(sum, theme.text)));
        }
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            truncate_to_width(" Press 4 then Enter to open linked issue", width),
            theme.muted,
        )));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}
