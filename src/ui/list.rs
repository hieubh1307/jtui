//! Issue list screen with saved filters, JQL input, fuzzy filter, and status badges.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table};
use unicode_width::UnicodeWidthStr;

use crate::app::{
    Action, App, KeyContext, ListInputMode, Overlay, base_query_restricts_status_or_resolution,
};
use crate::doc::links::escape_control_chars;
use crate::domain::{Issue, format_relative_time};
use crate::ui::detail::{format_priority, issue_type_glyph};
use crate::ui::layout::{fit_to_width, text_input_spans, truncate_to_width};
use crate::ui::preview::render_preview;
use crate::ui::profile::{ScreenHeaderSpec, profile_switch_key_label, render_screen_header};
use crate::ui::theme::Theme;

/// Renders the issue list screen (saved filter pills, JQL bar, fuzzy filter, issue table, and optional preview).
///
/// When terminal width is at least `app.config.ui.preview_min_width` (default 160),
/// splits the main area horizontally with a live issue preview pane on the right.
pub fn render_list(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    if area.width < 10 || area.height < 6 {
        return;
    }

    let has_status_chip = app.list.has_status_filter();
    let has_inline_error = app.list.last_error.is_some()
        && (app.list.rejected_jql_draft.is_some()
            || (!app.offline.is_offline
                && (!app.list.issues.is_empty() || app.list.input_mode == ListInputMode::JqlEdit)));

    let chunks = Layout::vertical([
        Constraint::Length(1),                           // Breadcrumb header
        Constraint::Length(1),                           // Saved filter pills
        Constraint::Length(1),                           // JQL bar
        Constraint::Length(u16::from(has_status_chip)),  // Optional active status filter chip row
        Constraint::Length(u16::from(has_inline_error)), // Optional JQL/search error bar
        Constraint::Length(3),                           // Quick fuzzy filter box
        Constraint::Min(6), // Issues table (or table | preview when wide)
    ])
    .split(area);

    render_header(frame, chunks[0], app, theme);
    render_filter_bar(frame, chunks[1], app, theme);
    render_jql_bar(frame, chunks[2], app, theme);
    if has_status_chip {
        render_status_filter_bar(frame, chunks[3], app, theme);
    }
    if has_inline_error && let Some(err) = &app.list.last_error {
        render_jql_error_bar(
            frame,
            chunks[4],
            err,
            app.list.rejected_jql_draft.is_some(),
            app.list.input_mode == ListInputMode::JqlEdit,
            theme,
        );
    }
    render_fuzzy_box(frame, chunks[5], app, theme);

    if let Some((left_w, _right_w)) = app.list_split_widths(chunks[6].width) {
        let panes =
            Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)]).split(chunks[6]);
        render_issue_table(frame, panes[0], app, theme);
        render_preview(frame, panes[1], app, theme);
    } else {
        render_issue_table(frame, chunks[6], app, theme);
    }
}

