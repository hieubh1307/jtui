//! Integration tests for UX2 (`Cmd+P` on macOS and Kitty keyboard protocol disambiguation):
//! - `Cmd+P` behaves identically to `Ctrl+P` in every context (screens, composer, pickers)
//! - `Cmd+<letter>` never inserts characters into any text input and unbound `Cmd` chords are ignored
//! - Disambiguated keys (`Esc`, `Enter`, `Tab`, `Shift+Tab`, `Backspace`, `Ctrl+letter`, `Alt+Enter`,
//!   and shifted symbols `?`, `:`, `G`, `J`, `+`) continue working identically
//! - `Cmd+P` hints/help render only when `app.show_cmd_p_hint` is enabled (platform-deterministic)

use std::collections::BTreeMap;
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, BoardPickerOverlay, BoardPickerState, BoardPickerStep, ComposerMode, ComposerOverlay,
    ConfirmAction, ConfirmOverlay, CreateIssueOverlay, CreateIssueStep, CreateIssueTypePickerState,
    DetailState, DetailTab, EditFieldOverlay, EditFieldStep, FieldPickerState, ImageViewerState,
    ListInputMode, Msg, Overlay, Screen, TransitionOverlay, TransitionPickerState, TransitionStep,
    UploadAttachmentOverlay, update,
};
use jtui::config::{AuthMode, Config, DeploymentMode, ProfileConfig, SavedFilter};
use jtui::domain::{
    AllowedValue, Attachment, Board, BoardColumn, BoardStatus, DeploymentType, FieldMeta, Issue,
    IssueTypeMeta, SearchPage, StatusCategory, Transition, User,
};
use jtui::ui;
use jtui::ui::form::{FieldControl, FormKeyOutcome, FormState};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Cell;

fn cmd(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::SUPER)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn plain(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn sample_user(id: &str, name: &str, handle: &str) -> User {
    User {
        id: id.to_string(),
        display_name: name.to_string(),
        handle: Some(handle.to_string()),
        email: Some(format!("{handle}@example.com")),
        active: true,
    }
}

fn sample_issue(key: &str, summary: &str, status: &str, cat: StatusCategory) -> Issue {
    Issue {
        id: format!("id-{key}"),
        key: key.to_string(),
        summary: summary.to_string(),
        issue_type: "Bug".to_string(),
        status: status.to_string(),
        status_category: cat,
        priority: Some("High".to_string()),
        assignee: Some(sample_user("u-alice", "Alice Nguyen", "alice")),
        reporter: Some(sample_user("u-bob", "Bob Tran", "bob")),
        created: Some("2026-12-16T08:00:00Z".to_string()),
        updated: Some("2026-12-17T08:00:00Z".to_string()),
        attachments: vec![
            Attachment {
                id: "att-1".to_string(),
                filename: "screen1.png".to_string(),
                mime_type: "image/png".to_string(),
                size_bytes: 2048,
                content_url: "https://example.atlassian.net/att/1".to_string(),
                author: None,
                created: Some("2026-12-17T08:00:00Z".to_string()),
            },
            Attachment {
                id: "att-2".to_string(),
                filename: "screen2.png".to_string(),
                mime_type: "image/png".to_string(),
                size_bytes: 4096,
                content_url: "https://example.atlassian.net/att/2".to_string(),
                author: None,
                created: Some("2026-12-17T08:05:00Z".to_string()),
            },
        ],
        ..Issue::default()
    }
}

fn build_app_with_keys(keys: BTreeMap<String, String>) -> App {
    let profile = ProfileConfig {
        base_url: "https://example.atlassian.net".to_string(),
        email: Some("alice@example.com".to_string()),
        username: None,
        auth: AuthMode::Basic,
        token_env: Some("JIRA_API_TOKEN".to_string()),
        token_command: None,
        default_project: Some("PROJ".to_string()),
        deployment: DeploymentMode::Cloud,
        board_id: Some(7),
        filters: vec![
            SavedFilter {
                name: "My issues".to_string(),
                jql: "project = PROJ ORDER BY updated DESC".to_string(),
            },
            SavedFilter {
                name: "In progress".to_string(),
                jql: "project = PROJ AND status = \"In Progress\"".to_string(),
            },
        ],
        templates: Vec::new(),
    };
    let mut config = Config {
        default_profile: Some("work".to_string()),
        keys,
        ..Config::default()
    };
    config.profiles.insert("work".to_string(), profile.clone());

    let mut app = App::new(config, "work".to_string(), &profile, DeploymentType::Cloud);
    app.current_user = Some(sample_user("u-alice", "Alice Nguyen", "alice"));
    app.now_unix_secs = 1_797_500_000;

    let issues = vec![
        sample_issue("PROJ-101", "First issue", "To Do", StatusCategory::ToDo),
        sample_issue(
            "PROJ-102",
            "Second issue",
            "In Progress",
            StatusCategory::InProgress,
        ),
        sample_issue("PROJ-103", "Third issue", "Done", StatusCategory::Done),
    ];
    for issue in &issues {
        app.issue_cache.insert(issue.key.clone(), issue.clone());
    }
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: 0,
            append: false,
            result: Ok(SearchPage {
                issues,
                total: Some(3),
                next: None,
                is_last: true,
            }),
        },
    );
    app
}

