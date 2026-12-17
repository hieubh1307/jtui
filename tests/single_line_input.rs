//! Integration and snapshot tests for FIX3: shared grapheme-aware single-line `TextInput`,
//! horizontal scrolling at 80 columns, bracketed paste, context key precedence, and rejected JQL recovery.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, BoardPickerOverlay, BoardPickerStep, CreateIssueOverlay, CreateIssueStep,
    CreateIssueTypePickerState, EditFieldOverlay, EditFieldStep, Effect, FieldPickerState,
    LinkPickerOverlay, ListInputMode, Msg, Overlay, Screen, TransitionOverlay,
    TransitionPickerState, TransitionStep, UploadAttachmentOverlay, update,
};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::doc::links::{ExtractedLink, LinkSource};
use jtui::domain::{
    AllowedValue, Board, BoardColumn, BoardConfig, BoardStatus, DeploymentType, FieldMeta, Issue,
    IssueTypeMeta, PageCursor, SearchPage, StatusCategory, Transition, User,
    parse_jira_timestamp_unix,
};
use jtui::ui;
use jtui::ui::form::{FieldControl, FormState};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Modifier;

fn key(code: KeyCode) -> Msg {
    Msg::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn ctrl(ch: char) -> Msg {
    Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL))
}

fn alt(code: KeyCode) -> Msg {
    Msg::Key(KeyEvent::new(code, KeyModifiers::ALT))
}

fn cmd(code: KeyCode) -> Msg {
    Msg::Key(KeyEvent::new(code, KeyModifiers::SUPER))
}

fn type_str(app: &mut App, s: &str) {
    for ch in s.chars() {
        let _ = update(app, key(KeyCode::Char(ch)));
    }
}

fn build_app() -> App {
    let profile = ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: Some("PROJ".to_string()),
        filters: vec![
            SavedFilter {
                name: "My issues".to_string(),
                jql: "project = PROJ AND sprint in openSprints() AND assignee = currentUser() AND status != \"Done\" ORDER BY updated DESC".to_string(),
            },
            SavedFilter {
                name: "In progress".to_string(),
                jql: "statusCategory = \"In Progress\" ORDER BY updated DESC".to_string(),
            },
        ],
        ..ProfileConfig::default()
    };

    let mut app = App::new(
        Config::default(),
        "work".to_string(),
        &profile,
        DeploymentType::Cloud,
    );
    app.now_unix_secs =
        parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("valid clock");
    app.current_user = Some(User {
        id: "acc-minh".to_string(),
        display_name: "Minh Pham".to_string(),
        handle: Some("minh".to_string()),
        email: Some("minh@example.com".to_string()),
        active: true,
    });
    app.list.filter_counts = vec![Some(2), Some(1)];

    let issues = vec![
        Issue {
            key: "PROJ-1042".to_string(),
            id: "10042".to_string(),
            summary: "Sửa lỗi hiển thị danh sách khi tên dài có dấu".to_string(),
            issue_type: "Bug".to_string(),
            status: "In Progress".to_string(),
            status_category: StatusCategory::InProgress,
            priority: Some("High".to_string()),
            assignee: app.current_user.clone(),
            updated: Some("2026-12-17T10:08:00.000+0700".to_string()),
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1048".to_string(),
            id: "10048".to_string(),
            summary: "Add multi-currency rounding for VNĐ & USD".to_string(),
            issue_type: "Story".to_string(),
            status: "To Do".to_string(),
            status_category: StatusCategory::ToDo,
            priority: Some("Medium".to_string()),
            updated: Some("2026-12-17T09:52:00.000+0700".to_string()),
            ..Issue::default()
        },
    ];

    app.list.search_seq = 1;
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: 1,
            append: false,
            result: Ok(SearchPage {
                issues,
                next: Some(PageCursor::Token("next".to_string())),
                total: Some(2),
                is_last: false,
            }),
        },
    );
    app
}