fn render_header(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let filter_name = app.list.active_filter_name();
    let user_handle = app
        .current_user
        .as_ref()
        .map(|u| format!("@{}", u.short_handle()))
        .unwrap_or_else(|| "@...".to_string());

    let palette_active = matches!(app.overlay, Some(Overlay::Palette(_)));
    let p_switch = profile_switch_key_label(app, KeyContext::List);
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
        Span::styled(" ▸ Issues ▸ ", theme.muted),
        Span::styled(filter_name, theme.accent),
    ];

    if app.list.loading {
        let label = if app.list.from_cache && !app.list.issues.is_empty() {
            "refreshing…"
        } else {
            "loading…"
        };
        crumb_spans.push(Span::styled(
            format!("  [{} {label}]", app.spinner_frame()),
            theme.info,
        ));
    } else if app.list.loading_more {
        crumb_spans.push(Span::styled(
            format!("  [{} loading more…]", app.spinner_frame()),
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

fn render_filter_bar(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let mut spans = vec![Span::raw("  ")];
    for (idx, filter) in app.list.filters.iter().enumerate().take(9) {
        let is_active = app.list.active_filter == Some(idx);
        let num = idx + 1;
        let count_suffix = app
            .list
            .filter_counts
            .get(idx)
            .and_then(|c| *c)
            .map(|n| format!(" ({n})"))
            .unwrap_or_default();

        if is_active {
            spans.push(Span::styled("● ", theme.accent));
            spans.push(Span::styled(
                format!("{num} {}{count_suffix}", filter.name),
                theme.accent,
            ));
        } else {
            spans.push(Span::styled(
                format!("{num} {}{count_suffix}", filter.name),
                theme.muted,
            ));
        }
        spans.push(Span::raw("    "));
    }

    if app.list.active_filter.is_none() {
        spans.push(Span::styled("● ", theme.accent));
        if app.list.mine_filter_active {
            let count_suffix = app
                .list
                .mine_filter_count
                .map(|n| format!(" ({n})"))
                .unwrap_or_default();
            spans.push(Span::styled(
                format!("{}{count_suffix}", crate::app::MINE_FILTER_NAME),
                theme.accent,
            ));
        } else {
            spans.push(Span::styled("Custom JQL", theme.accent));
        }
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_jql_error_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    err: &str,
    has_rejected_draft: bool,
    editing_jql: bool,
    theme: &Theme,
) {
    let safe_err = escape_control_chars(err);
    let msg = if has_rejected_draft && !editing_jql {
        format!("  ✗ JQL error: {safe_err}  (press J to fix)")
    } else if has_rejected_draft {
        format!("  ✗ JQL error: {safe_err}")
    } else {
        format!("  ✗ Search error: {safe_err}")
    };
    let clipped = truncate_to_width(&msg, usize::from(area.width));
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(clipped, theme.error))),
        area,
    );
}

fn render_jql_bar(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let editing = app.list.input_mode == ListInputMode::JqlEdit;
    let total_width = area.width as usize;
    let hint = if editing {
        if total_width >= 115 {
            "←/→ move · Alt+←/→ word · Enter run · Esc cancel ".to_string()
        } else if total_width >= 95 {
            "←/→ move · Enter run · Esc cancel ".to_string()
        } else {
            "Enter run · Esc cancel ".to_string()
        }
    } else {
        let n = app.list.filters.len().min(9);
        if n > 1 {
            format!("Press 1-{n} switch filter · J edit ")
        } else {
            "Press J edit JQL ".to_string()
        }
    };
    let hint_width = UnicodeWidthStr::width(hint.as_str());

    let prefix = "  JQL: ";
    let prefix_width = UnicodeWidthStr::width(prefix);
    let max_jql = total_width.saturating_sub(prefix_width + hint_width + 2);

    let mut spans = vec![Span::styled(
        prefix,
        if editing { theme.accent } else { theme.muted },
    )];
    let jql_width = if editing {
        let text_style = theme.text.add_modifier(Modifier::BOLD);
        let (input_spans, w) = text_input_spans(
            &app.list.jql_draft,
            max_jql,
            text_style,
            text_style,
            text_style,
        );
        spans.extend(input_spans);
        w
    } else {
        let display = truncate_to_width(&app.list.active_jql, max_jql);
        let w = UnicodeWidthStr::width(display.as_str());
        spans.push(Span::styled(display, theme.text));
        w
    };

    let used = prefix_width + jql_width;
    if used + hint_width < total_width {
        spans.push(Span::raw(" ".repeat(total_width - used - hint_width)));
        spans.push(Span::styled(hint, theme.muted));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_status_filter_bar(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    if area.height == 0 || area.width == 0 || !app.list.has_status_filter() {
        return;
    }

    let total_width = usize::from(area.width);
    let status_key = app
        .keymap
        .key_for_with_cmd(KeyContext::List, Action::FilterStatus, app.show_cmd_p_hint)
        .unwrap_or_else(|| "s".to_string());
    let hint = if total_width >= 76 {
        format!("{status_key} edit · :status clear ")
    } else {
        ":status clear ".to_string()
    };
    let hint_width = UnicodeWidthStr::width(hint.as_str());

    let prefix = "  Status: ";
    let prefix_width = UnicodeWidthStr::width(prefix);
    let max_chips_end = total_width.saturating_sub(hint_width + 2);

    let mut spans = vec![Span::styled(prefix, theme.accent)];
    let mut used = prefix_width;
    let total_statuses = app.list.status_filter.len();

    for (idx, name) in app.list.status_filter.iter().enumerate() {
        let safe_name = escape_control_chars(name);
        let chip_text = format!("[{safe_name}]");
        let chip_w = UnicodeWidthStr::width(chip_text.as_str());
        let sep_w = if idx > 0 { 1 } else { 0 };
        let remaining = total_statuses.saturating_sub(idx);
        let overflow_reserve = if remaining > 1 { 7 } else { 0 };

        if used + sep_w + chip_w + overflow_reserve > max_chips_end && idx > 0 {
            let more = format!(" (+{remaining})");
            used += UnicodeWidthStr::width(more.as_str());
            spans.push(Span::styled(more, theme.muted));
            break;
        }
        if idx > 0 {
            spans.push(Span::raw(" "));
            used += 1;
        }
        let clipped = truncate_to_width(&chip_text, max_chips_end.saturating_sub(used));
        used += UnicodeWidthStr::width(clipped.as_str());
        let cat = app.resolve_status_category(name);
        spans.push(Span::styled(clipped, theme.status_badge(cat)));
    }

    if used + hint_width < total_width {
        spans.push(Span::raw(" ".repeat(total_width - used - hint_width)));
        spans.push(Span::styled(hint, theme.muted));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_fuzzy_box(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let focused = app.list.input_mode == ListInputMode::FuzzyFilter;
    let border_style = if focused {
        theme.border_focused
    } else {
        theme.border
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let shown = app.list.filtered_indices.len();
    let loaded = app.list.issues.len();
    let filter_name = app.list.active_filter_name();
    let inner_width = inner.width as usize;
    let right_meta = if focused && inner_width >= 100 {
        format!("{shown}/{loaded} in {filter_name} · ←/→ move · Esc clear ")
    } else {
        format!("{shown}/{loaded} in {filter_name} · Esc clear ")
    };
    let right_width = UnicodeWidthStr::width(right_meta.as_str());

    let prefix = " / Quick fuzzy filter: ";
    let prefix_width = UnicodeWidthStr::width(prefix);
    let max_query = inner_width.saturating_sub(prefix_width + right_width + 2);

    let mut spans = vec![Span::styled(
        prefix,
        if focused { theme.accent } else { theme.muted },
    )];
    let query_width = if focused {
        let text_style = theme.text.add_modifier(Modifier::BOLD);
        let (input_spans, w) = text_input_spans(
            &app.list.fuzzy_query,
            max_query,
            text_style,
            text_style,
            text_style,
        );
        spans.extend(input_spans);
        w
    } else if app.list.fuzzy_query.is_empty() {
        let placeholder = truncate_to_width("press / to filter loaded issues…", max_query);
        let w = UnicodeWidthStr::width(placeholder.as_str());
        spans.push(Span::styled(placeholder, theme.muted));
        w
    } else {
        let text = truncate_to_width(app.list.fuzzy_query.as_str(), max_query);
        let w = UnicodeWidthStr::width(text.as_str());
        spans.push(Span::styled(text, theme.accent));
        w
    };

    let used = prefix_width + query_width;
    if used + right_width < inner_width {
        spans.push(Span::raw(" ".repeat(inner_width - used - right_width)));
        spans.push(Span::styled(right_meta, theme.muted));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), inner);
}

fn render_issue_table(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let filter_name = app.list.active_filter_name();
    let total_suffix = match app.list.total {
        Some(total) => format!(" ({}/{total})", app.list.issues.len()),
        None if !app.list.issues.is_empty() => format!(" ({})", app.list.issues.len()),
        None => String::new(),
    };
    let updated_count = app
        .list
        .visible_issues()
        .filter(|issue| app.is_issue_changed(issue))
        .count();
    let updated_suffix = if updated_count > 0 {
        format!(" · ● {updated_count} updated")
    } else {
        String::new()
    };
    let left_title = format!(" Issues · {filter_name}{total_suffix}{updated_suffix} ");
    let right_title = " Enter open · : commands ";

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border)
        .title_top(Line::from(Span::styled(left_title, theme.accent)).left_aligned())
        .title_top(Line::from(Span::styled(right_title, theme.muted)).right_aligned());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height < 3 || inner.width < 20 {
        return;
    }

    let sections = Layout::vertical([
        Constraint::Min(2),    // Table body
        Constraint::Length(1), // Selected-row metadata bar
    ])
    .split(inner);

    let table_area = sections[0];
    let meta_area = sections[1];

    if app.list.loading && app.list.issues.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!("  {} Loading issues from Jira…", app.spinner_frame()),
                theme.info,
            ))),
            table_area,
        );
        render_selected_meta(frame, meta_area, app, theme);
        return;
    }

    if let Some(err) = &app.list.last_error
        && app.list.issues.is_empty()
        && app.list.input_mode != ListInputMode::JqlEdit
        && app.list.rejected_jql_draft.is_none()
    {
        let err_lines = vec![
            Line::from(Span::styled(
                truncate_to_width(
                    &format!("  ✗ Failed to load issues: {err}"),
                    table_area.width as usize,
                ),
                theme.error,
            )),
            Line::from(Span::styled(
                "  Press r to retry · J to edit JQL · 1-9 to switch filter",
                theme.muted,
            )),
        ];
        frame.render_widget(Paragraph::new(err_lines), table_area);
        render_selected_meta(frame, meta_area, app, theme);
        return;
    }

    if app.list.filtered_indices.is_empty() {
        let empty_lines = if app.list.issues.is_empty() {
            if app.list.has_status_filter() {
                let status_key = app
                    .keymap
                    .key_for_with_cmd(KeyContext::List, Action::FilterStatus, app.show_cmd_p_hint)
                    .unwrap_or_else(|| "s".to_string());
                let joined = app
                    .list
                    .status_filter
                    .iter()
                    .map(|s| escape_control_chars(s))
                    .collect::<Vec<_>>()
                    .join(", ");
                let headline = truncate_to_width(
                    &format!("  No issues matched the active query with status: {joined}."),
                    table_area.width as usize,
                );
                let hint = if base_query_restricts_status_or_resolution(&app.list.active_jql) {
                    let mine_key = app
                        .keymap
                        .key_for_with_cmd(KeyContext::List, Action::ToggleMine, app.show_cmd_p_hint)
                        .unwrap_or_else(|| "m".to_string());
                    truncate_to_width(
                        &format!(
                            "  The base filter restricts status/resolution — press {mine_key} for all statuses, or {status_key} / :status clear."
                        ),
                        table_area.width as usize,
                    )
                } else {
                    truncate_to_width(
                        &format!(
                            "  Press {status_key} or :status clear to change status filter · J to edit JQL · 1-9 to switch filter"
                        ),
                        table_area.width as usize,
                    )
                };
                vec![
                    Line::from(Span::styled(headline, theme.muted)),
                    Line::from(Span::styled(hint, theme.info)),
                ]
            } else {
                vec![
                    Line::from(Span::styled(
                        "  No issues matched the active JQL query.",
                        theme.muted,
                    )),
                    Line::from(Span::styled(
                        "  Press J to edit JQL · 1-9 to switch filter · r to refresh",
                        theme.muted,
                    )),
                ]
            }
        } else {
            vec![Line::from(Span::styled(
                "  No issues match the quick fuzzy filter. Press Esc to clear.",
                theme.muted,
            ))]
        };
        frame.render_widget(Paragraph::new(empty_lines), table_area);
        render_selected_meta(frame, meta_area, app, theme);
        return;
    }

    let width = table_area.width as usize;
    let show_type = width >= 72;
    let show_pri = width >= 76;
    let show_status = width >= 46;
    let show_updated = width >= 54;
    let show_assignee = width >= 106;
    let show_media = width >= 124;

    // Column widths in cells.
    let sel_w = 2_usize;
    let key_w = 11_usize;
    let type_w = if show_type { 8_usize } else { 0 };
    let status_w = if !show_status {
        0
    } else if width >= 76 {
        18_usize
    } else {
        12_usize
    };
    let pri_w = if show_pri { 7_usize } else { 0 };
    let assignee_w = if show_assignee { 10_usize } else { 0 };
    let media_w = if show_media { 12_usize } else { 0 };
    let updated_w = if show_updated { 8_usize } else { 0 };

    let col_count = 3
        + usize::from(show_type)
        + usize::from(show_status)
        + usize::from(show_pri)
        + usize::from(show_assignee)
        + usize::from(show_media)
        + usize::from(show_updated);
    let fixed_sum =
        sel_w + key_w + type_w + status_w + pri_w + assignee_w + media_w + updated_w + col_count;
    let summary_w = width
        .saturating_sub(fixed_sum)
        .max(if width >= 76 { 16 } else { 8 });

    let mut header_cells = vec![
        Cell::from("  "),
        Cell::from(Span::styled("KEY", theme.table_header)),
    ];
    let mut constraints = vec![
        Constraint::Length(sel_w as u16),
        Constraint::Length(key_w as u16),
    ];

    if show_type {
        header_cells.push(Cell::from(Span::styled("TYPE", theme.table_header)));
        constraints.push(Constraint::Length(type_w as u16));
    }
    if show_status {
        header_cells.push(Cell::from(Span::styled("STATUS", theme.table_header)));
        constraints.push(Constraint::Length(status_w as u16));
    }
    if show_pri {
        header_cells.push(Cell::from(Span::styled("PRI", theme.table_header)));
        constraints.push(Constraint::Length(pri_w as u16));
    }
    header_cells.push(Cell::from(Span::styled("SUMMARY", theme.table_header)));
    constraints.push(Constraint::Min(summary_w as u16));

    if show_assignee {
        header_cells.push(Cell::from(Span::styled("ASSIGNEE", theme.table_header)));
        constraints.push(Constraint::Length(assignee_w as u16));
    }
    if show_media {
        header_cells.push(Cell::from(Span::styled("MEDIA", theme.table_header)));
        constraints.push(Constraint::Length(media_w as u16));
    }
    if show_updated {
        header_cells.push(Cell::from(Span::styled("UPDATED", theme.table_header)));
        constraints.push(Constraint::Length(updated_w as u16));
    }

    // Compute visible row slice keeping `app.list.selected` inside viewport.
    let available_rows = (table_area.height as usize).saturating_sub(2).max(1);
    let total_visible = app.list.filtered_indices.len();
    let scroll_start = if app.list.selected >= available_rows {
        (app.list.selected + 1)
            .saturating_sub(available_rows)
            .min(total_visible.saturating_sub(available_rows))
    } else {
        0
    };
    let scroll_end = (scroll_start + available_rows).min(total_visible);

    let cols = TableColumns {
        summary_w,
        status_w,
        show_type,
        show_status,
        show_pri,
        show_assignee,
        show_media,
        show_updated,
    };

    let rows = (scroll_start..scroll_end).filter_map(|vis_idx| {
        let issue_idx = *app.list.filtered_indices.get(vis_idx)?;
        let issue = app.list.issues.get(issue_idx)?;
        let selected = vis_idx == app.list.selected;
        let changed = app.is_issue_changed(issue);
        Some(build_issue_row(
            issue,
            selected,
            changed,
            cols,
            app.now_unix_secs,
            theme,
        ))
    });

    let header = Row::new(header_cells).height(1).bottom_margin(1);
    let table = Table::new(rows, constraints)
        .header(header)
        .column_spacing(1);
    frame.render_widget(table, table_area);

    render_selected_meta(frame, meta_area, app, theme);
}