fn render_text(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| ui::view(frame, app))
        .expect("draw frame");
    terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(Cell::symbol)
        .collect()
}

fn field_meta(key: &str, name: &str, schema_type: &str, custom: Option<&str>) -> FieldMeta {
    FieldMeta {
        key: key.to_string(),
        name: name.to_string(),
        required: false,
        schema_type: schema_type.to_string(),
        schema_items: None,
        schema_system: None,
        schema_custom: custom.map(ToString::to_string),
        operations: vec!["set".to_string()],
        allowed_values: Vec::new(),
        has_default_value: false,
        default_value: None,
    }
}

fn all_controls_form() -> FormState {
    let mut single = field_meta("priority", "Priority", "priority", None);
    single.allowed_values = vec![
        AllowedValue {
            id: "1".to_string(),
            name: "High".to_string(),
            description: None,
        },
        AllowedValue {
            id: "2".to_string(),
            name: "Low".to_string(),
            description: None,
        },
    ];

    let mut multi = field_meta("labels", "Labels", "array", None);
    multi.schema_items = Some("string".to_string());
    multi.schema_system = Some("labels".to_string());

    let text = field_meta("summary", "Summary", "string", None);
    let number = field_meta("customfield_10016", "Story Points", "number", None);
    let date = field_meta("duedate", "Due Date", "date", None);
    let textarea = field_meta(
        "description",
        "Description",
        "string",
        Some("com.atlassian.jira.plugin.system.customfieldtypes:textarea"),
    );
    let user = field_meta("assignee", "Assignee", "user", None);

    let mut form =
        FormState::from_fields(&[single, multi, text, number, date, textarea, user], false);
    if let FieldControl::UserPicker(up) = &mut form.fields[6].control {
        up.suggestions = vec![
            sample_user("u-alice", "Alice Nguyen", "alice"),
            sample_user("u-bob", "Bob Tran", "bob"),
            sample_user("u-lan", "Lan Le", "lan"),
        ];
    }
    form
}

