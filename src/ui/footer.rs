//! Footer status and key-hint bar generated from the active screen's keymap.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, CreateIssueStep, Overlay, ProfileOverlay, Screen, ToastLevel};
use crate::ui::theme::Theme;

/// Renders the bottom single-line footer with keymap hints (or toast) and page badge.
pub fn render_footer(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let right_badge = page_badge(app);
    let right_width = UnicodeWidthStr::width(right_badge.as_str()) + 1;

    let mut spans: Vec<Span<'_>> = vec![Span::raw(" ")];
    let mut used_width = 1_usize;
    let max_left = (area.width as usize).saturating_sub(right_width + 1);

    if let Some(toast) = &app.toast {
        let style = match toast.level {
            ToastLevel::Error => theme.error,
            ToastLevel::Info => theme.info,
        };
        let display_msg = if app.active_uploads > 0 && toast.level == ToastLevel::Info {
            format!("{} {}", app.spinner_frame(), toast.message)
        } else {
            toast.message.clone()
        };
        let text = crate::ui::layout::truncate_to_width(&display_msg, max_left);
        used_width += UnicodeWidthStr::width(text.as_str());
        spans.push(Span::styled(text, style));
    } else {
        let context = app.active_key_context();
        let hints =
            app.keymap
                .hints_for_with_cmd(context, app.list.filters.len(), app.show_cmd_p_hint);
        for hint in hints {
            let chunk_width = UnicodeWidthStr::width(hint.keys.as_str())
                + 1
                + UnicodeWidthStr::width(hint.label)
                + 2;
            if used_width + chunk_width > max_left {
                break;
            }
            spans.push(Span::styled(hint.keys, theme.keycap));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(hint.label, theme.muted));
            spans.push(Span::raw("  "));
            used_width += chunk_width;
        }
    }

    let total_width = area.width as usize;
    if used_width + right_width <= total_width {
        let gap = total_width - used_width - right_width;
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(right_badge, theme.muted));
        spans.push(Span::raw(" "));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn page_badge(app: &App) -> String {
    if let Some(overlay) = &app.overlay {
        return match overlay {
            Overlay::Transition(tr) => format!("[MODAL: TRANSITION · {}]", tr.issue_key),
            Overlay::EditField(ef) => format!("[MODAL: EDIT · {}]", ef.issue_key),
            Overlay::CreateIssue(ci) => match &ci.step {
                CreateIssueStep::ComposeDescription { .. } => {
                    format!("[MODAL: DESCRIPTION · {}]", ci.project)
                }
                _ if ci.is_subtask() => format!(
                    "[MODAL: SUB-TASK · {}]",
                    ci.parent_key.as_deref().unwrap_or(&ci.project)
                ),
                _ => format!(
                    "[MODAL: CREATE · {}]",
                    if ci.project.is_empty() {
                        "NEW"
                    } else {
                        ci.project.as_str()
                    }
                ),
            },
            Overlay::Composer(c) => {
                if c.is_edit_description() {
                    format!("[MODAL: DESCRIPTION · {}]", c.issue_key)
                } else if c.is_edit() {
                    "[PAGE: COMMENTS · EDIT]".to_string()
                } else {
                    "[PAGE: COMMENTS · COMPOSE]".to_string()
                }
            }
            Overlay::Confirm(_) => "[MODAL: CONFIRM]".to_string(),
            Overlay::UploadAttachment(u) => format!("[MODAL: UPLOAD · {}]", u.issue_key),
            Overlay::BoardPicker(_) => "[MODAL: SELECT BOARD]".to_string(),
            Overlay::LinkPicker(lp) => format!("[MODAL: LINKS · {}]", lp.issue_key),
            Overlay::StatusPicker(_) => "[MODAL: STATUS FILTER]".to_string(),
            Overlay::Profile(po) => match po.as_ref() {
                ProfileOverlay::Picker(_) => "[MODAL: SWITCH PROFILE]".to_string(),
                ProfileOverlay::AddForm(_) => "[MODAL: ADD PROFILE]".to_string(),
            },
            Overlay::Palette(_) => "[COMMAND PALETTE]".to_string(),
            Overlay::Help(_) => "[HELP]".to_string(),
        };
    }
    match app.active_screen() {
        Screen::List => {
            let visible = app.list.filtered_indices.len();
            if visible == 0 {
                "[PAGE: LIST]  0/0".to_string()
            } else {
                format!("[PAGE: LIST]  {}/{}", app.list.selected + 1, visible)
            }
        }
        Screen::Board => {
            if let Some(col) = app.board.focused_column() {
                let (pos, total) = app.board.focused_card_position();
                format!("[KANBAN · {} {pos}/{total}]", col.name.to_uppercase())
            } else {
                "[KANBAN · BOARD]".to_string()
            }
        }
        Screen::Detail(detail) => {
            format!("[PAGE: DETAIL · {}]", detail.tab.badge_label())
        }
        Screen::ImageViewer(viewer) => {
            format!(
                "[PAGE: IMAGE {}/{}]",
                viewer.active_image_idx + 1,
                viewer.image_count()
            )
        }
    }
}
