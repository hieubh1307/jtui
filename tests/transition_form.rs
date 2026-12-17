//! TEA workflow transition overlay tests and TestBackend snapshots matching mockup B3.

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{App, Effect, Msg, Overlay, ToastLevel, TransitionStep, update};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::domain::{
    AllowedValue, DeploymentType, FieldMeta, Issue, SearchPage, StatusCategory, Transition, User,
    parse_jira_timestamp_unix,
};
use jtui::ui;
use jtui::ui::form::FormSubmitError;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;

fn build_app_on_proj_1048() -> App {
    let profile = ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: Some("PROJ".to_string()),
        filters: vec![
            SavedFilter {
                name: "My issues".to_string(),
                jql: "assignee = currentUser() ORDER BY updated DESC".to_string(),
            },
            SavedFilter {
                name: "In progress".to_string(),
                jql: "statusCategory = \"In Progress\" ORDER BY updated DESC".to_string(),
            },
            SavedFilter {
                name: "Current sprint".to_string(),
                jql: "project = PROJ AND sprint in openSprints() ORDER BY updated DESC".to_string(),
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
        parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("valid fixed clock");
    app.current_user = Some(User {
        id: "acc-minh".to_string(),
        display_name: "Minh Pham".to_string(),
        handle: Some("minh".to_string()),
        email: Some("minh@example.com".to_string()),
        active: true,
    });
    app.list.active_filter = Some(2);
    app.list.active_jql = profile.filters[2].jql.clone();
    app.list.filter_counts = vec![Some(6), Some(4), Some(12)];
    app.list.search_seq = 1;

    let issues = vec![
        Issue {
            key: "PROJ-1042".to_string(),
            id: "10042".to_string(),
            summary: "Sửa lỗi hiển thị danh sách khi tên dài có dấu".to_string(),
            issue_type: "Bug".to_string(),
            status: "In Progress".to_string(),
            status_category: StatusCategory::InProgress,
            priority: Some("High".to_string()),
            assignee: Some(User {
                id: "acc-minh".to_string(),
                display_name: "Minh Pham".to_string(),
                handle: Some("minh".to_string()),
                ..User::default()
            }),
            updated: Some("2026-12-17T10:08:00.000+0700".to_string()),
            image_count: 2,
            comment_count: 3,
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1048".to_string(),
            id: "10048".to_string(),
            summary: "Add multi-currency rounding for VNĐ & USD".to_string(),
            issue_type: "Story".to_string(),
            status: "New".to_string(),
            status_category: StatusCategory::ToDo,
            priority: Some("High".to_string()),
            assignee: Some(User {
                id: "acc-alice".to_string(),
                display_name: "Alice Nguyen".to_string(),
                handle: Some("alice".to_string()),
                ..User::default()
            }),
            updated: Some("2026-12-17T09:52:00.000+0700".to_string()),
            image_count: 1,
            comment_count: 2,
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1045".to_string(),
            id: "10045".to_string(),
            summary: "Cập nhật bộ lọc tìm kiếm theo ngày nhận phòng".to_string(),
            issue_type: "Task".to_string(),
            status: "Ready for staging".to_string(),
            status_category: StatusCategory::Review,
            priority: Some("Medium".to_string()),
            assignee: Some(User {
                id: "acc-lan".to_string(),
                display_name: "Lan Tran".to_string(),
                handle: Some("lan".to_string()),
                ..User::default()
            }),
            updated: Some("2026-12-17T09:20:00.000+0700".to_string()),
            comment_count: 4,
            ..Issue::default()
        },
    ];

    update(
        &mut app,
        Msg::SearchLoaded {
            seq: 1,
            append: false,
            result: Ok(SearchPage {
                issues,
                next: None,
                total: Some(12),
                is_last: true,
            }),
        },
    );

    // Select PROJ-1048 (row 2).
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
    );
    app
}

fn sample_transitions() -> Vec<Transition> {
    vec![
        Transition {
            id: "11".to_string(),
            name: "Start Progress".to_string(),
            to_status: "In Progress".to_string(),
            to_status_id: Some("3".to_string()),
            to_category: StatusCategory::InProgress,
            has_screen: false,
            fields: Vec::new(),
        },
        Transition {
            id: "31".to_string(),
            name: "Ready for staging".to_string(),
            to_status: "Ready for staging".to_string(),
            to_status_id: Some("10001".to_string()),
            to_category: StatusCategory::Review,
            has_screen: true,
            fields: vec![
                FieldMeta {
                    key: "components".to_string(),
                    name: "Components".to_string(),
                    required: true,
                    schema_type: "array".to_string(),
                    schema_items: Some("component".to_string()),
                    schema_system: Some("components".to_string()),
                    allowed_values: vec![
                        AllowedValue {
                            id: "10100".to_string(),
                            name: "frontend".to_string(),
                            description: None,
                        },
                        AllowedValue {
                            id: "10101".to_string(),
                            name: "billing-api".to_string(),
                            description: None,
                        },
                        AllowedValue {
                            id: "10102".to_string(),
                            name: "mobile-sdk".to_string(),
                            description: None,
                        },
                        AllowedValue {
                            id: "10103".to_string(),
                            name: "webhooks".to_string(),
                            description: None,
                        },
                        AllowedValue {
                            id: "10104".to_string(),
                            name: "analytics".to_string(),
                            description: None,
                        },
                    ],
                    ..FieldMeta::default()
                },
                FieldMeta {
                    key: "fixVersions".to_string(),
                    name: "Fix version".to_string(),
                    required: true,
                    schema_type: "version".to_string(),
                    schema_system: Some("fixVersions".to_string()),
                    allowed_values: vec![
                        AllowedValue {
                            id: "10200".to_string(),
                            name: "v2.14.0-rc1".to_string(),
                            description: Some("Staging RC (Active)".to_string()),
                        },
                        AllowedValue {
                            id: "10201".to_string(),
                            name: "v2.14.0".to_string(),
                            description: Some("Prod release Dec 22".to_string()),
                        },
                        AllowedValue {
                            id: "10202".to_string(),
                            name: "v2.15.0-next".to_string(),
                            description: Some("Next sprint".to_string()),
                        },
                    ],
                    ..FieldMeta::default()
                },
            ],
        },
        Transition {
            id: "41".to_string(),
            name: "Close Issue".to_string(),
            to_status: "Done".to_string(),
            to_status_id: Some("10002".to_string()),
            to_category: StatusCategory::Done,
            has_screen: true,
            fields: vec![FieldMeta {
                key: "assignee".to_string(),
                name: "Assignee".to_string(),
                required: false,
                schema_type: "user".to_string(),
                schema_system: Some("assignee".to_string()),
                ..FieldMeta::default()
            }],
        },
    ]
}

fn render_to_string(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test backend initializes");
    terminal
        .draw(|frame| ui::view(frame, app))
        .expect("draw succeeds");

    let buffer = terminal.backend().buffer();
    let mut lines = Vec::with_capacity(height as usize);
    for y in 0..height {
        let mut row = String::new();
        for x in 0..width {
            row.push_str(buffer[(x, y)].symbol());
        }
        lines.push(row.trim_end().to_string());
    }
    lines.join("\n")
}

#[test]
fn transition_flow_skips_form_when_no_fields_and_refreshes_on_success() {
    let mut app = build_app_on_proj_1048();

    // Press `t` -> fetches transitions for PROJ-1048.
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE)),
    );
    assert_eq!(
        effects,
        vec![Effect::FetchTransitions {
            seq: 1,
            key: "PROJ-1048".to_string(),
        }]
    );

    // Load transitions -> lands in PickTransition.
    update(
        &mut app,
        Msg::TransitionsLoaded {
            seq: 1,
            key: "PROJ-1048".to_string(),
            result: Ok(sample_transitions()),
        },
    );
    assert!(matches!(
        app.overlay,
        Some(Overlay::Transition(ref tr)) if matches!(tr.step, TransitionStep::PickTransition(_))
    ));

    // Press Enter on transition #0 ("Start Progress", which has no fields) -> submits immediately!
    let submit_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(
        submit_effects,
        vec![Effect::SubmitTransition {
            seq: 1,
            key: "PROJ-1048".to_string(),
            transition_id: "11".to_string(),
            transition_name: "Start Progress".to_string(),
            to_status: "In Progress".to_string(),
            fields: json!({}),
            comment: None,
        }]
    );

    // Submit succeeds -> closes overlay, sets toast, refreshes issue list.
    let post_effects = update(
        &mut app,
        Msg::TransitionSubmitted {
            seq: 1,
            key: "PROJ-1048".to_string(),
            transition_name: "Start Progress".to_string(),
            to_status: "In Progress".to_string(),
            result: Ok(()),
        },
    );
    assert!(app.overlay.is_none());
    let toast = app.toast.as_ref().expect("success toast should appear");
    assert_eq!(toast.level, ToastLevel::Info);
    assert!(toast.message.contains("PROJ-1048"));
    assert!(toast.message.contains("In Progress"));
    assert!(
        post_effects
            .iter()
            .any(|e| matches!(e, Effect::Search { append: false, .. }))
    );
}

