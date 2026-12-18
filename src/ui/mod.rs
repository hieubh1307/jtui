//! Pure ratatui view modules for screens, overlays, theme, and layout.

pub mod board;
pub mod detail;
pub mod footer;
pub mod form;
pub mod help;
pub mod image_viewer;
pub mod layout;
pub mod link_picker;
pub mod list;
pub mod palette;
pub mod preview;
pub mod profile;
pub mod status_picker;
pub mod theme;
pub mod upload;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use unicode_width::UnicodeWidthStr;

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
use crate::ui::layout::truncate_to_width;
use crate::ui::link_picker::render_link_picker_overlay;
use crate::ui::list::render_list;
use crate::ui::palette::render_palette_overlay;
use crate::ui::profile::render_profile_overlay;
use crate::ui::status_picker::render_status_picker_overlay;
use crate::ui::theme::Theme;
use crate::ui::upload::render_upload_overlay;

/// Top-level pure TEA view function: renders the active screen, optional offline banner, overlay, and footer bar without I/O.
pub fn view(frame: &mut Frame<'_>, app: &App) {
    let theme = app.theme();
    let area = frame.area();
    if theme.has_explicit_bg() {
        frame.render_widget(Block::default().style(theme.bg), area);
    }
    let (banner_area, main_area, footer_area) = if app.offline.is_offline && area.height >= 8 {
        let rows = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(6),
            Constraint::Length(1),
        ])
        .split(area);
        (Some(rows[0]), rows[1], rows[2])
    } else {
        let rows = Layout::vertical([Constraint::Min(8), Constraint::Length(1)]).split(area);
        (None, rows[0], rows[1])
    };

    if let Some(banner_rect) = banner_area {
        render_offline_banner(frame, banner_rect, app, &theme);
    }

    match app.active_screen() {
        Screen::List => render_list(frame, main_area, app, &theme),
        Screen::Board => render_board(frame, main_area, app, &theme),
        Screen::Detail(detail) => render_detail(frame, main_area, detail, app, &theme),
        Screen::ImageViewer(viewer) => render_image_viewer(frame, main_area, viewer, app, &theme),
    }

    if let Some(overlay) = &app.overlay {
        match overlay {
            Overlay::Transition(tr) => render_transition_overlay(frame, main_area, tr, &theme),
            Overlay::EditField(ef) => {
                let issue_snapshot = app.active_issue_snapshot(&ef.issue_key);
                render_edit_field_overlay(
                    frame,
                    main_area,
                    ef,
                    issue_snapshot.as_ref(),
                    app.spinner_frame(),
                    &theme,
                );
            }
            Overlay::CreateIssue(ci) => {
                render_create_issue_overlay(frame, main_area, ci, app.show_cmd_p_hint, &theme);
            }
            Overlay::Composer(composer) => {
                let anchored_on_detail_comments = !composer.is_edit_description()
                    && matches!(
                        app.active_screen(),
                        Screen::Detail(d) if d.tab == DetailTab::Comments
                    );
                render_composer_overlay(
                    frame,
                    main_area,
                    composer,
                    anchored_on_detail_comments,
                    app.show_cmd_p_hint,
                    &theme,
                );
            }
            Overlay::Confirm(confirm) => render_confirm_overlay(frame, main_area, confirm, &theme),
            Overlay::UploadAttachment(upload) => {
                render_upload_overlay(frame, main_area, upload, &theme);
            }
            Overlay::BoardPicker(picker) => {
                render_board_picker_overlay(frame, main_area, picker, &theme);
            }
            Overlay::LinkPicker(picker) => {
                let comments_loading = matches!(
                    app.active_screen(),
                    Screen::Detail(d) if d.key == picker.issue_key && d.comments_loading
                );
                render_link_picker_overlay(frame, main_area, picker, comments_loading, &theme);
            }
            Overlay::StatusPicker(picker) => {
                render_status_picker_overlay(
                    frame,
                    main_area,
                    picker,
                    app.deployment,
                    app.spinner_frame(),
                    &theme,
                );
            }
            Overlay::Profile(profile_overlay) => {
                render_profile_overlay(
                    frame,
                    main_area,
                    profile_overlay,
                    app.spinner_frame(),
                    &theme,
                );
            }
            Overlay::Palette(palette) => {
                render_palette_overlay(frame, main_area, palette, app.show_cmd_p_hint, &theme);
            }
            Overlay::Help(help) => render_help_overlay(frame, main_area, help, app, &theme),
        }
    }

    render_footer(frame, footer_area, app, &theme);
}

fn render_offline_banner(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let synced_part = app.offline.last_synced_at.map(|ts| {
        let diff = app.now_unix_secs.saturating_sub(ts);
        let age = if diff < 60 {
            "just now".to_string()
        } else if diff < 3_600 {
            format!("{}m ago", diff / 60)
        } else if diff < 86_400 {
            format!("{}h ago", diff / 3_600)
        } else {
            format!("{}d ago", diff / 86_400)
        };
        format!(" (last sync {age})")
    });

    let reason_part = app
        .offline
        .reason
        .as_deref()
        .filter(|r| !r.is_empty())
        .map(|r| format!(" · {r}"))
        .unwrap_or_default();

    let left_raw = format!(
        " ⚠ OFFLINE · Showing cached data{}{reason_part}",
        synced_part.unwrap_or_default()
    );
    let right_raw = " r retry ";
    let total_w = area.width as usize;
    let right_w = UnicodeWidthStr::width(right_raw);

    let line = if total_w > right_w + 6 {
        let max_left = total_w.saturating_sub(right_w + 1);
        let left = truncate_to_width(&left_raw, max_left);
        let left_w = UnicodeWidthStr::width(left.as_str());
        let gap = total_w.saturating_sub(left_w + right_w);
        Line::from(vec![
            Span::styled(left, theme.offline_banner),
            Span::styled(" ".repeat(gap), theme.offline_banner),
            Span::styled(right_raw, theme.offline_banner),
        ])
    } else {
        let left = truncate_to_width(&left_raw, total_w);
        let left_w = UnicodeWidthStr::width(left.as_str());
        let pad = total_w.saturating_sub(left_w);
        Line::from(vec![
            Span::styled(left, theme.offline_banner),
            Span::styled(" ".repeat(pad), theme.offline_banner),
        ])
    };

    frame.render_widget(Paragraph::new(line).style(theme.offline_banner), area);
}
