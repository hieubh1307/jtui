//! TEA integration and TestBackend snapshot tests for P1a edit-fields workflows.

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{App, EditFieldStep, Effect, Msg, Overlay, ToastLevel, update};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::domain::{
    AllowedValue, DeploymentType, FieldMeta, Issue, SearchPage, StatusCategory, User,
    parse_jira_timestamp_unix,
};
use jtui::ui;
use jtui::ui::form::FormSubmitError;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;

fn render_to_string(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test backend initializes");
    terminal
        .draw(|frame| ui::view(frame, app))
        .expect("draw succeeds");
    let buffer = terminal.backend().buffer();
    let mut lines = Vec::with_capacity(usize::from(height));
    for y in 0..height {
        let mut row = String::new();
        for x in 0..width {
            row.push_str(buffer[(x, y)].symbol());
        }
        lines.push(row.trim_end().to_string());
    }
    lines.join("\n")
}

fn type_str(app: &mut App, text: &str) -> Vec<Effect> {
    let mut effects = Vec::new();
    for ch in text.chars() {
        effects.extend(update(
            app,
            Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
        ));
    }
    effects
}

fn build_detail_app(deployment: DeploymentType) -> App {
    let profile = ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: Some("PROJ".to_string()),
        filters: vec![SavedFilter {
            name: "Current sprint".to_string(),
            jql: "project = PROJ AND sprint in openSprints() ORDER BY updated DESC".to_string(),
        }],
        ..ProfileConfig::default()
    };

    let mut app = App::new(Config::default(), "work".to_string(), &profile, deployment);
    app.now_unix_secs =
        parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("valid fixed clock");
    let minh = User {
        id: if deployment.is_cloud() {
            "5b10ac8d82e05b22cc7d4ef5".to_string()
        } else {
            "minh".to_string()
        },
        display_name: "Minh Pham".to_string(),
        handle: Some("minh".to_string()),
        email: Some("minh@example.com".to_string()),
        active: true,
    };
    let alice = User {
        id: if deployment.is_cloud() {
            "5b10ac8d82e05b22cc7d4ef6".to_string()
        } else {
            "alice".to_string()
        },
        display_name: "Alice Nguyen".to_string(),
        handle: Some("alice".to_string()),
        email: Some("alice@example.com".to_string()),
        active: true,
    };
    app.current_user = Some(minh.clone());

    let issue = Issue {
        key: "PROJ-1042".to_string(),
        id: "10042".to_string(),
        summary: "Sửa lỗi hiển thị danh sách khi tên dài có dấu".to_string(),
        issue_type: "Bug".to_string(),
        status: "In Progress".to_string(),
        status_category: StatusCategory::InProgress,
        priority: Some("High".to_string()),
        assignee: Some(alice.clone()),
        reporter: Some(minh),
        updated: Some("2026-12-17T10:08:00.000+0700".to_string()),
        labels: vec!["vi-i18n".to_string(), "regression".to_string()],
        components: vec!["frontend".to_string(), "ui-table".to_string()],
        epic_key: Some("PROJ-980".to_string()),
        epic_summary: Some("UX Polish Q4".to_string()),
        sprint: Some("Sprint 24".to_string()),
        ..Issue::default()
    };

    app.issue_cache.insert(issue.key.clone(), issue.clone());
    app.list.search_seq = 1;
    update(
        &mut app,
        Msg::SearchLoaded {
            seq: 1,
            append: false,
            result: Ok(SearchPage {
                issues: vec![issue],
                next: None,
                total: Some(1),
                is_last: true,
            }),
        },
    );

    // Open Detail screen for PROJ-1042.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    app
}

