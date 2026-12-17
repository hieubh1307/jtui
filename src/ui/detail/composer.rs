//! Comment composer overlay (inline editor, `$EDITOR` workflow, mention popup) and confirmation modal renderer.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};
use ratatui_textarea::DataCursor;
use unicode_width::UnicodeWidthStr;

use crate::app::{
    ComposerMode, ComposerOverlay, ComposerTarget, ConfirmOverlay, DeleteConfirmState,
    MentionPopupState,
};
use crate::doc::compose::preview_doc;
use crate::doc::render::{flatten_blocks, render_doc};
use crate::ui::detail::clamp_scroll;
use crate::ui::layout::{clear_modal_area, truncate_to_width};
use crate::ui::theme::Theme;

/// Minimum composer inner width to show the side-by-side `$EDITOR Workflow` helper panel.
const EDITOR_HELPER_MIN_WIDTH: u16 = 108;

/// Computes the vertical split `(comments_timeline_area, composer_panel_area)` inside a Detail body
/// when the comment composer is open on the Comments tab.
#[must_use]
pub fn composer_split_rect(body_area: Rect) -> (Rect, Rect) {
    let min_composer: u16 = 13;
    let desired_composer = ((u32::from(body_area.height) * 56) / 100) as u16;
    let composer_h = desired_composer.max(min_composer).min(body_area.height);
    let top_h = body_area.height.saturating_sub(composer_h);
    let top = Rect {
        x: body_area.x,
        y: body_area.y,
        width: body_area.width,
        height: top_h,
    };
    let bottom = Rect {
        x: body_area.x,
        y: body_area.y.saturating_add(top_h),
        width: body_area.width,
        height: composer_h,
    };
    (top, bottom)
}

/// Renders the `Compose Comment` panel with inline Markdown editor, live preview, and `$EDITOR` helper.
///
/// When `anchored_on_detail_comments` is `true`, the panel aligns seamlessly beneath the Comments
/// Timeline split; otherwise it anchors cleanly over the bottom portion of `area`.
pub fn render_composer_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    composer: &ComposerOverlay,
    anchored_on_detail_comments: bool,
    show_cmd_p_hint: bool,
    theme: &Theme,
) {
    if area.width < 20 || area.height < 8 {
        return;
    }

    let panel_area = if anchored_on_detail_comments && !composer.is_edit_description() {
        // Detail screen uses 3 top rows (breadcrumb + tab strip + divider) when composer is open.
        let body = Rect {
            x: area.x,
            y: area.y.saturating_add(3),
            width: area.width,
            height: area.height.saturating_sub(3),
        };
        let (_, bottom) = composer_split_rect(body);
        bottom
    } else if composer.is_edit_description() {
        let panel_h = area.height.saturating_sub(2).max(12).min(area.height);
        Rect {
            x: area.x,
            y: area.y.saturating_add(area.height.saturating_sub(panel_h)),
            width: area.width,
            height: panel_h,
        }
    } else {
        let panel_h = ((u32::from(area.height) * 62) / 100)
            .max(14)
            .min(u32::from(area.height.saturating_sub(2))) as u16;
        Rect {
            x: area.x,
            y: area.y.saturating_add(area.height.saturating_sub(panel_h)),
            width: area.width,
            height: panel_h,
        }
    };

    clear_modal_area(frame, panel_area, theme);

    let title_left = match &composer.target {
        ComposerTarget::Edit { .. } => format!(" Edit Comment · {} ", composer.issue_key),
        ComposerTarget::New => format!(" Compose Comment · {} ", composer.issue_key),
        ComposerTarget::EditDescription => format!(" Edit Description · {} ", composer.issue_key),
        ComposerTarget::IssueDescription {
            project,
            issue_type,
        } => format!(" Compose Description · {project} ({issue_type}) "),
    };
    let title_right = format!(" Ctrl+E open $EDITOR ({}) ", composer.detected_editor);

    let outer = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title_top(Line::from(Span::styled(title_left, theme.accent)).left_aligned())
        .title_top(Line::from(Span::styled(title_right, theme.muted)).right_aligned());
    let inner = outer.inner(panel_area);
    frame.render_widget(outer, panel_area);

    if inner.width < 10 || inner.height < 5 {
        return;
    }

    let rows = Layout::vertical([
        Constraint::Length(1), // Mode bar (Write / Preview / Launch $EDITOR)
        Constraint::Length(1), // Divider
        Constraint::Min(3),    // Editor (+ optional helper box) or live Preview
        Constraint::Length(1), // Divider
        Constraint::Length(1), // Draft status + Submit / Cancel hints
    ])
    .split(inner);

    render_mode_bar(frame, rows[0], composer, show_cmd_p_hint, theme);
    render_rule(frame, rows[1], theme);

    if composer.loading_source {
        render_loading_source_body(frame, rows[2], composer, theme);
    } else if let Some(err) = &composer.load_error {
        render_load_error_body(frame, rows[2], err, theme);
    } else {
        match composer.mode {
            ComposerMode::Write => render_write_body(frame, rows[2], composer, theme),
            ComposerMode::Preview => {
                render_preview_body(frame, rows[2], composer, show_cmd_p_hint, theme);
            }
        }
    }

    render_rule(frame, rows[3], theme);
    render_status_bar(frame, rows[4], composer, theme);

    if let Some(reason) = &composer.unpreservable_error {
        render_unpreservable_modal(frame, area, reason, composer.lossless.is_some(), theme);
    } else if let Some(confirm) = &composer.confirm_delete {
        render_delete_confirm_modal(frame, area, confirm, theme);
    } else if composer.confirm_discard {
        render_discard_confirm_modal(frame, area, composer.is_description(), theme);
    }
}