fn render_frame(app: &App, width: u16, height: u16) -> (String, Vec<(u16, u16, String)>) {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test backend");
    terminal
        .draw(|frame| ui::view(frame, app))
        .expect("draw succeeds");
    let buf = terminal.backend().buffer();
    let mut lines = Vec::with_capacity(usize::from(height));
    let mut reversed_cells = Vec::new();
    for y in 0..height {
        let mut line = String::new();
        for x in 0..width {
            let cell = &buf[(x, y)];
            line.push_str(cell.symbol());
            if cell.modifier.contains(Modifier::REVERSED) {
                reversed_cells.push((x, y, cell.symbol().to_string()));
            }
        }
        lines.push(line.trim_end().to_string());
    }
    (lines.join("\n"), reversed_cells)
}

#[test]
fn jql_edit_in_middle_of_long_query_and_horizontal_scroll_snapshots_at_80_cols() {
    let mut app = build_app();

    // Press `J` -> starts with cursor at the very end of active JQL.
    let _ = update(&mut app, key(KeyCode::Char('J')));
    assert_eq!(app.list.input_mode, ListInputMode::JqlEdit);
    assert_eq!(app.list.jql_draft.cursor_byte(), app.list.active_jql.len());

    let (snap_end, _) = render_frame(&app, 80, 18);
    assert!(snap_end.contains("ORDER BY updated DESC█"));
    insta::assert_snapshot!("jql_80x18_cursor_end", snap_end);

    // Move cursor strictly into the middle of the long JQL (onto `currentUser`) so BOTH
    // left and right `…` ellipses appear at 80 columns.
    let _ = update(&mut app, key(KeyCode::Home));
    while !app.list.jql_draft.text()[app.list.jql_draft.cursor_byte()..].starts_with("currentUser")
    {
        let _ = update(&mut app, key(KeyCode::Right));
    }
    let (snap_both_clipped, reversed_both) = render_frame(&app, 80, 18);
    assert!(
        reversed_both
            .iter()
            .any(|&(_, y, ref s)| y == 2 && s == "c"),
        "expected REVERSED cursor on 'c' in currentUser at y=2, got {reversed_both:?}\n{snap_both_clipped}"
    );
    let jql_line = snap_both_clipped.lines().nth(2).unwrap_or_default();
    assert!(
        jql_line.contains("JQL: …") && jql_line.contains("…  Enter run"),
        "expected both left and right ellipses in middle scroll, got: {jql_line:?}"
    );
    insta::assert_snapshot!("jql_80x18_cursor_both_clipped", snap_both_clipped);

    // Move back to the end, then step back by words (`Alt+Left` / `Alt+B`) onto `Done`.
    let _ = update(&mut app, key(KeyCode::End));
    for _ in 0..4 {
        let _ = update(&mut app, alt(KeyCode::Left));
    }
    let _ = update(&mut app, alt(KeyCode::Char('b'))); // before `"`
    let _ = update(&mut app, alt(KeyCode::Char('b'))); // before `Done`
    assert_eq!(
        &app.list.jql_draft.text()[app.list.jql_draft.cursor_byte()..],
        "Done\" ORDER BY updated DESC"
    );

    // Snapshot with cursor sitting right on `D` in the middle of the long JQL at 80 cols.
    let (snap_mid, reversed_mid) = render_frame(&app, 80, 18);
    assert!(
        reversed_mid.iter().any(|&(_, y, ref s)| y == 2 && s == "D"),
        "expected REVERSED cursor on 'D' in JQL row (y=2), got {reversed_mid:?}\n{snap_mid}"
    );
    insta::assert_snapshot!("jql_80x18_cursor_middle", snap_mid);

    // Delete `Done` with `Delete` (4 chars) and insert `Cancelled` right in the middle.
    for _ in 0..4 {
        let _ = update(&mut app, key(KeyCode::Delete));
    }
    type_str(&mut app, "Cancelled");

    // Jump to start with `Cmd+Left` and verify horizontal scroll anchors to the start.
    let _ = update(&mut app, cmd(KeyCode::Left));
    assert_eq!(app.list.jql_draft.cursor_byte(), 0);
    let (snap_start, reversed_start) = render_frame(&app, 80, 18);
    assert!(
        reversed_start
            .iter()
            .any(|&(_, y, ref s)| y == 2 && s == "p"),
        "expected REVERSED cursor on 'p' at start of JQL row, got {reversed_start:?}\n{snap_start}"
    );
    insta::assert_snapshot!("jql_80x18_cursor_start", snap_start);

    // Submit with `Enter` -> executes the middle-edited query!
    let effects = update(&mut app, key(KeyCode::Enter));
    assert_eq!(
        effects,
        vec![Effect::Search {
            seq: 2,
            jql: "project = PROJ AND sprint in openSprints() AND assignee = currentUser() AND status != \"Cancelled\" ORDER BY updated DESC".to_string(),
            cursor: None,
            append: false,
        }]
    );
}

