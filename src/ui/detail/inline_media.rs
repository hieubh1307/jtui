//! Shared scrollable rich-text layout with fixed-height inline image slots and pane geometry.
//!
//! Both `app` (lazy-load planning in `update()`) and `ui` (pure rendering in `view()`) call these
//! helpers so visible viewport windows and image cell dimensions always match exactly.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui_image::sliced::SignedPosition;
use unicode_width::UnicodeWidthStr;

use crate::app::DetailState;
use crate::app::media_state::{ImageLoadState, MediaState};
use crate::app::panels::PanelState;
use crate::cache::DetailChangeHighlight;
use crate::doc::render::{RenderedBlock, render_doc};
use crate::domain::{Comment, Issue, format_relative_time};
use crate::media::AttachmentIndex;
use crate::ui::detail::clamp_scroll;
use crate::ui::layout::truncate_to_width;
use crate::ui::theme::Theme;

/// Minimum width before Overview splits into Description (left) + Attachments/Links sidebar (right).
pub const OVERVIEW_TWO_COL_MIN_WIDTH: u16 = 115;

/// Minimum inner width before Attachments tab splits into table (left) + thumbnail pane (right).
pub const ATTACHMENTS_THUMB_MIN_WIDTH: u16 = 96;

/// Minimum inner height before Attachments tab displays a side thumbnail pane.
pub const ATTACHMENTS_THUMB_MIN_HEIGHT: u16 = 8;

/// Fixed interior canvas height (in terminal rows) reserved for each inline image block.
pub const INLINE_IMAGE_CANVAS_ROWS: u16 = 7;

/// Extra rows scrolled past the visible viewport when prefetching lazy inline images.
pub const LAZY_LOOKAHEAD_ROWS: usize = 4;

/// A laid-out inline image slot inside a vertically scrollable text document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineImageSlot {
    /// First line index of the bordered image box in [`ScrollableContent::lines`].
    pub box_start_line: usize,
    /// Total height in lines of the bordered image box (top border + canvas + caption + bottom border).
    pub box_height: u16,
    /// First line index of the image canvas interior inside the box.
    pub canvas_start_line: usize,
    /// Cell width of the image canvas interior.
    pub canvas_width: u16,
    /// Cell height of the image canvas interior.
    pub canvas_height: u16,
    /// Leading horizontal indentation (0 for description, 2 for comments).
    pub indent_cols: u16,
    /// Resolved Jira attachment ID, if the reference matched an image attachment.
    pub attachment_id: Option<String>,
    /// Display filename.
    pub filename: String,
    /// 1-based ordinal `(pos, total)` among issue image attachments, if resolved.
    pub ordinal: Option<(usize, usize)>,
}

/// Flattened scrollable text lines paired with fixed-height [`InlineImageSlot`] overlays.
#[derive(Debug, Clone, Default)]
pub struct ScrollableContent {
    /// All styled lines (including bordered image box frames and fallback status lines).
    pub lines: Vec<Line<'static>>,
    /// Positioned inline image slots for lazy loading and `SlicedImage` overlay rendering.
    pub image_slots: Vec<InlineImageSlot>,
}

impl ScrollableContent {
    /// Returns all inline image slots intersecting `[scroll, scroll + viewport_height + lookahead)`.
    #[must_use]
    pub fn visible_slots(
        &self,
        scroll: usize,
        viewport_height: usize,
        lookahead: usize,
    ) -> Vec<&InlineImageSlot> {
        let clamped_scroll = clamp_scroll(scroll, self.lines.len(), viewport_height);
        let vp_start = clamped_scroll.saturating_sub(lookahead);
        let vp_end = clamped_scroll
            .saturating_add(viewport_height)
            .saturating_add(lookahead);
        self.image_slots
            .iter()
            .filter(|slot| {
                let slot_end = slot
                    .box_start_line
                    .saturating_add(usize::from(slot.box_height));
                slot_end > vp_start && slot.box_start_line < vp_end
            })
            .collect()
    }
}

/// Computes the Detail body area below breadcrumb, tab strip, divider, and header card.
#[must_use]
pub fn detail_body_area(terminal_size: (u16, u16)) -> Rect {
    let full = Rect::new(0, 0, terminal_size.0, terminal_size.1);
    let root = Layout::vertical([Constraint::Min(8), Constraint::Length(1)]).split(full);
    let detail_chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(5),
        Constraint::Min(6),
    ])
    .split(root[0]);
    detail_chunks[4]
}