#[test]
fn transition_form_validates_required_fields_handles_server_errors_and_submits() {
    let mut app = build_app_on_proj_1048();

    // Use `move <status>` shortcut targeting "staging" -> opens Ready for staging form directly.
    let effects = app.open_transition_modal(Some("staging".to_string()));
    assert_eq!(effects.len(), 1);
    update(
        &mut app,
        Msg::TransitionsLoaded {
            seq: 1,
            key: "PROJ-1048".to_string(),
            result: Ok(sample_transitions()),
        },
    );
    assert!(matches!(
        app.overlay,
        Some(Overlay::Transition(ref tr)) if matches!(tr.step, TransitionStep::Form { .. })
    ));

    // Ctrl+S before filling required fields must fail validation and emit zero effects.
    let empty_submit = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(empty_submit.is_empty());

    // Select `frontend` and `billing-api` in Components multi-select.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );

    // Tab to Fix version (single-select) and pick `v2.14.0-rc1`.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );

    // Tab to Transition note and type comment.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );
    for ch in "Rounding tests green on staging.".chars() {
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
        );
    }

    // Ctrl+S now passes validation and emits SubmitTransition with components + fixVersions + comment.
    let submit = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert_eq!(submit.len(), 1);
    match &submit[0] {
        Effect::SubmitTransition {
            key,
            transition_id,
            fields,
            comment,
            ..
        } => {
            assert_eq!(key, "PROJ-1048");
            assert_eq!(transition_id, "31");
            assert_eq!(
                fields["components"],
                json!([{ "id": "10100" }, { "id": "10101" }])
            );
            assert_eq!(fields["fixVersions"], json!({ "id": "10200" }));
            let body = comment.as_ref().expect("comment should be attached");
            assert_eq!(body.markdown, "Rounding tests green on staging.");
            assert_eq!(body.payload["type"], json!("doc"));
        }
        other => panic!("expected SubmitTransition, got {other:?}"),
    }

    // Simulate Jira returning a 400 per-field error -> overlay stays open and maps error to field.
    let mut field_errors = BTreeMap::new();
    field_errors.insert(
        "fixVersions".to_string(),
        "Release v2.14.0-rc1 is locked.".to_string(),
    );
    update(
        &mut app,
        Msg::TransitionSubmitted {
            seq: 1,
            key: "PROJ-1048".to_string(),
            transition_name: "Ready for staging".to_string(),
            to_status: "Ready for staging".to_string(),
            result: Err(FormSubmitError {
                messages: vec!["Staging gate requires an active version.".to_string()],
                field_errors,
            }),
        },
    );

    let Some(Overlay::Transition(tr)) = &app.overlay else {
        panic!("overlay should stay open on server validation error");
    };
    let TransitionStep::Form { form, .. } = &tr.step else {
        panic!("should remain on Form step");
    };
    assert_eq!(form.focused, 1);
    assert_eq!(
        form.fields[1].server_error.as_deref(),
        Some("Release v2.14.0-rc1 is locked.")
    );
    assert_eq!(
        form.form_errors,
        vec!["Staging gate requires an active version.".to_string()]
    );
}