#[test]
fn unicode_horizontal_scroll_snapshot_at_80_cols_keeps_real_cursor_visible() {
    let mut app = build_app();
    let _ = update(&mut app, key(KeyCode::Char('J')));
    let _ = update(&mut app, ctrl('u'));

    // Mix Vietnamese NFC, Vietnamese NFD, CJK, and emoji in a long JQL text query.
    let unicode_jql = "summary ~ \"Sửa lỗi Su\u{031b}\u{0309}a lo\u{0302}\u{0303}i 日本語テスト 🚀 launch 👨‍👩‍👧‍👦 sprint 🇻🇳 update\" AND status != \"Done\" AND priority = High ORDER BY updated DESC";
    let _ = update(&mut app, Msg::Paste(unicode_jql.to_string()));

    // Move to the start, then step right onto `日` (width-2 CJK).
    let _ = update(&mut app, key(KeyCode::Home));
    while !app.list.jql_draft.text()[app.list.jql_draft.cursor_byte()..].starts_with('日') {
        let _ = update(&mut app, key(KeyCode::Right));
    }

    let (rendered, reversed) = render_frame(&app, 80, 18);
    assert!(
        reversed.iter().any(|&(_, y, ref s)| y == 2 && s == "日"),
        "expected REVERSED cursor on wide CJK char '日' at y=2, got {reversed:?}\n{rendered}"
    );
    insta::assert_snapshot!("jql_80x18_unicode_middle", rendered);

    // Move further right onto `👨‍👩‍👧‍👦` (ZWJ family emoji) so BOTH sides scroll with `…`.
    let family = "👨‍👩‍👧‍👦";
    while !app.list.jql_draft.text()[app.list.jql_draft.cursor_byte()..].starts_with(family) {
        let _ = update(&mut app, key(KeyCode::Right));
    }
    let (rendered_emoji, reversed_emoji) = render_frame(&app, 80, 18);
    assert!(
        reversed_emoji
            .iter()
            .any(|&(_, y, ref s)| y == 2 && s == family),
        "expected REVERSED cursor on ZWJ emoji at y=2, got {reversed_emoji:?}\n{rendered_emoji}"
    );
    let emoji_line = rendered_emoji.lines().nth(2).unwrap_or_default();
    assert!(
        emoji_line.contains("JQL: …") && emoji_line.contains("…  Enter run"),
        "expected both-sides clipped Unicode scroll, got: {emoji_line:?}"
    );
    insta::assert_snapshot!("jql_80x18_unicode_emoji_both_clipped", rendered_emoji);
}