#[test]
fn cmd_p_acts_like_ctrl_p_in_every_context() {
    let mut app = build_app_with_keys(BTreeMap::new());

    // 1. List screen -> Cmd+P opens Command Palette; inside palette Cmd+P moves selection up.
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(app.overlay, Some(Overlay::Palette(_))));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Down)));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Down)));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Palette(ref p)) if p.selected == 2
    ));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Palette(ref p)) if p.selected == 1
    ));
    let _ = update(&mut app, Msg::Key(ctrl('p')));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Palette(ref p)) if p.selected == 0
    ));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Esc)));
    assert!(app.overlay.is_none());

    // 2. Detail screen -> Cmd+P opens Command Palette.
    app.screens.push(Screen::Detail(Box::new(DetailState::new(
        "PROJ-101".to_string(),
        Some(app.issue_cache["PROJ-101"].clone()),
        true,
        1,
    ))));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(app.overlay, Some(Overlay::Palette(_))));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Esc)));

    // 3. ImageViewer screen -> Cmd+P opens Command Palette.
    let viewer = ImageViewerState::new(
        "PROJ-101".to_string(),
        app.issue_cache["PROJ-101"].attachments.clone(),
        None,
    )
    .expect("image viewer should initialize from image attachments");
    app.screens.push(Screen::ImageViewer(Box::new(viewer)));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(app.overlay, Some(Overlay::Palette(_))));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Esc)));
    app.screens.pop(); // pop ImageViewer

    // 4. Board screen -> Cmd+P opens Command Palette.
    app.board.board_id = Some(7);
    app.board.board_name = "Sprint Board".to_string();
    app.board.columns = vec![BoardColumn {
        name: "To Do".to_string(),
        statuses: vec![BoardStatus {
            id: "1".to_string(),
            name: Some("To Do".to_string()),
        }],
        min: None,
        max: None,
    }];
    app.screens.push(Screen::Board);
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(app.overlay, Some(Overlay::Palette(_))));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Esc)));
    app.screens.pop(); // pop Board

    // 5. Comment Composer -> Cmd+P toggles Write <-> Preview (just like Ctrl+P).
    app.overlay = Some(Overlay::Composer(Box::new(ComposerOverlay::new_comment(
        1,
        "PROJ-101".to_string(),
        DeploymentType::Cloud,
    ))));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Composer(ref c)) if c.mode == ComposerMode::Preview
    ));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Composer(ref c)) if c.mode == ComposerMode::Write
    ));
    let _ = update(&mut app, Msg::Key(ctrl('p')));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Composer(ref c)) if c.mode == ComposerMode::Preview
    ));
    app.overlay = None;

    // 6. Create-Issue Description Composer -> Cmd+P toggles Write <-> Preview.
    let desc_composer = ComposerOverlay::issue_description(
        2,
        "PROJ".to_string(),
        "Bug".to_string(),
        DeploymentType::Cloud,
        "initial".to_string(),
    );
    app.overlay = Some(Overlay::CreateIssue(Box::new(CreateIssueOverlay {
        seq: 1,
        project: "PROJ".to_string(),
        parent_key: None,
        parent_summary: None,
        target_hint: None,
        issue_types: Vec::new(),
        step: CreateIssueStep::ComposeDescription {
            issue_type: IssueTypeMeta {
                id: "1".to_string(),
                name: "Bug".to_string(),
                description: None,
                subtask: false,
            },
            template_name: None,
            form: all_controls_form(),
            composer: Box::new(desc_composer),
        },
        submitting: false,
    })));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(
        app.overlay,
        Some(Overlay::CreateIssue(ref ci))
            if matches!(
                &ci.step,
                CreateIssueStep::ComposeDescription { composer, .. }
                    if composer.mode == ComposerMode::Preview
            )
    ));
    app.overlay = None;

    // 7. Transition Picker -> Cmd+P moves selection up ("previous item").
    let transitions = vec![
        Transition {
            id: "11".to_string(),
            name: "Start Progress".to_string(),
            to_status: "In Progress".to_string(),
            to_status_id: None,
            to_category: StatusCategory::InProgress,
            has_screen: false,
            fields: Vec::new(),
        },
        Transition {
            id: "21".to_string(),
            name: "Done".to_string(),
            to_status: "Done".to_string(),
            to_status_id: None,
            to_category: StatusCategory::Done,
            has_screen: false,
            fields: Vec::new(),
        },
    ];
    let mut tp = TransitionPickerState::new(&transitions, String::new());
    tp.selected = 1;
    let mut tr_overlay = TransitionOverlay::loading(
        1,
        "PROJ-101".to_string(),
        "First issue".to_string(),
        "To Do".to_string(),
        StatusCategory::ToDo,
        None,
    );
    tr_overlay.transitions = transitions;
    tr_overlay.step = TransitionStep::PickTransition(tp);
    app.overlay = Some(Overlay::Transition(Box::new(tr_overlay)));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Transition(ref tr))
            if matches!(&tr.step, TransitionStep::PickTransition(p) if p.selected == 0)
    ));

    // 8. EditField Picker -> Cmd+P moves selection up.
    let fields = vec![
        field_meta("summary", "Summary", "string", None),
        field_meta("priority", "Priority", "priority", None),
    ];
    let mut fp = FieldPickerState::new(&fields, String::new());
    fp.selected = 1;
    let mut ef_overlay = EditFieldOverlay::loading(
        1,
        "PROJ-101".to_string(),
        "First issue".to_string(),
        None,
        None,
    );
    ef_overlay.fields = fields;
    ef_overlay.step = EditFieldStep::PickField(fp);
    app.overlay = Some(Overlay::EditField(Box::new(ef_overlay)));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(
        app.overlay,
        Some(Overlay::EditField(ref ef))
            if matches!(&ef.step, EditFieldStep::PickField(p) if p.selected == 0)
    ));

    // 9. CreateIssueType Picker -> Cmd+P moves selection up.
    let issue_types = vec![
        IssueTypeMeta {
            id: "1".to_string(),
            name: "Bug".to_string(),
            description: None,
            subtask: false,
        },
        IssueTypeMeta {
            id: "2".to_string(),
            name: "Task".to_string(),
            description: None,
            subtask: false,
        },
    ];
    let mut itp = CreateIssueTypePickerState::new(&issue_types, &[], false, String::new());
    itp.selected = 1;
    let mut ci_overlay = CreateIssueOverlay::loading_types(1, "PROJ".to_string(), None, None, None);
    ci_overlay.issue_types = issue_types;
    ci_overlay.step = CreateIssueStep::PickIssueType(itp);
    app.overlay = Some(Overlay::CreateIssue(Box::new(ci_overlay)));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(
        app.overlay,
        Some(Overlay::CreateIssue(ref ci))
            if matches!(&ci.step, CreateIssueStep::PickIssueType(p) if p.selected == 0)
    ));

    // 10. Board Picker -> Cmd+P moves selection up.
    let boards = vec![
        Board {
            id: 1,
            name: "Alpha".to_string(),
            board_type: "scrum".to_string(),
            project_key: Some("PROJ".to_string()),
            project_name: Some("Project".to_string()),
        },
        Board {
            id: 2,
            name: "Beta".to_string(),
            board_type: "kanban".to_string(),
            project_key: Some("PROJ".to_string()),
            project_name: Some("Project".to_string()),
        },
    ];
    let mut bp = BoardPickerState::new(&boards, String::new());
    bp.selected = 1;
    let mut bp_overlay = BoardPickerOverlay::loading(1, String::new());
    bp_overlay.boards = boards;
    bp_overlay.step = BoardPickerStep::Pick(bp);
    app.overlay = Some(Overlay::BoardPicker(Box::new(bp_overlay)));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(
        app.overlay,
        Some(Overlay::BoardPicker(ref b))
            if matches!(&b.step, BoardPickerStep::Pick(p) if p.selected == 0)
    ));

    // 11. UploadAttachment modal -> Cmd+P moves selection up.
    let mut upload = UploadAttachmentOverlay::with_base_dir(
        1,
        "PROJ-101".to_string(),
        PathBuf::from("."),
        String::new(),
    );
    assert!(
        upload.candidates.len() >= 2,
        "repo root should have at least 2 path candidates"
    );
    upload.selected = 1;
    app.overlay = Some(Overlay::UploadAttachment(Box::new(upload)));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    assert!(matches!(
        app.overlay,
        Some(Overlay::UploadAttachment(ref u)) if u.selected == 0
    ));

    // 12. Form UserPicker -> Cmd+P moves suggestion cursor up.
    let mut form = all_controls_form();
    form.focused = 6; // UserPicker
    if let FieldControl::UserPicker(up) = &mut form.fields[6].control {
        up.cursor = 2;
    }
    app.overlay = Some(Overlay::EditField(Box::new(EditFieldOverlay::direct_form(
        2,
        "PROJ-101".to_string(),
        "First issue".to_string(),
        field_meta("assignee", "Assignee", "user", None),
        form,
    ))));
    let _ = update(&mut app, Msg::Key(cmd('p')));
    if let Some(Overlay::EditField(ef)) = &app.overlay
        && let EditFieldStep::Form { form, .. } = &ef.step
        && let FieldControl::UserPicker(up) = &form.fields[6].control
    {
        assert_eq!(up.cursor, 1);
    } else {
        panic!("expected UserPicker form");
    }

    // 13. Explicit `[keys]` override on `ctrl+p` is followed by `Cmd+P`; explicit `cmd+p` wins too.
    let mut ctrl_override = BTreeMap::new();
    ctrl_override.insert("list.ctrl+p".to_string(), "refresh".to_string());
    let mut app_ctrl_ovr = build_app_with_keys(ctrl_override);
    let effects = update(&mut app_ctrl_ovr, Msg::Key(cmd('p')));
    assert!(
        !effects.is_empty() && app_ctrl_ovr.overlay.is_none(),
        "Cmd+P should follow overridden Ctrl+P (refresh)"
    );

    let mut cmd_override = BTreeMap::new();
    cmd_override.insert("list.cmd+p".to_string(), "refresh".to_string());
    let mut app_cmd_ovr = build_app_with_keys(cmd_override);
    let effects = update(&mut app_cmd_ovr, Msg::Key(cmd('p')));
    assert!(
        !effects.is_empty() && app_cmd_ovr.overlay.is_none(),
        "explicit [keys] cmd+p override should trigger refresh"
    );
    let _ = update(&mut app_cmd_ovr, Msg::Key(ctrl('p')));
    assert!(matches!(app_cmd_ovr.overlay, Some(Overlay::Palette(_))));
}