#[derive(Debug, Clone, Copy)]
struct TableColumns {
    summary_w: usize,
    status_w: usize,
    show_type: bool,
    show_status: bool,
    show_pri: bool,
    show_assignee: bool,
    show_media: bool,
    show_updated: bool,
}

fn build_issue_row<'a>(
    issue: &'a Issue,
    selected: bool,
    changed: bool,
    cols: TableColumns,
    now_unix_secs: i64,
    theme: &Theme,
) -> Row<'a> {
    let marker_cell = match (selected, changed) {
        (true, true) => Cell::from(Line::from(vec![
            Span::styled("●", theme.changed),
            Span::styled("▶", theme.accent),
        ])),
        (true, false) => Cell::from(Span::styled(" ▶", theme.accent)),
        (false, true) => Cell::from(Span::styled(" ●", theme.changed)),
        (false, false) => Cell::from("  "),
    };
    let summary_label = truncate_to_width(&issue.summary, cols.summary_w);

    let mut cells = vec![
        marker_cell,
        Cell::from(Span::styled(
            fit_to_width(&issue.key, 11),
            if selected {
                theme.accent
            } else {
                theme.text.add_modifier(Modifier::BOLD)
            },
        )),
    ];

    if cols.show_type {
        let type_glyph = issue_type_glyph(&issue.issue_type);
        let type_label = fit_to_width(&format!("{type_glyph} {}", issue.issue_type), 8);
        cells.push(Cell::from(Span::styled(
            type_label,
            theme.issue_type_style(&issue.issue_type),
        )));
    }
    if cols.show_status {
        let status_label = fit_to_width(&issue.status, cols.status_w);
        cells.push(Cell::from(Span::styled(
            status_label,
            theme.status_badge(issue.status_category),
        )));
    }
    if cols.show_pri {
        let pri_label = fit_to_width(&format_priority(issue.priority.as_deref()), 7);
        cells.push(Cell::from(Span::styled(
            pri_label,
            theme.priority_style(issue.priority.as_deref()),
        )));
    }

    cells.push(Cell::from(Span::styled(
        summary_label,
        if selected {
            theme.selected_row
        } else {
            theme.text
        },
    )));

    if cols.show_assignee {
        let assignee = issue
            .assignee
            .as_ref()
            .map(|u| format!("@{}", u.short_handle()))
            .unwrap_or_else(|| "-".to_string());
        cells.push(Cell::from(Span::styled(
            fit_to_width(&assignee, 10),
            theme.muted,
        )));
    }

    if cols.show_media {
        let media = format_media(issue.image_count, issue.comment_count);
        cells.push(Cell::from(Span::styled(
            fit_to_width(&media, 12),
            theme.muted,
        )));
    }

    if cols.show_updated {
        let updated_label = format_relative_time(issue.updated.as_deref(), now_unix_secs);
        cells.push(Cell::from(Span::styled(
            format!("{updated_label:>5}"),
            if changed { theme.changed } else { theme.muted },
        )));
    }

    let row = Row::new(cells).height(1);
    if selected {
        row.style(theme.selected_row)
    } else {
        row
    }
}