/// Computes the padded inner `(width, height)` of the Detail Overview description pane
/// using the default panel split state.
#[must_use]
pub fn overview_pane_inner_size(terminal_size: (u16, u16)) -> (u16, u16) {
    overview_pane_inner_size_with_panels(terminal_size, &PanelState::default())
}

/// Computes the padded inner `(width, height)` of the Detail Overview description pane
/// honouring the active resizable [`PanelState`].
#[must_use]
pub fn overview_pane_inner_size_with_panels(
    terminal_size: (u16, u16),
    panels: &PanelState,
) -> (u16, u16) {
    let body = detail_body_area(terminal_size);
    let desc_area = if let Some((left_w, _)) = panels.detail_split_widths(body.width) {
        Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)]).split(body)[0]
    } else {
        body
    };
    (
        desc_area.width.saturating_sub(4).max(10),
        desc_area.height.saturating_sub(2),
    )
}

/// Computes the padded inner `(width, height)` of the Detail Comments timeline pane.
#[must_use]
pub fn comments_pane_inner_size(terminal_size: (u16, u16)) -> (u16, u16) {
    let body = detail_body_area(terminal_size);
    (
        body.width.saturating_sub(4).max(12),
        body.height.saturating_sub(2),
    )
}

/// Computes the thumbnail image canvas `(width, height)` on the Attachments tab when space allows.
#[must_use]
pub fn attachments_thumbnail_canvas_size(terminal_size: (u16, u16)) -> Option<(u16, u16)> {
    let body = detail_body_area(terminal_size);
    if body.width < 14 || body.height < 4 {
        return None;
    }
    let inner = Rect {
        x: body.x + 1,
        y: body.y + 1,
        width: body.width.saturating_sub(2),
        height: body.height.saturating_sub(2),
    };
    let sections = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
    attachments_thumbnail_canvas_for_main(sections[0])
}

/// Computes the thumbnail canvas `(width, height)` from the Attachments tab main content rect.
#[must_use]
pub fn attachments_thumbnail_canvas_for_main(main_area: Rect) -> Option<(u16, u16)> {
    if main_area.width < ATTACHMENTS_THUMB_MIN_WIDTH
        || main_area.height < ATTACHMENTS_THUMB_MIN_HEIGHT
    {
        return None;
    }
    let cols = Layout::horizontal([
        Constraint::Percentage(62),
        Constraint::Length(1),
        Constraint::Percentage(38),
    ])
    .split(main_area);
    let preview_pane = cols[2];
    let inner_w = preview_pane.width.saturating_sub(4);
    // Reserve borders (2) + metadata header (2) + hint footer (1).
    let inner_h = preview_pane.height.saturating_sub(5);
    if inner_w >= 8 && inner_h >= 3 {
        Some((inner_w, inner_h))
    } else {
        None
    }
}

/// Computes the image canvas `(width, height)` inside the full-screen Image Viewer screen.
#[must_use]
pub fn image_viewer_canvas_size(terminal_size: (u16, u16)) -> (u16, u16) {
    let full = Rect::new(0, 0, terminal_size.0, terminal_size.1);
    let root = Layout::vertical([Constraint::Min(8), Constraint::Length(1)]).split(full);
    image_viewer_canvas_for_screen(root[0])
}

/// Computes the image canvas `(width, height)` from the Image Viewer screen rect.
#[must_use]
pub fn image_viewer_canvas_for_screen(screen_area: Rect) -> (u16, u16) {
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(5),
        Constraint::Length(3),
    ])
    .split(screen_area);
    let canvas_outer = chunks[1];
    let margin_x = if canvas_outer.width >= 40 { 4 } else { 2 };
    let margin_y = if canvas_outer.height >= 12 { 2 } else { 0 };
    let frame_w = canvas_outer.width.saturating_sub(margin_x);
    let frame_h = canvas_outer.height.saturating_sub(margin_y);
    let inner_w = frame_w.saturating_sub(4).max(1);
    let inner_h = frame_h.saturating_sub(2).max(1);
    (inner_w, inner_h)
}