#[test]
fn cmd_letter_never_inserts_into_any_text_input_and_unbound_cmd_is_ignored() {
    let mut app = build_app_with_keys(BTreeMap::new());

    // Normal List screen: unbound Cmd+q / Cmd+x are ignored.
    let _ = update(&mut app, Msg::Key(cmd('q')));
    let _ = update(&mut app, Msg::Key(cmd('x')));
    assert!(!app.should_quit);
    assert!(app.overlay.is_none());

    // 1. List fuzzy filter (`/`)
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Char('/'))));
    assert_eq!(app.list.input_mode, ListInputMode::FuzzyFilter);
    for ch in ['a', 'x', 'u', 'p'] {
        let _ = update(&mut app, Msg::Key(cmd(ch)));
    }
    assert!(app.list.fuzzy_query.is_empty());
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Esc)));

    // 2. List JQL bar (`J`)
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT)),
    );
    assert_eq!(app.list.input_mode, ListInputMode::JqlEdit);
    let before_jql = app.list.jql_draft.clone();
    for ch in ['a', 'x', 'u', 'p'] {
        let _ = update(&mut app, Msg::Key(cmd(ch)));
    }
    assert_eq!(app.list.jql_draft, before_jql);
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Esc)));

    // 3. Board fuzzy filter (`/`)
    app.screens.push(Screen::Board);
    app.board.filter_input_active = true;
    for ch in ['a', 'x', 'u', 'p'] {
        let _ = update(&mut app, Msg::Key(cmd(ch)));
    }
    assert!(app.board.fuzzy_query.is_empty());
    app.board.filter_input_active = false;
    app.screens.pop();

    // 4. Command Palette input
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Char(':'))));
    for ch in ['a', 'x', 'u', 'p'] {
        let _ = update(&mut app, Msg::Key(cmd(ch)));
    }
    assert!(matches!(
        app.overlay,
        Some(Overlay::Palette(ref p)) if p.query.is_empty()
    ));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Esc)));

    // 5. Transition Picker input
    let transitions = vec![Transition {
        id: "1".to_string(),
        name: "Done".to_string(),
        to_status: "Done".to_string(),
        to_status_id: None,
        to_category: StatusCategory::Done,
        has_screen: false,
        fields: Vec::new(),
    }];
    let tp = TransitionPickerState::new(&transitions, String::new());
    let mut tr_overlay = TransitionOverlay::loading(
        1,
        "PROJ-101".to_string(),
        "First issue".to_string(),
        "To Do".to_string(),
        StatusCategory::ToDo,
        None,
    );
    tr_overlay.transitions = transitions;
    tr_overlay.step = TransitionStep::PickTransition(tp);
    app.overlay = Some(Overlay::Transition(Box::new(tr_overlay)));
    for ch in ['a', 'x', 'u', 'p'] {
        let _ = update(&mut app, Msg::Key(cmd(ch)));
    }
    assert!(matches!(
        app.overlay,
        Some(Overlay::Transition(ref tr))
            if matches!(&tr.step, TransitionStep::PickTransition(p) if p.query.is_empty())
    ));

    // 6. EditField Picker input
    let fields = vec![field_meta("summary", "Summary", "string", None)];
    let fp = FieldPickerState::new(&fields, String::new());
    let mut ef_overlay = EditFieldOverlay::loading(
        1,
        "PROJ-101".to_string(),
        "First issue".to_string(),
        None,
        None,
    );
    ef_overlay.fields = fields;
    ef_overlay.step = EditFieldStep::PickField(fp);
    app.overlay = Some(Overlay::EditField(Box::new(ef_overlay)));
    for ch in ['a', 'x', 'u', 'p'] {
        let _ = update(&mut app, Msg::Key(cmd(ch)));
    }
    assert!(matches!(
        app.overlay,
        Some(Overlay::EditField(ref ef))
            if matches!(&ef.step, EditFieldStep::PickField(p) if p.query.is_empty())
    ));

    // 7. CreateProject input
    app.overlay = Some(Overlay::CreateIssue(Box::new(
        CreateIssueOverlay::enter_project(1, String::new(), None, None, None),
    )));
    for ch in ['a', 'x', 'u', 'p'] {
        let _ = update(&mut app, Msg::Key(cmd(ch)));
    }
    assert!(matches!(
        app.overlay,
        Some(Overlay::CreateIssue(ref ci))
            if matches!(&ci.step, CreateIssueStep::EnterProject { project_input, .. } if project_input.is_empty())
    ));

    // 8. All Form field controls (SingleSelect, MultiSelect, Text, Number, Date, Textarea, UserPicker)
    let mut form = all_controls_form();
    if let FieldControl::SingleSelect(sel) = &mut form.fields[0].control {
        sel.filtering = true;
    }
    if let FieldControl::MultiSelect(multi) = &mut form.fields[1].control {
        multi.filtering = true;
    }
    app.overlay = Some(Overlay::EditField(Box::new(EditFieldOverlay::direct_form(
        3,
        "PROJ-101".to_string(),
        "First issue".to_string(),
        field_meta("summary", "Summary", "string", None),
        form,
    ))));
    for idx in 0..7 {
        if let Some(Overlay::EditField(ef)) = app.overlay.as_mut()
            && let EditFieldStep::Form { form, .. } = &mut ef.step
        {
            form.focused = idx;
        }
        for ch in ['a', 'x', 'u', 'p', '1'] {
            let _ = update(&mut app, Msg::Key(cmd(ch)));
        }
    }
    if let Some(Overlay::EditField(ef)) = &app.overlay
        && let EditFieldStep::Form { form, .. } = &ef.step
    {
        assert!(
            matches!(&form.fields[0].control, FieldControl::SingleSelect(s) if s.filter.is_empty())
        );
        assert!(
            matches!(&form.fields[1].control, FieldControl::MultiSelect(m) if m.filter.is_empty())
        );
        assert!(
            matches!(&form.fields[2].control, FieldControl::Text { value } if value.is_empty())
        );
        assert!(matches!(&form.fields[3].control, FieldControl::Number { raw } if raw.is_empty()));
        assert!(
            matches!(&form.fields[4].control, FieldControl::Date { raw, .. } if raw.is_empty())
        );
        assert!(
            matches!(&form.fields[5].control, FieldControl::Textarea { value } if value.is_empty())
        );
        assert!(
            matches!(&form.fields[6].control, FieldControl::UserPicker(u) if u.query.is_empty())
        );
    } else {
        panic!("expected form overlay");
    }

    // 9. Comment Composer (`ratatui-textarea`) — Cmd+<letter> must NEVER insert text!
    app.overlay = Some(Overlay::Composer(Box::new(ComposerOverlay::new_comment(
        5,
        "PROJ-101".to_string(),
        DeploymentType::Cloud,
    ))));
    for ch in ['a', 'x', 'v', 's', 'e', 'k'] {
        let _ = update(&mut app, Msg::Key(cmd(ch)));
    }
    assert!(matches!(
        app.overlay,
        Some(Overlay::Composer(ref c)) if c.markdown_text().is_empty() && c.mode == ComposerMode::Write
    ));

    // 10. UploadAttachment path input
    app.overlay = Some(Overlay::UploadAttachment(Box::new(
        UploadAttachmentOverlay::with_base_dir(
            1,
            "PROJ-101".to_string(),
            PathBuf::from("."),
            String::new(),
        ),
    )));
    for ch in ['a', 'x', 'u', 'w', 'p'] {
        let _ = update(&mut app, Msg::Key(cmd(ch)));
    }
    assert!(matches!(
        app.overlay,
        Some(Overlay::UploadAttachment(ref u)) if u.input.is_empty()
    ));

    // 11. Confirm & Help overlays ignore unbound Cmd+<letter>
    app.overlay = Some(Overlay::Confirm(ConfirmOverlay {
        title: "Delete".to_string(),
        message: "Delete?".to_string(),
        confirm_label: "Delete".to_string(),
        action: ConfirmAction::DeleteComment {
            issue_key: "PROJ-101".to_string(),
            comment_id: "c1".to_string(),
        },
    }));
    let eff = update(&mut app, Msg::Key(cmd('y')));
    assert!(eff.is_empty());
    assert!(matches!(app.overlay, Some(Overlay::Confirm(_))));
    let _ = update(&mut app, Msg::Key(cmd('n')));
    assert!(matches!(app.overlay, Some(Overlay::Confirm(_))));
}

