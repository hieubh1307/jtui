//! Kanban / Scrum board view and Agile board picker overlay.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, BoardPickerOverlay, BoardPickerStep, Overlay};
use crate::domain::{BoardColumn, Issue, StatusCategory, format_relative_time};
use crate::ui::detail::issue_type_glyph;
use crate::ui::layout::{clear_modal_area, fit_to_width, text_input_spans, truncate_to_width};
use crate::ui::palette::centered_modal_rect;
use crate::ui::theme::Theme;

/// Height in terminal rows of an unselected Kanban card box (border + 4 content lines).
const CARD_HEIGHT: u16 = 6;
/// Height in terminal rows of the selected card in the focused column (includes `◀ H move  Enter open  move L ▶`).
const SELECTED_CARD_HEIGHT: u16 = 7;

/// Renders the Kanban / Scrum board screen with sprint header, filters, and status columns.
pub fn render_board(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    if area.width < 12 || area.height < 6 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(1), // Header bar
        Constraint::Length(1), // Filter + Who + horizontal scroll bar
        Constraint::Min(4),    // Columns grid
    ])
    .split(area);

    render_board_header(frame, chunks[0], app, theme);
    render_board_filter_bar(frame, chunks[1], app, chunks[2].width, theme);
    render_board_body(frame, chunks[2], app, theme);
}

fn render_board_header(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let board = &app.board;
    let user_handle = app
        .current_user
        .as_ref()
        .map(|u| format!("@{}", u.short_handle()))
        .unwrap_or_else(|| "@...".to_string());

    let palette_active = matches!(app.overlay, Some(Overlay::Palette(_)));
    let right_text = if palette_active {
        "Command Palette Active ".to_string()
    } else {
        format!("b board  │  {user_handle}  │  ? help ")
    };
    let right_width = UnicodeWidthStr::width(right_text.as_str());

    let board_label = if !board.board_name.is_empty() {
        board.board_name.clone()
    } else if let Some(id) = board.board_id {
        format!("Board #{id}")
    } else {
        app.project_label.clone()
    };

    let sprint_suffix = board.active_sprint.as_ref().map(|sprint| {
        if let Some(left) = sprint.remaining_label(app.now_unix_secs) {
            format!(" · {} ({left})", sprint.name)
        } else {
            format!(" · {}", sprint.name)
        }
    });

    let mut left_spans = vec![
        Span::raw(" "),
        Span::styled(" JIRA-BOARD ", theme.brand_badge),
        Span::styled("  ● Board", theme.accent),
        Span::styled("   List (v)", theme.muted),
        Span::raw("   "),
        Span::styled(board_label, theme.text.add_modifier(Modifier::BOLD)),
    ];

    if let Some(suffix) = sprint_suffix {
        left_spans.push(Span::styled(suffix, theme.text));
    }

    if board.is_loading() {
        let label = if board.loading_config {
            "loading board…"
        } else if board.loading_more {
            "loading more…"
        } else {
            "loading cards…"
        };
        left_spans.push(Span::styled(
            format!("  [{} {label}]", app.spinner_frame()),
            theme.info,
        ));
    }

    let left_width: usize = left_spans
        .iter()
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum();
    let total_width = area.width as usize;

    if left_width + right_width < total_width {
        left_spans.push(Span::raw(
            " ".repeat(total_width - left_width - right_width),
        ));
        left_spans.push(Span::styled(
            right_text,
            if palette_active {
                theme.accent
            } else {
                theme.muted
            },
        ));
    }

    frame.render_widget(Paragraph::new(Line::from(left_spans)), area);
}