/// Renders a reusable centered confirmation modal (e.g. delete own comment).
pub fn render_confirm_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    confirm: &ConfirmOverlay,
    theme: &Theme,
) {
    let modal_w = area.width.min(62).max(34.min(area.width));
    let modal_h = area.height.min(9).max(6.min(area.height));
    let modal = centered_rect(area, modal_w, modal_h);
    clear_modal_area(frame, modal, theme);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.error)
        .title_top(Line::from(Span::styled(
            format!(" {} ", confirm.title),
            theme.error,
        )));
    let inner = block.inner(modal);
    frame.render_widget(block, modal);

    if inner.height == 0 || inner.width < 8 {
        return;
    }

    let chunks = Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).split(inner);
    let body = Paragraph::new(Line::from(Span::styled(
        format!(" {}", confirm.message),
        theme.text,
    )))
    .wrap(Wrap { trim: false });
    frame.render_widget(body, chunks[0]);

    let actions = Line::from(vec![
        Span::raw(" "),
        Span::styled("y / Enter", theme.error),
        Span::styled(format!(" {}    ", confirm.confirm_label), theme.text),
        Span::styled("n / Esc", theme.keycap),
        Span::styled(" Cancel", theme.muted),
    ]);
    frame.render_widget(Paragraph::new(actions), chunks[1]);
}

fn render_mode_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    composer: &ComposerOverlay,
    show_cmd_p_hint: bool,
    theme: &Theme,
) {
    let fmt = composer.format_label();
    let preview_label = format!("Preview ({fmt})");
    let preview_key = if show_cmd_p_hint { "Cmd+P" } else { "Ctrl+P" };

    let write_label = if composer.is_raw_wiki() {
        "Write (Jira Wiki)"
    } else {
        "Write (Markdown)"
    };
    let mut spans = vec![Span::raw("  ")];
    if composer.mode == ComposerMode::Write {
        spans.push(Span::styled(format!("● {write_label}"), theme.accent));
        spans.push(Span::raw("   "));
        spans.push(Span::styled(preview_label, theme.muted));
    } else {
        spans.push(Span::styled(write_label, theme.muted));
        spans.push(Span::raw("   "));
        spans.push(Span::styled(format!("● {preview_label}"), theme.accent));
    }
    if area.width >= 90 {
        spans.push(Span::raw("   "));
        spans.push(Span::styled("Ctrl+E", theme.keycap));
        spans.push(Span::styled(" Launch $EDITOR", theme.muted));
        spans.push(Span::raw("   "));
        spans.push(Span::styled(preview_key, theme.keycap));
        spans.push(Span::styled(" Toggle Preview", theme.muted));
    } else if area.width >= 60 {
        spans.push(Span::raw("   "));
        spans.push(Span::styled(preview_key, theme.keycap));
        spans.push(Span::styled(" Preview", theme.muted));
    }

    let right_text = format!("Target: Jira {fmt} ");
    let left_w: usize = spans
        .iter()
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum();
    let right_w = UnicodeWidthStr::width(right_text.as_str());
    let total_w = usize::from(area.width);
    if left_w + right_w < total_w {
        spans.push(Span::raw(" ".repeat(total_w - left_w - right_w)));
        spans.push(Span::styled(right_text, theme.muted));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_rule(frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
    let line = "─".repeat(usize::from(area.width));
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(line, theme.border))),
        area,
    );
}

