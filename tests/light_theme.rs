//! Integration tests for UX7 light theme: colour-depth isolation (no RGB in 256/ANSI frames),
//! no bare Black/White text in ANSI-16 light frames, full-frame background painting across
//! List/Detail/Board/ImageViewer and modals, selected-row legibility, visible cursors and text
//! selections in inputs and composers, transparent PNG half-block compositing, and live `:theme`
//! switching in both directions with zero leftover colours.

use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use jtui::app::{
    App, Effect, EncodeTarget, EncodedImage, ImageLoadState, Msg, Overlay, Screen, update,
};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::doc::wiki::parse_wiki;
use jtui::domain::{
    Attachment, BoardColumn, BoardConfig, BoardStatus, Comment, DeploymentType, Issue, IssueLink,
    IssueStub, SearchPage, Sprint, StatusCategory, Transition, User, parse_jira_timestamp_unix,
};
use jtui::media::{
    DecodedImage, PickerInit, decode_image_bytes, encode_inline_sliced, encode_thumbnail,
    encode_viewer,
};
use jtui::ui;
use jtui::ui::theme::{ColorDepth, Theme, ThemeKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};

fn build_transparent_png_bytes() -> Vec<u8> {
    let mut img = RgbaImage::new(64, 64);
    for y in 0..64_u32 {
        for x in 0..64_u32 {
            let px = if y < 24 {
                Rgba([255, 0, 255, 0])
            } else if y < 44 {
                Rgba([255, 0, 0, 128])
            } else {
                Rgba([0, 200, 50, 255])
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

fn build_rich_light_app(depth: ColorDepth) -> (App, Arc<DynamicImage>) {
    let profile = ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: Some("PROJ".to_string()),
        board_id: Some(42),
        filters: vec![
            SavedFilter {
                name: "My issues".to_string(),
                jql: "assignee = currentUser() ORDER BY updated DESC".to_string(),
            },
            SavedFilter {
                name: "Current sprint".to_string(),
                jql: "project = PROJ ORDER BY updated DESC".to_string(),
            },
        ],
        ..ProfileConfig::default()
    };

    let mut cfg = Config::default();
    cfg.ui.theme = "light".to_string();

    let mut app = App::new(
        cfg,
        "work".to_string(),
        &profile,
        DeploymentType::DataCenter,
    );
    app.color_depth = depth;
    app.theme_kind = ThemeKind::Light;
    app.terminal_size = (140, 32);
    app.set_picker_init(PickerInit::halfblocks_for_test());
    app.now_unix_secs =
        parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("valid timestamp");

    let alice = User {
        id: "alice".to_string(),
        display_name: "Alice Nguyen".to_string(),
        handle: Some("alice".to_string()),
        email: Some("alice@example.com".to_string()),
        active: true,
    };
    let bob = User {
        id: "bob".to_string(),
        display_name: "Bob Wilson".to_string(),
        handle: Some("bob".to_string()),
        email: Some("bob@example.com".to_string()),
        active: true,
    };
    app.current_user = Some(alice.clone());

    let png_bytes = build_transparent_png_bytes();
    let (img, w, h) = decode_image_bytes(&png_bytes).expect("decode transparent PNG");
    app.media.images.insert(
        "att-1".to_string(),
        ImageLoadState::Ready(DecodedImage {
            image: img.clone(),
            width: w,
            height: h,
            cache_path: PathBuf::from("/tmp/probe-light.png"),
        }),
    );

    let description = parse_wiki(
        "h2. Overview\n\n\
         Verify light theme with *bold*, {{inline_code}}, [docs|https://example.com], and [~bob].\n\n\
         bq. Quoted detail note for light theme style verification.\n\n\
         !probe.png|width=64,height=64!",
    );
    let comment = Comment {
        id: "c-1".to_string(),
        author: Some(bob.clone()),
        body: parse_wiki("Looks good on light theme, ready for review."),
        raw_body: None,
        created: Some("2026-12-17T10:15:00.000+0700".to_string()),
        updated: None,
    };
    let attachment = Attachment {
        id: "att-1".to_string(),
        filename: "probe.png".to_string(),
        mime_type: "image/png".to_string(),
        size_bytes: png_bytes.len() as u64,
        content_url: "https://example-site.atlassian.net/secure/attachment/att-1/probe.png"
            .to_string(),
        author: Some(alice.clone()),
        created: Some("2026-12-17T10:10:00.000+0700".to_string()),
    };

    let issues = vec![
        Issue {
            key: "PROJ-101".to_string(),
            id: "101".to_string(),
            summary: "Verify light theme selected row legibility".to_string(),
            issue_type: "Bug".to_string(),
            status: "In Progress".to_string(),
            status_category: StatusCategory::InProgress,
            priority: Some("High".to_string()),
            assignee: Some(alice.clone()),
            reporter: Some(bob.clone()),
            updated: Some("2026-12-17T10:18:00.000+0700".to_string()),
            comment_count: 1,
            image_count: 1,
            attachment_count: 1,
            description,
            comments: vec![comment],
            attachments: vec![attachment],
            links: vec![IssueLink {
                relation: "blocks".to_string(),
                target: IssueStub {
                    key: "PROJ-102".to_string(),
                    summary: "Polish light board cards".to_string(),
                    status: "In Review".to_string(),
                    status_category: StatusCategory::Review,
                    issue_type: "Story".to_string(),
                },
            }],
            ..Issue::default()
        },
        Issue {
            key: "PROJ-102".to_string(),
            id: "102".to_string(),
            summary: "Polish light board cards".to_string(),
            issue_type: "Story".to_string(),
            status: "In Review".to_string(),
            status_category: StatusCategory::Review,
            priority: Some("Medium".to_string()),
            assignee: Some(bob),
            updated: Some("2026-12-17T09:50:00.000+0700".to_string()),
            ..Issue::default()
        },
        Issue {
            key: "PROJ-103".to_string(),
            id: "103".to_string(),
            summary: "Ship light theme documentation".to_string(),
            issue_type: "Task".to_string(),
            status: "Done".to_string(),
            status_category: StatusCategory::Done,
            priority: Some("Low".to_string()),
            assignee: Some(alice),
            updated: Some("2026-12-17T08:00:00.000+0700".to_string()),
            ..Issue::default()
        },
        Issue {
            key: "PROJ-104".to_string(),
            id: "104".to_string(),
            summary: "Backlog triage epic".to_string(),
            issue_type: "Epic".to_string(),
            status: "To Do".to_string(),
            status_category: StatusCategory::ToDo,
            priority: None,
            updated: Some("2026-12-17T07:00:00.000+0700".to_string()),
            ..Issue::default()
        },
    ];

    app.issue_cache
        .insert("PROJ-101".to_string(), issues[0].clone());
    let search_seq = app.list.search_seq;
    update(
        &mut app,
        Msg::SearchLoaded {
            seq: search_seq,
            append: false,
            result: Ok(SearchPage {
                issues: issues.clone(),
                total: Some(issues.len() as u32),
                next: None,
                is_last: true,
            }),
        },
    );

    app.board.board_id = Some(42);
    app.board.board_name = "PROJ Sprint Board".to_string();
    app.board.active_sprint = Some(Sprint {
        id: 7,
        name: "Sprint 24".to_string(),
        state: "active".to_string(),
        start_date: None,
        end_date: Some("2026-12-22T17:00:00.000+0700".to_string()),
        goal: None,
    });
    app.board.apply_config(BoardConfig {
        id: 42,
        name: "PROJ Sprint Board".to_string(),
        board_type: "scrum".to_string(),
        constraint_type: Some("issueCount".to_string()),
        columns: vec![
            BoardColumn {
                name: "To Do".to_string(),
                statuses: vec![BoardStatus {
                    id: "1".to_string(),
                    name: Some("To Do".to_string()),
                }],
                min: None,
                max: None,
            },
            BoardColumn {
                name: "In Progress".to_string(),
                statuses: vec![BoardStatus {
                    id: "3".to_string(),
                    name: Some("In Progress".to_string()),
                }],
                min: None,
                max: Some(3),
            },
            BoardColumn {
                name: "Review".to_string(),
                statuses: vec![BoardStatus {
                    id: "4".to_string(),
                    name: Some("In Review".to_string()),
                }],
                min: None,
                max: Some(2),
            },
            BoardColumn {
                name: "Done".to_string(),
                statuses: vec![BoardStatus {
                    id: "5".to_string(),
                    name: Some("Done".to_string()),
                }],
                min: None,
                max: None,
            },
        ],
    });
    app.board.issues = issues;
    app.board.loading_config = false;
    app.board.loading_issues = false;

    (app, img)
}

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

fn render_buffer(app: &App, width: u16, height: u16) -> Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| ui::view(frame, app))
        .expect("draw frame");
    terminal.backend().buffer().clone()
}

fn assert_no_rgb_cells(buf: &Buffer, label: &str) {
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            let cell = &buf[(x, y)];
            assert!(
                !matches!(cell.fg, Color::Rgb(_, _, _)),
                "{label}: found RGB fg {:?} at ({x}, {y}) symbol={:?}",
                cell.fg,
                cell.symbol()
            );
            assert!(
                !matches!(cell.bg, Color::Rgb(_, _, _)),
                "{label}: found RGB bg {:?} at ({x}, {y}) symbol={:?}",
                cell.bg,
                cell.symbol()
            );
        }
    }
}

