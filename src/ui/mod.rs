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
pub mod upload;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};

use crate::app::{App, DetailTab, Overlay, Screen};
use crate::ui::board::{render_board, render_board_picker_overlay};
use crate::ui::detail::composer::{render_composer_overlay, render_confirm_overlay};
use crate::ui::detail::render_detail;
use crate::ui::footer::render_footer;
use crate::ui::form::{
    render_create_issue_overlay, render_edit_field_overlay, render_transition_overlay,
};
use crate::ui::help::render_help_overlay;
use crate::ui::image_viewer::render_image_viewer;
use crate::ui::list::render_list;
use crate::ui::palette::render_palette_overlay;
use crate::ui::upload::render_upload_overlay;

/// Top-level pure TEA view function: renders the active screen, optional overlay, and footer bar without I/O.
pub fn view(frame: &mut Frame<'_>, app: &App) {
    let theme = app.theme();
    let root = Layout::vertical([Constraint::Min(8), Constraint::Length(1)]).split(frame.area());

    match app.active_screen() {
        Screen::List => render_list(frame, root[0], app, &theme),
        Screen::Board => render_board(frame, root[0], app, &theme),
        Screen::Detail(detail) => render_detail(frame, root[0], detail, app, &theme),
        Screen::ImageViewer(viewer) => render_image_viewer(frame, root[0], viewer, app, &theme),
    }

    if let Some(overlay) = &app.overlay {
        match overlay {
            Overlay::Transition(tr) => render_transition_overlay(frame, root[0], tr, &theme),
            Overlay::EditField(ef) => {
                let issue_snapshot = app.active_issue_snapshot(&ef.issue_key);
                render_edit_field_overlay(frame, root[0], ef, issue_snapshot.as_ref(), &theme);
            }
            Overlay::CreateIssue(ci) => {
                render_create_issue_overlay(frame, root[0], ci, &theme);
            }
            Overlay::Composer(composer) => {
                let anchored_on_detail_comments = matches!(
                    app.active_screen(),
                    Screen::Detail(d) if d.tab == DetailTab::Comments
                );
                render_composer_overlay(
                    frame,
                    root[0],
                    composer,
                    anchored_on_detail_comments,
                    &theme,
                );
            }
            Overlay::Confirm(confirm) => render_confirm_overlay(frame, root[0], confirm, &theme),
            Overlay::UploadAttachment(upload) => {
                render_upload_overlay(frame, root[0], upload, &theme);
            }
            Overlay::BoardPicker(picker) => {
                render_board_picker_overlay(frame, root[0], picker, &theme);
            }
            Overlay::Palette(palette) => render_palette_overlay(frame, root[0], palette, &theme),
            Overlay::Help(help) => render_help_overlay(frame, root[0], help, app, &theme),
        }
    }

    render_footer(frame, root[1], app, &theme);
}
