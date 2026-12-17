//! Integration and snapshot tests for P1d: Kanban board screen, horizontal scroll,
//! board picker modal, `H`/`L` card-move transition resolution (direct & M4 required fields),
//! quick fuzzy/assignee filters, and Detail/List navigation.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, BoardPickerStep, Effect, Msg, Overlay, Screen, ToastLevel, TransitionStep, update,
};
use jtui::config::{Config, ProfileConfig};
use jtui::domain::{
    AllowedValue, Board, BoardColumn, BoardConfig, BoardPage, BoardStatus, DeploymentType,
    FieldMeta, Issue, SearchPage, Sprint, StatusCategory, Transition, User,
    parse_jira_timestamp_unix,
};
use jtui::ui;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn render_to_string(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test backend initializes");
    terminal
        .draw(|frame| ui::view(frame, app))
        .expect("draw succeeds");
    let buf = terminal.backend().buffer().clone();
    let mut lines = Vec::with_capacity(usize::from(height));
    for y in 0..height {
        let mut row = String::new();
        for x in 0..width {
            row.push_str(buf[(x, y)].symbol());
        }
        lines.push(row.trim_end().to_string());
    }
    lines.join("\n")
}

fn user(id: &str, handle: &str, name: &str) -> User {
    User {
        id: id.to_string(),
        display_name: name.to_string(),
        handle: Some(handle.to_string()),
        email: Some(format!("{handle}@example.com")),
        active: true,
    }
}

