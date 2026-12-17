//! Integration tests for UX4: readable half-block image fallback on non-truecolor terminals.
//!
//! Verifies colour-depth quantization across all four image paths (Overview inline, Comments inline,
//! Attachments thumbnail, and Image Viewer fit/zoomed), native protocol preservation (Kitty, iTerm2,
//! Sixel), transparent PNG compositing onto dark/light theme backgrounds, scrolling clipping, and
//! half-block caption/footer hints.

use std::collections::HashSet;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
use jtui::app::{
    App, DetailTab, Effect, EncodeTarget, EncodedImage, ImageLoadState, Msg, Screen, update,
};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::doc::wiki::parse_wiki;
use jtui::domain::{
    Attachment, Comment, DeploymentType, Issue, SearchPage, StatusCategory, User,
    parse_jira_timestamp_unix,
};
use jtui::media::{
    DecodedImage, ImageEncodeOptions, ImageProtocolConfig, PickerInit, decode_image_bytes,
    encode_inline_sliced, encode_thumbnail, encode_viewer, fallback_halfblocks_picker,
};
use jtui::ui;
use jtui::ui::theme::{ColorDepth, Theme, ThemeKind, rgb_to_xterm256};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Color;
use ratatui_image::picker::{Picker, ProtocolType};

/// Generates a 96x64 photo-like multi-hue RGB gradient PNG fixture in memory.
fn build_gradient_png_bytes() -> Vec<u8> {
    let mut img = RgbImage::new(96, 64);
    for y in 0..64_u32 {
        let luma = (y * 255) / 63;
        for x in 0..96_u32 {
            // Smooth multi-hue spectrum horizontally blended with vertical luminance + subtle bands.
            let phase = (x * 6) / 96;
            let frac = ((x * 6) % 96) * 255 / 96;
            let (base_r, base_g, base_b) = match phase {
                0 => (255, frac, 0),
                1 => (255 - frac, 255, 0),
                2 => (0, 255, frac),
                3 => (0, 255 - frac, 255),
                4 => (frac, 0, 255),
                _ => (255, 0, 255 - frac),
            };
            // Mix hue with vertical brightness so both bright and dark tones + grays appear.
            let r = ((base_r * (255 - luma / 2) + luma * 128) / 255).min(255) as u8;
            let g = ((base_g * (255 - luma / 2) + luma * 128) / 255).min(255) as u8;
            let b = ((base_b * (255 - luma / 2) + luma * 128) / 255).min(255) as u8;
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("encode gradient PNG");
    bytes
}

/// Generates a 64x64 RGBA PNG with transparent (loud-magenta underlying RGB), semi-transparent,
/// and opaque bands so any failure to alpha-composite onto the theme background is unmistakable.
fn build_transparent_png_bytes() -> Vec<u8> {
    let mut img = RgbaImage::new(64, 64);
    for y in 0..64_u32 {
        for x in 0..64_u32 {
            let px = if y < 24 {
                // Fully transparent with loud magenta RGB underneath to catch naive to_rgb8() drops.
                Rgba([255, 0, 255, 0])
            } else if y < 44 {
                // 50% semi-transparent bright red.
                Rgba([255, 0, 0, 128])
            } else {
                // Fully opaque green.
                Rgba([0, 220, 40, 255])
            };
            img.put_pixel(x, y, px);
        }
    }
    let mut bytes = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("encode transparent PNG");
    bytes
}

fn key(code: KeyCode) -> Msg {
    Msg::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn render_buffer(app: &App, width: u16, height: u16) -> Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test backend initializes");
    terminal
        .draw(|frame| ui::view(frame, app))
        .expect("draw succeeds");
    terminal.backend().buffer().clone()
}

fn buffer_text(buf: &Buffer) -> String {
    let mut lines = Vec::with_capacity(usize::from(buf.area.height));
    for y in 0..buf.area.height {
        let mut row = String::new();
        for x in 0..buf.area.width {
            row.push_str(buf[(x, y)].symbol());
        }
        lines.push(row.trim_end().to_string());
    }
    lines.join("\n")
}

fn build_app_with_image(
    depth: ColorDepth,
    theme_kind: ThemeKind,
    terminal_size: (u16, u16),
    png_bytes: &[u8],
) -> (App, Arc<DynamicImage>) {
    let profile = ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: Some("PROJ".to_string()),
        filters: vec![SavedFilter {
            name: "My issues".to_string(),
            jql: "project = PROJ ORDER BY updated DESC".to_string(),
        }],
        ..ProfileConfig::default()
    };
    let mut cfg = Config::default();
    cfg.ui.theme = theme_kind.as_str().to_string();

    let mut app = App::new(
        cfg,
        "work".to_string(),
        &profile,
        DeploymentType::DataCenter,
    );
    app.color_depth = depth;
    app.theme_kind = theme_kind;
    app.terminal_size = terminal_size;
    app.set_picker_init(PickerInit::halfblocks_for_test());
    app.now_unix_secs =
        parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("fixed clock");

    let alice = User {
        id: "alice".to_string(),
        display_name: "Alice Nguyen".to_string(),
        handle: Some("alice".to_string()),
        email: Some("alice@example.com".to_string()),
        active: true,
    };
    app.current_user = Some(alice.clone());

    let attachment = Attachment {
        id: "att-grad".to_string(),
        filename: "gradient.png".to_string(),
        mime_type: "image/png".to_string(),
        size_bytes: png_bytes.len() as u64,
        content_url: "https://example-site.atlassian.net/secure/attachment/att-grad/gradient.png"
            .to_string(),
        author: Some(alice.clone()),
        created: Some("2026-12-17T09:00:00.000+0700".to_string()),
    };

    let issue = Issue {
        key: "PROJ-200".to_string(),
        id: "200".to_string(),
        summary: "Verify half-block image colour depth fallback".to_string(),
        issue_type: "Bug".to_string(),
        status: "In Progress".to_string(),
        status_category: StatusCategory::InProgress,
        priority: Some("High".to_string()),
        assignee: Some(alice.clone()),
        reporter: Some(alice.clone()),
        updated: Some("2026-12-17T10:15:00.000+0700".to_string()),
        comment_count: 1,
        image_count: 1,
        attachment_count: 1,
        description: parse_wiki("Top paragraph.\n\n!gradient.png!\n\nBottom paragraph."),
        comments: vec![Comment {
            id: "c-10".to_string(),
            author: Some(alice),
            body: parse_wiki("Comment screenshot:\n\n!gradient.png!"),
            raw_body: None,
            created: Some("2026-12-17T10:00:00.000+0700".to_string()),
            updated: None,
        }],
        attachments: vec![attachment],
        ..Issue::default()
    };

    let search_seq = app.list.search_seq;
    update(
        &mut app,
        Msg::SearchLoaded {
            seq: search_seq,
            append: false,
            result: Ok(SearchPage {
                issues: vec![issue.clone()],
                next: None,
                total: Some(1),
                is_last: true,
            }),
        },
    );
    app.issue_cache.insert(issue.key.clone(), issue);

    let (img, w, h) = decode_image_bytes(png_bytes).expect("decode PNG fixture");
    app.media.images.insert(
        "att-grad".to_string(),
        ImageLoadState::Ready(DecodedImage {
            image: img.clone(),
            width: w,
            height: h,
            cache_path: PathBuf::from("/tmp/att-grad.png"),
        }),
    );

    (app, img)
}

/// Drives any `Effect::EncodeImage` requests emitted by TEA using the app's picker & encode options.
fn drive_encode_effects(app: &mut App, img: &Arc<DynamicImage>, effects: Vec<Effect>) -> usize {
    let picker = app
        .media
        .picker
        .clone()
        .expect("picker must be enabled in test");
    let options = app.image_encode_options();
    let mut encoded_count = 0;

    for eff in effects {
        if let Effect::EncodeImage { target } = eff {
            let encoded = match &target {
                EncodeTarget::Inline(k) => EncodedImage::Inline(
                    encode_inline_sliced(&picker, img, k.width, k.height, options)
                        .expect("inline encode"),
                ),
                EncodeTarget::Thumbnail(k) => EncodedImage::Fixed(
                    encode_thumbnail(&picker, img, k.width, k.height, options)
                        .expect("thumbnail encode"),
                ),
                EncodeTarget::Viewer(k) => EncodedImage::Fixed(
                    encode_viewer(&picker, img, k.width, k.height, k.zoom_pct, options)
                        .expect("viewer encode"),
                ),
            };
            update(
                app,
                Msg::ImageEncoded {
                    target,
                    result: Ok(encoded),
                },
            );
            encoded_count += 1;
        }
    }
    encoded_count
}

fn is_named_ansi16(color: Color) -> bool {
    matches!(
        color,
        Color::Black
            | Color::Red
            | Color::Green
            | Color::Yellow
            | Color::Blue
            | Color::Magenta
            | Color::Cyan
            | Color::Gray
            | Color::DarkGray
            | Color::LightRed
            | Color::LightGreen
            | Color::LightYellow
            | Color::LightBlue
            | Color::LightMagenta
            | Color::LightCyan
            | Color::White
    )
}

/// Asserts frame-wide colour-depth invariants and verifies rendered half-block image cells
/// use the expected colour kind with multiple distinct colours.
fn assert_frame_image_color_depth(buf: &Buffer, depth: ColorDepth, label: &str) {
    let mut halfblock_count = 0_usize;
    let mut distinct_rgb: HashSet<(u8, u8, u8)> = HashSet::new();
    let mut distinct_indexed: HashSet<u8> = HashSet::new();
    let mut distinct_ansi: HashSet<Color> = HashSet::new();

    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            let cell = &buf[(x, y)];
            for (slot, color) in [("fg", cell.fg), ("bg", cell.bg)] {
                match depth {
                    ColorDepth::Indexed256 => {
                        assert!(
                            !matches!(color, Color::Rgb(_, _, _)),
                            "{label} (256-colour): leaked RGB cell {slot}={color:?} at ({x},{y})"
                        );
                    }
                    ColorDepth::Ansi16 => {
                        assert!(
                            !matches!(color, Color::Rgb(_, _, _) | Color::Indexed(_)),
                            "{label} (ANSI-16): leaked non-ANSI cell {slot}={color:?} at ({x},{y})"
                        );
                    }
                    ColorDepth::Rgb => {}
                }
            }

            if matches!(cell.symbol(), "▀" | "▄") {
                halfblock_count += 1;
                for color in [cell.fg, cell.bg] {
                    match depth {
                        ColorDepth::Rgb => {
                            if let Color::Rgb(r, g, b) = color {
                                distinct_rgb.insert((r, g, b));
                            }
                        }
                        ColorDepth::Indexed256 => {
                            if let Color::Indexed(idx) = color {
                                assert!(
                                    idx >= 16,
                                    "{label}: image cell mapped to theme-dependent ANSI index {idx}"
                                );
                                distinct_indexed.insert(idx);
                            }
                        }
                        ColorDepth::Ansi16 => {
                            assert!(
                                is_named_ansi16(color),
                                "{label}: ANSI-16 image cell expected named ANSI colour, got {color:?}"
                            );
                            distinct_ansi.insert(color);
                        }
                    }
                }
            }
        }
    }

    assert!(
        halfblock_count > 0,
        "{label} ({depth:?}): expected half-block cells to be rendered"
    );
    match depth {
        ColorDepth::Rgb => assert!(
            distinct_rgb.len() >= 6,
            "{label} (RGB): expected rich truecolor gradient cells, got only {} distinct RGB colours",
            distinct_rgb.len()
        ),
        ColorDepth::Indexed256 => assert!(
            distinct_indexed.len() >= 6,
            "{label} (256): expected multi-colour xterm-256 gradient cells, got only {} distinct indices",
            distinct_indexed.len()
        ),
        ColorDepth::Ansi16 => assert!(
            distinct_ansi.len() >= 4,
            "{label} (ANSI-16): expected multiple ANSI-16 colours in gradient, got only {:?}",
            distinct_ansi
        ),
    }
}

