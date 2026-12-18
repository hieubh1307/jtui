//! Stacked issue detail screen (breadcrumb, tab strip, metadata card, and tab views).

pub mod attachments;
pub mod comments;
pub mod composer;
pub mod inline_media;
pub mod links;
pub mod overview;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, DetailState, DetailTab, KeyContext, Overlay};
use crate::cache::DetailChangeHighlight;
use crate::domain::{Issue, format_relative_time};
use crate::ui::layout::truncate_to_width;
use crate::ui::profile::{ScreenHeaderSpec, profile_switch_key_label, render_screen_header};
use crate::ui::theme::Theme;

/// Renders the active [`DetailState`] screen (breadcrumb, tabs, header card, and active tab body).
pub fn render_detail(
    frame: &mut Frame<'_>,
    area: Rect,
    detail: &DetailState,
    app: &App,
    theme: &Theme,
) {
    if area.width < 12 || area.height < 6 {
        return;
    }

    let composer_on_comments =
        detail.tab == DetailTab::Comments && matches!(app.overlay, Some(Overlay::Composer(_)));

    if composer_on_comments {
        // Composer layout: breadcrumb + tab strip + divider, then Comments Timeline above Compose Comment.
        let chunks = Layout::vertical([
            Constraint::Length(1), // Breadcrumb bar
            Constraint::Length(1), // Tab strip
            Constraint::Length(1), // Divider line
            Constraint::Min(6),    // Comments Timeline + Compose Comment split
        ])
        .split(area);

        render_breadcrumb(frame, chunks[0], detail, app, theme);
        render_tab_strip(frame, chunks[1], detail, theme);
        render_divider(frame, chunks[2], theme);
        let (timeline_area, _) = composer::composer_split_rect(chunks[3]);
        if timeline_area.height >= 3 {
            comments::render_comments(frame, timeline_area, detail, app, theme);
        }
        return;
    }

    let header_card_h = if area.height < 13 { 3 } else { 5 };
    let chunks = Layout::vertical([
        Constraint::Length(1),             // Breadcrumb bar
        Constraint::Length(1),             // Tab strip
        Constraint::Length(1),             // Divider line
        Constraint::Length(header_card_h), // Metadata header card
        Constraint::Min(2),                // Active tab body
    ])
    .split(area);

    render_breadcrumb(frame, chunks[0], detail, app, theme);
    render_tab_strip(frame, chunks[1], detail, theme);
    render_divider(frame, chunks[2], theme);
    render_header_card(frame, chunks[3], detail, app, theme);

    match detail.tab {
        DetailTab::Overview => overview::render_overview(frame, chunks[4], detail, app, theme),
        DetailTab::Comments => comments::render_comments(frame, chunks[4], detail, app, theme),
        DetailTab::Attachments => {
            attachments::render_attachments(frame, chunks[4], detail, app, theme);
        }
        DetailTab::Links => links::render_links(frame, chunks[4], detail, app, theme),
    }
}

fn render_breadcrumb(
    frame: &mut Frame<'_>,
    area: Rect,
    detail: &DetailState,
    app: &App,
    theme: &Theme,
) {
    let user_handle = app
        .current_user
        .as_ref()
        .map(|u| format!("@{}", u.short_handle()))
        .unwrap_or_else(|| "@...".to_string());
    let palette_active = matches!(app.overlay, Some(Overlay::Palette(_)));
    let p_switch = profile_switch_key_label(app, KeyContext::Detail);
    let p_key = app.ctrl_or_cmd_p_label();
    let right_candidates = if palette_active {
        vec!["Command Palette Active ".to_string()]
    } else {
        vec![
            format!("{p_switch} profile  │  :cmd  {p_key} palette  │  {user_handle}  │  ? help "),
            format!("{p_switch} profile  :cmd  {p_key} palette  │  {user_handle}  │  ? help "),
            format!(":cmd  {p_key} palette  │  {user_handle}  │  ? help "),
            format!("{p_switch} profile  │  {user_handle}  │  ? help "),
            format!("{p_switch} profile "),
        ]
    };

    let mut crumb_spans = vec![
        Span::styled("  ▸ ", theme.muted),
        Span::styled(
            app.project_label.as_str(),
            theme.text.add_modifier(Modifier::BOLD),
        ),
        Span::styled(" ▸ ", theme.muted),
        Span::styled(app.list.active_filter_name(), theme.muted),
    ];

    let trail = app.detail_breadcrumb_keys();
    let total_trail = trail.len();
    for (idx, key) in trail.into_iter().enumerate() {
        crumb_spans.push(Span::styled(" ▸ ", theme.muted));
        let style = if idx + 1 == total_trail {
            theme.accent
        } else {
            theme.text
        };
        crumb_spans.push(Span::styled(key, style));
    }

    if detail.tab == DetailTab::Comments && matches!(app.overlay, Some(Overlay::Composer(_))) {
        crumb_spans.push(Span::styled(" ▸ ", theme.muted));
        crumb_spans.push(Span::styled("Comments", theme.accent));
    }

    if detail.loading {
        let label = if detail.from_cache && detail.issue.is_some() {
            "refreshing…"
        } else {
            "loading…"
        };
        crumb_spans.push(Span::styled(
            format!("  [{} {label}]", app.spinner_frame()),
            theme.info,
        ));
    }

    render_screen_header(
        frame,
        area,
        app,
        ScreenHeaderSpec {
            brand_badge: " JIRA ",
            breadcrumb_spans: crumb_spans,
            right_candidates: &right_candidates,
            right_accent: palette_active,
        },
        theme,
    );
}