fn sample_board_config() -> BoardConfig {
    BoardConfig {
        id: 42,
        name: "PROJ".to_string(),
        board_type: "scrum".to_string(),
        columns: vec![
            BoardColumn {
                name: "New / To Do".to_string(),
                statuses: vec![BoardStatus {
                    id: "10000".to_string(),
                    name: Some("New".to_string()),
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
                min: Some(1),
                max: Some(5),
            },
            BoardColumn {
                name: "Ready for Staging".to_string(),
                statuses: vec![BoardStatus {
                    id: "10001".to_string(),
                    name: Some("Ready for staging".to_string()),
                }],
                min: None,
                max: None,
            },
            BoardColumn {
                name: "Done".to_string(),
                statuses: vec![BoardStatus {
                    id: "10002".to_string(),
                    name: Some("Done".to_string()),
                }],
                min: None,
                max: None,
            },
        ],
        constraint_type: Some("issueCount".to_string()),
    }
}

fn sample_sprint() -> Sprint {
    Sprint {
        id: 240,
        name: "Sprint 24".to_string(),
        state: "active".to_string(),
        start_date: Some("2026-12-08T10:20:00.000+0700".to_string()),
        end_date: Some("2026-12-22T10:20:00.000+0700".to_string()),
        goal: Some("Polish Kanban board and Vietnamese i18n".to_string()),
    }
}

fn sample_board_issues() -> Vec<Issue> {
    let alice = user("acc-alice", "alice", "Alice Nguyen");
    let bob = user("acc-bob", "bob", "Bob Wilson");
    let minh = user("acc-minh", "minh", "Minh Pham");
    let lan = user("acc-lan", "lan", "Lan Tran");

    vec![
        Issue {
            key: "PROJ-1048".into(),
            summary: "Add multi-currency rounding for VNĐ & USD".into(),
            issue_type: "Story".into(),
            status: "New".into(),
            status_id: Some("10000".into()),
            status_category: StatusCategory::ToDo,
            priority: Some("High".into()),
            assignee: Some(alice.clone()),
            updated: Some("2026-12-17T09:52:00.000+0700".into()),
            image_count: 1,
            comment_count: 2,
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1051".into(),
            summary: "Tối ưu truy vấn phân trang lịch sử đặt phòng".into(),
            issue_type: "Task".into(),
            status: "New".into(),
            status_id: Some("10000".into()),
            status_category: StatusCategory::ToDo,
            priority: Some("Low".into()),
            assignee: Some(lan.clone()),
            updated: Some("2026-12-17T06:20:00.000+0700".into()),
            image_count: 0,
            comment_count: 0,
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1042".into(),
            summary: "Sửa lỗi hiển thị danh sách khi tên dài có dấu".into(),
            issue_type: "Bug".into(),
            status: "In Progress".into(),
            status_id: Some("3".into()),
            status_category: StatusCategory::InProgress,
            priority: Some("High".into()),
            assignee: Some(minh.clone()),
            updated: Some("2026-12-17T10:08:00.000+0700".into()),
            image_count: 2,
            comment_count: 3,
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1039".into(),
            summary: "Race condition on webhook retry queue".into(),
            issue_type: "Bug".into(),
            status: "In Progress".into(),
            status_id: Some("3".into()),
            status_category: StatusCategory::InProgress,
            priority: Some("High".into()),
            assignee: Some(bob.clone()),
            updated: Some("2026-12-17T08:20:00.000+0700".into()),
            image_count: 1,
            comment_count: 5,
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1041".into(),
            summary: "Export monthly occupancy CSV with UTF-8 BOM".into(),
            issue_type: "Story".into(),
            status: "In Progress".into(),
            status_id: Some("3".into()),
            status_category: StatusCategory::InProgress,
            priority: Some("Medium".into()),
            assignee: Some(minh.clone()),
            updated: Some("2026-12-17T07:20:00.000+0700".into()),
            image_count: 0,
            comment_count: 1,
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1045".into(),
            summary: "Cập nhật bộ lọc tìm kiếm theo ngày nhận phòng".into(),
            issue_type: "Task".into(),
            status: "Ready for staging".into(),
            status_id: Some("10001".into()),
            status_category: StatusCategory::Review,
            priority: Some("Medium".into()),
            assignee: Some(lan.clone()),
            updated: Some("2026-12-17T09:20:00.000+0700".into()),
            image_count: 0,
            comment_count: 4,
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1036".into(),
            summary: "Fix OAuth refresh token loop after 24h idle".into(),
            issue_type: "Bug".into(),
            status: "Ready for staging".into(),
            status_id: Some("10001".into()),
            status_category: StatusCategory::Review,
            priority: Some("Medium".into()),
            assignee: Some(alice.clone()),
            updated: Some("2026-12-17T05:20:00.000+0700".into()),
            image_count: 1,
            comment_count: 3,
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1033".into(),
            summary: "Hiển thị cảnh báo hết phòng trên màn hình QT".into(),
            issue_type: "Story".into(),
            status: "Done".into(),
            status_id: Some("10002".into()),
            status_category: StatusCategory::Done,
            priority: Some("Medium".into()),
            assignee: Some(bob),
            updated: Some("2026-12-16T10:20:00.000+0700".into()),
            image_count: 2,
            comment_count: 6,
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1029".into(),
            summary: "Migrate CI cache key to Cargo.lock v4 hash".into(),
            issue_type: "Task".into(),
            status: "Done".into(),
            status_id: Some("10002".into()),
            status_category: StatusCategory::Done,
            priority: Some("Low".into()),
            assignee: Some(minh),
            updated: Some("2026-12-15T10:20:00.000+0700".into()),
            image_count: 0,
            comment_count: 2,
            ..Issue::default()
        },
    ]
}

fn app_with_loaded_board(board_id: Option<u64>) -> App {
    let profile = ProfileConfig {
        base_url: "https://example-site.atlassian.net".into(),
        default_project: Some("PROJ".into()),
        board_id,
        ..ProfileConfig::default()
    };
    let mut app = App::new(
        Config::default(),
        "work".into(),
        &profile,
        DeploymentType::Cloud,
    );
    app.now_unix_secs =
        parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("valid timestamp");
    app.current_user = Some(user("acc-minh", "minh", "Minh Pham"));
    app.terminal_size = (140, 36);
    app
}

fn load_default_board_into(app: &mut App) {
    // Press `B` from List -> activates configured board_id 42.
    let effects = update(
        app,
        Msg::Key(KeyEvent::new(KeyCode::Char('B'), KeyModifiers::SHIFT)),
    );
    assert_eq!(app.active_screen(), &Screen::Board);
    let seq = match effects.as_slice() {
        [Effect::FetchBoardConfig { seq, board_id: 42 }] => *seq,
        other => panic!("expected FetchBoardConfig(42), got {other:?}"),
    };

    let sprint_effects = update(
        app,
        Msg::BoardConfigLoaded {
            seq,
            board_id: 42,
            result: Ok(sample_board_config()),
        },
    );
    assert!(matches!(
        sprint_effects.as_slice(),
        [Effect::FetchBoardActiveSprint { board_id: 42, .. }]
    ));

    let issues_effects = update(
        app,
        Msg::BoardActiveSprintLoaded {
            seq,
            board_id: 42,
            result: Ok(Some(sample_sprint())),
        },
    );
    assert!(matches!(
        issues_effects.as_slice(),
        [Effect::FetchSprintIssues {
            board_id: 42,
            sprint_id: 240,
            append: false,
            ..
        }]
    ));

    let _ = update(
        app,
        Msg::BoardIssuesLoaded {
            seq,
            board_id: 42,
            append: false,
            result: Ok(SearchPage {
                issues: sample_board_issues(),
                next: None,
                total: Some(9),
                is_last: true,
            }),
        },
    );
}

#[test]
fn board_c1_full_width_navigation_detail_return_and_horizontal_scroll_snapshots() {
    let mut app = app_with_loaded_board(Some(42));
    load_default_board_into(&mut app);

    // Move column focus right (`l`) onto IN PROGRESS so PROJ-1042 is highlighted like mockup C1.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)),
    );
    assert_eq!(app.board.focused_col, 1);
    assert_eq!(
        app.board.selected_issue().map(|i| i.key.as_str()),
        Some("PROJ-1042")
    );

    let full_snap = render_to_string(&app, 140, 36);
    insta::assert_snapshot!("kanban_board_c1_140x36", full_snap);

    // Move card down (`j`) to PROJ-1039 and open Detail (`Enter`), then `Esc` back to Board.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
    );
    assert_eq!(
        app.board.selected_issue().map(|i| i.key.as_str()),
        Some("PROJ-1039")
    );
    let detail_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.key == "PROJ-1039"
    ));
    assert!(matches!(
        detail_effects.as_slice(),
        [Effect::FetchIssue { key, .. }] if key == "PROJ-1039"
    ));

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert_eq!(app.active_screen(), &Screen::Board);

    // Narrow viewport (72 cols -> 2 columns fit): press `l` to scroll horizontally onto Ready for Staging.
    let _ = update(&mut app, Msg::Resize(72, 28));
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)),
    );
    assert_eq!(app.board.focused_col, 2);
    assert_eq!(app.board.horizontal_offset, 1);

    let narrow_snap = render_to_string(&app, 72, 28);
    insta::assert_snapshot!("kanban_board_narrow_hscroll_72x28", narrow_snap);

    // `v` returns cleanly from Board back to List view.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE)),
    );
    assert_eq!(app.active_screen(), &Screen::List);
}

