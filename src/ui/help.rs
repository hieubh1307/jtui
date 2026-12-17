//! Keyboard shortcuts help overlay (`?`) generated dynamically from the active [`crate::app::Keymap`].

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use crate::app::{App, HelpOverlay};
use crate::ui::detail::clamp_scroll;
use crate::ui::layout::{clear_modal_area, fit_to_width, truncate_to_width};
use crate::ui::palette::centered_modal_rect;
use crate::ui::theme::Theme;

/// Renders the scrollable `?` keyboard shortcuts help modal generated from `app.keymap`.
pub fn render_help_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    help: &HelpOverlay,
    app: &App,
    theme: &Theme,
) {
    if area.width < 26 || area.height < 9 {
        return;
    }

    let modal_area = centered_modal_rect(area, 96, 28, 38, 10);
    clear_modal_area(frame, modal_area, theme);

    let inner_w = modal_area.width.saturating_sub(4) as usize;
    let body_h = modal_area.height.saturating_sub(4) as usize;
    let lines = build_help_lines(help, app, inner_w, theme);
    let total_lines = lines.len();
    let scroll = clamp_scroll(help.scroll, total_lines, body_h);

    let right_title = if total_lines > body_h && body_h > 0 {
        format!(
            " {}/{} · ? / Esc close ",
            scroll + 1,
            total_lines.saturating_sub(body_h) + 1
        )
    } else {
        " ? / Esc close ".to_string()
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title_top(
            Line::from(Span::styled(
                " Keyboard Shortcuts & Commands ",
                theme.accent,
            ))
            .left_aligned(),
        )
        .title_top(Line::from(Span::styled(right_title, theme.muted)).right_aligned());

    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    if inner.width < 10 || inner.height < 3 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };

    let chunks = Layout::vertical([
        Constraint::Min(1),    // Scrollable help sections
        Constraint::Length(1), // Divider
        Constraint::Length(1), // Footer hint
    ])
    .split(padded);

    let visible: Vec<Line<'static>> = lines
        .into_iter()
        .skip(scroll)
        .take(usize::from(chunks[0].height))
        .collect();
    frame.render_widget(Paragraph::new(visible), chunks[0]);

    frame.render_widget(
        Paragraph::new(Span::styled(
            "─".repeat(usize::from(chunks[1].width)),
            theme.border,
        )),
        chunks[1],
    );

    let footer = Line::from(vec![
        Span::styled("j/k", theme.keycap),
        Span::styled(" scroll  ·  ", theme.muted),
        Span::styled("Ctrl+D/U", theme.keycap),
        Span::styled(" page  ·  ", theme.muted),
        Span::styled("g/G", theme.keycap),
        Span::styled(" top/bottom  ·  ", theme.muted),
        Span::styled("Esc/?", theme.keycap),
        Span::styled(" close", theme.muted),
    ]);
    frame.render_widget(Paragraph::new(footer), chunks[2]);
}

/// Builds all formatted lines for the `?` help modal from the live [`crate::app::Keymap`].
#[must_use]
pub fn build_help_lines(
    help: &HelpOverlay,
    app: &App,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let sections = app.keymap.help_sections_with_cmd(
        help.origin_context,
        app.list.filters.len(),
        app.show_cmd_p_hint,
    );
    let key_col_w = (width / 3).clamp(14, 24);
    let desc_col_w = width.saturating_sub(key_col_w + 4).max(10);

    let mut lines: Vec<Line<'static>> = Vec::new();
    for (sec_idx, section) in sections.into_iter().enumerate() {
        if sec_idx > 0 {
            lines.push(Line::raw(""));
        }

        let heading = if section.is_active {
            format!("● {} (active)", section.title)
        } else {
            section.title.to_string()
        };
        lines.push(Line::from(Span::styled(
            truncate_to_width(&heading, width),
            if section.is_active {
                theme.accent
            } else {
                theme.table_header
            },
        )));
        lines.push(Line::from(Span::styled(
            "─".repeat(width.min(48)),
            theme.border,
        )));

        for row in section.rows {
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(fit_to_width(&row.keys, key_col_w), theme.keycap),
                Span::raw("  "),
                Span::styled(truncate_to_width(&row.description, desc_col_w), theme.text),
            ]));
        }
    }

    if !app.startup_warnings.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            "Config Validation Warnings",
            theme.error.add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(Span::styled(
            "─".repeat(width.min(48)),
            theme.border,
        )));
        for warn in &app.startup_warnings {
            lines.push(Line::from(Span::styled(
                truncate_to_width(&format!("  ✗ {warn}"), width),
                theme.error,
            )));
        }
    }

    lines
}