#[test]
fn gradient_renders_with_strict_colour_depth_across_all_four_image_paths() {
    let png = build_gradient_png_bytes();

    for depth in [ColorDepth::Indexed256, ColorDepth::Ansi16, ColorDepth::Rgb] {
        let (mut app, img) = build_app_with_image(depth, ThemeKind::Dark, (140, 32), &png);

        // 1. Detail Overview inline image.
        let overview_eff = update(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            app.active_screen(),
            Screen::Detail(d) if d.tab == DetailTab::Overview
        ));
        assert!(
            drive_encode_effects(&mut app, &img, overview_eff) > 0,
            "Overview should encode inline image"
        );
        let overview_buf = render_buffer(&app, 140, 32);
        assert_frame_image_color_depth(&overview_buf, depth, "Detail Overview inline");
        let overview_txt = buffer_text(&overview_buf);
        assert!(
            overview_txt.contains("(i, then o to open)"),
            "half-blocks inline caption should tell user how to open full image:\n{overview_txt}"
        );

        // Scroll partially past the top of the inline image -> clipped quantized slice still obeys colour depth.
        for _ in 0..4 {
            let eff = update(&mut app, key(KeyCode::Char('j')));
            drive_encode_effects(&mut app, &img, eff);
        }
        let scrolled_buf = render_buffer(&app, 140, 32);
        assert_frame_image_color_depth(&scrolled_buf, depth, "Detail Overview scrolled inline");

        // 2. Detail Comments tab inline image.
        let comments_eff = update(&mut app, key(KeyCode::Char('2')));
        assert!(matches!(
            app.active_screen(),
            Screen::Detail(d) if d.tab == DetailTab::Comments
        ));
        drive_encode_effects(&mut app, &img, comments_eff);
        let comments_buf = render_buffer(&app, 140, 32);
        assert_frame_image_color_depth(&comments_buf, depth, "Detail Comments inline");
        assert!(buffer_text(&comments_buf).contains("(i, then o to open)"));

        // 3. Detail Attachments tab thumbnail.
        let att_eff = update(&mut app, key(KeyCode::Char('3')));
        assert!(matches!(
            app.active_screen(),
            Screen::Detail(d) if d.tab == DetailTab::Attachments
        ));
        assert!(
            drive_encode_effects(&mut app, &img, att_eff) > 0,
            "Attachments tab should encode thumbnail"
        );
        let att_buf = render_buffer(&app, 140, 32);
        assert_frame_image_color_depth(&att_buf, depth, "Detail Attachments thumbnail");
        assert!(buffer_text(&att_buf).contains("o open full"));

        // 4a. Full-screen Image Viewer (Fit).
        let viewer_eff = update(&mut app, key(KeyCode::Enter));
        assert!(matches!(app.active_screen(), Screen::ImageViewer(_)));
        assert!(
            drive_encode_effects(&mut app, &img, viewer_eff) > 0,
            "Image Viewer should encode fit view"
        );
        let viewer_buf = render_buffer(&app, 140, 32);
        assert_frame_image_color_depth(&viewer_buf, depth, "Image Viewer Fit");
        assert!(buffer_text(&viewer_buf).contains("Protocol: Halfblocks · o open full"));

        // 4b. Full-screen Image Viewer (Zoomed 200%).
        let z1 = update(&mut app, key(KeyCode::Char('+')));
        drive_encode_effects(&mut app, &img, z1);
        let z2 = update(&mut app, key(KeyCode::Char('+')));
        drive_encode_effects(&mut app, &img, z2);
        let z3 = update(&mut app, key(KeyCode::Char('+')));
        drive_encode_effects(&mut app, &img, z3);
        let z4 = update(&mut app, key(KeyCode::Char('+')));
        drive_encode_effects(&mut app, &img, z4);
        let zoomed_buf = render_buffer(&app, 140, 32);
        assert_frame_image_color_depth(&zoomed_buf, depth, "Image Viewer zoomed");
    }
}

