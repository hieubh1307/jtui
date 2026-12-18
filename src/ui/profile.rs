//! Header profile chip helper, profile switcher picker overlay, and in-app "Add profile" form UI.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::app::{
    Action, AddProfileField, AddProfileFormState, App, KeyContext, ProfileOverlay,
    ProfilePickerState, ProfileTestStatus, TokenSourceKind,
};
use crate::config::{AuthMode, DeploymentMode, extract_host};
use crate::doc::links::escape_control_chars;
use crate::ui::layout::{clear_modal_area, fit_to_width, text_input_spans, truncate_to_width};
use crate::ui::palette::centered_modal_rect;
use crate::ui::theme::Theme;

/// Inputs for [`render_screen_header`] describing the brand badge, breadcrumbs, and right hints.
pub struct ScreenHeaderSpec<'a> {
    /// Brand badge label rendered on the far left (e.g. `" JIRA "` or `" JIRA-BOARD "`).
    pub brand_badge: &'a str,
    /// Ordered breadcrumb spans rendered after the profile chip.
    pub breadcrumb_spans: Vec<Span<'a>>,
    /// Prioritized right-side hint strings from richest to most compact.
    pub right_candidates: &'a [String],
    /// Whether the right-side hint text uses accent styling (e.g. when Command Palette is active).
    pub right_accent: bool,
}

/// Renders a single-line screen header containing the brand badge, always-visible active profile
/// chip (`⇄ <name>`, optionally with truncated host when room permits — never truncating `<name>`),
/// breadcrumb trail, and prioritized right-side hint area.
pub fn render_screen_header(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    spec: ScreenHeaderSpec<'_>,
    theme: &Theme,
) {
    let ScreenHeaderSpec {
        brand_badge,
        breadcrumb_spans,
        right_candidates,
        right_accent,
    } = spec;
    if area.width == 0 || area.height == 0 {
        return;
    }

    let total_width = usize::from(area.width);
    let safe_profile = escape_control_chars(&app.profile_name);
    let chip_name = format!("⇄ {safe_profile}");
    let host = extract_host(&app.base_url).map(|h| escape_control_chars(&h));

    let prefix_spans = vec![
        Span::raw(" "),
        Span::styled(brand_badge, theme.brand_badge),
        Span::raw("  "),
        Span::styled(chip_name, theme.accent.add_modifier(Modifier::BOLD)),
    ];
    let prefix_w: usize = prefix_spans
        .iter()
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum();
    let crumb_w: usize = breadcrumb_spans
        .iter()
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum();

    // Pick the richest right-hand hint candidate that fits alongside the prefix + breadcrumb.
    let mut chosen_right: Option<&str> = None;
    for candidate in right_candidates {
        let rw = UnicodeWidthStr::width(candidate.as_str());
        if prefix_w + crumb_w + 2 + rw <= total_width {
            chosen_right = Some(candidate.as_str());
            break;
        }
    }
    let right_w = chosen_right.map_or(0, UnicodeWidthStr::width);

    // If spare width remains, append ` · <host>` (truncated if needed, never truncating the profile name).
    let spare_for_host =
        total_width.saturating_sub(prefix_w + crumb_w + if right_w > 0 { right_w + 2 } else { 0 });
    let host_span = host.and_then(|h| {
        const SEP: &str = " · ";
        const MIN_HOST_COLS: usize = 7;
        let sep_w = UnicodeWidthStr::width(SEP);
        if spare_for_host >= sep_w + MIN_HOST_COLS {
            let max_host = spare_for_host - sep_w;
            let fitted = truncate_to_width(&h, max_host);
            Some(Span::styled(format!("{SEP}{fitted}"), theme.muted))
        } else {
            None
        }
    });

    let mut line_spans = prefix_spans;
    if let Some(hs) = host_span {
        line_spans.push(hs);
    }

    let left_before_crumb_w: usize = line_spans
        .iter()
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum();

    // Append breadcrumb spans, truncating only the breadcrumb tail on very narrow terminals so the
    // active profile chip is never clipped.
    let crumb_budget =
        total_width.saturating_sub(left_before_crumb_w + if right_w > 0 { right_w + 1 } else { 0 });
    if crumb_w <= crumb_budget {
        line_spans.extend(breadcrumb_spans);
    } else if crumb_budget > 0 {
        let mut remaining = crumb_budget;
        for span in breadcrumb_spans {
            if remaining == 0 {
                break;
            }
            let sw = UnicodeWidthStr::width(span.content.as_ref());
            if sw <= remaining {
                remaining -= sw;
                line_spans.push(span);
            } else {
                let clipped = truncate_to_width(span.content.as_ref(), remaining);
                if !clipped.is_empty() {
                    line_spans.push(Span::styled(clipped, span.style));
                }
                break;
            }
        }
    }

    let left_w: usize = line_spans
        .iter()
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum();
    if let Some(right_text) = chosen_right
        && left_w + right_w < total_width
    {
        line_spans.push(Span::raw(" ".repeat(total_width - left_w - right_w)));
        line_spans.push(Span::styled(
            right_text.to_string(),
            if right_accent {
                theme.accent
            } else {
                theme.muted
            },
        ));
    }

    frame.render_widget(Paragraph::new(Line::from(line_spans)), area);
}