fn render_write_body(frame: &mut Frame<'_>, area: Rect, composer: &ComposerOverlay, theme: &Theme) {
    let padded = Rect {
        x: area.x.saturating_add(1),
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };
    if padded.width < 6 || padded.height == 0 {
        return;
    }

    let (editor_area, helper_area) = if padded.width >= EDITOR_HELPER_MIN_WIDTH {
        let helper_w = 56.min(padded.width / 2);
        let cols = Layout::horizontal([
            Constraint::Min(30),
            Constraint::Length(1),
            Constraint::Length(helper_w),
        ])
        .split(padded);
        (cols[0], Some(cols[2]))
    } else {
        (padded, None)
    };

    if composer.textarea.is_empty() {
        let mut placeholder_view = composer.textarea.clone();
        placeholder_view.set_style(theme.text);
        placeholder_view.set_placeholder_style(theme.muted);
        frame.render_widget(&placeholder_view, editor_area);
    } else {
        // Paint editor area with theme text style and render the live TextArea directly so
        // its viewport scroll tracks the cursor across frames.
        frame.render_widget(Block::default().style(theme.text), editor_area);
        frame.render_widget(&composer.textarea, editor_area);
    }

    if let Some(helper_rect) = helper_area {
        render_editor_workflow_card(frame, helper_rect, composer, theme);
    }

    if let Some(popup) = &composer.mention {
        render_mention_popup(frame, padded, editor_area, composer, popup, theme);
    }
}