#[test]
fn transparent_png_composites_onto_theme_background_across_themes_and_depths() {
    let png = build_transparent_png_bytes();
    let (img, _, _) = decode_image_bytes(&png).expect("decode transparent PNG");
    let picker = fallback_halfblocks_picker();

    let cases: &[(ThemeKind, ColorDepth, Color)] = &[
        (
            ThemeKind::Dark,
            ColorDepth::Rgb,
            Color::Rgb(0x1a, 0x1b, 0x26),
        ),
        (
            ThemeKind::Dark,
            ColorDepth::Indexed256,
            Color::Indexed(rgb_to_xterm256(0x1a, 0x1b, 0x26)),
        ),
        (ThemeKind::Dark, ColorDepth::Ansi16, Color::Black),
        (
            ThemeKind::Light,
            ColorDepth::Rgb,
            Color::Rgb(0xf5, 0xf7, 0xfc),
        ),
        (
            ThemeKind::Light,
            ColorDepth::Indexed256,
            Color::Indexed(231),
        ),
        (ThemeKind::Light, ColorDepth::Ansi16, Color::White),
    ];

    for &(kind, depth, expected_bg_color) in cases {
        let theme = Theme::for_kind_and_depth(kind, depth);
        let opts = ImageEncodeOptions::from_theme_and_depth(&theme, depth);
        let proto = encode_thumbnail(&picker, &img, 16, 8, opts).expect("encode transparent thumb");
        let sz = proto.size();
        let area = ratatui::layout::Rect::new(0, 0, sz.width, sz.height);
        let mut buf = Buffer::empty(area);
        ratatui::widgets::Widget::render(proto.widget(), area, &mut buf);

        // Top row lies completely inside the alpha=0 region (which has underlying magenta RGB).
        // Compositing must replace it with the exact theme background colour, never magenta or black.
        for x in 0..sz.width {
            let top_cell = &buf[(x, 0)];
            assert_eq!(
                top_cell.bg, expected_bg_color,
                "transparent top row bg mismatch for {kind:?}/{depth:?} at x={x}"
            );
            assert_eq!(
                top_cell.fg, expected_bg_color,
                "transparent top row fg mismatch for {kind:?}/{depth:?} at x={x}"
            );
        }

        // Bottom row lies inside the opaque green region -> must NOT equal the theme background.
        let bottom_cell = &buf[(sz.width / 2, sz.height - 1)];
        assert_ne!(
            bottom_cell.bg, expected_bg_color,
            "opaque bottom row should keep green pixels for {kind:?}/{depth:?}"
        );
    }

    // Semi-transparent red band blended onto Light theme must be brighter than onto Dark theme.
    let dark_opts = ImageEncodeOptions::from_theme_and_depth(&Theme::dark(), ColorDepth::Rgb);
    let light_opts = ImageEncodeOptions::from_theme_and_depth(&Theme::light(), ColorDepth::Rgb);
    let dark_proto = encode_thumbnail(&picker, &img, 16, 8, dark_opts).expect("dark thumb");
    let light_proto = encode_thumbnail(&picker, &img, 16, 8, light_opts).expect("light thumb");
    let area = ratatui::layout::Rect::new(0, 0, dark_proto.size().width, dark_proto.size().height);
    let mut dark_buf = Buffer::empty(area);
    let mut light_buf = Buffer::empty(area);
    ratatui::widgets::Widget::render(dark_proto.widget(), area, &mut dark_buf);
    ratatui::widgets::Widget::render(light_proto.widget(), area, &mut light_buf);

    let mid_y = area.height / 2;
    let mid_x = area.width / 2;
    let (Color::Rgb(dr, dg, db), Color::Rgb(lr, lg, lb)) =
        (dark_buf[(mid_x, mid_y)].bg, light_buf[(mid_x, mid_y)].bg)
    else {
        panic!("expected RGB cells in truecolor half-block mode");
    };
    assert!(
        u16::from(lr) + u16::from(lg) + u16::from(lb)
            > u16::from(dr) + u16::from(dg) + u16::from(db) + 150,
        "semi-transparent band should blend much brighter on light ({lr},{lg},{lb}) than dark ({dr},{dg},{db})"
    );
}