/// Returns the active key label bound to [`Action::ProfileSwitch`] for header hints.
#[must_use]
pub fn profile_switch_key_label(app: &App, context: KeyContext) -> String {
    app.keymap
        .key_for_with_cmd(context, Action::ProfileSwitch, app.show_cmd_p_hint)
        .unwrap_or_else(|| "P".to_string())
}

/// Renders the active [`ProfileOverlay`] (either the profile switcher picker or the "Add profile" form).
pub fn render_profile_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &ProfileOverlay,
    spinner_frame: &str,
    theme: &Theme,
) {
    match overlay {
        ProfileOverlay::Picker(picker) => {
            render_profile_picker_overlay(frame, area, picker, spinner_frame, theme);
        }
        ProfileOverlay::AddForm(form) => {
            render_add_profile_overlay(frame, area, form, spinner_frame, theme);
        }
    }
}

/// Renders the centered profile switcher modal (`P` / `:profile`).
pub fn render_profile_picker_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    picker: &ProfilePickerState,
    spinner_frame: &str,
    theme: &Theme,
) {
    if area.width < 28 || area.height < 10 {
        return;
    }

    let modal_area = centered_modal_rect(area, 88, 22, 42, 11);
    clear_modal_area(frame, modal_area, theme);

    let count = picker.items.len();
    let count_word = if count == 1 { "profile" } else { "profiles" };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title_top(Line::from(Span::styled(" Switch Profile ", theme.accent)).left_aligned())
        .title_top(
            Line::from(Span::styled(
                format!(" {count} {count_word} · Esc close "),
                theme.muted,
            ))
            .right_aligned(),
        );

    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    if inner.width < 16 || inner.height < 6 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };
    let width = usize::from(padded.width);

    let status_rows: u16 = if picker.connecting_to.is_some() {
        1
    } else if let Some(err) = &picker.error {
        let safe_len = UnicodeWidthStr::width(escape_control_chars(err).as_str()) + 2;
        if width > 0 && safe_len > width { 2 } else { 1 }
    } else {
        0
    };

    let sections = Layout::vertical([
        Constraint::Length(1),           // Filter input bar
        Constraint::Length(1),           // Divider
        Constraint::Min(2),              // Profile list + "＋ Add profile…"
        Constraint::Length(status_rows), // Optional connecting spinner or error
        Constraint::Length(1),           // Divider
        Constraint::Length(1),           // Action hints
    ])
    .split(padded);

    // Filter bar
    let filter_line = if picker.filtering {
        let text_style = theme.text.add_modifier(Modifier::BOLD);
        let mut spans = vec![Span::styled("/ ", theme.accent)];
        let (input_spans, _) = text_input_spans(
            &picker.query,
            width.saturating_sub(2),
            text_style,
            text_style,
            text_style,
        );
        spans.extend(input_spans);
        Line::from(spans)
    } else {
        Line::from(vec![
            Span::styled("/ ", theme.muted),
            Span::styled(
                truncate_to_width("Type to filter profiles…", width.saturating_sub(2)),
                theme.muted,
            ),
        ])
    };
    frame.render_widget(Paragraph::new(filter_line), sections[0]);

    let rule = "─".repeat(width);
    frame.render_widget(
        Paragraph::new(Span::styled(rule.clone(), theme.border)),
        sections[1],
    );

    render_profile_rows(frame, sections[2], picker, width, theme);

    if status_rows > 0 {
        if let Some(target) = &picker.connecting_to {
            let safe_target = escape_control_chars(target);
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    truncate_to_width(
                        &format!("{spinner_frame} Connecting to {safe_target}…"),
                        width,
                    ),
                    theme.info,
                ))),
                sections[3],
            );
        } else if let Some(err) = &picker.error {
            let safe_err = escape_control_chars(err);
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    format!("✗ {safe_err}"),
                    theme.error,
                )))
                .wrap(Wrap { trim: false }),
                sections[3],
            );
        }
    }

    frame.render_widget(
        Paragraph::new(Span::styled(rule, theme.border)),
        sections[4],
    );

    let hints = if picker.connecting_to.is_some() {
        Line::from(vec![
            Span::styled("Esc", theme.keycap),
            Span::styled(" cancel switch", theme.muted),
        ])
    } else {
        Line::from(vec![
            Span::styled("j/k", theme.keycap),
            Span::styled(" move  ", theme.muted),
            Span::styled("Enter", theme.keycap),
            Span::styled(" switch  ", theme.muted),
            Span::styled("d", theme.keycap),
            Span::styled(" default  ", theme.muted),
            Span::styled("a", theme.keycap),
            Span::styled(" add  ", theme.muted),
            Span::styled("/", theme.keycap),
            Span::styled(" filter  ", theme.muted),
            Span::styled("Esc", theme.keycap),
            Span::styled(" close", theme.muted),
        ])
    };
    frame.render_widget(Paragraph::new(hints), sections[5]);
}