fn render_board_filter_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    grid_width: u16,
    theme: &Theme,
) {
    let board = &app.board;
    let total_cols = board.columns.len();
    let visible_cols = board.visible_column_count(grid_width);
    let col_offset = board.effective_horizontal_offset(grid_width);

    let scroll_indicator = if total_cols > visible_cols && visible_cols > 0 {
        let start = col_offset + 1;
        let end = (col_offset + visible_cols).min(total_cols);
        let left_arrow = if col_offset > 0 { "◀ " } else { "  " };
        let right_arrow = if end < total_cols { " ▶" } else { "  " };
        format!("{left_arrow}cols {start}-{end}/{total_cols}{right_arrow} ")
    } else {
        String::new()
    };
    let right_width = UnicodeWidthStr::width(scroll_indicator.as_str());
    let max_left = (area.width as usize).saturating_sub(right_width + 1);

    let mut spans: Vec<Span<'_>> = vec![Span::raw(" ")];
    let mut used = 1_usize;

    if board.filter_input_active {
        let filter_prefix = "/ filter: ";
        let prefix_w = UnicodeWidthStr::width(filter_prefix);
        used += prefix_w;
        spans.push(Span::styled(filter_prefix, theme.accent));

        let input_budget = 28_usize.min(max_left.saturating_sub(used));
        let text_style = theme.text.add_modifier(Modifier::BOLD);
        let (input_spans, val_w) = text_input_spans(
            &board.fuzzy_query,
            input_budget,
            text_style,
            text_style,
            text_style,
        );
        used += val_w;
        spans.extend(input_spans);
    } else if !board.fuzzy_query.is_empty() {
        let filter_prefix = "/ filter: ";
        used += UnicodeWidthStr::width(filter_prefix);
        spans.push(Span::styled(filter_prefix, theme.accent));
        let filter_val = truncate_to_width(board.fuzzy_query.as_str(), 24);
        let val_w = UnicodeWidthStr::width(filter_val.as_str());
        if used + val_w <= max_left {
            used += val_w;
            spans.push(Span::styled(filter_val, theme.accent));
        }
    } else {
        let filter_val = "/ quick filter…";
        let val_w = UnicodeWidthStr::width(filter_val);
        if used + val_w <= max_left {
            used += val_w;
            spans.push(Span::styled(filter_val, theme.muted));
        }
    }

    if !board.fuzzy_query.is_empty() || board.assignee_filter.is_some() {
        let shown = board.visible_card_count();
        let total = board.issues.len();
        let count_text = format!(" ({shown}/{total})");
        let cw = UnicodeWidthStr::width(count_text.as_str());
        if used + cw <= max_left {
            used += cw;
            spans.push(Span::styled(count_text, theme.muted));
        }
    }

    let assignees = board.available_assignees();
    if !assignees.is_empty() {
        let sep = "  │  Who: ";
        let sep_w = UnicodeWidthStr::width(sep);
        if used + sep_w + 4 <= max_left {
            used += sep_w;
            spans.push(Span::styled(sep, theme.muted));

            let all_label = if board.assignee_filter.is_none() {
                "● All"
            } else {
                "All"
            };
            let all_w = UnicodeWidthStr::width(all_label);
            if used + all_w <= max_left {
                used += all_w;
                spans.push(Span::styled(
                    all_label,
                    if board.assignee_filter.is_none() {
                        theme.accent
                    } else {
                        theme.muted
                    },
                ));
            }

            for handle in assignees {
                let active = board
                    .assignee_filter
                    .as_deref()
                    .is_some_and(|f| f.eq_ignore_ascii_case(&handle));
                let chip = if active {
                    format!("  ● @{handle}")
                } else {
                    format!("  @{handle}")
                };
                let chip_w = UnicodeWidthStr::width(chip.as_str());
                if used + chip_w > max_left {
                    break;
                }
                used += chip_w;
                spans.push(Span::styled(
                    chip,
                    if active { theme.accent } else { theme.muted },
                ));
            }
        }
    }

    let total_width = area.width as usize;
    if !scroll_indicator.is_empty() && used + right_width <= total_width {
        spans.push(Span::raw(" ".repeat(total_width - used - right_width)));
        spans.push(Span::styled(scroll_indicator, theme.accent));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_board_body(frame: &mut Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let board = &app.board;

    if board.loading_config && board.columns.is_empty() {
        render_board_status_box(
            frame,
            area,
            &format!("{} Loading Agile board configuration…", app.spinner_frame()),
            "Fetching columns, active sprint, and cards from Jira.",
            theme.info,
            theme,
        );
        return;
    }

    if let Some(err) = &board.error
        && board.columns.is_empty()
    {
        render_board_status_box(
            frame,
            area,
            &format!("Could not load board: {err}"),
            "Press r to retry · b switch board · v return to list view",
            theme.error,
            theme,
        );
        return;
    }

    if board.columns.is_empty() {
        render_board_status_box(
            frame,
            area,
            "No board columns configured.",
            "Press b to pick another Agile board or v to return to list view.",
            theme.muted,
            theme,
        );
        return;
    }

    let buckets = board.column_issue_indices();
    let visible_count = board.visible_column_count(area.width).max(1);
    let offset = board.effective_horizontal_offset(area.width);
    let end = (offset + visible_count).min(board.columns.len());
    let slice_len = end.saturating_sub(offset).max(1);

    let constraints: Vec<Constraint> = (0..slice_len)
        .map(|_| Constraint::Ratio(1, slice_len as u32))
        .collect();
    let col_areas = Layout::horizontal(constraints).split(area);

    for (slot_idx, col_idx) in (offset..end).enumerate() {
        let column = &board.columns[col_idx];
        let card_indices = buckets.get(col_idx).map(Vec::as_slice).unwrap_or(&[]);
        let is_focused = col_idx == board.focused_col;
        let selected_pos = board
            .col_selected
            .get(col_idx)
            .copied()
            .unwrap_or(0)
            .min(card_indices.len().saturating_sub(1));

        render_board_column(
            frame,
            col_areas[slot_idx],
            column,
            col_idx,
            board.columns.len(),
            card_indices,
            &board.issues,
            is_focused,
            selected_pos,
            app.now_unix_secs,
            theme,
        );
    }
}

fn render_board_status_box(
    frame: &mut Frame<'_>,
    area: Rect,
    headline: &str,
    hint: &str,
    headline_style: ratatui::style::Style,
    theme: &Theme,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 6 || inner.height < 2 {
        return;
    }

    let max_w = inner.width.saturating_sub(4) as usize;
    let lines = vec![
        Line::raw(""),
        Line::from(Span::styled(
            format!("  {}", truncate_to_width(headline, max_w)),
            headline_style,
        )),
        Line::raw(""),
        Line::from(Span::styled(
            format!("  {}", truncate_to_width(hint, max_w)),
            theme.muted,
        )),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}

#[allow(clippy::too_many_arguments)]
fn render_board_column(
    frame: &mut Frame<'_>,
    area: Rect,
    column: &BoardColumn,
    col_idx: usize,
    total_cols: usize,
    card_indices: &[usize],
    all_issues: &[Issue],
    is_focused: bool,
    selected_pos: usize,
    now_unix_secs: i64,
    theme: &Theme,
) {
    if area.width < 6 || area.height < 4 {
        return;
    }

    let border_style = if is_focused {
        theme.border_focused
    } else {
        theme.border
    };

    // Reserve 2 rows inside the column box for the column header + horizontal divider.
    let inner_h = area.height.saturating_sub(2);
    let cards_viewport_h = inner_h.saturating_sub(2);
    let (start_card, end_card) = compute_visible_card_window(
        card_indices.len(),
        selected_pos,
        is_focused,
        cards_viewport_h,
    );

    let above_count = start_card;
    let below_count = card_indices.len().saturating_sub(end_card);

    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style);
    if above_count > 0 || below_count > 0 {
        let mut parts = Vec::new();
        if above_count > 0 {
            parts.push(format!("↑ {above_count}"));
        }
        if below_count > 0 {
            parts.push(format!("↓ {below_count}"));
        }
        block = block.title_bottom(
            Line::from(Span::styled(
                format!(" {} ", parts.join(" · ")),
                theme.muted,
            ))
            .right_aligned(),
        );
    }

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 4 || inner.height < 2 {
        return;
    }

    let sections = Layout::vertical([
        Constraint::Length(1), // Column heading + count/WIP
        Constraint::Length(1), // Horizontal rule
        Constraint::Min(0),    // Cards viewport
    ])
    .split(inner);

    // Infer semantic status colour from first card in column or column configuration.
    let col_category = card_indices
        .first()
        .and_then(|&idx| all_issues.get(idx))
        .map(|i| i.status_category)
        .filter(|&c| c != StatusCategory::Unknown)
        .unwrap_or_else(|| column.inferred_category());
    let dot_style = theme.status_badge(col_category);

    let count = card_indices.len();
    let (count_label, count_style) = match column.max {
        Some(max) if max > 0 => {
            let style = if count > max as usize {
                theme.error
            } else if count == max as usize {
                theme.info
            } else {
                theme.muted
            };
            (format!("{count}/{max}"), style)
        }
        _ => (count.to_string(), theme.muted),
    };
    let count_w = UnicodeWidthStr::width(count_label.as_str());
    let col_w = sections[0].width as usize;
    let max_title_w = col_w.saturating_sub(count_w + 5);
    let title_upper = truncate_to_width(&column.name.to_uppercase(), max_title_w);
    let title_w = UnicodeWidthStr::width(title_upper.as_str());
    let used_left = 3 + title_w; // " ● " + title
    let gap = col_w.saturating_sub(used_left + count_w + 1);

    let header_line = Line::from(vec![
        Span::raw(" "),
        Span::styled("●", dot_style),
        Span::raw(" "),
        Span::styled(
            title_upper,
            if is_focused {
                theme.text.add_modifier(Modifier::BOLD)
            } else {
                theme.table_header
            },
        ),
        Span::raw(" ".repeat(gap)),
        Span::styled(count_label, count_style),
        Span::raw(" "),
    ]);
    frame.render_widget(Paragraph::new(header_line), sections[0]);

    frame.render_widget(
        Paragraph::new(Span::styled(
            "─".repeat(usize::from(sections[1].width)),
            theme.border,
        )),
        sections[1],
    );

    let cards_area = sections[2];
    if cards_area.height == 0 || cards_area.width < 4 {
        return;
    }

    if card_indices.is_empty() {
        let empty_y =
            cards_area.y + (cards_area.height / 3).min(cards_area.height.saturating_sub(1));
        let empty_rect = Rect {
            x: cards_area.x,
            y: empty_y,
            width: cards_area.width,
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width("  (no issues)", cards_area.width as usize),
                theme.muted,
            ))),
            empty_rect,
        );
        return;
    }

    let mut cur_y = cards_area.y;
    let max_y = cards_area.y.saturating_add(cards_area.height);

    for (pos, &issue_idx) in card_indices
        .iter()
        .enumerate()
        .skip(start_card)
        .take(end_card.saturating_sub(start_card))
    {
        let Some(issue) = all_issues.get(issue_idx) else {
            continue;
        };
        let is_selected = is_focused && pos == selected_pos;
        let desired_h = if is_selected {
            SELECTED_CARD_HEIGHT
        } else {
            CARD_HEIGHT
        };
        let remaining = max_y.saturating_sub(cur_y);
        if remaining < 4 {
            break;
        }
        let card_h = desired_h.min(remaining);
        let card_rect = Rect {
            x: cards_area.x,
            y: cur_y,
            width: cards_area.width,
            height: card_h,
        };
        render_board_card(
            frame,
            card_rect,
            issue,
            is_selected,
            col_idx > 0,
            col_idx + 1 < total_cols,
            now_unix_secs,
            theme,
        );
        cur_y = cur_y.saturating_add(card_h);
        // Add a single blank row spacer between cards when there is room.
        if cur_y < max_y {
            cur_y = cur_y.saturating_add(1);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_board_card(
    frame: &mut Frame<'_>,
    area: Rect,
    issue: &Issue,
    is_selected: bool,
    can_move_left: bool,
    can_move_right: bool,
    now_unix_secs: i64,
    theme: &Theme,
) {
    let border_style = if is_selected {
        theme.border_focused
    } else {
        theme.border
    };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style);
    if is_selected && theme.has_explicit_bg() {
        block = block.style(theme.surface);
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 4 || inner.height == 0 {
        return;
    }

    let inner_w = inner.width as usize;
    let content_w = inner_w.saturating_sub(2).max(1);
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(usize::from(inner.height));

    // Line 1: `<type_glyph> <KEY>` (left) and `<pri_glyph> <age>` (right).
    let type_glyph = issue_type_glyph(&issue.issue_type);
    let type_style = theme.issue_type_style(&issue.issue_type);
    let pri_glyph = priority_compact_glyph(issue.priority.as_deref());
    let pri_style = theme.priority_style(issue.priority.as_deref());
    let age = format_relative_time(issue.updated.as_deref(), now_unix_secs);
    let right_w = UnicodeWidthStr::width(pri_glyph) + 1 + UnicodeWidthStr::width(age.as_str());
    let max_key_w = content_w.saturating_sub(right_w + 3).max(4);
    let key_text = truncate_to_width(&issue.key, max_key_w);
    let left_w = UnicodeWidthStr::width(type_glyph) + 1 + UnicodeWidthStr::width(key_text.as_str());
    let gap1 = content_w.saturating_sub(left_w + right_w);

    let key_style = if is_selected {
        theme.accent
    } else {
        theme.text.add_modifier(Modifier::BOLD)
    };
    lines.push(Line::from(vec![
        Span::raw(" "),
        Span::styled(type_glyph, type_style),
        Span::raw(" "),
        Span::styled(key_text, key_style),
        Span::raw(" ".repeat(gap1)),
        Span::styled(pri_glyph, pri_style),
        Span::raw(" "),
        Span::styled(age, theme.muted),
        Span::raw(" "),
    ]));

    // Lines 2-3: Summary wrapped across up to 2 lines cleanly at grapheme/word boundaries.
    let summary_lines = wrap_card_summary(&issue.summary, content_w, 2);
    let summary_style = if is_selected {
        theme.text.add_modifier(Modifier::BOLD)
    } else {
        theme.text
    };
    for sline in summary_lines {
        if lines.len() >= usize::from(inner.height) {
            break;
        }
        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(sline, summary_style),
        ]));
    }

    // Line 4: `@assignee` (left) and `img:N cmt:M` (right).
    if lines.len() < usize::from(inner.height) {
        let assignee_label = issue
            .assignee
            .as_ref()
            .map(|u| format!("@{}", u.short_handle()))
            .unwrap_or_else(|| "Unassigned".to_string());
        let assignee_style = if issue.assignee.is_some() {
            theme.mention
        } else {
            theme.muted
        };

        let mut meta_parts = Vec::new();
        if issue.image_count > 0 {
            meta_parts.push(format!("img:{}", issue.image_count));
        }
        meta_parts.push(format!("cmt:{}", issue.comment_count));
        let meta_text = meta_parts.join(" ");
        let meta_w = UnicodeWidthStr::width(meta_text.as_str());
        let max_assignee_w = content_w.saturating_sub(meta_w + 1).max(3);
        let assignee_clipped = truncate_to_width(&assignee_label, max_assignee_w);
        let a_w = UnicodeWidthStr::width(assignee_clipped.as_str());
        let gap4 = content_w.saturating_sub(a_w + meta_w);

        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(assignee_clipped, assignee_style),
            Span::raw(" ".repeat(gap4)),
            Span::styled(meta_text, theme.muted),
            Span::raw(" "),
        ]));
    }

    // Line 5 (selected focused card only): `◀ H move  Enter open  move L ▶`
    if is_selected && lines.len() < usize::from(inner.height) {
        let hint_line =
            build_selected_card_hint_line(content_w, can_move_left, can_move_right, theme);
        lines.push(hint_line);
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn build_selected_card_hint_line(
    content_w: usize,
    can_move_left: bool,
    can_move_right: bool,
    theme: &Theme,
) -> Line<'static> {
    let full = "◀ H move  Enter open  move L ▶";
    let compact = "◀ H  Enter  L ▶";

    if UnicodeWidthStr::width(full) <= content_w {
        let pad = (content_w.saturating_sub(UnicodeWidthStr::width(full))) / 2;
        let left_style = if can_move_left {
            theme.keycap
        } else {
            theme.muted
        };
        let right_style = if can_move_right {
            theme.keycap
        } else {
            theme.muted
        };
        Line::from(vec![
            Span::raw(" ".repeat(1 + pad)),
            Span::styled("◀ H", left_style),
            Span::styled(" move  ", theme.muted),
            Span::styled("Enter", theme.keycap),
            Span::styled(" open  ", theme.muted),
            Span::styled("move ", theme.muted),
            Span::styled("L ▶", right_style),
        ])
    } else if UnicodeWidthStr::width(compact) <= content_w {
        let pad = (content_w.saturating_sub(UnicodeWidthStr::width(compact))) / 2;
        Line::from(vec![
            Span::raw(" ".repeat(1 + pad)),
            Span::styled(
                "◀ H",
                if can_move_left {
                    theme.keycap
                } else {
                    theme.muted
                },
            ),
            Span::raw("  "),
            Span::styled("Enter", theme.keycap),
            Span::raw("  "),
            Span::styled(
                "L ▶",
                if can_move_right {
                    theme.keycap
                } else {
                    theme.muted
                },
            ),
        ])
    } else {
        Line::from(vec![
            Span::raw(" "),
            Span::styled(
                truncate_to_width("H/L move · Enter", content_w),
                theme.muted,
            ),
        ])
    }
}