fn sample_edit_meta() -> Vec<FieldMeta> {
    vec![
        FieldMeta {
            key: "assignee".to_string(),
            name: "Assignee".to_string(),
            required: false,
            schema_type: "user".to_string(),
            schema_system: Some("assignee".to_string()),
            operations: vec!["set".to_string()],
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "components".to_string(),
            name: "Components".to_string(),
            required: false,
            schema_type: "array".to_string(),
            schema_items: Some("component".to_string()),
            schema_system: Some("components".to_string()),
            operations: vec!["add".to_string(), "set".to_string(), "remove".to_string()],
            allowed_values: vec![
                AllowedValue {
                    id: "10100".to_string(),
                    name: "frontend".to_string(),
                    description: None,
                },
                AllowedValue {
                    id: "10101".to_string(),
                    name: "ui-table".to_string(),
                    description: None,
                },
                AllowedValue {
                    id: "10102".to_string(),
                    name: "billing-api".to_string(),
                    description: None,
                },
            ],
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "duedate".to_string(),
            name: "Due Date".to_string(),
            required: false,
            schema_type: "date".to_string(),
            schema_system: Some("duedate".to_string()),
            operations: vec!["set".to_string()],
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "labels".to_string(),
            name: "Labels".to_string(),
            required: false,
            schema_type: "array".to_string(),
            schema_items: Some("string".to_string()),
            schema_system: Some("labels".to_string()),
            operations: vec!["add".to_string(), "set".to_string(), "remove".to_string()],
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "priority".to_string(),
            name: "Priority".to_string(),
            required: false,
            schema_type: "priority".to_string(),
            schema_system: Some("priority".to_string()),
            operations: vec!["set".to_string()],
            allowed_values: vec![
                AllowedValue {
                    id: "1".to_string(),
                    name: "Highest".to_string(),
                    description: Some("Blocks production release".to_string()),
                },
                AllowedValue {
                    id: "2".to_string(),
                    name: "High".to_string(),
                    description: Some("Important sprint commitment".to_string()),
                },
                AllowedValue {
                    id: "3".to_string(),
                    name: "Medium".to_string(),
                    description: Some("Standard priority".to_string()),
                },
                AllowedValue {
                    id: "4".to_string(),
                    name: "Low".to_string(),
                    description: Some("Nice to have".to_string()),
                },
            ],
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "customfield_10010".to_string(),
            name: "Story Points".to_string(),
            required: false,
            schema_type: "number".to_string(),
            operations: vec!["set".to_string()],
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "summary".to_string(),
            name: "Summary".to_string(),
            required: true,
            schema_type: "string".to_string(),
            schema_system: Some("summary".to_string()),
            operations: vec!["set".to_string()],
            ..FieldMeta::default()
        },
    ]
}