#[test]
fn rejected_jql_keeps_draft_reopens_on_j_and_keeps_error_visible() {
    let mut app = build_app();
    let original_jql = app.list.active_jql.clone();

    // 1. Open JQL editor (`J`), edit to an invalid query, press Enter.
    let _ = update(&mut app, key(KeyCode::Char('J')));
    let _ = update(&mut app, ctrl('u'));
    type_str(&mut app, "project = PROJ AND badField = 123");
    let effects = update(&mut app, key(KeyCode::Enter));
    let seq = match effects.as_slice() {
        [Effect::Search { seq, jql, .. }] => {
            assert_eq!(jql, "project = PROJ AND badField = 123");
            *seq
        }
        other => panic!("expected Search effect, got {other:?}"),
    };

    // 2. Jira rejects the query with a 400 validation error.
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq,
            append: false,
            result: Err(
                "Jira validation error (HTTP 400): Field 'badField' does not exist".to_string(),
            ),
        },
    );

    // Active JQL rolled back to the working filter while rejected draft + error are preserved.
    assert_eq!(app.list.active_jql, original_jql);
    assert_eq!(app.list.active_filter, Some(0));
    assert_eq!(
        app.list.rejected_jql_draft.as_deref(),
        Some("project = PROJ AND badField = 123")
    );
    let (after_reject, _) = render_frame(&app, 80, 18);
    assert!(
        after_reject.contains("✗ JQL error:") && after_reject.contains("Field 'badField'"),
        "expected error visible after rejection:\n{after_reject}"
    );

    // 3. Pressing `J` again reopens the rejected text with cursor at end, AND the error stays visible!
    let _ = update(&mut app, key(KeyCode::Char('J')));
    assert_eq!(app.list.input_mode, ListInputMode::JqlEdit);
    assert_eq!(
        app.list.jql_draft.text(),
        "project = PROJ AND badField = 123"
    );
    assert_eq!(
        app.list.jql_draft.cursor_byte(),
        "project = PROJ AND badField = 123".len()
    );

    let (reopened_snap, _) = render_frame(&app, 80, 18);
    assert!(
        reopened_snap.contains("badField = 123█"),
        "expected reopened rejected draft:\n{reopened_snap}"
    );
    assert!(
        reopened_snap.contains("✗ JQL error:") && reopened_snap.contains("Field 'badField'"),
        "expected error to stay visible while editing rejected JQL:\n{reopened_snap}"
    );
    insta::assert_snapshot!("jql_80x18_rejected_reopened", reopened_snap);

    // 4. Fix `badField` in the middle -> submit -> Jira accepts -> error and rejected draft clear.
    for _ in 0..3 {
        let _ = update(&mut app, alt(KeyCode::Left));
    }
    for _ in 0..8 {
        let _ = update(&mut app, key(KeyCode::Delete));
    }
    type_str(&mut app, "priority");
    let fixed_effects = update(&mut app, key(KeyCode::Enter));
    let fixed_seq = match fixed_effects.as_slice() {
        [Effect::Search { seq, jql, .. }] => {
            assert_eq!(jql, "project = PROJ AND priority = 123");
            *seq
        }
        other => panic!("expected Search effect, got {other:?}"),
    };

    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: fixed_seq,
            append: false,
            result: Ok(SearchPage {
                issues: Vec::new(),
                next: None,
                total: Some(0),
                is_last: true,
            }),
        },
    );
    assert!(app.list.last_error.is_none());
    assert!(app.list.rejected_jql_draft.is_none());
    assert_eq!(app.list.active_jql, "project = PROJ AND priority = 123");
}