/// Computes the inclusive-start, exclusive-end card slice visible in a column viewport
/// while guaranteeing `selected_pos` stays completely visible.
fn compute_visible_card_window(
    total_cards: usize,
    selected_pos: usize,
    is_focused: bool,
    viewport_height: u16,
) -> (usize, usize) {
    if total_cards == 0 || viewport_height < 4 {
        return (0, 0);
    }
    let selected = selected_pos.min(total_cards - 1);

    let card_slot_height = |idx: usize| -> u16 {
        let base = if is_focused && idx == selected {
            SELECTED_CARD_HEIGHT
        } else {
            CARD_HEIGHT
        };
        base + 1 // +1 spacer row between cards
    };

    // Start from 0 and advance start_idx until `selected` fits within `viewport_height`.
    let mut start = 0_usize;
    while start < selected {
        let needed: u16 = (start..=selected)
            .map(|i| {
                if i == selected {
                    if is_focused {
                        SELECTED_CARD_HEIGHT
                    } else {
                        CARD_HEIGHT
                    }
                } else {
                    card_slot_height(i)
                }
            })
            .sum();
        if needed <= viewport_height {
            break;
        }
        start += 1;
    }

    let mut used = 0_u16;
    let mut end = start;
    while end < total_cards {
        let h = if is_focused && end == selected {
            SELECTED_CARD_HEIGHT
        } else {
            CARD_HEIGHT
        };
        if end > start && used + h > viewport_height {
            break;
        }
        used = used.saturating_add(h).saturating_add(1);
        end += 1;
        if used >= viewport_height {
            break;
        }
    }

    (start, end.max(start + 1).min(total_cards))
}