/// Builds scrollable Overview content (description + recent comments) with inline image slots.
#[must_use]
#[allow(clippy::too_many_arguments)] // Shared layout builder mirroring view parameters cleanly.
pub fn build_scrollable_overview(
    issue: &Issue,
    comments: &[Comment],
    width: u16,
    now_unix_secs: i64,
    media: &MediaState,
    theme: &Theme,
    max_recent_comments: usize,
    change_highlight: Option<&DetailChangeHighlight>,
) -> ScrollableContent {
    let content_w = width.max(12);
    let index = AttachmentIndex::from_attachments(&issue.attachments);
    let ctx = InlineRenderCtx {
        index: &index,
        media,
        theme,
    };
    let mut out = ScrollableContent::default();
    let mut appearance_counter = 0_usize;

    if issue.description.is_empty() {
        out.lines.push(Line::from(Span::styled(
            "(No description provided.)",
            theme.muted,
        )));
    } else {
        let blocks = render_doc(&issue.description, content_w, theme);
        push_rendered_blocks(
            &blocks,
            content_w,
            0,
            &ctx,
            &mut appearance_counter,
            &mut out,
        );
    }

    let total_comments = issue.comment_count.max(comments.len());
    if total_comments > 0 || !comments.is_empty() {
        out.lines.push(Line::raw(""));
        out.lines.push(Line::from(Span::styled(
            "─".repeat(usize::from(content_w)),
            theme.border,
        )));
        let new_count = change_highlight.map_or(0, |h| h.new_comment_count);
        let mut header_spans = vec![Span::styled(
            format!("RECENT COMMENTS ({total_comments})"),
            theme.accent,
        )];
        if new_count > 0 {
            header_spans.push(Span::styled(
                format!("  ·  ● +{new_count} new"),
                theme.changed,
            ));
        }
        header_spans.push(Span::styled(
            "  ·  press 2 for full Comments tab",
            theme.muted,
        ));
        out.lines.push(Line::from(header_spans));

        if comments.is_empty() {
            out.lines.push(Line::from(Span::styled(
                "  Open Comments tab (key 2) to load comments.",
                theme.muted,
            )));
        } else {
            let start = comments.len().saturating_sub(max_recent_comments);
            let body_w = content_w.saturating_sub(2).max(10);
            for comment in &comments[start..] {
                let handle = comment
                    .author
                    .as_ref()
                    .map(|u| format!("@{}", u.short_handle()))
                    .unwrap_or_else(|| "@unknown".to_string());
                let age = format_relative_time(comment.created.as_deref(), now_unix_secs);
                let is_new = change_highlight.is_some_and(|h| h.is_new_comment(&comment.id));

                let mut c_spans = Vec::new();
                if is_new {
                    c_spans.push(Span::styled("● ", theme.changed));
                }
                c_spans.push(Span::styled(handle, theme.accent));
                c_spans.push(Span::styled(format!(" {age} ago:"), theme.muted));
                if is_new {
                    c_spans.push(Span::raw(" "));
                    c_spans.push(Span::styled(" NEW ", theme.new_badge));
                }
                out.lines.push(Line::from(c_spans));

                let blocks = render_doc(&comment.body, body_w, theme);
                let mut comment_content = ScrollableContent::default();
                push_rendered_blocks(
                    &blocks,
                    body_w,
                    2,
                    &ctx,
                    &mut appearance_counter,
                    &mut comment_content,
                );

                // Keep compact recent comments on Overview while still allowing one inline image box.
                let line_limit = if comment_content.image_slots.is_empty() {
                    4
                } else {
                    14
                };
                let base_line = out.lines.len();
                let taken_count = comment_content.lines.len().min(line_limit);
                out.lines
                    .extend(comment_content.lines.into_iter().take(taken_count));
                for mut slot in comment_content.image_slots {
                    if slot.box_start_line + usize::from(slot.box_height) <= taken_count {
                        slot.box_start_line += base_line;
                        slot.canvas_start_line += base_line;
                        out.image_slots.push(slot);
                    }
                }
            }
        }
    }

    out
}