fn render_tab_strip(frame: &mut Frame<'_>, area: Rect, detail: &DetailState, theme: &Theme) {
    let highlight = detail.change_highlight();
    let comments_label = if highlight.new_comment_count > 0 {
        format!(
            "2 Comments ({} · +{} new)",
            detail.effective_comment_count(),
            highlight.new_comment_count
        )
    } else {
        format!("2 Comments ({})", detail.effective_comment_count())
    };
    let tabs = [
        (DetailTab::Overview, "1 Overview".to_string()),
        (DetailTab::Comments, comments_label),
        (
            DetailTab::Attachments,
            format!("3 Attachments ({})", detail.attachment_count()),
        ),
        (
            DetailTab::Links,
            format!("4 Links & Subtasks ({})", detail.links_count()),
        ),
    ];

    let mut spans = vec![Span::raw("  ")];
    for (tab, label) in &tabs {
        if *tab == detail.tab {
            spans.push(Span::styled("● ", theme.accent));
            spans.push(Span::styled(label.as_str(), theme.accent));
        } else if *tab == DetailTab::Comments && highlight.new_comment_count > 0 {
            spans.push(Span::styled("● ", theme.changed));
            spans.push(Span::styled(label.as_str(), theme.changed));
        } else {
            spans.push(Span::styled(label.as_str(), theme.muted));
        }
        spans.push(Span::raw("    "));
    }

    let right_hint = "Tab / [ ] switch tabs  ·  Esc back ";
    let left_w: usize = spans
        .iter()
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum();
    let right_w = UnicodeWidthStr::width(right_hint);
    let total_w = area.width as usize;
    if left_w + right_w < total_w {
        spans.push(Span::raw(" ".repeat(total_w - left_w - right_w)));
        spans.push(Span::styled(right_hint, theme.muted));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_divider(frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
    let line = "─".repeat(area.width as usize);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(line, theme.border))),
        area,
    );
}

fn render_header_card(
    frame: &mut Frame<'_>,
    area: Rect,
    detail: &DetailState,
    app: &App,
    theme: &Theme,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width < 10 {
        return;
    }

    let Some(issue) = &detail.issue else {
        let lines = if let Some(err) = &detail.error {
            vec![
                Line::from(Span::styled(
                    truncate_to_width(
                        &format!(" ✗ {} — Failed to load: {err}", detail.key),
                        inner.width as usize,
                    ),
                    theme.error,
                )),
                Line::from(Span::styled(
                    " Press r to retry · Esc to go back",
                    theme.muted,
                )),
            ]
        } else {
            vec![Line::from(Span::styled(
                format!(
                    " {} {} — Loading issue details…",
                    app.spinner_frame(),
                    detail.key
                ),
                theme.info,
            ))]
        };
        frame.render_widget(Paragraph::new(lines), inner);
        return;
    };

    let width = inner.width as usize;
    let highlight = detail.change_highlight();
    let lines = build_header_card_lines(issue, &highlight, width, app.now_unix_secs, theme);
    frame.render_widget(Paragraph::new(lines), inner);
}

