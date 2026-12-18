//! Full-screen attachment Image Viewer with gallery strip, zoom controls, and protocol status.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::app::media_state::ImageLoadState;
use crate::app::{App, ImageViewerState, KeyContext};
use crate::domain::{format_bytes, format_relative_time};
use crate::ui::detail::inline_media::image_viewer_canvas_for_screen;
use crate::ui::layout::truncate_to_width;
use crate::ui::profile::{ScreenHeaderSpec, profile_switch_key_label, render_screen_header};
use crate::ui::theme::Theme;

/// Renders the full-screen attachment Image Viewer screen (`Screen::ImageViewer`).
pub fn render_image_viewer(
    frame: &mut Frame<'_>,
    area: Rect,
    viewer: &ImageViewerState,
    app: &App,
    theme: &Theme,
) {
    if area.width < 10 || area.height < 6 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(1), // Top breadcrumb + dims/size/zoom bar
        Constraint::Min(5),    // Centered image canvas frame
        Constraint::Length(3), // Divider + prev/meta/next + gallery/protocol bar
    ])
    .split(area);

    render_header(frame, chunks[0], viewer, app, theme);
    render_canvas(frame, chunks[1], area, viewer, app, theme);
    render_gallery_footer(frame, chunks[2], viewer, app, theme);
}

fn render_header(
    frame: &mut Frame<'_>,
    area: Rect,
    viewer: &ImageViewerState,
    app: &App,
    theme: &Theme,
) {
    let Some(att) = viewer.active_attachment() else {
        return;
    };

    let pos = viewer.active_image_idx + 1;
    let total = viewer.image_count();
    let dims = app
        .media
        .image_dimensions(&att.id)
        .map(|(w, h)| format!("{w}x{h} · "))
        .unwrap_or_default();
    let p_switch = profile_switch_key_label(app, KeyContext::ImageViewer);
    let meta_right = format!(
        "{dims}{} · {} ",
        format_bytes(att.size_bytes),
        viewer.zoom.label()
    );
    let right_candidates = vec![
        format!("{p_switch} profile  │  {meta_right}"),
        meta_right,
        format!("{p_switch} profile "),
    ];

    let crumb_spans = vec![
        Span::styled("  ▸ ", theme.muted),
        Span::styled(
            app.project_label.as_str(),
            theme.text.add_modifier(Modifier::BOLD),
        ),
        Span::styled(" ▸ ", theme.muted),
        Span::styled(viewer.issue_key.as_str(), theme.text),
        Span::styled(" ▸ Attachments ▸ ", theme.muted),
        Span::styled(format!("{} ({pos}/{total})", att.filename), theme.accent),
    ];

    render_screen_header(
        frame,
        area,
        app,
        ScreenHeaderSpec {
            brand_badge: " JIRA ",
            breadcrumb_spans: crumb_spans,
            right_candidates: &right_candidates,
            right_accent: false,
        },
        theme,
    );
}

fn render_canvas(
    frame: &mut Frame<'_>,
    area: Rect,
    screen_area: Rect,
    viewer: &ImageViewerState,
    app: &App,
    theme: &Theme,
) {
    let margin_x = if area.width >= 40 { 2 } else { 1 };
    let margin_y = if area.height >= 12 { 1 } else { 0 };
    let frame_rect = Rect {
        x: area.x + margin_x,
        y: area.y + margin_y,
        width: area.width.saturating_sub(margin_x * 2),
        height: area.height.saturating_sub(margin_y * 2),
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(theme.border_focused);
    let inner = block.inner(frame_rect);
    frame.render_widget(block, frame_rect);

    if inner.width < 2 || inner.height == 0 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };

    let Some(att) = viewer.active_attachment() else {
        render_centered_message(frame, padded, "No image attachment selected.", theme.muted);
        return;
    };

    if !app.media.is_enabled() {
        render_centered_message(
            frame,
            padded,
            "Image rendering disabled (image_protocol = \"off\") — press o to open or s to save",
            theme.muted,
        );
        return;
    }

    let (canvas_w, canvas_h) = image_viewer_canvas_for_screen(screen_area);
    let zoom_pct = viewer.zoom.as_pct();
    if let Some(proto) = app
        .media
        .viewer_protocol(&att.id, canvas_w, canvas_h, zoom_pct)
    {
        let proto_size = proto.size();
        let x_pad = padded.width.saturating_sub(proto_size.width) / 2;
        let y_pad = padded.height.saturating_sub(proto_size.height) / 2;
        let target = Rect {
            x: padded.x + x_pad,
            y: padded.y + y_pad,
            width: padded.width.saturating_sub(x_pad),
            height: padded.height.saturating_sub(y_pad),
        };
        frame.render_widget(proto.widget(), target);
    } else {
        let (msg, style) = match app.media.image_state(&att.id) {
            Some(ImageLoadState::Failed(err)) => (
                format!(
                    "✗ Failed to load {}: {err} (press o open · s save · Esc back)",
                    att.filename
                ),
                theme.error,
            ),
            Some(ImageLoadState::Ready(_)) => (
                format!(
                    "{} Rendering {} ({})…",
                    app.spinner_frame(),
                    att.filename,
                    viewer.zoom.label()
                ),
                theme.info,
            ),
            Some(ImageLoadState::Loading) | None => (
                format!("{} Loading {}…", app.spinner_frame(), att.filename),
                theme.info,
            ),
        };
        render_centered_message(frame, padded, &msg, style);
    }
}