/// Builds scrollable full Comments timeline content with inline image slots.
#[must_use]
pub fn build_scrollable_comments(
    detail: &DetailState,
    width: u16,
    now_unix_secs: i64,
    media: &MediaState,
    theme: &Theme,
) -> ScrollableContent {
    let inner_w = width.max(12);
    let comments = detail.effective_comments();
    let total = detail.effective_comment_count();
    let attachments = detail
        .issue
        .as_ref()
        .map(|i| i.attachments.as_slice())
        .unwrap_or(&[]);
    let index = AttachmentIndex::from_attachments(attachments);
    let ctx = InlineRenderCtx {
        index: &index,
        media,
        theme,
    };
    let mut out = ScrollableContent::default();
    let mut appearance_counter = 0_usize;

    if comments.is_empty() {
        if let Some(err) = detail.comments_error.as_deref().or(detail.error.as_deref()) {
            out.lines.push(Line::from(Span::styled(
                format!("✗ Failed to load comments: {err}"),
                theme.error,
            )));
            out.lines.push(Line::from(Span::styled(
                "Press r to retry · c to add a comment.",
                theme.muted,
            )));
        } else if detail.comments_loading || detail.loading {
            out.lines
                .push(Line::from(Span::styled("Loading comments…", theme.info)));
        } else {
            out.lines.push(Line::from(Span::styled(
                "No comments on this issue yet. Press c to write one.",
                theme.muted,
            )));
        }
        return out;
    }

    let highlight = detail.change_highlight();
    if highlight.new_comment_count > 0 {
        let noun = if highlight.new_comment_count == 1 {
            "comment"
        } else {
            "comments"
        };
        out.lines.push(Line::from(Span::styled(
            format!(
                "● {} new {noun} since last open",
                highlight.new_comment_count
            ),
            theme.changed,
        )));
        out.lines.push(Line::raw(""));
    }

    let body_w = inner_w.saturating_sub(2).max(10);
    for (idx, comment) in comments.iter().enumerate() {
        if idx > 0 {
            out.lines.push(Line::from(Span::styled(
                "·".repeat(usize::from(inner_w)),
                theme.border,
            )));
        }

        let (handle, display_name) = match &comment.author {
            Some(u) => (format!("@{}", u.short_handle()), u.display_name.clone()),
            None => ("@unknown".to_string(), "Unknown".to_string()),
        };
        let age = format_relative_time(comment.created.as_deref(), now_unix_secs);
        let is_new = highlight.is_new_comment(&comment.id);

        let mut header = vec![
            Span::styled("● ", if is_new { theme.changed } else { theme.accent }),
            Span::styled(handle, theme.accent),
            Span::raw(" "),
            Span::styled(
                display_name,
                theme.text.add_modifier(ratatui::style::Modifier::BOLD),
            ),
            Span::styled(format!(" · {age} ago"), theme.muted),
        ];
        if is_new {
            header.push(Span::raw("  "));
            header.push(Span::styled(" NEW ", theme.new_badge));
        }
        out.lines.push(Line::from(header));

        if comment.body.is_empty() {
            out.lines
                .push(Line::from(Span::styled("  (empty comment)", theme.muted)));
        } else {
            let blocks = render_doc(&comment.body, body_w, theme);
            push_rendered_blocks(&blocks, body_w, 2, &ctx, &mut appearance_counter, &mut out);
        }
    }

    out.lines.push(Line::raw(""));
    let status = if detail.comments_loading {
        "  ─── Loading more comments… ───".to_string()
    } else if detail.comments_next.is_some() {
        format!(
            "  ─── {} of {total} comments shown · scroll down for more ───",
            comments.len()
        )
    } else {
        format!("  ─── {} of {total} comments shown ───", comments.len())
    };
    out.lines
        .push(Line::from(Span::styled(status, theme.muted)));

    out
}