fn render_profile_rows(
    frame: &mut Frame<'_>,
    area: Rect,
    picker: &ProfilePickerState,
    width: usize,
    theme: &Theme,
) {
    let list_rows = usize::from(area.height);
    if list_rows == 0 {
        return;
    }

    let total = picker.total_rows();
    let scroll = window_start(picker.selected, total, list_rows);

    let max_name_len = picker
        .items
        .iter()
        .map(|i| UnicodeWidthStr::width(i.name.as_str()))
        .max()
        .unwrap_or(6)
        .clamp(6, 20);
    let show_project = width >= 58;
    let dep_w = 6_usize;
    let proj_w = if show_project { 8_usize } else { 0_usize };
    let default_w = 9_usize; // " [default]"

    let mut lines = Vec::with_capacity(list_rows);
    for row_idx in scroll..(scroll + list_rows).min(total) {
        let is_sel = row_idx == picker.selected;
        if row_idx == picker.filtered_indices.len() {
            let marker = if is_sel { "▸ " } else { "  " };
            let label = "＋ Add profile…";
            let style = if is_sel {
                theme.selected_row.add_modifier(Modifier::BOLD)
            } else {
                theme.accent
            };
            let pad = width.saturating_sub(2 + UnicodeWidthStr::width(label));
            lines.push(Line::from(vec![
                Span::styled(marker, if is_sel { theme.accent } else { theme.muted }),
                Span::styled(label, style),
                Span::styled(
                    " ".repeat(pad),
                    if is_sel {
                        theme.selected_row
                    } else {
                        theme.surface
                    },
                ),
            ]));
            continue;
        }

        let item_idx = picker.filtered_indices[row_idx];
        let Some(item) = picker.items.get(item_idx) else {
            continue;
        };

        let marker = if is_sel { "▸ " } else { "  " };
        let active_dot = if item.is_active { "● " } else { "  " };
        let safe_name = escape_control_chars(&item.name);
        let name_cell = fit_to_width(&safe_name, max_name_len);
        let dep_cell = fit_to_width(item.deployment_badge(), dep_w);
        let default_cell = if item.is_default {
            " default "
        } else {
            "         "
        };

        let fixed_w = 2
            + 2
            + max_name_len
            + 2
            + dep_w
            + 2
            + proj_w
            + if show_project { 2 } else { 0 }
            + default_w;
        let host_w = width.saturating_sub(fixed_w);
        let safe_host = escape_control_chars(&item.host);
        let host_cell = if host_w >= 4 {
            fit_to_width(&safe_host, host_w)
        } else {
            String::new()
        };

        let row_bg = if is_sel {
            theme.selected_row
        } else {
            theme.surface
        };
        let name_style = if is_sel {
            theme.selected_row.add_modifier(Modifier::BOLD)
        } else if item.is_active {
            theme.accent.add_modifier(Modifier::BOLD)
        } else {
            theme.text
        };
        let dot_style = if item.is_active {
            if is_sel {
                theme.selected_row.add_modifier(Modifier::BOLD)
            } else {
                theme.success
            }
        } else {
            row_bg
        };
        let meta_style = if is_sel {
            theme.selected_row
        } else {
            theme.muted
        };
        let def_style = if item.is_default {
            if is_sel {
                theme.selected_row.add_modifier(Modifier::BOLD)
            } else {
                theme.info
            }
        } else {
            row_bg
        };

        let mut spans = vec![
            Span::styled(marker, if is_sel { theme.accent } else { theme.muted }),
            Span::styled(active_dot, dot_style),
            Span::styled(name_cell, name_style),
            Span::styled("  ", row_bg),
            Span::styled(dep_cell, meta_style),
            Span::styled("  ", row_bg),
        ];
        if !host_cell.is_empty() {
            spans.push(Span::styled(host_cell, meta_style));
        }
        if show_project {
            let proj_text = item.default_project.as_deref().unwrap_or("—");
            spans.push(Span::styled("  ", row_bg));
            spans.push(Span::styled(fit_to_width(proj_text, proj_w), meta_style));
        }
        spans.push(Span::styled(default_cell, def_style));

        let used_w: usize = spans
            .iter()
            .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
            .sum();
        if used_w < width {
            spans.push(Span::styled(" ".repeat(width - used_w), row_bg));
        }
        lines.push(Line::from(spans));
    }

    frame.render_widget(Paragraph::new(lines), area);
}