fn render_gallery_footer(
    frame: &mut Frame<'_>,
    area: Rect,
    viewer: &ImageViewerState,
    app: &App,
    theme: &Theme,
) {
    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(area);

    // Row 0: divider rule
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(rows[0].width as usize),
            theme.border,
        ))),
        rows[0],
    );

    // Row 1: `◀ h Prev   [image 1/2: screenshot.png 1280x720]  Uploaded by Alice · 2h ago   Next l ▶`
    if let Some(att) = viewer.active_attachment() {
        let pos = viewer.active_image_idx + 1;
        let total = viewer.image_count();
        let has_prev = viewer.active_image_idx > 0;
        let has_next = viewer.active_image_idx + 1 < total;

        let prev_label = "  ◀ h Prev";
        let next_label = "Next l ▶  ";
        let prev_style = if has_prev { theme.accent } else { theme.muted };
        let next_style = if has_next { theme.accent } else { theme.muted };

        let dims = app
            .media
            .image_dimensions(&att.id)
            .map(|(w, h)| format!(" {w}x{h}"))
            .unwrap_or_default();
        let author = att
            .author
            .as_ref()
            .map(|u| u.display_name.as_str())
            .unwrap_or("Unknown");
        let age = format_relative_time(att.created.as_deref(), app.now_unix_secs);

        let mid_text = format!(
            "[image {pos}/{total}: {}{dims}]  Uploaded by {author} · {age} ago",
            att.filename
        );
        let total_w = rows[1].width as usize;
        let side_w = UnicodeWidthStr::width(prev_label) + UnicodeWidthStr::width(next_label) + 4;
        let avail_mid = total_w.saturating_sub(side_w);
        let fitted_mid = truncate_to_width(&mid_text, avail_mid);
        let mid_w = UnicodeWidthStr::width(fitted_mid.as_str());
        let gap_total = total_w.saturating_sub(
            UnicodeWidthStr::width(prev_label) + mid_w + UnicodeWidthStr::width(next_label),
        );
        let gap_left = gap_total / 2;
        let gap_right = gap_total.saturating_sub(gap_left);

        let line1 = Line::from(vec![
            Span::styled(prev_label, prev_style),
            Span::raw(" ".repeat(gap_left)),
            Span::styled(fitted_mid, theme.info),
            Span::raw(" ".repeat(gap_right)),
            Span::styled(next_label, next_style),
        ]);
        frame.render_widget(Paragraph::new(line1), rows[1]);
    }

    // Row 2: Gallery strip + Protocol indicator
    let proto_right = if app.media.is_halfblocks() {
        "Protocol: Halfblocks · o open full  ".to_string()
    } else {
        format!("Protocol: {}  ", app.media.protocol_label())
    };
    let right_w = UnicodeWidthStr::width(proto_right.as_str());
    let total_w = rows[2].width as usize;
    let max_left = total_w.saturating_sub(right_w + 2);

    let active_att_idx = viewer.image_indices.get(viewer.active_image_idx).copied();
    let mut gallery_spans = vec![Span::styled("  Gallery: ", theme.muted)];
    let mut used_w = UnicodeWidthStr::width("  Gallery: ");

    for (idx, att) in viewer.all_attachments.iter().enumerate() {
        let is_active = active_att_idx == Some(idx);
        let is_img = att.is_image();
        let bullet = if is_active {
            "●"
        } else if is_img {
            "○"
        } else {
            "·"
        };
        let suffix = if is_img {
            app.media
                .image_dimensions(&att.id)
                .map(|(w, h)| format!(" ({w}x{h})"))
                .unwrap_or_default()
        } else {
            " (file)".to_string()
        };
        let entry = format!("{bullet} {} {}{suffix}   ", idx + 1, att.filename);
        let entry_w = UnicodeWidthStr::width(entry.as_str());
        if used_w + entry_w > max_left {
            break;
        }
        let style = if is_active {
            theme.accent
        } else if is_img {
            theme.text
        } else {
            theme.muted
        };
        gallery_spans.push(Span::styled(entry, style));
        used_w += entry_w;
    }

    if used_w + right_w <= total_w {
        gallery_spans.push(Span::raw(" ".repeat(total_w - used_w - right_w)));
        gallery_spans.push(Span::styled(proto_right, theme.muted));
    }
    frame.render_widget(Paragraph::new(Line::from(gallery_spans)), rows[2]);
}

fn render_centered_message(
    frame: &mut Frame<'_>,
    area: Rect,
    text: &str,
    style: ratatui::style::Style,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let y = area.y + area.height / 2;
    let row = Rect {
        x: area.x,
        y,
        width: area.width,
        height: 1,
    };
    let fitted = truncate_to_width(text, area.width as usize);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(fitted, style))).alignment(Alignment::Center),
        row,
    );
}