fn assert_ansi16_light_invariants(buf: &Buffer, label: &str) {
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            let cell = &buf[(x, y)];
            assert!(
                !matches!(cell.fg, Color::Rgb(_, _, _) | Color::Indexed(_)),
                "{label}: found non-ANSI fg {:?} at ({x}, {y}) symbol={:?}",
                cell.fg,
                cell.symbol()
            );
            assert!(
                !matches!(cell.bg, Color::Rgb(_, _, _) | Color::Indexed(_)),
                "{label}: found non-ANSI bg {:?} at ({x}, {y}) symbol={:?}",
                cell.bg,
                cell.symbol()
            );
            if cell.bg == Color::Reset && !cell.symbol().trim().is_empty() {
                assert_ne!(
                    cell.fg,
                    Color::Black,
                    "{label}: bare Color::Black text {:?} on Reset bg at ({x}, {y})",
                    cell.symbol()
                );
                assert_ne!(
                    cell.fg,
                    Color::White,
                    "{label}: bare Color::White text {:?} on Reset bg at ({x}, {y})",
                    cell.symbol()
                );
            }
        }
    }
}

fn assert_full_frame_bg_painted(buf: &Buffer, label: &str) {
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            let cell = &buf[(x, y)];
            assert_ne!(
                cell.bg,
                Color::Reset,
                "{label}: cell at ({x}, {y}) symbol={:?} has Reset bg",
                cell.symbol()
            );
        }
    }
}