fn render_selected_meta(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let visible = app.list.filtered_indices.len();
    let mut parts: Vec<String> = Vec::new();
    if visible > 0 {
        parts.push(format!("Row {} of {visible}", app.list.selected + 1));
    } else {
        parts.push("0 rows".to_string());
    }

    if let Some(issue) = app.list.selected_issue() {
        let diff = app.issue_change_highlight(issue);
        if let Some(summary) = diff.summary_label(&issue.status) {
            parts.push(format!("● {summary}"));
        }
        if let Some(epic_key) = &issue.epic_key {
            let epic_part = match &issue.epic_summary {
                Some(sum) => format!("Epic: {epic_key} · {sum}"),
                None => format!("Epic: {epic_key}"),
            };
            parts.push(epic_part);
        }
        if !issue.components.is_empty() {
            parts.push(format!("Components: {}", issue.components.join(", ")));
        }
    }

    if app.list.loading_more {
        parts.push(format!("{} Loading next page…", app.spinner_frame()));
    } else if !app.list.is_last && app.list.next_cursor.is_some() {
        parts.push("Scroll down for more".to_string());
    } else {
        parts.push("Press Enter for detail".to_string());
    }

    let line = format!("  {}", parts.join("  │  "));
    let clipped = truncate_to_width(&line, area.width as usize);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(clipped, theme.muted))),
        area,
    );
}

fn format_media(images: usize, comments: usize) -> String {
    match (images, comments) {
        (0, 0) => String::new(),
        (0, c) => format!("      cmt:{c}"),
        (i, c) => format!("img:{i} cmt:{c}"),
    }
}