#[test]
fn transition_user_picker_triggers_debounced_assignable_search() {
    let mut app = build_app_on_proj_1048();
    app.open_transition_modal(Some("Done".to_string()));
    let init_effects = update(
        &mut app,
        Msg::TransitionsLoaded {
            seq: 1,
            key: "PROJ-1048".to_string(),
            result: Ok(sample_transitions()),
        },
    );

    // Opening a transition form with a UserPicker triggers an immediate initial lookup (debounce_ms = 0).
    assert_eq!(
        init_effects,
        vec![Effect::SearchAssignableUsers {
            field_key: "assignee".to_string(),
            issue_key: "PROJ-1048".to_string(),
            query: String::new(),
            seq: 1,
            debounce_ms: 0,
        }]
    );

    // Typing into the UserPicker emits debounced SearchAssignableUsers (300ms).
    let debounced = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)),
    );
    assert_eq!(
        debounced,
        vec![Effect::SearchAssignableUsers {
            field_key: "assignee".to_string(),
            issue_key: "PROJ-1048".to_string(),
            query: "l".to_string(),
            seq: 2,
            debounce_ms: 300,
        }]
    );
}

#[test]
fn transition_picker_and_b3_form_snapshots() {
    let mut app = build_app_on_proj_1048();
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::TransitionsLoaded {
            seq: 1,
            key: "PROJ-1048".to_string(),
            result: Ok(sample_transitions()),
        },
    );

    // Snapshot 1: fuzzy transition picker modal.
    for ch in "stag".chars() {
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
        );
    }
    insta::assert_snapshot!("transition_picker_140x28", render_to_string(&app, 140, 28));

    // Enter selects "Ready for staging" -> opens dynamic form matching mockup B3.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    // Select frontend + billing-api, v2.14.0-rc1, and add transition note.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );
    for ch in "Rounding tests green on staging.\ncc @lan for QA sign-off.".chars() {
        if ch == '\n' {
            update(
                &mut app,
                Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            );
        } else {
            update(
                &mut app,
                Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
            );
        }
    }
    // Focus back on Components (field 1) to match mockup B3 visually.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );

    // Snapshot 2: mockup B3 two-column form (2/2 valid).
    insta::assert_snapshot!("transition_form_b3_140x32", render_to_string(&app, 140, 32));

    // Snapshot 3: narrow single-column responsive form.
    insta::assert_snapshot!(
        "transition_form_narrow_70x28",
        render_to_string(&app, 70, 28)
    );

    // Snapshot 4: server validation error per field + general errorMessages banner.
    let mut field_errors = BTreeMap::new();
    field_errors.insert(
        "fixVersions".to_string(),
        "Version v2.14.0-rc1 is already released.".to_string(),
    );
    update(
        &mut app,
        Msg::TransitionSubmitted {
            seq: 1,
            key: "PROJ-1048".to_string(),
            transition_name: "Ready for staging".to_string(),
            to_status: "Ready for staging".to_string(),
            result: Err(FormSubmitError {
                messages: vec!["Staging Gate validator rejected transition.".to_string()],
                field_errors,
            }),
        },
    );
    insta::assert_snapshot!(
        "transition_form_errors_140x32",
        render_to_string(&app, 140, 32)
    );
}