#[test]
fn native_graphics_protocols_remain_unquantized_and_keep_standard_captions() {
    let png = build_gradient_png_bytes();
    let (img, _, _) = decode_image_bytes(&png).expect("decode gradient PNG");

    for proto_type in [
        ProtocolType::Kitty,
        ProtocolType::Iterm2,
        ProtocolType::Sixel,
    ] {
        let mut picker = Picker::halfblocks();
        picker.set_protocol_type(proto_type);

        for depth in [ColorDepth::Indexed256, ColorDepth::Ansi16, ColorDepth::Rgb] {
            let opts = ImageEncodeOptions {
                color_depth: depth,
                background_rgb: Theme::dark_for_depth(depth).canvas_bg_rgb(),
            };
            let inline = encode_inline_sliced(&picker, &img, 20, 6, opts).expect("inline native");
            let thumb = encode_thumbnail(&picker, &img, 20, 6, opts).expect("thumb native");
            let viewer = encode_viewer(&picker, &img, 40, 12, 0, opts).expect("viewer native");

            assert!(
                !inline.is_quantized(),
                "{proto_type:?} inline must remain native at {depth:?}"
            );
            assert!(
                !thumb.is_quantized(),
                "{proto_type:?} thumbnail must remain native at {depth:?}"
            );
            assert!(
                !viewer.is_quantized(),
                "{proto_type:?} viewer must remain native at {depth:?}"
            );
        }
    }

    // Verify native Kitty captions/footers stay unchanged (no half-blocks fallback hint).
    let (mut app, _) = build_app_with_image(ColorDepth::Rgb, ThemeKind::Dark, (140, 32), &png);
    let mut kitty_picker = fallback_halfblocks_picker();
    kitty_picker.set_protocol_type(ProtocolType::Kitty);
    app.set_picker_init(PickerInit {
        picker: Some(kitty_picker),
        configured: ImageProtocolConfig::Kitty,
        resolved: Some(ProtocolType::Kitty),
        tmux_fallback_hint: None,
        fallback_warning: None,
    });

    update(&mut app, key(KeyCode::Enter));
    let overview_txt = buffer_text(&render_buffer(&app, 140, 32));
    assert!(overview_txt.contains("(i zoom)"));
    assert!(!overview_txt.contains("(i, then o to open)"));

    update(&mut app, key(KeyCode::Char('3')));
    let att_txt = buffer_text(&render_buffer(&app, 140, 32));
    assert!(att_txt.contains("Enter/i zoom · o open · s save"));

    update(&mut app, key(KeyCode::Enter));
    let viewer_txt = buffer_text(&render_buffer(&app, 140, 32));
    assert!(viewer_txt.contains("Protocol: Kitty"));
    assert!(!viewer_txt.contains("o open full"));
}

