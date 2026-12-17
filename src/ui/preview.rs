//! Responsive issue preview pane rendered alongside the List table when width >= `preview_min_width`.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use crate::app::App;
use crate::domain::format_relative_time;
use crate::ui::detail::overview::build_overview_lines;
use crate::ui::detail::{format_priority, issue_type_glyph};
use crate::ui::layout::truncate_to_width;
use crate::ui::theme::Theme;

/// Renders the responsive preview pane for the currently selected list issue.
///
/// Reuses [`build_overview_lines`] from the Detail Overview renderer so rich text,
/// tables, image placeholders, and recent comments stay visually consistent.
pub fn render_preview(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let Some(issue) = app.preview_issue() else {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme.border)
            .title_top(Line::from(Span::styled(" Preview ", theme.accent)).left_aligned());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "  Select an issue to preview.",
                theme.muted,
            ))),
            inner,
        );
        return;
    };

    let loading_full = app.preview_loading_key.as_deref() == Some(issue.key.as_str());
    let preview_err = app
        .preview_error
        .as_ref()
        .filter(|(k, _)| k == &issue.key)
        .map(|(_, msg)| msg.as_str());
    let title = format!(" Preview · {} ", issue.key);
    let right_title = if loading_full {
        format!(" {} loading… ", app.spinner_frame())
    } else if preview_err.is_some() {
        " preview error ".to_string()
    } else if area.width >= 44 {
        " Enter full detail ".to_string()
    } else {
        String::new()
    };

    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border)
        .title_top(Line::from(Span::styled(title, theme.accent)).left_aligned());
    if !right_title.is_empty() {
        block = block.title_top(Line::from(Span::styled(right_title, theme.muted)).right_aligned());
    }

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 8 || inner.height < 3 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };
    let width = padded.width as usize;

    let mut lines = Vec::new();

    // Summary title
    lines.push(Line::from(Span::styled(
        truncate_to_width(&issue.summary, width),
        theme.text.add_modifier(Modifier::BOLD),
    )));

    // Status + Type + Priority + Sprint badges
    let glyph = issue_type_glyph(&issue.issue_type);
    let priority = format_priority(issue.priority.as_deref());
    let mut badge_spans = vec![
        Span::styled(
            issue.status.clone(),
            theme.status_badge(issue.status_category),
        ),
        Span::raw("  "),
        Span::styled(
            format!("{glyph} {}", issue.issue_type),
            theme.issue_type_style(&issue.issue_type),
        ),
        Span::raw("  "),
        Span::styled(priority, theme.priority_style(issue.priority.as_deref())),
    ];
    if let Some(sprint) = &issue.sprint {
        badge_spans.push(Span::styled(format!("  ·  {sprint}"), theme.muted));
    }
    lines.push(Line::from(badge_spans));

    // Compact metadata lines
    let assignee = issue
        .assignee
        .as_ref()
        .map(|u| format!("@{}", u.short_handle()))
        .unwrap_or_else(|| "Unassigned".to_string());
    let reporter = issue
        .reporter
        .as_ref()
        .map(|u| format!("@{}", u.short_handle()))
        .unwrap_or_else(|| "-".to_string());
    let updated = format_relative_time(issue.updated.as_deref(), app.now_unix_secs);
    lines.push(Line::from(Span::styled(
        truncate_to_width(
            &format!("Assignee: {assignee}   Reporter: {reporter}   Updated: {updated} ago"),
            width,
        ),
        theme.muted,
    )));

    let mut extra_meta = Vec::new();
    if !issue.components.is_empty() {
        extra_meta.push(format!("Components: {}", issue.components.join(", ")));
    }
    if let Some(epic_key) = &issue.epic_key {
        let epic = match &issue.epic_summary {
            Some(s) => format!("Epic: {epic_key} · {s}"),
            None => format!("Epic: {epic_key}"),
        };
        extra_meta.push(epic);
    }
    if !extra_meta.is_empty() {
        lines.push(Line::from(Span::styled(
            truncate_to_width(&extra_meta.join("  │  "), width),
            theme.muted,
        )));
    }

    lines.push(Line::from(Span::styled("─".repeat(width), theme.border)));

    // Reuse the Detail Overview renderer for description + recent comments!
    if loading_full && issue.description.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("{} Loading issue description…", app.spinner_frame()),
            theme.info,
        )));
    } else if let Some(err) = preview_err
        && issue.description.is_empty()
    {
        lines.push(Line::from(Span::styled(
            truncate_to_width(&format!("✗ Failed to load preview: {err}"), width),
            theme.error,
        )));
        lines.push(Line::from(Span::styled(
            truncate_to_width("Press Enter to open full detail and retry.", width),
            theme.muted,
        )));
    } else {
        lines.extend(build_overview_lines(
            issue,
            &issue.comments,
            padded.width,
            app.now_unix_secs,
            theme,
            2,
        ));
    }

    let visible: Vec<Line<'static>> = lines.into_iter().take(padded.height as usize).collect();
    frame.render_widget(Paragraph::new(visible), padded);
}