fn build_header_card_lines(
    issue: &Issue,
    highlight: &DetailChangeHighlight,
    width: usize,
    now_unix_secs: i64,
    theme: &Theme,
) -> Vec<Line<'static>> {
    // Line 1: `● PROJ-1042  Summary ...` + optional `● PrevStatus → ` + right-aligned Status badge.
    let glyph = issue_type_glyph(&issue.issue_type);
    let status_text = format!(" {} ", issue.status);
    let prev_status_prefix = highlight
        .previous_status
        .as_deref()
        .map(|prev| format!("● {prev} → "));
    let prev_w = prev_status_prefix
        .as_deref()
        .map_or(0, UnicodeWidthStr::width);
    let status_w = UnicodeWidthStr::width(status_text.as_str());
    let right_badge_w = prev_w + status_w;
    let prefix = format!(" {glyph} {}  ", issue.key);
    let prefix_w = UnicodeWidthStr::width(prefix.as_str());
    let max_summary = width.saturating_sub(prefix_w + right_badge_w + 2);
    let summary = truncate_to_width(&issue.summary, max_summary);
    let summary_w = UnicodeWidthStr::width(summary.as_str());

    let mut line1 = vec![
        Span::styled(
            format!(" {glyph} "),
            theme.issue_type_style(&issue.issue_type),
        ),
        Span::styled(format!("{}  ", issue.key), theme.accent),
        Span::styled(summary, theme.text.add_modifier(Modifier::BOLD)),
    ];
    let used1 = prefix_w + summary_w;
    if used1 + right_badge_w < width {
        line1.push(Span::raw(" ".repeat(width - used1 - right_badge_w)));
        if let Some(prev_prefix) = prev_status_prefix {
            line1.push(Span::styled(prev_prefix, theme.changed));
        }
        line1.push(Span::styled(
            status_text,
            theme.status_badge(issue.status_category),
        ));
    } else if used1 + status_w < width {
        line1.push(Span::raw(" ".repeat(width - used1 - status_w)));
        line1.push(Span::styled(
            status_text,
            theme.status_badge(issue.status_category),
        ));
    }

    // Line 2: Type, Priority, Assignee, Reporter, Sprint.
    let priority = format_priority(issue.priority.as_deref());
    let assignee = issue
        .assignee
        .as_ref()
        .map(|u| format!("{} (@{})", u.display_name, u.short_handle()))
        .unwrap_or_else(|| "Unassigned".to_string());
    let reporter = issue
        .reporter
        .as_ref()
        .map(|u| format!("{} (@{})", u.display_name, u.short_handle()))
        .unwrap_or_else(|| "-".to_string());

    let mut meta2_parts = vec![
        format!("Type: {}", issue.issue_type),
        format!("Priority: {priority}"),
        format!("Assignee: {assignee}"),
        format!("Reporter: {reporter}"),
    ];
    if let Some(sprint) = &issue.sprint {
        meta2_parts.push(format!("Sprint: {sprint}"));
    }
    let meta2 = truncate_to_width(&format!(" {}", meta2_parts.join("    ")), width);

    // Line 3: Components, Epic/Parent, Updated, Labels, plus non-redundant change note.
    let mut meta3_parts = Vec::new();
    if !issue.components.is_empty() {
        meta3_parts.push(format!("Components: {}", issue.components.join(", ")));
    }
    if let Some(epic_key) = &issue.epic_key {
        let epic = match &issue.epic_summary {
            Some(sum) => format!("Epic/Parent: ◈ {epic_key} · {sum}"),
            None => format!("Epic/Parent: ◈ {epic_key}"),
        };
        meta3_parts.push(epic);
    }
    let updated = format_relative_time(issue.updated.as_deref(), now_unix_secs);
    meta3_parts.push(format!("Updated: {updated} ago"));
    if !issue.labels.is_empty() {
        meta3_parts.push(format!("Labels: {}", issue.labels.join(", ")));
    }
    let extra_change = if highlight.new_comment_count > 0 {
        let noun = if highlight.new_comment_count == 1 {
            "comment"
        } else {
            "comments"
        };
        Some(format!("● +{} new {noun}", highlight.new_comment_count))
    } else if highlight.updated_changed && highlight.previous_status.is_none() {
        Some("● Updated since last seen".to_string())
    } else {
        None
    };

    let meta3_line = if let Some(change_note) = extra_change {
        let base = format!(" {}", meta3_parts.join("   │   "));
        let sep = "   │   ";
        let note_w = UnicodeWidthStr::width(sep) + UnicodeWidthStr::width(change_note.as_str());
        if width > note_w + 10 {
            let base_trunc = truncate_to_width(&base, width - note_w);
            Line::from(vec![
                Span::styled(base_trunc, theme.muted),
                Span::styled(sep, theme.muted),
                Span::styled(change_note, theme.changed),
            ])
        } else {
            Line::from(Span::styled(
                truncate_to_width(&format!("{base}{sep}{change_note}"), width),
                theme.changed,
            ))
        }
    } else {
        let meta3 = truncate_to_width(&format!(" {}", meta3_parts.join("   │   ")), width);
        Line::from(Span::styled(meta3, theme.muted))
    };

    vec![
        Line::from(line1),
        Line::from(Span::styled(meta2, theme.text)),
        meta3_line,
    ]
}

/// Returns the compact glyph representing a Jira issue type.
#[must_use]
pub fn issue_type_glyph(issue_type: &str) -> &'static str {
    match issue_type.to_ascii_lowercase().as_str() {
        "bug" | "defect" => "●",
        "story" | "feature" => "■",
        "epic" => "◈",
        "sub-task" | "subtask" => "└",
        _ => "◆",
    }
}

/// Formats an optional Jira priority string with directional arrow icons.
#[must_use]
pub fn format_priority(priority: Option<&str>) -> String {
    match priority.unwrap_or_default().to_ascii_lowercase().as_str() {
        "highest" | "blocker" | "critical" => "▲ Crit".to_string(),
        "high" => "▲ High".to_string(),
        "medium" | "normal" => "═ Med".to_string(),
        "low" | "minor" => "▼ Low".to_string(),
        "lowest" => "▼ Min".to_string(),
        "" => "-".to_string(),
        other => other.to_string(),
    }
}

/// Clamps a vertical scroll offset to `[0, max_scroll]` given content and viewport heights.
#[must_use]
pub fn clamp_scroll(offset: usize, total_lines: usize, viewport_height: usize) -> usize {
    let max_scroll = total_lines.saturating_sub(viewport_height);
    offset.min(max_scroll)
}