#[test]
fn disambiguated_keys_behave_identically_across_screens_and_forms() {
    let mut app = build_app_with_keys(BTreeMap::new());

    // Shifted symbols on List: `G` jumps bottom, `:` opens palette, `?` opens help, `J` opens JQL.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT)),
    );
    assert_eq!(app.list.selected, 2);

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT)),
    );
    assert!(matches!(app.overlay, Some(Overlay::Help(_))));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Esc)));
    assert!(app.overlay.is_none());

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::SHIFT)),
    );
    assert!(matches!(app.overlay, Some(Overlay::Palette(_))));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Esc)));

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT)),
    );
    assert_eq!(app.list.input_mode, ListInputMode::JqlEdit);
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Char('x'))));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Backspace)));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Esc)));
    assert_eq!(app.list.input_mode, ListInputMode::Normal);

    // Enter pushes Detail; Tab / Shift+Tab (BackTab + SHIFT under Kitty disambiguation) switch tabs.
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Enter)));
    assert!(matches!(app.active_screen(), Screen::Detail(d) if d.tab == DetailTab::Overview));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Tab)));
    assert!(matches!(app.active_screen(), Screen::Detail(d) if d.tab == DetailTab::Comments));
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)),
    );
    assert!(matches!(app.active_screen(), Screen::Detail(d) if d.tab == DetailTab::Overview));

    // ImageViewer `+` with SHIFT zooms in.
    let viewer = ImageViewerState::new(
        "PROJ-101".to_string(),
        app.issue_cache["PROJ-101"].attachments.clone(),
        None,
    )
    .expect("image viewer");
    app.screens.push(Screen::ImageViewer(Box::new(viewer)));
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::SHIFT)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::ImageViewer(v) if v.zoom.label() != "Fit"
    ));

    // Alt+Enter submits a form under disambiguation (`CSI 13 ; 3 u`).
    let mut form = all_controls_form();
    let outcome = form.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
    assert_eq!(outcome, FormKeyOutcome::Submit);
}