fn render_editor_workflow_card(
    frame: &mut Frame<'_>,
    area: Rect,
    composer: &ComposerOverlay,
    theme: &Theme,
) {
    if area.height < 4 || area.width < 20 {
        return;
    }
    let fmt = composer.format_label();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(theme.border)
        .title_top(Line::from(Span::styled(
            " $EDITOR Workflow (Ctrl+E) ",
            theme.muted,
        )));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width < 10 {
        return;
    }

    let w = usize::from(inner.width.saturating_sub(1));
    let heading = if composer.is_description() {
        " Prefer Vim/Helix for long descriptions?"
    } else {
        " Prefer Vim/Helix for long comments?"
    };
    let lines = vec![
        Line::from(Span::styled(
            truncate_to_width(heading, w),
            theme.text.add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            truncate_to_width(" 1. Ctrl+E suspends TUI & opens temp .md in $EDITOR", w),
            theme.muted,
        )),
        Line::from(Span::styled(
            truncate_to_width(" 2. Write Markdown with @mentions & code fences", w),
            theme.muted,
        )),
        Line::from(Span::styled(
            truncate_to_width(
                &format!(" 3. Save & quit (:wq) -> returns with {fmt} preview"),
                w,
            ),
            theme.muted,
        )),
        Line::raw(""),
        Line::from(vec![
            Span::styled(" Detected editor: ", theme.muted),
            Span::styled(
                truncate_to_width(
                    &format!("$EDITOR={}", composer.detected_editor),
                    w.saturating_sub(18),
                ),
                theme.accent,
            ),
        ]),
        Line::from(Span::styled(
            truncate_to_width(" Inline draft syncs automatically — zero lost edits.", w),
            theme.muted,
        )),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_mention_popup(
    frame: &mut Frame<'_>,
    container: Rect,
    editor_area: Rect,
    composer: &ComposerOverlay,
    popup: &MentionPopupState,
    theme: &Theme,
) {
    if container.width < 24 || container.height < 4 {
        return;
    }

    let popup_w = container.width.clamp(24, 54);
    let visible_rows = popup.users.len().clamp(1, 5) as u16;
    // 2 borders + visible rows + 1 footer line inside popup.
    let desired_h = visible_rows.saturating_add(3);
    let popup_h = desired_h.min(container.height);

    let DataCursor(cursor_row, _) = composer.textarea.cursor();
    let (scroll_top, scroll_left) = composer.textarea.scroll_offset();
    let rel_row = cursor_row.saturating_sub(usize::from(scroll_top)) as u16;
    let rel_col = popup.at_col.saturating_sub(usize::from(scroll_left)) as u16;

    let below_y = editor_area.y.saturating_add(rel_row).saturating_add(1);
    let max_y = container
        .y
        .saturating_add(container.height)
        .saturating_sub(popup_h);
    let popup_y = if below_y <= max_y {
        below_y
    } else {
        // Flip above cursor line if there is not enough room below.
        editor_area
            .y
            .saturating_add(rel_row)
            .saturating_sub(popup_h)
            .max(container.y)
    };

    let desired_x = editor_area.x.saturating_add(rel_col);
    let max_x = container
        .x
        .saturating_add(container.width)
        .saturating_sub(popup_w);
    let popup_x = desired_x.min(max_x).max(container.x);

    let popup_rect = Rect {
        x: popup_x,
        y: popup_y,
        width: popup_w,
        height: popup_h,
    };

    clear_modal_area(frame, popup_rect, theme);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(theme.border_focused)
        .title_top(Line::from(Span::styled(" Mention User ", theme.accent)).left_aligned())
        .title_top(Line::from(Span::styled(" ↑/↓ · Enter ", theme.muted)).right_aligned());
    let inner = block.inner(popup_rect);
    frame.render_widget(block, popup_rect);

    if inner.height == 0 || inner.width < 8 {
        return;
    }

    let inner_w = usize::from(inner.width);
    let list_h = usize::from(inner.height.saturating_sub(1)).max(1);
    let mut lines: Vec<Line<'static>> = Vec::new();

    if popup.loading && popup.users.is_empty() {
        lines.push(Line::from(Span::styled(
            truncate_to_width(" Searching assignable users…", inner_w),
            theme.info,
        )));
    } else if let Some(err) = &popup.error {
        lines.push(Line::from(Span::styled(
            truncate_to_width(&format!(" Search failed: {err}"), inner_w),
            theme.error,
        )));
    } else if popup.users.is_empty() {
        lines.push(Line::from(Span::styled(
            truncate_to_width(" No matching assignable users", inner_w),
            theme.muted,
        )));
    } else {
        let start = if popup.selected >= list_h {
            popup.selected + 1 - list_h
        } else {
            0
        };
        let end = (start + list_h).min(popup.users.len());
        for (idx, user) in popup.users.iter().enumerate().take(end).skip(start) {
            let selected = idx == popup.selected;
            let marker = if selected { "▸ " } else { "  " };
            let handle = format!("@{}", user.short_handle());
            let detail = user
                .email
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(user.id.as_str());
            let row_text = format!(
                "{marker}{:<10} {:<16} {}",
                truncate_to_width(&handle, 10),
                truncate_to_width(&user.display_name, 16),
                detail
            );
            let style = if selected {
                theme.selected_row
            } else {
                theme.text
            };
            let line = Line::from(Span::styled(truncate_to_width(&row_text, inner_w), style));
            lines.push(if selected {
                line.style(theme.selected_row)
            } else {
                line
            });
        }
    }

    if inner.height >= 2 {
        while lines.len() + 1 < usize::from(inner.height) {
            lines.push(Line::raw(""));
        }
        let id_kind = if composer.deployment.is_cloud() {
            "accountId"
        } else {
            "username"
        };
        let status = if popup.loading { " (searching…)" } else { "" };
        let footer = format!(
            " Matching '@{}' · {id_kind} resolved on post{status}",
            popup.query
        );
        lines.push(Line::from(Span::styled(
            truncate_to_width(&footer, inner_w),
            theme.muted,
        )));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_preview_body(
    frame: &mut Frame<'_>,
    area: Rect,
    composer: &ComposerOverlay,
    show_cmd_p_hint: bool,
    theme: &Theme,
) {
    let padded = Rect {
        x: area.x.saturating_add(2),
        y: area.y,
        width: area.width.saturating_sub(4),
        height: area.height,
    };
    if padded.width < 6 || padded.height == 0 {
        return;
    }

    let draft = composer.markdown_text();
    if draft.trim().is_empty() {
        let preview_key = if show_cmd_p_hint { "Cmd+P" } else { "Ctrl+P" };
        let msg = Line::from(Span::styled(
            format!("Nothing to preview yet — press {preview_key} to return to Write mode."),
            theme.muted,
        ));
        frame.render_widget(Paragraph::new(msg), padded);
        return;
    }

    let doc = if let Some(session) = &composer.lossless {
        session.preview_doc(&draft)
    } else {
        preview_doc(&draft, composer.deployment)
    };
    let blocks = render_doc(&doc, padded.width, theme);
    let lines = flatten_blocks(&blocks);

    let scroll = clamp_scroll(
        composer.preview_scroll,
        lines.len(),
        usize::from(padded.height),
    );
    let visible: Vec<Line<'static>> = lines
        .into_iter()
        .skip(scroll)
        .take(usize::from(padded.height))
        .collect();
    frame.render_widget(Paragraph::new(visible), padded);
}

fn render_status_bar(frame: &mut Frame<'_>, area: Rect, composer: &ComposerOverlay, theme: &Theme) {
    let fmt = composer.format_label();
    let submit_label = match &composer.target {
        ComposerTarget::Edit { .. } => "Save Comment",
        ComposerTarget::New => "Post Comment",
        ComposerTarget::EditDescription => "Save Description",
        ComposerTarget::IssueDescription { .. } => "Apply Description",
    };

    let right_spans = vec![
        Span::styled("Ctrl+S", theme.keycap),
        Span::styled(format!("  {submit_label}   "), theme.text),
        Span::styled("Esc", theme.keycap),
        Span::styled(" Back ", theme.muted),
    ];
    let right_w: usize = right_spans
        .iter()
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum();
    let max_left = usize::from(area.width).saturating_sub(right_w + 3);

    let (left_text, left_style) = if composer.loading_source {
        let noun = if composer.is_edit_description() {
            "description"
        } else {
            "comment"
        };
        (format!("  Loading latest {noun} from Jira…"), theme.info)
    } else if composer.submitting {
        let msg = if composer.is_edit_description() {
            "  Saving description to Jira…".to_string()
        } else if composer.is_edit() {
            "  Saving comment to Jira…".to_string()
        } else {
            "  Posting comment to Jira…".to_string()
        };
        (msg, theme.info)
    } else if composer.uploading_image {
        (
            "  Uploading clipboard image as attachment…".to_string(),
            theme.info,
        )
    } else if let Some(err) = &composer.error {
        (format!("  ! {err}"), theme.error)
    } else {
        let chars = composer.char_count();
        let dirty = if composer.is_dirty() {
            " · unsaved"
        } else {
            ""
        };
        let pipeline = if composer.is_raw_wiki() {
            "Jira Wiki".to_string()
        } else {
            format!("Markdown -> Jira {fmt}")
        };
        (
            format!("  Draft: {chars} chars · {pipeline}{dirty}"),
            theme.muted,
        )
    };

    let clipped_left = truncate_to_width(&left_text, max_left);
    let left_w = UnicodeWidthStr::width(clipped_left.as_str());
    let mut spans = vec![Span::styled(clipped_left, left_style)];
    let total_w = usize::from(area.width);
    if left_w + right_w < total_w {
        spans.push(Span::raw(" ".repeat(total_w - left_w - right_w)));
        spans.extend(right_spans);
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_discard_confirm_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    is_description: bool,
    theme: &Theme,
) {
    let modal_w = area.width.min(58).max(34.min(area.width));
    let modal_h = area.height.min(7).max(5.min(area.height));
    let modal = centered_rect(area, modal_w, modal_h);
    clear_modal_area(frame, modal, theme);

    let title = if is_description {
        " Discard Description Changes? "
    } else {
        " Discard Comment Draft? "
    };
    let body_msg = if is_description {
        " You have unsaved changes in this description draft."
    } else {
        " You have unsaved changes in this comment draft."
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.info)
        .title_top(Line::from(Span::styled(title, theme.info)));
    let inner = block.inner(modal);
    frame.render_widget(block, modal);

    if inner.height == 0 || inner.width < 10 {
        return;
    }

    let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
    let msg =
        Paragraph::new(Line::from(Span::styled(body_msg, theme.text))).wrap(Wrap { trim: false });
    frame.render_widget(msg, chunks[0]);

    let actions = Line::from(vec![
        Span::raw(" "),
        Span::styled("y / Enter", theme.error),
        Span::styled(" Discard    ", theme.text),
        Span::styled("n / Esc", theme.keycap),
        Span::styled(" Keep editing", theme.muted),
    ]);
    frame.render_widget(Paragraph::new(actions), chunks[1]);
}

fn render_loading_source_body(
    frame: &mut Frame<'_>,
    area: Rect,
    composer: &ComposerOverlay,
    theme: &Theme,
) {
    let noun = if composer.is_edit_description() {
        "description"
    } else {
        "comment"
    };
    let lines = vec![
        Line::raw(""),
        Line::from(Span::styled(
            format!("  ⟳ Loading latest {noun} for {}…", composer.issue_key),
            theme.info,
        )),
        Line::raw(""),
        Line::from(Span::styled("  Press Esc to cancel", theme.muted)),
    ];
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_load_error_body(frame: &mut Frame<'_>, area: Rect, err: &str, theme: &Theme) {
    let lines = vec![
        Line::raw(""),
        Line::from(Span::styled(
            format!("  ✗ Failed to load: {err}"),
            theme.error,
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "  Editing is disabled until the latest server content is loaded.",
            theme.muted,
        )),
        Line::raw(""),
        Line::from(vec![
            Span::raw("  "),
            Span::styled("r", theme.keycap),
            Span::styled(" retry   ", theme.muted),
            Span::styled("o", theme.keycap),
            Span::styled(" open in browser   ", theme.muted),
            Span::styled("Esc", theme.keycap),
            Span::styled(" close", theme.muted),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

fn render_unpreservable_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    reason: &str,
    has_draft: bool,
    theme: &Theme,
) {
    let modal_w = area.width.min(68).max(38.min(area.width));
    let modal_h = area.height.min(10).max(7.min(area.height));
    let modal = centered_rect(area, modal_w, modal_h);
    clear_modal_area(frame, modal, theme);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.error)
        .title_top(Line::from(Span::styled(
            " Cannot Save Losslessly ",
            theme.error,
        )));
    let inner = block.inner(modal);
    frame.render_widget(block, modal);

    if inner.height == 0 || inner.width < 10 {
        return;
    }

    let chunks = Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).split(inner);
    let body = Paragraph::new(vec![
        Line::from(Span::styled(format!(" ✗ {reason}"), theme.error)),
        Line::raw(""),
        Line::from(Span::styled(
            " Saving is blocked so existing Jira content is not destroyed.",
            theme.muted,
        )),
    ])
    .wrap(Wrap { trim: false });
    frame.render_widget(body, chunks[0]);

    let esc_label = if has_draft {
        " Back to draft"
    } else {
        " Close"
    };
    let actions = Line::from(vec![
        Span::raw(" "),
        Span::styled("o", theme.keycap),
        Span::styled(" Open in browser    ", theme.text),
        Span::styled("Esc", theme.keycap),
        Span::styled(esc_label, theme.muted),
    ]);
    frame.render_widget(Paragraph::new(actions), chunks[1]);
}

fn render_delete_confirm_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    confirm: &DeleteConfirmState,
    theme: &Theme,
) {
    let modal_w = area.width.min(64).max(36.min(area.width));
    let modal_h = area.height.min(9).max(6.min(area.height));
    let modal = centered_rect(area, modal_w, modal_h);
    clear_modal_area(frame, modal, theme);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.error)
        .title_top(Line::from(Span::styled(
            " Confirm Content Removal ",
            theme.error,
        )));
    let inner = block.inner(modal);
    frame.render_widget(block, modal);

    if inner.height == 0 || inner.width < 10 {
        return;
    }

    let chunks = Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).split(inner);
    let body = Paragraph::new(vec![
        Line::from(Span::styled(
            format!(" This save {}.", confirm.summary),
            theme.text,
        )),
        Line::from(Span::styled(
            " Removed embedded Jira blocks/inline items cannot be undone here.",
            theme.muted,
        )),
    ])
    .wrap(Wrap { trim: false });
    frame.render_widget(body, chunks[0]);

    let actions = Line::from(vec![
        Span::raw(" "),
        Span::styled("y / Enter", theme.error),
        Span::styled(" Save anyway    ", theme.text),
        Span::styled("n / Esc", theme.keycap),
        Span::styled(" Keep editing", theme.muted),
    ]);
    frame.render_widget(Paragraph::new(actions), chunks[1]);
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let x = area.x.saturating_add(area.width.saturating_sub(width) / 2);
    let y = area
        .y
        .saturating_add(area.height.saturating_sub(height) / 2);
    Rect {
        x,
        y,
        width: width.min(area.width),
        height: height.min(area.height),
    }
}