#[test]
fn live_theme_toggle_reencodes_halfblock_images_for_new_background() {
    let png = build_transparent_png_bytes();
    let (mut app, img) =
        build_app_with_image(ColorDepth::Indexed256, ThemeKind::Dark, (140, 32), &png);

    // Open Detail -> Attachments -> ImageViewer and encode on Dark 256.
    update(&mut app, key(KeyCode::Enter));
    update(&mut app, key(KeyCode::Char('3')));
    let viewer_eff = update(&mut app, key(KeyCode::Enter));
    assert!(drive_encode_effects(&mut app, &img, viewer_eff) > 0);
    assert!(!app.media.viewer_protocols.is_empty());

    // Switch to Light theme via `:theme light` -> clears old dark-composited half-blocks and re-plans.
    update(&mut app, key(KeyCode::Char(':')));
    for ch in "theme light".chars() {
        update(&mut app, key(KeyCode::Char(ch)));
    }
    let reencode_effects = update(&mut app, key(KeyCode::Enter));
    assert_eq!(app.theme_kind, ThemeKind::Light);
    assert!(
        reencode_effects.iter().any(|e| matches!(
            e,
            Effect::EncodeImage {
                target: EncodeTarget::Viewer(_)
            }
        )),
        "switching theme in half-blocks mode should schedule re-encode for transparent PNGs"
    );

    drive_encode_effects(&mut app, &img, reencode_effects);
    let buf = render_buffer(&app, 140, 32);
    // Still zero RGB cells on 256-colour terminal after switching to Light theme.
    for cell in &buf.content {
        assert!(!matches!(cell.fg, Color::Rgb(_, _, _)));
        assert!(!matches!(cell.bg, Color::Rgb(_, _, _)));
    }
}