/// Renders the centered in-app "Add profile" modal overlay.
pub fn render_add_profile_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    form: &AddProfileFormState,
    spinner_frame: &str,
    theme: &Theme,
) {
    if area.width < 32 || area.height < 12 {
        return;
    }

    let modal_area = centered_modal_rect(area, 88, 25, 44, 14);
    clear_modal_area(frame, modal_area, theme);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title_top(Line::from(Span::styled(" Add Jira Profile ", theme.accent)).left_aligned())
        .title_top(Line::from(Span::styled(" Esc back ", theme.muted)).right_aligned());

    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    if inner.width < 20 || inner.height < 8 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };
    let width = usize::from(padded.width);

    let status_rows: u16 = if form.saving
        || form.general_error.is_some()
        || !matches!(form.test_status, ProfileTestStatus::Idle)
    {
        2
    } else {
        0
    };

    let sections = Layout::vertical([
        Constraint::Length(1),           // Security reminder line
        Constraint::Length(1),           // Divider
        Constraint::Min(4),              // Scrollable fields + action buttons
        Constraint::Length(status_rows), // Test result / saving / general error
        Constraint::Length(1),           // Divider
        Constraint::Length(1),           // Key hints
    ])
    .split(padded);

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            truncate_to_width(
                "Tokens are never saved to config.toml — only the env var name or command.",
                width,
            ),
            theme.muted,
        ))),
        sections[0],
    );

    let rule = "─".repeat(width);
    frame.render_widget(
        Paragraph::new(Span::styled(rule.clone(), theme.border)),
        sections[1],
    );

    render_add_profile_fields(frame, sections[2], form, width, theme);

    if status_rows > 0 {
        let status_line = if form.saving {
            Line::from(Span::styled(
                format!("{spinner_frame} Saving profile to config.toml…"),
                theme.info,
            ))
        } else if let Some(err) = &form.general_error {
            Line::from(Span::styled(
                format!("✗ {}", escape_control_chars(err)),
                theme.error,
            ))
        } else {
            match &form.test_status {
                ProfileTestStatus::Idle => Line::raw(""),
                ProfileTestStatus::Testing { .. } => Line::from(Span::styled(
                    format!("{spinner_frame} Testing connection (serverInfo + myself)…"),
                    theme.info,
                )),
                ProfileTestStatus::Passed { summary } => Line::from(Span::styled(
                    format!("✓ {}", escape_control_chars(summary)),
                    theme.success,
                )),
                ProfileTestStatus::Failed { message } => Line::from(Span::styled(
                    format!("✗ {}", escape_control_chars(message)),
                    theme.error,
                )),
            }
        };
        frame.render_widget(
            Paragraph::new(status_line).wrap(Wrap { trim: false }),
            sections[3],
        );
    }

    frame.render_widget(
        Paragraph::new(Span::styled(rule, theme.border)),
        sections[4],
    );

    let hints = Line::from(vec![
        Span::styled("Tab", theme.keycap),
        Span::styled(" next  ", theme.muted),
        Span::styled("Space", theme.keycap),
        Span::styled(" toggle  ", theme.muted),
        Span::styled("Ctrl+T", theme.keycap),
        Span::styled(" test  ", theme.muted),
        Span::styled("Ctrl+S", theme.keycap),
        Span::styled(" save  ", theme.muted),
        Span::styled("Esc", theme.keycap),
        Span::styled(" back", theme.muted),
    ]);
    frame.render_widget(Paragraph::new(hints), sections[5]);
}