/// Wraps a card summary across up to `max_lines` lines with grapheme-safe width limits.
fn wrap_card_summary(summary: &str, max_width: usize, max_lines: usize) -> Vec<String> {
    if max_lines == 0 || max_width == 0 {
        return Vec::new();
    }
    let clean = summary.replace(['\r', '\n'], " ");
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return vec![String::new(); max_lines];
    }

    let mut lines: Vec<String> = Vec::with_capacity(max_lines);
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    let mut idx = 0_usize;

    while idx < words.len() && lines.len() < max_lines {
        let is_last_line = lines.len() + 1 == max_lines;
        if is_last_line {
            let rest = words[idx..].join(" ");
            lines.push(truncate_to_width(&rest, max_width));
            break;
        }

        let mut line = String::new();
        let mut line_w = 0_usize;
        while idx < words.len() {
            let word = words[idx];
            let word_w = UnicodeWidthStr::width(word);
            if line.is_empty() {
                if word_w <= max_width {
                    line.push_str(word);
                    line_w = word_w;
                    idx += 1;
                } else {
                    // Single word exceeds line width: break on grapheme boundary.
                    let mut chunk = String::new();
                    let mut chunk_w = 0_usize;
                    for g in word.graphemes(true) {
                        let gw = UnicodeWidthStr::width(g);
                        if chunk_w + gw > max_width {
                            break;
                        }
                        chunk.push_str(g);
                        chunk_w += gw;
                    }
                    lines.push(chunk);
                    idx += 1;
                    line.clear();
                    break;
                }
            } else if line_w + 1 + word_w <= max_width {
                line.push(' ');
                line.push_str(word);
                line_w += 1 + word_w;
                idx += 1;
            } else {
                break;
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }

    while lines.len() < max_lines {
        lines.push(String::new());
    }
    lines
}

/// Compact single-character priority icon for Kanban cards (`▲`, `═`, `▼`).
fn priority_compact_glyph(priority: Option<&str>) -> &'static str {
    match priority.unwrap_or_default().to_ascii_lowercase().as_str() {
        "highest" | "blocker" | "critical" | "high" => "▲",
        "medium" | "normal" => "═",
        "low" | "lowest" | "minor" => "▼",
        _ => "·",
    }
}