#[test]
fn board_picker_opens_when_board_id_absent_and_filters_boards() {
    let mut app = app_with_loaded_board(None);

    // Pressing `B` without `board_id` opens the Agile board picker overlay.
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('B'), KeyModifiers::SHIFT)),
    );
    let seq = match effects.as_slice() {
        [
            Effect::FetchBoards {
                seq,
                project_key: Some(proj),
            },
        ] if proj == "PROJ" => *seq,
        other => panic!("expected FetchBoards(PROJ), got {other:?}"),
    };
    assert!(matches!(
        app.overlay,
        Some(Overlay::BoardPicker(ref bp)) if matches!(bp.step, BoardPickerStep::Loading)
    ));

    let _ = update(
        &mut app,
        Msg::BoardsLoaded {
            seq,
            result: Ok(BoardPage {
                boards: vec![
                    Board {
                        id: 42,
                        name: "PROJ Sprint Board".into(),
                        board_type: "scrum".into(),
                        project_key: Some("PROJ".into()),
                        project_name: Some("Booking Platform".into()),
                    },
                    Board {
                        id: 55,
                        name: "PROJ Kanban Ops".into(),
                        board_type: "kanban".into(),
                        project_key: Some("PROJ".into()),
                        project_name: Some("Booking Platform".into()),
                    },
                ],
                next: None,
                total: Some(2),
                is_last: true,
            }),
        },
    );

    let picker_snap = render_to_string(&app, 120, 26);
    insta::assert_snapshot!("board_picker_modal_120x26", picker_snap);

    // Type "kanban" to filter down to board #55, then press Enter to open it.
    for ch in "kanban".chars() {
        let _ = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
        );
    }
    let open_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());
    assert_eq!(app.active_screen(), &Screen::Board);
    assert_eq!(app.board.board_id, Some(55));
    assert!(matches!(
        open_effects.as_slice(),
        [Effect::FetchBoardConfig { board_id: 55, .. }]
    ));
}