fn render_add_profile_fields(
    frame: &mut Frame<'_>,
    area: Rect,
    form: &AddProfileFormState,
    width: usize,
    theme: &Theme,
) {
    let viewport_rows = usize::from(area.height);
    if viewport_rows == 0 {
        return;
    }

    let label_w = if width >= 54 { 18_usize } else { 13_usize };
    let value_w = width.saturating_sub(label_w + 2).max(10);

    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut focused_line_idx = 0_usize;

    let push_text_field = |lines: &mut Vec<Line<'static>>,
                           focused_line_idx: &mut usize,
                           field: AddProfileField,
                           label: &str,
                           input: &crate::app::TextInput,
                           placeholder: &str| {
        let is_focused = form.focused == field;
        if is_focused {
            *focused_line_idx = lines.len();
        }
        let pointer = if is_focused { "▸ " } else { "  " };
        let label_style = if is_focused {
            theme.accent.add_modifier(Modifier::BOLD)
        } else {
            theme.muted
        };
        let mut spans = vec![
            Span::styled(
                pointer.to_string(),
                if is_focused {
                    theme.accent
                } else {
                    theme.muted
                },
            ),
            Span::styled(fit_to_width(label, label_w), label_style),
        ];

        if is_focused {
            if input.is_empty() {
                spans.push(Span::styled("█".to_string(), theme.accent));
                if value_w > 2 {
                    spans.push(Span::styled(
                        format!(" {}", truncate_to_width(placeholder, value_w - 2)),
                        theme.muted,
                    ));
                }
            } else {
                let text_style = theme.text.add_modifier(Modifier::BOLD);
                let (input_spans, _) =
                    text_input_spans(input, value_w, text_style, text_style, text_style);
                spans.extend(
                    input_spans
                        .into_iter()
                        .map(|s| Span::styled(s.content.into_owned(), s.style)),
                );
            }
        } else if input.is_empty() {
            spans.push(Span::styled(
                truncate_to_width(placeholder, value_w),
                theme.muted,
            ));
        } else {
            spans.push(Span::styled(
                truncate_to_width(&escape_control_chars(input.as_str()), value_w),
                theme.text,
            ));
        }
        lines.push(Line::from(spans));

        if let Some(err) = form.field_errors.get(&field) {
            let indent = " ".repeat(label_w + 2);
            lines.push(Line::from(Span::styled(
                format!(
                    "{indent}✗ {}",
                    truncate_to_width(&escape_control_chars(err), value_w.saturating_sub(2))
                ),
                theme.error,
            )));
        }
    };

    let push_toggle_field = |lines: &mut Vec<Line<'static>>,
                             focused_line_idx: &mut usize,
                             field: AddProfileField,
                             label: &str,
                             opt_a: &str,
                             opt_b: &str,
                             first_selected: bool| {
        let is_focused = form.focused == field;
        if is_focused {
            *focused_line_idx = lines.len();
        }
        let pointer = if is_focused { "▸ " } else { "  " };
        let label_style = if is_focused {
            theme.accent.add_modifier(Modifier::BOLD)
        } else {
            theme.muted
        };
        let active_style = if is_focused {
            theme.accent.add_modifier(Modifier::BOLD)
        } else {
            theme.text.add_modifier(Modifier::BOLD)
        };
        let a_mark = if first_selected { "(●) " } else { "( ) " };
        let b_mark = if !first_selected { "(●) " } else { "( ) " };

        lines.push(Line::from(vec![
            Span::styled(
                pointer.to_string(),
                if is_focused {
                    theme.accent
                } else {
                    theme.muted
                },
            ),
            Span::styled(fit_to_width(label, label_w), label_style),
            Span::styled(
                format!("{a_mark}{opt_a}"),
                if first_selected {
                    active_style
                } else {
                    theme.muted
                },
            ),
            Span::raw("   "),
            Span::styled(
                format!("{b_mark}{opt_b}"),
                if !first_selected {
                    active_style
                } else {
                    theme.muted
                },
            ),
        ]));
    };

    push_text_field(
        &mut lines,
        &mut focused_line_idx,
        AddProfileField::Name,
        "Name *",
        &form.name,
        "e.g. work, staging-eu ([a-z0-9_-])",
    );
    push_toggle_field(
        &mut lines,
        &mut focused_line_idx,
        AddProfileField::Deployment,
        "Deployment",
        "Cloud",
        "Data Center",
        matches!(form.deployment, DeploymentMode::Cloud),
    );
    push_text_field(
        &mut lines,
        &mut focused_line_idx,
        AddProfileField::BaseUrl,
        "Base URL *",
        &form.base_url,
        if matches!(form.deployment, DeploymentMode::Cloud) {
            "https://your-site.atlassian.net"
        } else {
            "https://jira.example.internal"
        },
    );
    push_toggle_field(
        &mut lines,
        &mut focused_line_idx,
        AddProfileField::Auth,
        "Auth",
        "Basic",
        "Bearer PAT",
        matches!(form.auth, AuthMode::Basic),
    );
    if form.shows_email() {
        let email_label = if matches!(form.deployment, DeploymentMode::Cloud) {
            "Email *"
        } else {
            "Username *"
        };
        push_text_field(
            &mut lines,
            &mut focused_line_idx,
            AddProfileField::Email,
            email_label,
            &form.email,
            "alice@example.com",
        );
    }
    push_toggle_field(
        &mut lines,
        &mut focused_line_idx,
        AddProfileField::TokenSource,
        "Token source",
        "Env var",
        "Command",
        matches!(form.token_source, TokenSourceKind::EnvVar),
    );
    match form.token_source {
        TokenSourceKind::EnvVar => {
            push_text_field(
                &mut lines,
                &mut focused_line_idx,
                AddProfileField::TokenValue,
                "Token env var *",
                &form.token_env,
                "JIRA_API_TOKEN",
            );
        }
        TokenSourceKind::Command => {
            push_text_field(
                &mut lines,
                &mut focused_line_idx,
                AddProfileField::TokenValue,
                "Token command *",
                &form.token_command,
                "security find-generic-password -s jtui -w",
            );
        }
    }
    push_text_field(
        &mut lines,
        &mut focused_line_idx,
        AddProfileField::DefaultProject,
        "Default project",
        &form.default_project,
        "optional, e.g. PROJ",
    );
    push_text_field(
        &mut lines,
        &mut focused_line_idx,
        AddProfileField::BoardId,
        "Board ID",
        &form.board_id,
        "optional, e.g. 42",
    );

    // Blank spacer before action buttons when height allows.
    if viewport_rows >= lines.len() + 2 {
        lines.push(Line::raw(""));
    }

    let test_focused = form.focused == AddProfileField::TestButton;
    let save_focused = form.focused == AddProfileField::SaveButton;
    if test_focused || save_focused {
        focused_line_idx = lines.len();
    }
    let test_style = if test_focused {
        theme.brand_badge
    } else {
        theme.keycap
    };
    let save_style = if save_focused {
        theme.brand_badge
    } else {
        theme.accent
    };
    lines.push(Line::from(vec![
        Span::raw("  "),
        Span::styled(" Test connection (Ctrl+T) ", test_style),
        Span::raw("   "),
        Span::styled(" Save profile (Ctrl+S) ", save_style),
    ]));

    let scroll = window_start(focused_line_idx, lines.len(), viewport_rows);
    let visible: Vec<Line<'static>> = lines.into_iter().skip(scroll).take(viewport_rows).collect();
    frame.render_widget(Paragraph::new(visible), area);
}

fn window_start(selected: usize, total: usize, viewport: usize) -> usize {
    if total <= viewport || viewport == 0 {
        return 0;
    }
    let half = viewport / 2;
    let max_start = total.saturating_sub(viewport);
    selected.saturating_sub(half).min(max_start)
}