#[test]
fn edit_key_on_detail_opens_fuzzy_picker_edits_field_handles_errors_and_saves() {
    let mut app = build_detail_app(DeploymentType::Cloud);

    // Press `e` on Detail Overview -> emits FetchEditMeta.
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    assert_eq!(
        effects,
        vec![Effect::FetchEditMeta {
            seq: 1,
            key: "PROJ-1042".to_string(),
        }]
    );

    // Load editmeta -> opens PickField fuzzy picker.
    update(
        &mut app,
        Msg::EditMetaLoaded {
            seq: 1,
            key: "PROJ-1042".to_string(),
            result: Ok(sample_edit_meta()),
        },
    );
    assert!(matches!(
        app.overlay,
        Some(Overlay::EditField(ref ef)) if matches!(ef.step, EditFieldStep::PickField(_))
    ));

    // Snapshot the fuzzy field picker modal showing current issue values & type badges.
    let picker_snap = render_to_string(&app, 140, 32);
    assert!(picker_snap.contains("Edit Field · PROJ-1042"));
    assert!(picker_snap.contains("Story Points"));
    assert!(picker_snap.contains("[MODAL: EDIT · PROJ-1042]"));
    insta::assert_snapshot!("edit_field_picker_140x32", picker_snap);

    // Fuzzy-filter for "story" and press Enter -> emits FetchIssueField and shows loading spinner.
    type_str(&mut app, "story");
    let field_fetch = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(
        field_fetch,
        vec![Effect::FetchIssueField {
            seq: 1,
            key: "PROJ-1042".to_string(),
            field_key: "customfield_10010".to_string(),
        }]
    );
    assert!(app.is_loading());
    update(
        &mut app,
        Msg::IssueFieldLoaded {
            seq: 1,
            key: "PROJ-1042".to_string(),
            field_key: "customfield_10010".to_string(),
            result: Ok(serde_json::Value::Null),
        },
    );
    assert!(matches!(
        app.overlay,
        Some(Overlay::EditField(ref ef))
            if matches!(ef.step, EditFieldStep::Form { ref field_meta, .. } if field_meta.key == "customfield_10010")
    ));

    // Type invalid number -> Ctrl+S fails client validation without emitting effects.
    type_str(&mut app, "abc");
    let invalid_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(invalid_effects.is_empty());

    // Clear with Ctrl+U, enter `8`, submit with Ctrl+S.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)),
    );
    type_str(&mut app, "8");
    let submit = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert_eq!(
        submit,
        vec![Effect::EditIssue {
            seq: 1,
            key: "PROJ-1042".to_string(),
            field_label: "Story Points".to_string(),
            fields: json!({ "customfield_10010": 8 }),
        }]
    );

    // Simulate Jira 400 per-field error -> keeps overlay open with inline error.
    let mut field_errors = BTreeMap::new();
    field_errors.insert(
        "customfield_10010".to_string(),
        "Story points must be a Fibonacci number.".to_string(),
    );
    update(
        &mut app,
        Msg::IssueEdited {
            seq: 1,
            key: "PROJ-1042".to_string(),
            field_label: "Story Points".to_string(),
            result: Err(FormSubmitError {
                messages: Vec::new(),
                field_errors,
            }),
        },
    );
    assert!(app.overlay.is_some());
    assert_eq!(app.toast.as_ref().map(|t| t.level), Some(ToastLevel::Error));

    // Retry submit and succeed -> closes overlay, refreshes Detail & List, shows info toast.
    let retry = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert_eq!(retry.len(), 1);
    let post = update(
        &mut app,
        Msg::IssueEdited {
            seq: 1,
            key: "PROJ-1042".to_string(),
            field_label: "Story Points".to_string(),
            result: Ok(()),
        },
    );
    assert!(app.overlay.is_none());
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.level == ToastLevel::Info && t.message.contains("Story Points"))
    );
    assert!(
        post.iter()
            .any(|e| matches!(e, Effect::FetchIssue { key, .. } if key == "PROJ-1042"))
    );
    assert!(
        post.iter()
            .any(|e| matches!(e, Effect::Search { append: false, .. }))
    );
}

