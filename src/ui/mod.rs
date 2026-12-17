//! Pure ratatui view modules for screens, overlays, theme, and layout.

pub mod board;
pub mod detail;
pub mod footer;
pub mod form;
pub mod help;
pub mod image_viewer;
pub mod layout;
pub mod list;
pub mod palette;
pub mod preview;
pub mod theme;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use crate::app::{App, Screen};
use crate::ui::footer::render_footer;
use crate::ui::list::render_list;
use crate::ui::theme::Theme;

/// Top-level pure TEA view function: renders the active screen and footer bar without I/O.
pub fn view(frame: &mut Frame<'_>, app: &App) {
    let theme = Theme::default();
    let root = Layout::vertical([Constraint::Min(8), Constraint::Length(1)]).split(frame.area());

    match app.active_screen() {
        Screen::List => render_list(frame, root[0], app, &theme),
        Screen::Detail { key } => render_detail_stub(frame, root[0], key, app, &theme),
    }

    render_footer(frame, root[1], app, &theme);
}

fn render_detail_stub(
    frame: &mut Frame<'_>,
    area: ratatui::layout::Rect,
    key: &str,
    app: &App,
    theme: &Theme,
) {
    let summary = app
        .list
        .issues
        .iter()
        .find(|i| i.key == key)
        .map(|i| i.summary.as_str())
        .unwrap_or("(summary unavailable)");

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title(format!(" Issue Detail · {key} "));

    let lines = vec![
        Line::raw(""),
        Line::from(vec![
            Span::styled("  Key:     ", theme.muted),
            Span::styled(key, theme.accent),
        ]),
        Line::from(vec![
            Span::styled("  Summary: ", theme.muted),
            Span::styled(summary, theme.text),
        ]),
        Line::raw(""),
        Line::from(Span::styled(
            "  Full rich-text Detail screen (Overview, Comments, Attachments, Links) arrives in M2.",
            theme.muted,
        )),
        Line::from(Span::styled(
            "  Press Esc to pop back to the issue list.",
            theme.info,
        )),
    ];

    frame.render_widget(Paragraph::new(lines).block(block), area);
}