#[test]
fn bracketed_paste_inserts_at_cursor_normalizes_newlines_and_never_triggers_bindings() {
    let mut app = build_app();

    // 1. Pasting shortcut characters (`q:t\n`) on normal List screen never quits or opens overlays.
    let effects = update(&mut app, Msg::Paste("q:t/J\n".to_string()));
    assert!(effects.is_empty());
    assert!(!app.should_quit);
    assert!(app.overlay.is_none());
    assert_eq!(app.list.input_mode, ListInputMode::Normal);

    // 2. List JQL edit: paste inserts at cursor in middle, newlines -> spaces, never submits!
    let _ = update(&mut app, key(KeyCode::Char('J')));
    let _ = update(&mut app, ctrl('u'));
    type_str(&mut app, "project =  ORDER BY updated");
    let _ = update(&mut app, key(KeyCode::Home));
    for _ in 0..10 {
        let _ = update(&mut app, key(KeyCode::Right));
    }
    let paste_effects = update(
        &mut app,
        Msg::Paste("PROJ\r\nAND\nstatus = Done".to_string()),
    );
    assert!(paste_effects.is_empty());
    assert_eq!(app.list.input_mode, ListInputMode::JqlEdit);
    assert_eq!(
        app.list.jql_draft.text(),
        "project = PROJ AND status = Done ORDER BY updated"
    );
    let _ = update(&mut app, key(KeyCode::Esc));

    // 3. List fuzzy filter: paste with newline inserts sanitized text at cursor.
    let _ = update(&mut app, key(KeyCode::Char('/')));
    type_str(&mut app, "ac");
    let _ = update(&mut app, key(KeyCode::Left));
    let _ = update(&mut app, Msg::Paste("b\nd".to_string()));
    assert_eq!(app.list.fuzzy_query.text(), "ab dc");
    let _ = update(&mut app, key(KeyCode::Esc));

    // 4. Board fuzzy filter: paste works in middle.
    app.screens.push(Screen::Board);
    app.board.apply_config(BoardConfig {
        id: 1,
        name: "Board".into(),
        board_type: "kanban".into(),
        columns: vec![BoardColumn {
            name: "To Do".into(),
            statuses: vec![BoardStatus {
                id: "1".into(),
                name: Some("To Do".into()),
            }],
            min: None,
            max: None,
        }],
        constraint_type: None,
    });
    // Normal board mode: paste does not quit or trigger shortcuts.
    let _ = update(&mut app, Msg::Paste("qB/".to_string()));
    assert!(!app.board.filter_input_active);
    let _ = update(&mut app, key(KeyCode::Char('/')));
    let _ = update(&mut app, Msg::Paste("sprint\n1".to_string()));
    assert_eq!(app.board.fuzzy_query.text(), "sprint 1");
    let _ = update(&mut app, key(KeyCode::Esc));
    app.screens.pop();

    // 5. Command Palette: paste inserts at cursor without executing.
    let _ = update(&mut app, key(KeyCode::Char(':')));
    let _ = update(&mut app, Msg::Paste("open\nPROJ-1042".to_string()));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Palette(ref p)) if p.query.text() == "open PROJ-1042"
    ));
    let _ = update(&mut app, key(KeyCode::Esc));

    // 6. Upload modal: paste inserts sanitized path at cursor.
    app.overlay = Some(Overlay::UploadAttachment(Box::new(
        UploadAttachmentOverlay::with_base_dir(
            1,
            "PROJ-1042".into(),
            std::env::temp_dir(),
            "dir/file.png".into(),
        ),
    )));
    let _ = update(&mut app, key(KeyCode::Home));
    for _ in 0..4 {
        let _ = update(&mut app, key(KeyCode::Right));
    }
    let _ = update(&mut app, Msg::Paste("sub\ndir/".to_string()));
    assert!(matches!(
        app.overlay,
        Some(Overlay::UploadAttachment(ref u)) if u.input.text() == "dir/sub dir/file.png"
    ));
    app.overlay = None;

    // 7. Create project prompt: paste filters & uppercases valid key characters.
    app.overlay = Some(Overlay::CreateIssue(Box::new(
        CreateIssueOverlay::enter_project(1, "PR".into(), None, None, None),
    )));
    let _ = update(&mut app, Msg::Paste("oj_1!\n".to_string()));
    assert!(matches!(
        app.overlay,
        Some(Overlay::CreateIssue(ref ci))
            if matches!(&ci.step, CreateIssueStep::EnterProject { project_input, .. } if project_input.text() == "PROJ_1")
    ));
    app.overlay = None;

    // 8. Form fields (Text, Number, Date, SingleSelect filter, MultiSelect filter, UserPicker):
    let fields = vec![
        FieldMeta {
            key: "summary".into(),
            name: "Summary".into(),
            schema_type: "string".into(),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "points".into(),
            name: "Points".into(),
            schema_type: "number".into(),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "duedate".into(),
            name: "Due".into(),
            schema_type: "date".into(),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "priority".into(),
            name: "Priority".into(),
            schema_type: "priority".into(),
            allowed_values: vec![AllowedValue {
                id: "1".into(),
                name: "High".into(),
                description: None,
            }],
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "labels".into(),
            name: "Labels".into(),
            schema_type: "array".into(),
            schema_items: Some("string".into()),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "assignee".into(),
            name: "Assignee".into(),
            schema_type: "user".into(),
            ..FieldMeta::default()
        },
    ];
    let mut form = FormState::from_fields(&fields, false);
    // Text
    form.focused = 0;
    let _ = form.handle_paste("hello\nworld");
    assert!(
        matches!(&form.fields[0].control, FieldControl::Text { value } if value == "hello world")
    );
    // Number
    form.focused = 1;
    let _ = form.handle_paste("42\r\n");
    assert!(matches!(&form.fields[1].control, FieldControl::Number { raw } if raw == "42 "));
    // Date
    form.focused = 2;
    let _ = form.handle_paste("2026-12-25");
    assert!(
        matches!(&form.fields[2].control, FieldControl::Date { raw, .. } if raw == "2026-12-25")
    );
    // SingleSelect (only when filtering)
    form.focused = 3;
    let _ = form.handle_paste("ignored");
    assert!(
        matches!(&form.fields[3].control, FieldControl::SingleSelect(s) if s.filter.is_empty())
    );
    let _ = form.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    let _ = form.handle_paste("hi\ngh");
    assert!(
        matches!(&form.fields[3].control, FieldControl::SingleSelect(s) if s.filter == "hi gh")
    );
    // MultiSelect free-entry
    form.focused = 4;
    let _ = form.handle_paste("tag-one");
    assert!(
        matches!(&form.fields[4].control, FieldControl::MultiSelect(m) if m.filtering && m.filter == "tag-one")
    );
    // UserPicker triggers SearchUsers on paste
    form.focused = 5;
    let out = form.handle_paste("alice\nnguyen");
    assert!(matches!(
        out,
        jtui::ui::form::FormKeyOutcome::SearchUsers { ref query, .. } if query == "alice nguyen"
    ));
}

