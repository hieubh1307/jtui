//! Integration tests for UX3 dark theme: colour-depth isolation (no RGB in 256/ANSI frames),
//! full-frame background painting across screens and modals, selected-row readability with
//! preserved semantic colours, live `:theme` switching, and half-block inline images.

use std::fs;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, DetailTab, EncodeTarget, EncodedImage, ImageLoadState, Msg, Overlay, Screen, update,
};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::doc::wiki::parse_wiki;
use jtui::domain::{
    Attachment, BoardColumn, BoardConfig, BoardStatus, Comment, DeploymentType, Issue, IssueLink,
    IssueStub, SearchPage, Sprint, StatusCategory, Transition, User, parse_jira_timestamp_unix,
};
use jtui::media::{DecodedImage, PickerInit, decode_image_bytes, encode_inline_sliced};
use jtui::ui;
use jtui::ui::theme::{ColorDepth, Theme, ThemeKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Color;

fn build_rich_app(depth: ColorDepth) -> App {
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

    let mut app = App::new(
        Config::default(),
        "work".to_string(),
        &profile,
        DeploymentType::DataCenter,
    );
    app.color_depth = depth;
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

    let description = parse_wiki(
        "h2. Overview\n\n\
         Investigate rendering with *bold*, {{inline_code}}, and [~bob].\n\n\
         bq. Quoted detail note for style verification.\n\n\
         !probe.png|width=64,height=64!",
    );
    let comment = Comment {
        id: "c-1".to_string(),
        author: Some(bob.clone()),
        body: parse_wiki("Looks good to me, ready for review."),
        raw_body: None,
        created: Some("2026-12-17T10:15:00.000+0700".to_string()),
        updated: None,
    };
    let attachment = Attachment {
        id: "att-1".to_string(),
        filename: "probe.png".to_string(),
        mime_type: "image/png".to_string(),
        size_bytes: 1024,
        content_url: "https://example-site.atlassian.net/secure/attachment/att-1/probe.png"
            .to_string(),
        author: Some(alice.clone()),
        created: Some("2026-12-17T10:10:00.000+0700".to_string()),
    };

    let issues = vec![
        Issue {
            key: "PROJ-101".to_string(),
            id: "101".to_string(),
            summary: "Fix dark theme selected row legibility".to_string(),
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
            description: description.clone(),
            comments: vec![comment.clone()],
            attachments: vec![attachment],
            links: vec![IssueLink {
                relation: "blocks".to_string(),
                target: IssueStub {
                    key: "PROJ-102".to_string(),
                    summary: "Polish board cards".to_string(),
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
            summary: "Polish board cards".to_string(),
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
            summary: "Ship documentation update".to_string(),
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

    // Populate board state so Screen::Board renders full columns & cards.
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
    let board_cfg = BoardConfig {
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
    };
    app.board.apply_config(board_cfg);
    app.board.issues = issues;
    app.board.loading_config = false;
    app.board.loading_issues = false;

    app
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

fn assert_no_rgb_or_indexed_cells(buf: &Buffer, label: &str) {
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

#[test]
fn no_rgb_cells_in_256_or_ansi_frames_across_screens_and_modals() {
    for depth in [ColorDepth::Indexed256, ColorDepth::Ansi16] {
        let mut app = build_rich_app(depth);
        let tag = format!("{depth:?}");

        // 1. List (narrow + wide with Preview pane)
        for (w, h) in [(132_u16, 28_u16), (170, 32)] {
            let buf = render_buffer(&app, w, h);
            assert_no_rgb_cells(&buf, &format!("{tag} list {w}x{h}"));
            if depth == ColorDepth::Ansi16 {
                assert_no_rgb_or_indexed_cells(&buf, &format!("{tag} list {w}x{h}"));
            }
        }

        // 2. Palette modal over List
        update(&mut app, key(KeyCode::Char(':')));
        assert!(matches!(app.overlay, Some(Overlay::Palette(_))));
        let palette_buf = render_buffer(&app, 132, 28);
        assert_no_rgb_cells(&palette_buf, &format!("{tag} palette"));
        if depth == ColorDepth::Ansi16 {
            assert_no_rgb_or_indexed_cells(&palette_buf, &format!("{tag} palette"));
        }
        update(&mut app, key(KeyCode::Esc));

        // 3. Help modal over List
        update(&mut app, key(KeyCode::Char('?')));
        let help_buf = render_buffer(&app, 132, 28);
        assert_no_rgb_cells(&help_buf, &format!("{tag} help"));
        if depth == ColorDepth::Ansi16 {
            assert_no_rgb_or_indexed_cells(&help_buf, &format!("{tag} help"));
        }
        update(&mut app, key(KeyCode::Esc));

        // 4. Detail (all 4 tabs) + Composer modal
        update(&mut app, key(KeyCode::Enter));
        assert!(matches!(app.active_screen(), Screen::Detail(_)));
        for (tab_key, tab_name) in [
            ('1', "overview"),
            ('2', "comments"),
            ('3', "attachments"),
            ('4', "links"),
        ] {
            update(&mut app, key(KeyCode::Char(tab_key)));
            let buf = render_buffer(&app, 140, 32);
            assert_no_rgb_cells(&buf, &format!("{tag} detail/{tab_name}"));
            if depth == ColorDepth::Ansi16 {
                assert_no_rgb_or_indexed_cells(&buf, &format!("{tag} detail/{tab_name}"));
            }
        }

        update(&mut app, key(KeyCode::Char('c')));
        let composer_buf = render_buffer(&app, 140, 32);
        assert_no_rgb_cells(&composer_buf, &format!("{tag} composer"));
        if depth == ColorDepth::Ansi16 {
            assert_no_rgb_or_indexed_cells(&composer_buf, &format!("{tag} composer"));
        }
        update(&mut app, key(KeyCode::Esc));
        update(&mut app, key(KeyCode::Esc)); // pop Detail

        // 5. Board screen
        app.screens.push(Screen::Board);
        let board_buf = render_buffer(&app, 140, 32);
        assert_no_rgb_cells(&board_buf, &format!("{tag} board"));
        if depth == ColorDepth::Ansi16 {
            assert_no_rgb_or_indexed_cells(&board_buf, &format!("{tag} board"));
        }
    }
}

#[test]
fn full_frame_background_is_painted_on_list_detail_board_and_modals_for_rgb_and_256() {
    for depth in [ColorDepth::Rgb, ColorDepth::Indexed256] {
        let mut app = build_rich_app(depth);
        let theme = app.theme();
        let expected_surface = theme.surface.bg.expect("RGB/256 has explicit surface bg");
        let expected_bg = theme.bg.bg.expect("RGB/256 has explicit bg");
        assert_ne!(expected_surface, expected_bg);

        // 1. List (narrow + wide with Preview)
        assert_full_frame_bg_painted(&render_buffer(&app, 132, 28), &format!("{depth:?} list"));
        assert_full_frame_bg_painted(
            &render_buffer(&app, 170, 32),
            &format!("{depth:?} list+preview"),
        );

        // 2. Detail (Overview, Comments, Attachments, Links)
        update(&mut app, key(KeyCode::Enter));
        for (tab_key, tab_name) in [
            ('1', "overview"),
            ('2', "comments"),
            ('3', "attachments"),
            ('4', "links"),
        ] {
            update(&mut app, key(KeyCode::Char(tab_key)));
            assert_full_frame_bg_painted(
                &render_buffer(&app, 140, 32),
                &format!("{depth:?} detail/{tab_name}"),
            );
        }

        // 3. Composer modal (cleared region must use raised surface, zero Reset patches)
        update(&mut app, key(KeyCode::Char('c')));
        let composer_buf = render_buffer(&app, 140, 32);
        assert_full_frame_bg_painted(&composer_buf, &format!("{depth:?} composer modal"));
        update(&mut app, key(KeyCode::Esc));

        // 4. Transition modal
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
        let transition_buf = render_buffer(&app, 140, 32);
        assert_full_frame_bg_painted(&transition_buf, &format!("{depth:?} transition modal"));
        update(&mut app, key(KeyCode::Esc));

        // 5. Palette modal over List: verify full frame AND raised modal surface presence.
        update(&mut app, key(KeyCode::Esc)); // pop Detail
        update(&mut app, key(KeyCode::Char(':')));
        let palette_buf = render_buffer(&app, 132, 28);
        assert_full_frame_bg_painted(&palette_buf, &format!("{depth:?} palette modal"));
        let surface_cells = (0..palette_buf.area.height)
            .flat_map(|y| (0..palette_buf.area.width).map(move |x| (x, y)))
            .filter(|&(x, y)| palette_buf[(x, y)].bg == expected_surface)
            .count();
        assert!(
            surface_cells > 50,
            "{depth:?}: expected modal cells painted with raised surface {expected_surface:?}, found {surface_cells}"
        );
        update(&mut app, key(KeyCode::Esc));

        // 6. Board screen
        app.screens.push(Screen::Board);
        let board_buf = render_buffer(&app, 140, 32);
        assert_full_frame_bg_painted(&board_buf, &format!("{depth:?} board"));
    }

    // ANSI-16 dark theme must keep the terminal's own background (`Color::Reset`).
    let ansi_app = build_rich_app(ColorDepth::Ansi16);
    let ansi_buf = render_buffer(&ansi_app, 132, 28);
    let reset_bg_cells = (0..ansi_buf.area.height)
        .flat_map(|y| (0..ansi_buf.area.width).map(move |x| (x, y)))
        .filter(|&(x, y)| ansi_buf[(x, y)].bg == Color::Reset)
        .count();
    assert!(
        reset_bg_cells > 500,
        "ANSI-16 dark theme should keep terminal background (Reset), got only {reset_bg_cells}"
    );
}

#[test]
fn selected_row_preserves_semantic_colours_and_keeps_muted_legible_at_every_depth() {
    for depth in [ColorDepth::Rgb, ColorDepth::Indexed256, ColorDepth::Ansi16] {
        let app = build_rich_app(depth);
        let theme = app.theme();
        let expected_sel_bg = theme.selected_row.bg.expect("selected row has bg");
        let buf = render_buffer(&app, 140, 28);

        // Locate the row containing the selected marker `▶` and `PROJ-101`.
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

        // Check Bug (type), In Progress (status), High (priority), @alice (assignee), img:1 (media), and 2m (updated).
        let bug_x = find_col_x("Bug");
        let status_x = find_col_x("In Progress");
        let pri_x = find_col_x("High");
        let assignee_x = find_col_x("@alice");
        let media_x = find_col_x("img:1");
        let updated_x = find_col_x("2m");

        assert_eq!(buf[(bug_x, selected_y)].bg, expected_sel_bg);
        assert_eq!(
            Some(buf[(bug_x, selected_y)].fg),
            theme.issue_type_style("Bug").fg,
            "{depth:?}: Bug issue type colour must be preserved on selected row"
        );

        assert_eq!(buf[(status_x, selected_y)].bg, expected_sel_bg);
        assert_eq!(
            Some(buf[(status_x, selected_y)].fg),
            theme.status_badge(StatusCategory::InProgress).fg,
            "{depth:?}: Status colour must be preserved on selected row"
        );

        assert_eq!(buf[(pri_x, selected_y)].bg, expected_sel_bg);
        assert_eq!(
            Some(buf[(pri_x, selected_y)].fg),
            theme.priority_style(Some("High")).fg,
            "{depth:?}: Priority colour must be preserved on selected row"
        );

        for (col_name, col_x) in [
            ("assignee", assignee_x),
            ("media", media_x),
            ("updated", updated_x),
        ] {
            assert_eq!(buf[(col_x, selected_y)].bg, expected_sel_bg);
            assert_eq!(
                Some(buf[(col_x, selected_y)].fg),
                theme.muted.fg,
                "{depth:?}: {col_name} column uses muted style"
            );
            assert_ne!(
                buf[(col_x, selected_y)].fg,
                buf[(col_x, selected_y)].bg,
                "{depth:?}: {col_name} muted foreground must never match selected_row background"
            );
        }
    }
}

#[test]
fn live_theme_switching_in_both_directions_leaves_no_leftover_colours() {
    for depth in [ColorDepth::Rgb, ColorDepth::Indexed256] {
        let mut app = build_rich_app(depth);
        let backend = TestBackend::new(132, 28);
        let mut terminal = Terminal::new(backend).expect("test terminal");

        // 1. Start in Dark mode -> full-frame bg painted.
        terminal
            .draw(|frame| ui::view(frame, &app))
            .expect("draw dark frame");
        assert_full_frame_bg_painted(
            terminal.backend().buffer(),
            &format!("{depth:?} initial dark"),
        );

        // 2. Switch to Light via `:theme light` -> full-frame light bg painted, zero dark-bg leftovers.
        let dark_bg = app.theme().bg.bg.expect("dark theme has explicit bg");
        update(&mut app, key(KeyCode::Char(':')));
        for ch in "theme light".chars() {
            update(&mut app, key(KeyCode::Char(ch)));
        }
        update(&mut app, key(KeyCode::Enter));
        assert_eq!(app.theme_kind, ThemeKind::Light);
        assert_eq!(app.theme(), Theme::light_for_depth(depth));
        let light_bg = app.theme().bg.bg.expect("light RGB/256 has explicit bg");
        assert_ne!(dark_bg, light_bg);

        terminal
            .draw(|frame| ui::view(frame, &app))
            .expect("draw light frame");
        assert_full_frame_bg_painted(
            terminal.backend().buffer(),
            &format!("{depth:?} switched to light"),
        );
        if depth == ColorDepth::Indexed256 {
            assert_no_rgb_cells(
                terminal.backend().buffer(),
                "256 switched to light must not emit RGB",
            );
        }
        for y in 0..28 {
            for x in 0..132 {
                assert_ne!(
                    terminal.backend().buffer()[(x, y)].bg,
                    dark_bg,
                    "{depth:?}: leftover dark bg at ({x}, {y}) after switching to light"
                );
            }
        }

        // 3. Switch back to Dark via `:theme toggle` -> full-frame dark bg restored with no light leftovers.
        update(&mut app, key(KeyCode::Char(':')));
        for ch in "theme toggle".chars() {
            update(&mut app, key(KeyCode::Char(ch)));
        }
        update(&mut app, key(KeyCode::Enter));
        assert_eq!(app.theme_kind, ThemeKind::Dark);

        terminal
            .draw(|frame| ui::view(frame, &app))
            .expect("draw dark frame again");
        assert_full_frame_bg_painted(
            terminal.backend().buffer(),
            &format!("{depth:?} toggled back to dark"),
        );
        if depth == ColorDepth::Indexed256 {
            assert_no_rgb_cells(
                terminal.backend().buffer(),
                "256 toggled back to dark must not emit RGB",
            );
        }
        for y in 0..28 {
            for x in 0..132 {
                assert_ne!(
                    terminal.backend().buffer()[(x, y)].bg,
                    light_bg,
                    "{depth:?}: leftover light bg at ({x}, {y}) after toggling back to dark"
                );
            }
        }
    }
}

#[test]
fn inline_halfblocks_image_renders_cleanly_on_dark_rgb_background() {
    let mut app = build_rich_app(ColorDepth::Rgb);
    let init = PickerInit::halfblocks_for_test();
    let picker = init.picker.clone().expect("halfblocks picker");
    app.set_picker_init(init);
    app.terminal_size = (132, 34);

    // Open Detail Overview containing `!probe.png!`.
    update(&mut app, key(KeyCode::Enter));
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.tab == DetailTab::Overview
    ));

    // Decode fixture PNG and populate inline sliced image protocol.
    let bytes = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/probe.png"))
        .expect("probe.png fixture");
    let (img, w, h) = decode_image_bytes(&bytes).expect("decode probe.png");
    let decoded = DecodedImage {
        image: img.clone(),
        width: w,
        height: h,
        cache_path: PathBuf::from("/tmp/probe.png"),
    };
    app.media
        .images
        .insert("att-1".to_string(), ImageLoadState::Ready(decoded));

    // Trigger media planning by sending a resize and encode the requested inline target.
    let effects = update(&mut app, Msg::Resize(132, 34));
    let inline_target = effects
        .into_iter()
        .find_map(|eff| match eff {
            jtui::app::Effect::EncodeImage {
                target: target @ EncodeTarget::Inline(_),
            } => Some(target),
            _ => None,
        })
        .expect("should plan inline image encode");
    let EncodeTarget::Inline(ref key_spec) = inline_target else {
        unreachable!();
    };
    let sliced = encode_inline_sliced(
        &picker,
        &img,
        key_spec.width,
        key_spec.height,
        app.image_encode_options(),
    )
    .expect("encode inline halfblocks");
    update(
        &mut app,
        Msg::ImageEncoded {
            target: inline_target,
            result: Ok(EncodedImage::Inline(sliced)),
        },
    );

    let buf = render_buffer(&app, 132, 34);
    assert_full_frame_bg_painted(&buf, "dark RGB detail with inline halfblocks");

    // Verify half-block image cells (`▀`) actually rendered with non-Reset pixel colours.
    let halfblock_cells = (0..buf.area.height)
        .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
        .filter(|&(x, y)| buf[(x, y)].symbol() == "▀")
        .count();
    assert!(
        halfblock_cells > 0,
        "expected rendered half-block image cells (`▀`) on Dark RGB Detail Overview"
    );
}