#[test]
fn board_card_move_hl_handles_direct_submit_required_fields_form_and_unmatched() {
    let mut app = app_with_loaded_board(Some(42));
    load_default_board_into(&mut app);

    // Focus IN PROGRESS (col 1) -> PROJ-1042 selected.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)),
    );

    // 1. Press `H` (move left -> New / To Do, status 10000) with field-less transition => immediate submit!
    let fetch_eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('H'), KeyModifiers::SHIFT)),
    );
    let tr_seq = match fetch_eff.as_slice() {
        [Effect::FetchTransitions { seq, key }] if key == "PROJ-1042" => *seq,
        other => panic!("expected FetchTransitions(PROJ-1042), got {other:?}"),
    };

    let submit_eff = update(
        &mut app,
        Msg::TransitionsLoaded {
            seq: tr_seq,
            key: "PROJ-1042".into(),
            result: Ok(vec![Transition {
                id: "11".into(),
                name: "Move back to New".into(),
                to_status: "New".into(),
                to_status_id: Some("10000".into()),
                to_category: StatusCategory::ToDo,
                has_screen: false,
                fields: Vec::new(),
            }]),
        },
    );
    assert!(matches!(
        submit_eff.as_slice(),
        [Effect::SubmitTransition {
            key,
            transition_id,
            ..
        }] if key == "PROJ-1042" && transition_id == "11"
    ));

    let refresh_eff = update(
        &mut app,
        Msg::TransitionSubmitted {
            seq: tr_seq,
            key: "PROJ-1042".into(),
            transition_name: "Move back to New".into(),
            to_status: "New".into(),
            result: Ok(()),
        },
    );
    assert!(app.overlay.is_none());
    // Optimistically moved PROJ-1042 into col 0 (New / To Do) and followed focus!
    assert_eq!(app.board.focused_col, 0);
    assert_eq!(
        app.board.selected_issue().map(|i| i.key.as_str()),
        Some("PROJ-1042")
    );
    assert!(
        refresh_eff
            .iter()
            .any(|e| matches!(e, Effect::FetchSprintIssues { board_id: 42, .. }))
    );

    // 2. Press `L` (move right -> In Progress) where transition has required fields => opens M4 form!
    let fetch_eff2 = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT)),
    );
    let tr_seq2 = match fetch_eff2.as_slice() {
        [Effect::FetchTransitions { seq, key }] if key == "PROJ-1042" => *seq,
        other => panic!("expected FetchTransitions(PROJ-1042), got {other:?}"),
    };

    let _ = update(
        &mut app,
        Msg::TransitionsLoaded {
            seq: tr_seq2,
            key: "PROJ-1042".into(),
            result: Ok(vec![Transition {
                id: "21".into(),
                name: "Start Progress".into(),
                to_status: "In Progress".into(),
                to_status_id: Some("3".into()),
                to_category: StatusCategory::InProgress,
                has_screen: true,
                fields: vec![FieldMeta {
                    key: "components".into(),
                    name: "Components".into(),
                    required: true,
                    schema_type: "array".into(),
                    schema_items: Some("component".into()),
                    schema_system: Some("components".into()),
                    allowed_values: vec![
                        AllowedValue {
                            id: "10100".into(),
                            name: "frontend".into(),
                            description: None,
                        },
                        AllowedValue {
                            id: "10101".into(),
                            name: "billing-api".into(),
                            description: None,
                        },
                    ],
                    ..FieldMeta::default()
                }],
            }]),
        },
    );

    assert!(matches!(
        app.overlay,
        Some(Overlay::Transition(ref tr)) if matches!(tr.step, TransitionStep::Form { .. })
    ));

    // Toggle first component (`Space`) and submit (`Ctrl+S`).
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );
    let submit_form_eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(matches!(
        submit_form_eff.as_slice(),
        [Effect::SubmitTransition {
            key,
            transition_id,
            ..
        }] if key == "PROJ-1042" && transition_id == "21"
    ));

    // Close modal via successful submit.
    let _ = update(
        &mut app,
        Msg::TransitionSubmitted {
            seq: tr_seq2,
            key: "PROJ-1042".into(),
            transition_name: "Start Progress".into(),
            to_status: "In Progress".into(),
            result: Ok(()),
        },
    );
    assert_eq!(app.board.focused_col, 1);

    // 3. Press `L` (move right -> Ready for Staging) when Jira returns NO transition into that column.
    let fetch_eff3 = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT)),
    );
    let tr_seq3 = match fetch_eff3.as_slice() {
        [Effect::FetchTransitions { seq, .. }] => *seq,
        other => panic!("expected FetchTransitions, got {other:?}"),
    };
    let _ = update(
        &mut app,
        Msg::TransitionsLoaded {
            seq: tr_seq3,
            key: "PROJ-1042".into(),
            result: Ok(vec![Transition {
                id: "99".into(),
                name: "Done".into(),
                to_status: "Done".into(),
                to_status_id: Some("10002".into()),
                to_category: StatusCategory::Done,
                has_screen: false,
                fields: Vec::new(),
            }]),
        },
    );
    assert!(app.overlay.is_none());
    assert!(matches!(
        app.toast.as_ref(),
        Some(t) if t.level == ToastLevel::Error && t.message.contains("Ready for Staging")
    ));
}

#[test]
fn board_quick_fuzzy_filter_assignee_cycle_and_extreme_resizes_never_panic() {
    let mut app = app_with_loaded_board(Some(42));
    load_default_board_into(&mut app);

    // `/` filters board cards locally.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)),
    );
    for ch in "webhook".chars() {
        let _ = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
        );
    }
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(app.board.visible_card_count(), 1);

    // Esc clears board fuzzy filter without popping Screen::Board.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert_eq!(app.active_screen(), &Screen::Board);
    assert_eq!(app.board.visible_card_count(), 9);

    // `w` cycles assignee filter (`All` -> `@alice`).
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE)),
    );
    assert_eq!(app.board.assignee_filter.as_deref(), Some("alice"));
    assert_eq!(app.board.visible_card_count(), 2);

    // Extreme resizes never panic.
    for (w, h) in [(10, 5), (24, 10), (50, 18), (160, 44)] {
        let _ = update(&mut app, Msg::Resize(w, h));
        let _ = render_to_string(&app, w, h);
    }
}