fn key(code: KeyCode) -> Msg {
    Msg::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn run_palette_cmd(app: &mut App, cmd: &str) -> Vec<Effect> {
    let mut effects = update(app, key(KeyCode::Char(':')));
    for ch in cmd.chars() {
        effects.extend(update(app, key(KeyCode::Char(ch))));
    }
    effects.extend(update(app, key(KeyCode::Enter)));
    effects
}

#[test]
fn light_no_rgb_cells_in_256_or_ansi_frames_across_screens_and_modals() {
    for depth in [ColorDepth::Indexed256, ColorDepth::Ansi16] {
        let (mut app, img) = build_rich_light_app(depth);
        let tag = format!("Light/{depth:?}");

        let check = |buf: &Buffer, name: &str| {
            assert_no_rgb_cells(buf, &format!("{tag} {name}"));
            if depth == ColorDepth::Ansi16 {
                assert_ansi16_light_invariants(buf, &format!("{tag} {name}"));
            }
        };

        // 1. List (narrow + wide Preview) + Offline banner
        app.offline.is_offline = true;
        for (w, h) in [(132_u16, 28_u16), (170, 32)] {
            check(&render_buffer(&app, w, h), &format!("list {w}x{h}"));
        }
        app.offline.is_offline = false;

        // 2. Palette modal
        update(&mut app, key(KeyCode::Char(':')));
        check(&render_buffer(&app, 132, 28), "palette");
        update(&mut app, key(KeyCode::Esc));

        // 3. Help modal
        update(&mut app, key(KeyCode::Char('?')));
        check(&render_buffer(&app, 132, 28), "help");
        update(&mut app, key(KeyCode::Esc));

        // 4. Detail (all 4 tabs) + Composer (with active text selection!)
        let eff = update(&mut app, key(KeyCode::Enter));
        drive_encode_effects(&mut app, &img, eff);
        for (tab_key, tab_name) in [
            ('1', "overview"),
            ('2', "comments"),
            ('3', "attachments"),
            ('4', "links"),
        ] {
            let eff = update(&mut app, key(KeyCode::Char(tab_key)));
            drive_encode_effects(&mut app, &img, eff);
            check(&render_buffer(&app, 140, 32), &format!("detail/{tab_name}"));
        }

        // Open Image Viewer from Attachments tab
        let eff = update(&mut app, key(KeyCode::Char('3')));
        drive_encode_effects(&mut app, &img, eff);
        let eff = update(&mut app, key(KeyCode::Enter));
        drive_encode_effects(&mut app, &img, eff);
        assert!(matches!(app.active_screen(), Screen::ImageViewer(_)));
        check(&render_buffer(&app, 140, 32), "image_viewer");
        update(&mut app, key(KeyCode::Esc)); // pop ImageViewer

        // Composer with typed text and active selection
        update(&mut app, key(KeyCode::Char('c')));
        if let Some(Overlay::Composer(c)) = &mut app.overlay {
            c.insert_text_at_cursor("Selected light-theme text");
            c.textarea.select_all();
        }
        check(&render_buffer(&app, 140, 32), "composer+selection");
        if let Some(Overlay::Composer(c)) = &mut app.overlay {
            c.confirm_discard = false;
        }
        app.overlay = None;
        update(&mut app, key(KeyCode::Esc)); // pop Detail

        // 5. Board screen
        app.screens.push(Screen::Board);
        check(&render_buffer(&app, 140, 32), "board");
    }
}

#[test]
fn light_full_frame_background_is_painted_on_list_detail_board_image_viewer_and_modals() {
    for depth in [ColorDepth::Rgb, ColorDepth::Indexed256] {
        let (mut app, img) = build_rich_light_app(depth);
        let theme = app.theme();
        let expected_bg = theme.bg.bg.expect("light RGB/256 has explicit bg");
        let expected_surface = theme
            .surface
            .bg
            .expect("light RGB/256 has explicit surface");
        if depth == ColorDepth::Rgb {
            assert_eq!(expected_bg, Color::Rgb(0xf5, 0xf7, 0xfc));
            assert_eq!(expected_surface, Color::Rgb(0xff, 0xff, 0xff));
            assert_ne!(expected_bg, expected_surface);
        }

        // 1. List (narrow + wide Preview)
        assert_full_frame_bg_painted(
            &render_buffer(&app, 132, 28),
            &format!("Light/{depth:?} list"),
        );
        assert_full_frame_bg_painted(
            &render_buffer(&app, 170, 32),
            &format!("Light/{depth:?} list+preview"),
        );

        // 2. Detail (all 4 tabs)
        let eff = update(&mut app, key(KeyCode::Enter));
        drive_encode_effects(&mut app, &img, eff);
        for (tab_key, tab_name) in [
            ('1', "overview"),
            ('2', "comments"),
            ('3', "attachments"),
            ('4', "links"),
        ] {
            let eff = update(&mut app, key(KeyCode::Char(tab_key)));
            drive_encode_effects(&mut app, &img, eff);
            assert_full_frame_bg_painted(
                &render_buffer(&app, 140, 32),
                &format!("Light/{depth:?} detail/{tab_name}"),
            );
        }

        // 3. Image Viewer
        let eff = update(&mut app, key(KeyCode::Char('3')));
        drive_encode_effects(&mut app, &img, eff);
        let eff = update(&mut app, key(KeyCode::Enter));
        drive_encode_effects(&mut app, &img, eff);
        assert_full_frame_bg_painted(
            &render_buffer(&app, 140, 32),
            &format!("Light/{depth:?} image_viewer"),
        );
        update(&mut app, key(KeyCode::Esc));

        // 4. Composer modal
        update(&mut app, key(KeyCode::Char('c')));
        assert_full_frame_bg_painted(
            &render_buffer(&app, 140, 32),
            &format!("Light/{depth:?} composer modal"),
        );
        update(&mut app, key(KeyCode::Esc));

        // 5. Transition modal
        update(&mut app, key(KeyCode::Char('t')));
        if let Some(Overlay::Transition(tr)) = &app.overlay {
            let seq = tr.seq;
            update(
                &mut app,
                Msg::TransitionsLoaded {
                    seq,
                    key: "PROJ-101".to_string(),
                    result: Ok(vec![Transition {
                        id: "31".to_string(),
                        name: "Ready for Review".to_string(),
                        to_status_id: Some("4".to_string()),
                        to_status: "In Review".to_string(),
                        to_category: StatusCategory::Review,
                        has_screen: false,
                        fields: Vec::new(),
                    }]),
                },
            );
        }
        assert_full_frame_bg_painted(
            &render_buffer(&app, 140, 32),
            &format!("Light/{depth:?} transition modal"),
        );
        update(&mut app, key(KeyCode::Esc));

        // 6. Palette modal over List (verify raised modal surface cells)
        update(&mut app, key(KeyCode::Esc)); // pop Detail
        update(&mut app, key(KeyCode::Char(':')));
        let palette_buf = render_buffer(&app, 132, 28);
        assert_full_frame_bg_painted(&palette_buf, &format!("Light/{depth:?} palette modal"));
        let surface_cells = (0..palette_buf.area.height)
            .flat_map(|y| (0..palette_buf.area.width).map(move |x| (x, y)))
            .filter(|&(x, y)| palette_buf[(x, y)].bg == expected_surface)
            .count();
        assert!(
            surface_cells > 50,
            "Light/{depth:?}: expected raised surface cells {expected_surface:?}, got {surface_cells}"
        );
        update(&mut app, key(KeyCode::Esc));

        // 7. Board screen
        app.screens.push(Screen::Board);
        assert_full_frame_bg_painted(
            &render_buffer(&app, 140, 32),
            &format!("Light/{depth:?} board"),
        );
    }

    // ANSI-16 light theme keeps the terminal's own background (`Color::Reset`).
    let (ansi_app, _) = build_rich_light_app(ColorDepth::Ansi16);
    let ansi_buf = render_buffer(&ansi_app, 132, 28);
    let reset_bg_cells = (0..ansi_buf.area.height)
        .flat_map(|y| (0..ansi_buf.area.width).map(move |x| (x, y)))
        .filter(|&(x, y)| ansi_buf[(x, y)].bg == Color::Reset)
        .count();
    assert!(
        reset_bg_cells > 500,
        "ANSI-16 light theme must keep terminal background (Reset), got {reset_bg_cells}"
    );
}

#[test]
fn light_selected_row_preserves_semantic_colours_and_legibility_at_every_depth() {
    for depth in [ColorDepth::Rgb, ColorDepth::Indexed256, ColorDepth::Ansi16] {
        let (app, _) = build_rich_light_app(depth);
        let theme = app.theme();
        let expected_sel_bg = theme.selected_row.bg.expect("selected row has bg");
        let buf = render_buffer(&app, 140, 28);

        let selected_y = (0..buf.area.height)
            .find(|&y| {
                let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                row.contains("▶") && row.contains("PROJ-101")
            })
            .expect("selected row should be rendered");

        let find_col_x = |needle: &str| -> u16 {
            let needle_chars: Vec<char> = needle.chars().collect();
            let cells: Vec<&str> = (0..buf.area.width)
                .map(|x| buf[(x, selected_y)].symbol())
                .collect();
            (0..=cells.len().saturating_sub(needle_chars.len()))
                .find(|&x| {
                    needle_chars
                        .iter()
                        .enumerate()
                        .all(|(i, ch)| cells[x + i] == ch.to_string())
                })
                .unwrap_or_else(|| panic!("expected {needle:?} in selected row")) as u16
        };

        let bug_x = find_col_x("Bug");
        let status_x = find_col_x("In Progress");
        let pri_x = find_col_x("High");
        let summary_x = find_col_x("Verify light");
        let assignee_x = find_col_x("@alice");

        assert_eq!(buf[(bug_x, selected_y)].bg, expected_sel_bg);
        assert_eq!(
            Some(buf[(bug_x, selected_y)].fg),
            theme.issue_type_style("Bug").fg
        );
        assert_eq!(buf[(status_x, selected_y)].bg, expected_sel_bg);
        assert_eq!(
            Some(buf[(status_x, selected_y)].fg),
            theme.status_badge(StatusCategory::InProgress).fg
        );
        assert_eq!(buf[(pri_x, selected_y)].bg, expected_sel_bg);
        assert_eq!(
            Some(buf[(pri_x, selected_y)].fg),
            theme.priority_style(Some("High")).fg
        );
        assert_eq!(buf[(summary_x, selected_y)].bg, expected_sel_bg);
        assert_eq!(
            Some(buf[(summary_x, selected_y)].fg),
            theme.selected_row.fg,
            "Light/{depth:?}: selected summary must use selected_row fg (Black on Gray in ANSI-16)"
        );
        assert_eq!(buf[(assignee_x, selected_y)].bg, expected_sel_bg);
        assert_ne!(buf[(assignee_x, selected_y)].fg, expected_sel_bg);
    }
}

#[test]
fn light_inputs_and_composer_keep_cursor_and_selection_visible_at_every_depth() {
    for depth in [ColorDepth::Rgb, ColorDepth::Indexed256, ColorDepth::Ansi16] {
        let (mut app, _) = build_rich_light_app(depth);
        let theme = app.theme();

        // 1. Single-line input (JQL bar): cursor at end (`█`) and in middle (`REVERSED`).
        update(&mut app, key(KeyCode::Char('J')));
        let end_buf = render_buffer(&app, 120, 24);
        let has_end_cursor = (0..end_buf.area.height)
            .flat_map(|y| (0..end_buf.area.width).map(move |x| (x, y)))
            .any(|(x, y)| end_buf[(x, y)].symbol() == "█");
        assert!(
            has_end_cursor,
            "Light/{depth:?}: JQL input end cursor `█` must be rendered"
        );

        update(&mut app, key(KeyCode::Left));
        update(&mut app, key(KeyCode::Left));
        let mid_buf = render_buffer(&app, 120, 24);
        let mid_cursor_cell = mid_buf
            .content
            .iter()
            .find(|cell| cell.modifier.contains(Modifier::REVERSED))
            .expect("JQL middle cursor must use REVERSED modifier");
        if depth != ColorDepth::Ansi16 {
            assert_eq!(Some(mid_cursor_cell.fg), theme.text.fg);
            assert_ne!(mid_cursor_cell.bg, Color::Reset);
        }
        update(&mut app, key(KeyCode::Esc));

        // 2. Composer: empty placeholder cursor + non-empty cursor + active text selection.
        update(&mut app, key(KeyCode::Enter));
        update(&mut app, key(KeyCode::Char('c')));
        let empty_comp_buf = render_buffer(&app, 120, 28);
        let empty_cursor = empty_comp_buf
            .content
            .iter()
            .find(|cell| cell.modifier.contains(Modifier::REVERSED));
        assert!(
            empty_cursor.is_some(),
            "Light/{depth:?}: empty composer must render a visible REVERSED cursor"
        );

        if let Some(Overlay::Composer(c)) = &mut app.overlay {
            c.insert_text_at_cursor("Hello light theme");
            c.textarea.select_all();
        }
        let sel_comp_buf = render_buffer(&app, 120, 28);
        let expected_sel = theme.text_selection();
        let expected_sel_bg = expected_sel.bg.expect("text_selection sets bg");
        let mut selected_cells = 0_usize;
        let mut has_cursor = false;
        for y in 0..sel_comp_buf.area.height {
            for x in 0..sel_comp_buf.area.width {
                let cell = &sel_comp_buf[(x, y)];
                assert_ne!(
                    cell.bg,
                    Color::LightBlue,
                    "Light/{depth:?}: composer selection must never leak ratatui-textarea's LightBlue default"
                );
                if cell.modifier.contains(Modifier::REVERSED) {
                    has_cursor = true;
                }
                if cell.bg == expected_sel_bg
                    && ["H", "e", "l", "o", "g", "t"].contains(&cell.symbol())
                {
                    selected_cells += 1;
                    if let Some(fg) = expected_sel.fg {
                        assert_eq!(cell.fg, fg);
                    }
                }
            }
        }
        assert!(
            has_cursor,
            "Light/{depth:?}: composer cursor must stay visible with selection"
        );
        assert!(
            selected_cells >= 5,
            "Light/{depth:?}: expected selected text cells styled with {expected_sel:?}, got {selected_cells}"
        );
        if depth == ColorDepth::Indexed256 {
            assert_no_rgb_cells(&sel_comp_buf, "Light/256 composer selection");
        } else if depth == ColorDepth::Ansi16 {
            assert_ansi16_light_invariants(&sel_comp_buf, "Light/Ansi16 composer selection");
        }

        // 3. Dynamic FormTextarea (transition note) with cursor & active Shift+Left selection.
        app.overlay = None;
        update(&mut app, key(KeyCode::Char('t')));
        if let Some(Overlay::Transition(tr)) = &app.overlay {
            let seq = tr.seq;
            update(
                &mut app,
                Msg::TransitionsLoaded {
                    seq,
                    key: "PROJ-101".to_string(),
                    result: Ok(vec![Transition {
                        id: "31".to_string(),
                        name: "Start Review".to_string(),
                        to_status_id: Some("4".to_string()),
                        to_status: "In Review".to_string(),
                        to_category: StatusCategory::Review,
                        has_screen: true,
                        fields: Vec::new(),
                    }]),
                },
            );
        }
        update(&mut app, key(KeyCode::Enter));
        for ch in "Review note".chars() {
            update(&mut app, key(KeyCode::Char(ch)));
        }
        for _ in 0..6 {
            update(
                &mut app,
                Msg::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT)),
            );
        }
        let form_buf = render_buffer(&app, 120, 28);
        let form_sel_count = form_buf
            .content
            .iter()
            .filter(|cell| {
                assert_ne!(cell.bg, Color::LightBlue);
                cell.bg == expected_sel_bg && ["w", "n", "o", "t", "e"].contains(&cell.symbol())
            })
            .count();
        assert!(
            form_sel_count >= 4,
            "Light/{depth:?}: form textarea selection must use theme.text_selection(), got {form_sel_count}"
        );
    }
}

