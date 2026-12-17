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

use crate::app::{App, Screen};
use crate::ui::detail::render_detail;
use crate::ui::footer::render_footer;
use crate::ui::image_viewer::render_image_viewer;
use crate::ui::list::render_list;
use crate::ui::theme::Theme;

/// Top-level pure TEA view function: renders the active screen and footer bar without I/O.
pub fn view(frame: &mut Frame<'_>, app: &App) {
    let theme = Theme::default();
    let root = Layout::vertical([Constraint::Min(8), Constraint::Length(1)]).split(frame.area());

    match app.active_screen() {
        Screen::List => render_list(frame, root[0], app, &theme),
        Screen::Detail(detail) => render_detail(frame, root[0], detail, app, &theme),
        Screen::ImageViewer(viewer) => render_image_viewer(frame, root[0], viewer, app, &theme),
    }

    render_footer(frame, root[1], app, &theme);
}