#[test]
fn existing_context_key_meanings_win_over_single_line_defaults() {
    let mut app = build_app();

    // 1. Command Palette: Ctrl+K moves selection UP (does NOT delete to end), while Ctrl+A/Left/Delete edit query.
    let _ = update(&mut app, key(KeyCode::Char(':')));
    type_str(&mut app, "open");
    let _ = update(&mut app, key(KeyCode::Home));
    let _ = update(&mut app, key(KeyCode::Down));
    let selected_after_down = match &app.overlay {
        Some(Overlay::Palette(p)) => p.selected,
        _ => panic!("expected palette"),
    };
    let _ = update(&mut app, ctrl('k'));
    match &app.overlay {
        Some(Overlay::Palette(p)) => {
            assert_eq!(
                p.query.text(),
                "open",
                "Ctrl+K must NOT delete to end in palette"
            );
            assert_eq!(p.selected, selected_after_down.saturating_sub(1));
        }
        _ => panic!("expected palette"),
    }
    let _ = update(&mut app, key(KeyCode::Delete));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Palette(ref p)) if p.query.text() == "pen"
    ));
    let _ = update(&mut app, key(KeyCode::Esc));

    // 2. Transition Picker: Ctrl+K moves selection UP, cursor keys edit query.
    let transitions = vec![
        Transition {
            id: "1".into(),
            name: "Start Progress".into(),
            to_status: "In Progress".into(),
            to_category: StatusCategory::InProgress,
            ..Transition::default()
        },
        Transition {
            id: "2".into(),
            name: "Send to Staging".into(),
            to_status: "Staging".into(),
            to_category: StatusCategory::Review,
            ..Transition::default()
        },
    ];
    let mut tr = TransitionOverlay::loading(
        1,
        "PROJ-1042".into(),
        "Summary".into(),
        "To Do".into(),
        StatusCategory::ToDo,
        None,
    );
    tr.transitions = transitions.clone();
    tr.step = TransitionStep::PickTransition(TransitionPickerState::new(&transitions, "st".into()));
    app.overlay = Some(Overlay::Transition(Box::new(tr)));
    let _ = update(&mut app, key(KeyCode::Home));
    let _ = update(&mut app, key(KeyCode::Down));
    let _ = update(&mut app, ctrl('k'));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Transition(ref tr))
            if matches!(&tr.step, TransitionStep::PickTransition(p) if p.query == "st" && p.selected == 0)
    ));
    let _ = update(&mut app, key(KeyCode::Esc));
    app.overlay = None;

    // 3. EditField Picker: Ctrl+K moves selection UP.
    let fields = vec![
        FieldMeta {
            key: "summary".into(),
            name: "Summary".into(),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "priority".into(),
            name: "Priority".into(),
            ..FieldMeta::default()
        },
    ];
    let mut ef = EditFieldOverlay::loading(1, "PROJ-1042".into(), "Summary".into(), None, None);
    ef.fields = fields.clone();
    ef.step = EditFieldStep::PickField(FieldPickerState::new(&fields, "y".into()));
    app.overlay = Some(Overlay::EditField(Box::new(ef)));
    let _ = update(&mut app, key(KeyCode::Home));
    let _ = update(&mut app, key(KeyCode::Down));
    let _ = update(&mut app, ctrl('k'));
    assert!(matches!(
        app.overlay,
        Some(Overlay::EditField(ref ef))
            if matches!(&ef.step, EditFieldStep::PickField(p) if p.query == "y" && p.selected == 0)
    ));
    app.overlay = None;

    // 4. CreateIssueType Picker: Ctrl+K moves selection UP.
    let types = vec![
        IssueTypeMeta {
            id: "1".into(),
            name: "Bug".into(),
            description: None,
            subtask: false,
        },
        IssueTypeMeta {
            id: "2".into(),
            name: "Build".into(),
            description: None,
            subtask: false,
        },
    ];
    let mut ci = CreateIssueOverlay::loading_types(1, "PROJ".into(), None, None, None);
    ci.issue_types = types.clone();
    ci.step = CreateIssueStep::PickIssueType(CreateIssueTypePickerState::new(
        &types,
        &[],
        false,
        "b".into(),
    ));
    app.overlay = Some(Overlay::CreateIssue(Box::new(ci)));
    let _ = update(&mut app, key(KeyCode::Home));
    let _ = update(&mut app, key(KeyCode::Down));
    let _ = update(&mut app, ctrl('k'));
    assert!(matches!(
        app.overlay,
        Some(Overlay::CreateIssue(ref ci))
            if matches!(&ci.step, CreateIssueStep::PickIssueType(p) if p.query == "b" && p.selected == 0)
    ));
    app.overlay = None;

    // 5. Board Picker: Ctrl+K moves selection UP.
    let boards = vec![
        Board {
            id: 1,
            name: "Alpha Board".into(),
            board_type: "scrum".into(),
            project_key: Some("PROJ".into()),
            project_name: None,
        },
        Board {
            id: 2,
            name: "Beta Board".into(),
            board_type: "kanban".into(),
            project_key: Some("PROJ".into()),
            project_name: None,
        },
    ];
    let mut bp = BoardPickerOverlay::loading(1, String::new());
    bp.boards = boards.clone();
    bp.step = BoardPickerStep::Pick(jtui::app::BoardPickerState::new(&boards, "board".into()));
    app.overlay = Some(Overlay::BoardPicker(Box::new(bp)));
    let _ = update(&mut app, key(KeyCode::Home));
    let _ = update(&mut app, key(KeyCode::Down));
    let _ = update(&mut app, ctrl('k'));
    assert!(matches!(
        app.overlay,
        Some(Overlay::BoardPicker(ref bp))
            if matches!(&bp.step, BoardPickerStep::Pick(p) if p.query == "board" && p.selected == 0)
    ));
    app.overlay = None;

    // 6. Link Picker: Ctrl+K moves selection UP AND Home/End jump to first/last link,
    //    while Ctrl+A / Ctrl+E / Left / Right still move the filter text cursor.
    let links = vec![
        ExtractedLink {
            text: "Docs A".into(),
            url: "https://example.com/a".into(),
            source: LinkSource::Description,
            openable: true,
        },
        ExtractedLink {
            text: "Docs B".into(),
            url: "https://example.com/b".into(),
            source: LinkSource::Description,
            openable: true,
        },
        ExtractedLink {
            text: "Docs C".into(),
            url: "https://example.com/c".into(),
            source: LinkSource::Description,
            openable: true,
        },
    ];
    app.overlay = Some(Overlay::LinkPicker(Box::new(LinkPickerOverlay::new(
        "PROJ-1042".into(),
        "Summary".into(),
        links,
    ))));
    type_str(&mut app, "docs");
    // End jumps to last link (index 2), NOT text cursor end; Home jumps to first link (0).
    let _ = update(&mut app, key(KeyCode::End));
    assert!(matches!(
        app.overlay,
        Some(Overlay::LinkPicker(ref lp)) if lp.selected == 2
    ));
    let _ = update(&mut app, ctrl('k'));
    assert!(matches!(
        app.overlay,
        Some(Overlay::LinkPicker(ref lp)) if lp.selected == 1 && lp.query == "docs"
    ));
    let _ = update(&mut app, key(KeyCode::Home));
    assert!(matches!(
        app.overlay,
        Some(Overlay::LinkPicker(ref lp)) if lp.selected == 0
    ));
    // Ctrl+A moves text cursor to start, Delete removes 'd' -> "ocs".
    let _ = update(&mut app, ctrl('a'));
    let _ = update(&mut app, key(KeyCode::Delete));
    assert!(matches!(
        app.overlay,
        Some(Overlay::LinkPicker(ref lp)) if lp.query == "ocs"
    ));
    app.overlay = None;

    // 7. Create Issue Form: Ctrl+E opens Markdown description composer (wins over TextInput Ctrl+E),
    //    while End / Left / Ctrl+K edit the focused Summary field.
    let create_fields = vec![
        FieldMeta {
            key: "summary".into(),
            name: "Summary".into(),
            required: true,
            schema_type: "string".into(),
            schema_system: Some("summary".into()),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "description".into(),
            name: "Description".into(),
            required: false,
            schema_type: "string".into(),
            schema_system: Some("description".into()),
            ..FieldMeta::default()
        },
    ];
    let form = FormState::from_create_fields(&create_fields, None, None, None);
    let mut ci_form = CreateIssueOverlay::loading_types(1, "PROJ".into(), None, None, None);
    ci_form.step = CreateIssueStep::Form {
        issue_type: IssueTypeMeta {
            id: "1".into(),
            name: "Task".into(),
            description: None,
            subtask: false,
        },
        template_name: None,
        form,
    };
    app.overlay = Some(Overlay::CreateIssue(Box::new(ci_form)));
    type_str(&mut app, "Hello world");
    let _ = update(&mut app, key(KeyCode::Home));
    // Ctrl+E opens ComposeDescription rather than moving Summary cursor to end!
    let _ = update(&mut app, ctrl('e'));
    assert!(matches!(
        app.overlay,
        Some(Overlay::CreateIssue(ref ci))
            if matches!(ci.step, CreateIssueStep::ComposeDescription { .. })
    ));
    app.overlay = None;

    // 8. Upload Attachment: Ctrl+K moves candidate up, Ctrl+W deletes path segment before cursor.
    let mut upload = UploadAttachmentOverlay::with_base_dir(
        1,
        "PROJ-1042".into(),
        std::env::temp_dir(),
        "alpha/beta/gamma.png".into(),
    );
    upload.input.move_home();
    // Place cursor after "alpha/beta/"
    for _ in 0.."alpha/beta/".len() {
        upload.input.move_right();
    }
    let _ = upload.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    assert_eq!(
        upload.input.text(),
        "alpha/beta/gamma.png",
        "Ctrl+K must NOT delete to end in upload modal"
    );
    let _ = upload.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert_eq!(upload.input.text(), "alpha/gamma.png");
}