#[test]
fn live_theme_switching_both_ways_across_list_modal_board_and_image_viewer() {
    for depth in [ColorDepth::Rgb, ColorDepth::Indexed256, ColorDepth::Ansi16] {
        let (mut app, img) = build_rich_light_app(depth);
        // Start in Dark mode so we test Dark -> Light -> Dark across every screen.
        app.theme_kind = ThemeKind::Dark;
        let dark_bg = Theme::dark_for_depth(depth).bg.bg;
        let light_bg = Theme::light_for_depth(depth).bg.bg;

        let backend = TestBackend::new(140, 32);
        let mut terminal = Terminal::new(backend).expect("test terminal");

        let assert_buffer_clean = |buf: &Buffer, kind: ThemeKind, label: &str| match depth {
            ColorDepth::Rgb => {
                assert_full_frame_bg_painted(buf, label);
                let forbidden = if kind == ThemeKind::Light {
                    dark_bg.expect("dark RGB bg")
                } else {
                    light_bg.expect("light RGB bg")
                };
                for y in 0..buf.area.height {
                    for x in 0..buf.area.width {
                        assert_ne!(
                            buf[(x, y)].bg,
                            forbidden,
                            "{label}: leftover previous-theme bg {forbidden:?} at ({x}, {y})"
                        );
                    }
                }
            }
            ColorDepth::Indexed256 => {
                assert_full_frame_bg_painted(buf, label);
                assert_no_rgb_cells(buf, label);
                let forbidden = if kind == ThemeKind::Light {
                    dark_bg.expect("dark 256 bg")
                } else {
                    light_bg.expect("light 256 bg")
                };
                for y in 0..buf.area.height {
                    for x in 0..buf.area.width {
                        assert_ne!(
                            buf[(x, y)].bg,
                            forbidden,
                            "{label}: leftover previous-theme 256 bg {forbidden:?} at ({x}, {y})"
                        );
                    }
                }
            }
            ColorDepth::Ansi16 => {
                if kind == ThemeKind::Light {
                    assert_ansi16_light_invariants(buf, label);
                } else {
                    assert_no_rgb_cells(buf, label);
                }
            }
        };

        // 1. List screen: Dark -> Light -> Dark
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Dark,
            &format!("{depth:?} list dark"),
        );

        run_palette_cmd(&mut app, "theme light");
        assert_eq!(app.theme_kind, ThemeKind::Light);
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Light,
            &format!("{depth:?} list light"),
        );

        // 2. While a modal (Help and Composer with active text selection) is open -> switch both ways
        update(&mut app, key(KeyCode::Char('?')));
        assert!(matches!(app.overlay, Some(Overlay::Help(_))));
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Light,
            &format!("{depth:?} help modal light"),
        );
        update(&mut app, key(KeyCode::Esc));

        run_palette_cmd(&mut app, "theme dark");
        assert_eq!(app.theme_kind, ThemeKind::Dark);
        update(&mut app, key(KeyCode::Char('?')));
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Dark,
            &format!("{depth:?} help modal dark"),
        );
        update(&mut app, key(KeyCode::Esc));

        // Composer modal open with active selection: toggle Dark -> Light -> Dark directly.
        update(&mut app, key(KeyCode::Char('c')));
        if let Some(Overlay::Composer(c)) = &mut app.overlay {
            c.insert_text_at_cursor("Live theme modal check");
            c.textarea.select_all();
        }
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Dark,
            &format!("{depth:?} composer modal dark"),
        );
        app.theme_kind = ThemeKind::Light;
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Light,
            &format!("{depth:?} composer modal light"),
        );
        app.theme_kind = ThemeKind::Dark;
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Dark,
            &format!("{depth:?} composer modal back to dark"),
        );
        app.overlay = None;

        // 3. Board screen: Dark -> Light -> Dark
        app.screens.push(Screen::Board);
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Dark,
            &format!("{depth:?} board dark"),
        );

        run_palette_cmd(&mut app, "theme light");
        assert_eq!(app.theme_kind, ThemeKind::Light);
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Light,
            &format!("{depth:?} board light"),
        );

        run_palette_cmd(&mut app, "theme toggle");
        assert_eq!(app.theme_kind, ThemeKind::Dark);
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Dark,
            &format!("{depth:?} board back to dark"),
        );
        app.screens.pop(); // leave Board

        // 4. Image Viewer screen: Dark -> Light -> Dark (with transparent PNG re-encode!)
        let eff = update(&mut app, key(KeyCode::Enter));
        drive_encode_effects(&mut app, &img, eff);
        let eff = update(&mut app, key(KeyCode::Char('3')));
        drive_encode_effects(&mut app, &img, eff);
        let eff = update(&mut app, key(KeyCode::Enter));
        assert!(drive_encode_effects(&mut app, &img, eff) > 0);
        assert!(matches!(app.active_screen(), Screen::ImageViewer(_)));

        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Dark,
            &format!("{depth:?} image viewer dark"),
        );

        let reencode_light = run_palette_cmd(&mut app, "theme light");
        assert_eq!(app.theme_kind, ThemeKind::Light);
        assert!(
            drive_encode_effects(&mut app, &img, reencode_light) > 0,
            "{depth:?}: switching to light in ImageViewer must re-encode half-block PNG"
        );
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Light,
            &format!("{depth:?} image viewer light"),
        );

        let reencode_dark = run_palette_cmd(&mut app, "theme dark");
        assert_eq!(app.theme_kind, ThemeKind::Dark);
        assert!(
            drive_encode_effects(&mut app, &img, reencode_dark) > 0,
            "{depth:?}: switching back to dark in ImageViewer must re-encode half-block PNG"
        );
        terminal.draw(|f| ui::view(f, &app)).unwrap();
        assert_buffer_clean(
            terminal.backend().buffer(),
            ThemeKind::Dark,
            &format!("{depth:?} image viewer back to dark"),
        );
    }
}