/// Renders the centered Agile Board Picker overlay modal (`B` / `:board` when `board_id` is absent, or `b` on Board).
pub fn render_board_picker_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &BoardPickerOverlay,
    theme: &Theme,
) {
    if area.width < 26 || area.height < 9 {
        return;
    }

    let modal_area = centered_modal_rect(area, 76, 20, 36, 10);
    clear_modal_area(frame, modal_area, theme);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title_top(
            Line::from(Span::styled(" Select Jira Agile Board ", theme.accent)).left_aligned(),
        )
        .title_top(Line::from(Span::styled(" Esc close ", theme.muted)).right_aligned());
    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    if inner.width < 10 || inner.height < 4 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };

    match &overlay.step {
        BoardPickerStep::Loading => {
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled("Fetching Agile boards from Jira…", theme.info)),
                Line::raw(""),
                Line::from(Span::styled("GET /rest/agile/1.0/board", theme.muted)),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        BoardPickerStep::LoadError(err) => {
            let max_w = padded.width as usize;
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(&format!("Failed to load boards: {err}"), max_w),
                    theme.error,
                )),
                Line::raw(""),
                Line::from(vec![
                    Span::styled("r", theme.keycap),
                    Span::styled(" retry  ·  ", theme.muted),
                    Span::styled("Esc", theme.keycap),
                    Span::styled(" close", theme.muted),
                ]),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        BoardPickerStep::Pick(picker) => {
            let chunks = Layout::vertical([
                Constraint::Length(1), // Fuzzy filter input
                Constraint::Length(1), // Divider
                Constraint::Min(2),    // Board rows
                Constraint::Length(1), // Divider
                Constraint::Length(1), // Tip
            ])
            .split(padded);

            let max_q = chunks[0].width.saturating_sub(10) as usize;
            let text_style = theme.text.add_modifier(Modifier::BOLD);
            let mut query_spans = vec![Span::styled("Filter: ", theme.accent)];
            let (input_spans, _) =
                text_input_spans(&picker.query, max_q, text_style, text_style, text_style);
            query_spans.extend(input_spans);
            frame.render_widget(Paragraph::new(Line::from(query_spans)), chunks[0]);

            let rule = "─".repeat(usize::from(chunks[1].width));
            frame.render_widget(
                Paragraph::new(Span::styled(rule.clone(), theme.border)),
                chunks[1],
            );

            let list_h = usize::from(chunks[2].height);
            let total_matches = picker.filtered_indices.len();
            if total_matches == 0 {
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        "No boards matched your filter.",
                        theme.muted,
                    ))),
                    chunks[2],
                );
            } else {
                let start = picker.selected.saturating_sub(list_h.saturating_sub(1));
                let row_w = chunks[2].width as usize;
                let mut rows = Vec::with_capacity(list_h);

                for (pos, &board_idx) in picker
                    .filtered_indices
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(list_h)
                {
                    let Some(board) = overlay.boards.get(board_idx) else {
                        continue;
                    };
                    let is_sel = pos == picker.selected;
                    let marker = if is_sel { "▸ " } else { "  " };
                    let id_col = format!("#{:<4}", board.id);
                    let type_col = if board.board_type.is_empty() {
                        "board".to_string()
                    } else {
                        board.board_type.clone()
                    };
                    let proj_col = board.project_key.as_deref().unwrap_or("-");
                    let right_meta = format!("{proj_col} · {type_col}");
                    let right_w = UnicodeWidthStr::width(right_meta.as_str());
                    let id_w = UnicodeWidthStr::width(id_col.as_str());
                    let name_w = row_w.saturating_sub(2 + id_w + 1 + right_w + 2).max(8);
                    let name_text = fit_to_width(&board.name, name_w);

                    let row_style = if is_sel {
                        theme.selected_row
                    } else {
                        theme.text
                    };
                    let line = Line::from(vec![
                        Span::styled(marker, if is_sel { theme.accent } else { theme.muted }),
                        Span::styled(id_col, if is_sel { row_style } else { theme.muted }),
                        Span::styled(" ", row_style),
                        Span::styled(name_text, row_style),
                        Span::styled("  ", row_style),
                        Span::styled(right_meta, if is_sel { row_style } else { theme.info }),
                    ]);
                    rows.push(if is_sel {
                        line.style(theme.selected_row)
                    } else {
                        line
                    });
                }
                frame.render_widget(Paragraph::new(rows), chunks[2]);
            }

            frame.render_widget(Paragraph::new(Span::styled(rule, theme.border)), chunks[3]);

            let tip = Line::from(vec![
                Span::styled("Tip: ", theme.muted),
                Span::styled("set ", theme.muted),
                Span::styled("board_id = <id>", theme.keycap),
                Span::styled(" in [profiles.<name>] to open directly", theme.muted),
            ]);
            frame.render_widget(Paragraph::new(tip), chunks[4]);
        }
    }
}