#[test]
fn assign_shortcut_supports_me_and_user_search_on_cloud_and_dc() {
    // 1. Cloud: `a` then `me` + Enter immediately submits accountId payload.
    let mut cloud_app = build_detail_app(DeploymentType::Cloud);
    let open_effects = update(
        &mut cloud_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        open_effects.as_slice(),
        [Effect::SearchAssignableUsers {
            field_key,
            issue_key,
            query,
            debounce_ms: 0,
            ..
        }] if field_key == "assignee" && issue_key == "PROJ-1042" && query.is_empty()
    ));

    type_str(&mut cloud_app, "me");
    let assign_me_snap = render_to_string(&cloud_app, 140, 28);
    assert!(assign_me_snap.contains("Edit Assignee · PROJ-1042"));
    assert!(assign_me_snap.contains("[me] @minh"));
    insta::assert_snapshot!("edit_assignee_me_140x28", assign_me_snap);

    let me_submit = update(
        &mut cloud_app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(
        me_submit,
        vec![Effect::EditIssue {
            seq: 1,
            key: "PROJ-1042".to_string(),
            field_label: "Assignee".to_string(),
            fields: json!({ "assignee": { "accountId": "5b10ac8d82e05b22cc7d4ef5" } }),
        }]
    );

    // 2. Data Center: `a` then search `"lan"` -> pick Lan Tran -> Ctrl+S submits `{ "name": "lan" }`.
    let mut dc_app = build_detail_app(DeploymentType::DataCenter);
    update(
        &mut dc_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
    );
    let search_effects = type_str(&mut dc_app, "lan");
    let last_seq = search_effects
        .iter()
        .rev()
        .find_map(|e| match e {
            Effect::SearchAssignableUsers {
                field_key,
                query,
                seq,
                debounce_ms,
                ..
            } if field_key == "assignee" => {
                assert_eq!(query, "lan");
                assert_eq!(*debounce_ms, 300);
                Some(*seq)
            }
            _ => None,
        })
        .expect("debounced user search");

    update(
        &mut dc_app,
        Msg::AssignableUsersLoaded {
            field_key: "assignee".to_string(),
            seq: last_seq,
            result: Ok(vec![User {
                id: "lan".to_string(),
                display_name: "Lan Tran".to_string(),
                handle: Some("lan".to_string()),
                ..User::default()
            }]),
        },
    );
    update(
        &mut dc_app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    let dc_submit = update(
        &mut dc_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert_eq!(
        dc_submit,
        vec![Effect::EditIssue {
            seq: 1,
            key: "PROJ-1042".to_string(),
            field_label: "Assignee".to_string(),
            fields: json!({ "assignee": { "name": "lan" } }),
        }]
    );
}

#[test]
fn priority_and_labels_shortcuts_and_palette_commands_work() {
    let mut app = build_detail_app(DeploymentType::Cloud);

    // 1. `p` shortcut fetches editmeta and opens Priority SingleSelect pre-selected on High.
    let p_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)),
    );
    assert_eq!(
        p_effects,
        vec![Effect::FetchEditMeta {
            seq: 1,
            key: "PROJ-1042".to_string(),
        }]
    );
    let p_field_fetch = update(
        &mut app,
        Msg::EditMetaLoaded {
            seq: 1,
            key: "PROJ-1042".to_string(),
            result: Ok(sample_edit_meta()),
        },
    );
    assert_eq!(
        p_field_fetch,
        vec![Effect::FetchIssueField {
            seq: 1,
            key: "PROJ-1042".to_string(),
            field_key: "priority".to_string(),
        }]
    );
    update(
        &mut app,
        Msg::IssueFieldLoaded {
            seq: 1,
            key: "PROJ-1042".to_string(),
            field_key: "priority".to_string(),
            result: Ok(json!({ "id": "2", "name": "High" })),
        },
    );
    // Move up from High (idx 1) to Highest (idx 0), select, and save.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );
    let p_submit = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert_eq!(
        p_submit,
        vec![Effect::EditIssue {
            seq: 1,
            key: "PROJ-1042".to_string(),
            field_label: "Priority".to_string(),
            fields: json!({ "priority": { "id": "1" } }),
        }]
    );
    update(
        &mut app,
        Msg::IssueEdited {
            seq: 1,
            key: "PROJ-1042".to_string(),
            field_label: "Priority".to_string(),
            result: Ok(()),
        },
    );

    // 2. `l` shortcut opens Labels MultiSelect pre-populated with `vi-i18n` and `regression`.
    let l_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)),
    );
    assert_eq!(
        l_effects,
        vec![Effect::FetchEditMeta {
            seq: 2,
            key: "PROJ-1042".to_string(),
        }]
    );
    let l_field_fetch = update(
        &mut app,
        Msg::EditMetaLoaded {
            seq: 2,
            key: "PROJ-1042".to_string(),
            result: Ok(sample_edit_meta()),
        },
    );
    assert_eq!(
        l_field_fetch,
        vec![Effect::FetchIssueField {
            seq: 2,
            key: "PROJ-1042".to_string(),
            field_key: "labels".to_string(),
        }]
    );
    update(
        &mut app,
        Msg::IssueFieldLoaded {
            seq: 2,
            key: "PROJ-1042".to_string(),
            field_key: "labels".to_string(),
            result: Ok(json!(["vi-i18n", "regression"])),
        },
    );
    // Uncheck `vi-i18n` (row 0) and add new tag `hotfix`.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "hotfix");
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );

    let labels_snap = render_to_string(&app, 140, 28);
    assert!(labels_snap.contains("Edit Labels · PROJ-1042"));
    assert!(labels_snap.contains("hotfix"));
    insta::assert_snapshot!("edit_labels_form_140x28", labels_snap);

    let l_submit = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert_eq!(
        l_submit,
        vec![Effect::EditIssue {
            seq: 2,
            key: "PROJ-1042".to_string(),
            field_label: "Labels".to_string(),
            fields: json!({ "labels": ["regression", "hotfix"] }),
        }]
    );
    update(
        &mut app,
        Msg::IssueEdited {
            seq: 2,
            key: "PROJ-1042".to_string(),
            field_label: "Labels".to_string(),
            result: Ok(()),
        },
    );

    // 3. Palette `:assign me` submits directly without opening an overlay.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "assign me");
    let assign_direct = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());
    assert_eq!(
        assign_direct,
        vec![Effect::EditIssue {
            seq: 3,
            key: "PROJ-1042".to_string(),
            field_label: "Assignee → @minh".to_string(),
            fields: json!({ "assignee": { "accountId": "5b10ac8d82e05b22cc7d4ef5" } }),
        }]
    );
    update(
        &mut app,
        Msg::IssueEdited {
            seq: 3,
            key: "PROJ-1042".to_string(),
            field_label: "Assignee → @minh".to_string(),
            result: Ok(()),
        },
    );
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.message.contains("Updated Assignee → @minh on PROJ-1042"))
    );

    // 4. Palette `:priority Lowest` -> wait for editmeta -> submits directly for unique option!
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "priority Low");
    let pri_fetch = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(
        pri_fetch,
        vec![Effect::FetchEditMeta {
            seq: 4,
            key: "PROJ-1042".to_string(),
        }]
    );
    let pri_direct = update(
        &mut app,
        Msg::EditMetaLoaded {
            seq: 4,
            key: "PROJ-1042".to_string(),
            result: Ok(sample_edit_meta()),
        },
    );
    assert_eq!(
        pri_direct,
        vec![Effect::EditIssue {
            seq: 4,
            key: "PROJ-1042".to_string(),
            field_label: "Priority → Low".to_string(),
            fields: json!({ "priority": { "id": "4" } }),
        }]
    );
    update(
        &mut app,
        Msg::IssueEdited {
            seq: 4,
            key: "PROJ-1042".to_string(),
            field_label: "Priority → Low".to_string(),
            result: Ok(()),
        },
    );

    // 5. Palette `:edit summary` -> fetches editmeta -> jumps directly to Summary form!
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "edit summary");
    let edit_fetch = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(
        edit_fetch,
        vec![Effect::FetchEditMeta {
            seq: 5,
            key: "PROJ-1042".to_string(),
        }]
    );
    let sum_fetch = update(
        &mut app,
        Msg::EditMetaLoaded {
            seq: 5,
            key: "PROJ-1042".to_string(),
            result: Ok(sample_edit_meta()),
        },
    );
    assert_eq!(
        sum_fetch,
        vec![Effect::FetchIssueField {
            seq: 5,
            key: "PROJ-1042".to_string(),
            field_key: "summary".to_string(),
        }]
    );
    update(
        &mut app,
        Msg::IssueFieldLoaded {
            seq: 5,
            key: "PROJ-1042".to_string(),
            field_key: "summary".to_string(),
            result: Ok(json!("Sửa lỗi hiển thị danh sách khi tên dài có dấu")),
        },
    );
    assert!(matches!(
        app.overlay,
        Some(Overlay::EditField(ref ef))
            if matches!(ef.step, EditFieldStep::Form { ref field_meta, .. } if field_meta.key == "summary")
    ));
    // Press Esc -> closes immediately because opened directly via `:edit summary`.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());

    // 6. Palette `:label urgent` -> fetches editmeta -> opens Labels form with `urgent` pre-typed in tag filter.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "label urgent");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::EditMetaLoaded {
            seq: 6,
            key: "PROJ-1042".to_string(),
            result: Ok(sample_edit_meta()),
        },
    );
    update(
        &mut app,
        Msg::IssueFieldLoaded {
            seq: 6,
            key: "PROJ-1042".to_string(),
            field_key: "labels".to_string(),
            result: Ok(json!(["vi-i18n", "regression"])),
        },
    );
    // Enter adds `urgent` tag, Ctrl+S saves!
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    let label_palette_submit = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert_eq!(
        label_palette_submit,
        vec![Effect::EditIssue {
            seq: 6,
            key: "PROJ-1042".to_string(),
            field_label: "Labels".to_string(),
            fields: json!({ "labels": ["vi-i18n", "regression", "urgent"] }),
        }]
    );
}