#[test]
fn cmd_p_hints_render_only_when_show_cmd_p_hint_is_enabled() {
    // Default App state has show_cmd_p_hint == false on every platform.
    let mut app = build_app_with_keys(BTreeMap::new());
    assert!(!app.show_cmd_p_hint);

    // List header: Ctrl+P when false, Cmd+P when true.
    let list_ctrl = render_text(&app, 140, 20);
    assert!(list_ctrl.contains("Ctrl+P palette"));
    assert!(!list_ctrl.contains("Cmd+P"));

    app.show_cmd_p_hint = true;
    let list_cmd = render_text(&app, 140, 20);
    assert!(list_cmd.contains("Cmd+P palette"));
    assert!(!list_cmd.contains("Ctrl+P palette"));

    // Palette modal title.
    let _ = update(&mut app, Msg::Key(cmd('p')));
    let palette_cmd = render_text(&app, 140, 26);
    assert!(palette_cmd.contains("Command Palette (Cmd+P / :)"));
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Esc)));

    // Composer mode bar and footer hint.
    app.overlay = Some(Overlay::Composer(Box::new(ComposerOverlay::new_comment(
        1,
        "PROJ-101".to_string(),
        DeploymentType::Cloud,
    ))));
    let composer_cmd = render_text(&app, 140, 26);
    assert!(composer_cmd.contains("Cmd+P Toggle Preview"));
    assert!(composer_cmd.contains("Cmd+P preview"));

    app.show_cmd_p_hint = false;
    let composer_ctrl = render_text(&app, 140, 26);
    assert!(composer_ctrl.contains("Ctrl+P Toggle Preview"));
    assert!(composer_ctrl.contains("Ctrl+P preview"));
    assert!(!composer_ctrl.contains("Cmd+P"));
    app.overlay = None;

    // Detail header: Ctrl+P when false, Cmd+P when true.
    app.screens.push(Screen::Detail(Box::new(DetailState::new(
        "PROJ-101".to_string(),
        Some(app.issue_cache["PROJ-101"].clone()),
        true,
        1,
    ))));
    app.show_cmd_p_hint = false;
    let detail_ctrl = render_text(&app, 140, 20);
    assert!(detail_ctrl.contains("Ctrl+P palette"));
    assert!(!detail_ctrl.contains("Cmd+P"));

    app.show_cmd_p_hint = true;
    let detail_cmd = render_text(&app, 140, 20);
    assert!(detail_cmd.contains("Cmd+P palette"));
    assert!(!detail_cmd.contains("Ctrl+P palette"));
    app.screens.pop();

    // Help overlay shows Cmd+P only when show_cmd_p_hint is true.
    app.show_cmd_p_hint = false;
    let _ = update(&mut app, Msg::Key(plain(KeyCode::Char('?'))));
    // Scroll down one page so the `Open command palette` row of the Issue List section is visible.
    let _ = update(&mut app, Msg::Key(ctrl('d')));
    let help_ctrl = render_text(&app, 140, 32);
    assert!(help_ctrl.contains(": / Ctrl+P"));
    assert!(!help_ctrl.contains("Cmd+P"));

    app.show_cmd_p_hint = true;
    let help_cmd = render_text(&app, 140, 32);
    assert!(help_cmd.contains(": / Cmd+P"));
    assert!(!help_cmd.contains(": / Ctrl+P"));
}