/// Renders visible scrollable text lines and overlays any encoded [`SlicedImage`] inline images.
pub fn render_scrollable_content(
    frame: &mut Frame<'_>,
    padded: Rect,
    content: &ScrollableContent,
    scroll: usize,
    media: &MediaState,
) {
    if padded.width == 0 || padded.height == 0 {
        return;
    }

    let visible: Vec<Line<'static>> = content
        .lines
        .iter()
        .skip(scroll)
        .take(padded.height as usize)
        .cloned()
        .collect();
    frame.render_widget(Paragraph::new(visible), padded);

    if !media.is_enabled() {
        return;
    }

    let vp_end = scroll.saturating_add(padded.height as usize);
    for slot in &content.image_slots {
        let Some(att_id) = slot.attachment_id.as_deref() else {
            continue;
        };
        let slot_end = slot
            .canvas_start_line
            .saturating_add(usize::from(slot.canvas_height));
        if slot_end <= scroll || slot.canvas_start_line >= vp_end {
            continue;
        }
        let Some(sliced) = media.inline_protocol(att_id, slot.canvas_width, slot.canvas_height)
        else {
            continue;
        };

        let rel_x = slot.indent_cols.saturating_add(2);
        if rel_x >= padded.width {
            continue;
        }
        let avail_w = padded.width.saturating_sub(rel_x).min(slot.canvas_width);
        if avail_w == 0 {
            continue;
        }

        let proto_size = sliced.size();
        let x_pad = avail_w.saturating_sub(proto_size.width) / 2;
        let y_pad = slot.canvas_height.saturating_sub(proto_size.height) / 2;
        let render_start_line = slot.canvas_start_line.saturating_add(usize::from(y_pad));

        let pos_y = (render_start_line as isize - scroll as isize)
            .clamp(i16::MIN as isize, i16::MAX as isize) as i16;

        let clip_rect = Rect {
            x: padded.x + rel_x + x_pad,
            y: padded.y,
            width: avail_w.saturating_sub(x_pad).max(1),
            height: padded.height,
        };
        frame.render_widget(sliced.widget(SignedPosition::from((0, pos_y))), clip_rect);
    }
}

struct InlineRenderCtx<'a> {
    index: &'a AttachmentIndex,
    media: &'a MediaState,
    theme: &'a Theme,
}

struct ImageBoxSpec<'a> {
    filename: &'a str,
    doc_dims: Option<(u32, u32)>,
    appearance: usize,
    content_w: u16,
    indent_cols: u16,
}

fn push_rendered_blocks(
    blocks: &[RenderedBlock],
    content_w: u16,
    indent_cols: u16,
    ctx: &InlineRenderCtx<'_>,
    appearance_counter: &mut usize,
    out: &mut ScrollableContent,
) {
    let indent_str = " ".repeat(usize::from(indent_cols));
    for (idx, block) in blocks.iter().enumerate() {
        if idx > 0 {
            out.lines.push(Line::raw(""));
        }
        match block {
            RenderedBlock::Text(lines) | RenderedBlock::Table(lines) => {
                for line in lines {
                    if indent_cols == 0 {
                        out.lines.push(line.clone());
                    } else {
                        let mut spans = vec![Span::raw(indent_str.clone())];
                        spans.extend(line.spans.iter().cloned());
                        out.lines.push(Line::from(spans));
                    }
                }
            }
            RenderedBlock::Rule(rule) => {
                if indent_cols == 0 {
                    out.lines.push(rule.clone());
                } else {
                    let mut spans = vec![Span::raw(indent_str.clone())];
                    spans.extend(rule.spans.iter().cloned());
                    out.lines.push(Line::from(spans));
                }
            }
            RenderedBlock::Image {
                filename,
                width: doc_w,
                height: doc_h,
                ..
            } => {
                let appearance = *appearance_counter;
                *appearance_counter += 1;
                push_inline_image_box(
                    ImageBoxSpec {
                        filename,
                        doc_dims: doc_w.zip(*doc_h),
                        appearance,
                        content_w,
                        indent_cols,
                    },
                    ctx,
                    out,
                );
            }
        }
    }
}

fn push_inline_image_box(
    spec: ImageBoxSpec<'_>,
    ctx: &InlineRenderCtx<'_>,
    out: &mut ScrollableContent,
) {
    let InlineRenderCtx {
        index,
        media,
        theme,
    } = *ctx;
    let indent_str = " ".repeat(usize::from(spec.indent_cols));
    let resolved = index
        .resolve(spec.filename, spec.appearance)
        .filter(|a| a.is_image());
    let attachment_id = resolved.map(|a| a.id.clone());
    let display_name = resolved
        .map(|a| a.filename.as_str())
        .filter(|n| !n.is_empty())
        .unwrap_or(spec.filename);
    let ordinal = attachment_id
        .as_deref()
        .and_then(|id| index.image_ordinal(id));

    let dims = attachment_id
        .as_deref()
        .and_then(|id| media.image_dimensions(id))
        .or(spec.doc_dims);
    let dims_suffix = match dims {
        Some((w, h)) => format!(" {w}x{h}"),
        None => String::new(),
    };
    let ord_prefix = match ordinal {
        Some((pos, total)) => format!("image {pos}/{total}"),
        None => "image".to_string(),
    };

    let box_w = usize::from(spec.content_w).clamp(16, 72);
    let inner_w = box_w.saturating_sub(4).max(8);

    // Reserve fixed-height image canvas when protocol is enabled and attachment resolved.
    let use_canvas = media.is_enabled() && attachment_id.is_some();
    let canvas_rows: u16 = if use_canvas {
        INLINE_IMAGE_CANVAS_ROWS
    } else {
        0
    };

    let status_text: Option<(String, ratatui::style::Style)> = if !media.is_enabled() {
        Some(("image protocol off · press o/s".to_string(), theme.muted))
    } else if let Some(att_id) = attachment_id.as_deref() {
        match media.image_state(att_id) {
            Some(ImageLoadState::Loading) | None => {
                Some(("Loading image…".to_string(), theme.info))
            }
            Some(ImageLoadState::Failed(err)) => {
                Some((format!("Failed to load image: {err}"), theme.error))
            }
            Some(ImageLoadState::Ready(_)) => {
                if media
                    .inline_protocol(att_id, inner_w as u16, canvas_rows.max(1))
                    .is_some()
                {
                    None
                } else {
                    Some(("Decoding image…".to_string(), theme.info))
                }
            }
        }
    } else {
        Some(("unresolved attachment".to_string(), theme.muted))
    };

    let box_start_line = out.lines.len();
    let top_border = format!("{indent_str}┌{}┐", "─".repeat(box_w.saturating_sub(2)));
    let bot_border = format!("{indent_str}└{}┘", "─".repeat(box_w.saturating_sub(2)));

    out.lines
        .push(Line::from(Span::styled(top_border, theme.border)));

    let canvas_start_line = out.lines.len();
    let mid_row = usize::from(canvas_rows) / 2;
    for r in 0..usize::from(canvas_rows) {
        if r == mid_row
            && let Some((msg, style)) = &status_text
        {
            let fitted = truncate_to_width(msg, inner_w);
            let used = UnicodeWidthStr::width(fitted.as_str());
            let left_pad = inner_w.saturating_sub(used) / 2;
            let right_pad = inner_w.saturating_sub(used + left_pad);
            out.lines.push(Line::from(vec![
                Span::raw(indent_str.clone()),
                Span::styled("│ ", theme.border),
                Span::raw(" ".repeat(left_pad)),
                Span::styled(fitted, *style),
                Span::raw(" ".repeat(right_pad)),
                Span::styled(" │", theme.border),
            ]));
        } else {
            out.lines.push(Line::from(vec![
                Span::raw(indent_str.clone()),
                Span::styled("│ ", theme.border),
                Span::raw(" ".repeat(inner_w)),
                Span::styled(" │", theme.border),
            ]));
        }
    }

    let hint = if attachment_id.is_some() {
        if media.is_halfblocks() {
            "  (i, then o to open)"
        } else {
            "  (i zoom)"
        }
    } else {
        ""
    };
    let caption = truncate_to_width(
        &format!("[{ord_prefix}: {display_name}{dims_suffix}]{hint}"),
        inner_w,
    );
    let cap_pad = inner_w.saturating_sub(UnicodeWidthStr::width(caption.as_str()));
    out.lines.push(Line::from(vec![
        Span::raw(indent_str.clone()),
        Span::styled("│ ", theme.border),
        Span::styled(caption, theme.info),
        Span::raw(" ".repeat(cap_pad)),
        Span::styled(" │", theme.border),
    ]));

    out.lines
        .push(Line::from(Span::styled(bot_border, theme.border)));

    let box_height = (out.lines.len() - box_start_line) as u16;
    if use_canvas {
        out.image_slots.push(InlineImageSlot {
            box_start_line,
            box_height,
            canvas_start_line,
            canvas_width: inner_w as u16,
            canvas_height: canvas_rows,
            indent_cols: spec.indent_cols,
            attachment_id,
            filename: display_name.to_string(),
            ordinal,
        });
    }
}
