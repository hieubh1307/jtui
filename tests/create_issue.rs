//! TEA integration and TestBackend snapshot tests for P1b create issue / sub-task,
//! templates, createmeta forms, and description composer workflows.

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, CreateIssueStep, Effect, MENTION_SEARCH_FIELD_KEY, Msg, Overlay, Screen, ToastLevel,
    update,
};
use jtui::config::{Config, IssueTemplate, ProfileConfig, SavedFilter};
use jtui::domain::{
    AllowedValue, DeploymentType, FieldMeta, Issue, IssueTypeMeta, SearchPage, StatusCategory,
    User, parse_jira_timestamp_unix,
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

fn build_app(deployment: DeploymentType, with_default_project: bool) -> App {
    let profile = ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: with_default_project.then(|| "PROJ".to_string()),
        filters: vec![SavedFilter {
            name: "Current sprint".to_string(),
            jql: "project = PROJ AND sprint in openSprints() ORDER BY updated DESC".to_string(),
        }],
        templates: vec![
            IssueTemplate {
                name: "Bug report".to_string(),
                issuetype: "Bug".to_string(),
                summary_prefix: Some("[Bug] ".to_string()),
                description: Some("## Steps to reproduce\n1. \n\n## Expected\n".to_string()),
            },
            IssueTemplate {
                name: "Tech debt".to_string(),
                issuetype: "Task".to_string(),
                summary_prefix: Some("[Debt] ".to_string()),
                description: Some("Cleanup scope:".to_string()),
            },
        ],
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
    app.current_user = Some(minh.clone());

    if with_default_project {
        let issue = Issue {
            key: "PROJ-1042".to_string(),
            id: "10042".to_string(),
            summary: "Sửa lỗi hiển thị danh sách khi tên dài có dấu".to_string(),
            issue_type: "Bug".to_string(),
            status: "In Progress".to_string(),
            status_category: StatusCategory::InProgress,
            priority: Some("High".to_string()),
            assignee: Some(minh),
            updated: Some("2026-12-17T10:08:00.000+0700".to_string()),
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
    }

    app
}

fn sample_issue_types() -> Vec<IssueTypeMeta> {
    vec![
        IssueTypeMeta {
            id: "10004".to_string(),
            name: "Bug".to_string(),
            description: Some("A problem or defect impacting users".to_string()),
            subtask: false,
        },
        IssueTypeMeta {
            id: "10001".to_string(),
            name: "Story".to_string(),
            description: Some("User-facing product capability".to_string()),
            subtask: false,
        },
        IssueTypeMeta {
            id: "10002".to_string(),
            name: "Task".to_string(),
            description: Some("Engineering or operational task".to_string()),
            subtask: false,
        },
        IssueTypeMeta {
            id: "10003".to_string(),
            name: "Sub-task".to_string(),
            description: Some("Child task tracked under a parent issue".to_string()),
            subtask: true,
        },
    ]
}

fn sample_bug_create_meta() -> Vec<FieldMeta> {
    vec![
        FieldMeta {
            key: "project".to_string(),
            name: "Project".to_string(),
            required: true,
            schema_type: "project".to_string(),
            schema_system: Some("project".to_string()),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "issuetype".to_string(),
            name: "Issue Type".to_string(),
            required: true,
            schema_type: "issuetype".to_string(),
            schema_system: Some("issuetype".to_string()),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "summary".to_string(),
            name: "Summary".to_string(),
            required: true,
            schema_type: "string".to_string(),
            schema_system: Some("summary".to_string()),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "description".to_string(),
            name: "Description".to_string(),
            required: false,
            schema_type: "string".to_string(),
            schema_system: Some("description".to_string()),
            ..FieldMeta::default()
        },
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
                    name: "ui-table".to_string(),
                    description: None,
                },
            ],
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "priority".to_string(),
            name: "Priority".to_string(),
            required: false,
            schema_type: "priority".to_string(),
            schema_system: Some("priority".to_string()),
            has_default_value: true,
            default_value: Some(json!({ "id": "3", "name": "Medium" })),
            allowed_values: vec![
                AllowedValue {
                    id: "1".to_string(),
                    name: "Highest".to_string(),
                    description: None,
                },
                AllowedValue {
                    id: "2".to_string(),
                    name: "High".to_string(),
                    description: None,
                },
                AllowedValue {
                    id: "3".to_string(),
                    name: "Medium".to_string(),
                    description: None,
                },
            ],
            ..FieldMeta::default()
        },
    ]
}

fn sample_subtask_create_meta() -> Vec<FieldMeta> {
    vec![
        FieldMeta {
            key: "project".to_string(),
            name: "Project".to_string(),
            required: true,
            schema_type: "project".to_string(),
            schema_system: Some("project".to_string()),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "issuetype".to_string(),
            name: "Issue Type".to_string(),
            required: true,
            schema_type: "issuetype".to_string(),
            schema_system: Some("issuetype".to_string()),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "parent".to_string(),
            name: "Parent".to_string(),
            required: true,
            schema_type: "issuelink".to_string(),
            schema_system: Some("parent".to_string()),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "summary".to_string(),
            name: "Summary".to_string(),
            required: true,
            schema_type: "string".to_string(),
            schema_system: Some("summary".to_string()),
            ..FieldMeta::default()
        },
        FieldMeta {
            key: "description".to_string(),
            name: "Description".to_string(),
            required: false,
            schema_type: "string".to_string(),
            schema_system: Some("description".to_string()),
            ..FieldMeta::default()
        },
    ]
}

#[test]
fn create_issue_template_composer_and_push_detail_on_cloud() {
    let mut app = build_app(DeploymentType::Cloud, true);

    // 1. Press `n` on List -> loads issue types for default_project PROJ.
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)),
    );
    assert_eq!(
        effects,
        vec![Effect::FetchCreateIssueTypes {
            seq: 1,
            project: "PROJ".to_string(),
        }]
    );

    // 2. Receive issue types -> shows fuzzy picker with configured templates + issue types.
    update(
        &mut app,
        Msg::CreateIssueTypesLoaded {
            seq: 1,
            project: "PROJ".to_string(),
            result: Ok(sample_issue_types()),
        },
    );
    let picker_snap = render_to_string(&app, 140, 32);
    assert!(picker_snap.contains("New Issue · PROJ"));
    assert!(picker_snap.contains("Bug report"));
    assert!(picker_snap.contains("[template · Bug]"));
    assert!(picker_snap.contains("[MODAL: CREATE · PROJ]"));
    insta::assert_snapshot!("create_issue_type_picker_140x32", picker_snap);

    // 3. Press Enter on highlighted "Bug report" template -> emits FetchCreateMeta for Bug (10004).
    let meta_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(
        meta_effects,
        vec![Effect::FetchCreateMeta {
            seq: 1,
            project: "PROJ".to_string(),
            issue_type_id: "10004".to_string(),
        }]
    );

    // 4. Receive create_meta -> builds dynamic form with template summary prefix & description.
    update(
        &mut app,
        Msg::CreateMetaLoaded {
            seq: 1,
            project: "PROJ".to_string(),
            issue_type_id: "10004".to_string(),
            result: Ok(sample_bug_create_meta()),
        },
    );
    let form_snap = render_to_string(&app, 140, 34);
    assert!(form_snap.contains("New Bug · PROJ"));
    assert!(form_snap.contains("[template: Bug report]"));
    assert!(form_snap.contains("[Bug] "));
    assert!(form_snap.contains("Components"));
    insta::assert_snapshot!("create_issue_form_template_140x34", form_snap);

    // 5. Append to summary (`[Bug] ` already seeded), Tab to Description, Tab to Components, toggle `frontend`.
    type_str(&mut app, "Table wraps diacritics");
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );

    // 6. Press Ctrl+E -> opens embedded Markdown composer for Description with template text.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL)),
    );
    if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut()
        && let CreateIssueStep::ComposeDescription { composer, .. } = &mut ci.step
    {
        // Pin editor display name for deterministic snapshot across developer machines.
        composer.detected_editor = "nvim".to_string();
    }

    // Move cursor to end and type `@l` to trigger project-scoped mention lookup.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
    );
    let mention_effects = type_str(&mut app, "Review @l");
    let mention_seq = mention_effects
        .iter()
        .rev()
        .find_map(|e| match e {
            Effect::SearchAssignableUsers {
                field_key,
                issue_key,
                query,
                seq,
                ..
            } if field_key == MENTION_SEARCH_FIELD_KEY => {
                assert_eq!(issue_key, "PROJ");
                assert_eq!(query, "l");
                Some(*seq)
            }
            _ => None,
        })
        .expect("project-scoped mention search effect");

    update(
        &mut app,
        Msg::AssignableUsersLoaded {
            field_key: MENTION_SEARCH_FIELD_KEY.to_string(),
            seq: mention_seq,
            result: Ok(vec![User {
                id: "5b10ac8d82e05b22cc7d4ef7".to_string(),
                display_name: "Lan Tran".to_string(),
                handle: Some("lan".to_string()),
                email: Some("lan@example.com".to_string()),
                active: true,
            }]),
        },
    );

    let composer_snap = render_to_string(&app, 140, 34);
    assert!(composer_snap.contains("Compose Description · PROJ (Bug)"));
    assert!(composer_snap.contains("Apply Description"));
    assert!(composer_snap.contains("[MODAL: DESCRIPTION · PROJ]"));
    insta::assert_snapshot!("create_issue_description_composer_140x34", composer_snap);

    // Insert mention via Enter, then apply description back to form via Ctrl+S.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(matches!(
        app.overlay,
        Some(Overlay::CreateIssue(ref ci)) if matches!(ci.step, CreateIssueStep::Form { .. })
    ));

    // 7. Submit form with Ctrl+S -> emits Effect::CreateIssue with Cloud ADF description + mention!
    let submit = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert_eq!(submit.len(), 1);
    match &submit[0] {
        Effect::CreateIssue {
            project,
            issue_type_name,
            summary,
            parent_key,
            fields,
            ..
        } => {
            assert_eq!(project, "PROJ");
            assert_eq!(issue_type_name, "Bug");
            assert_eq!(summary, "[Bug] Table wraps diacritics");
            assert_eq!(parent_key.as_deref(), None);
            assert_eq!(fields["project"], json!({ "key": "PROJ" }));
            assert_eq!(fields["issuetype"], json!({ "id": "10004" }));
            assert_eq!(fields["components"], json!([{ "id": "10100" }]));
            assert_eq!(fields["description"]["type"], json!("doc"));
            let desc_str = fields["description"].to_string();
            assert!(desc_str.contains("5b10ac8d82e05b22cc7d4ef7"));
        }
        other => panic!("expected Effect::CreateIssue, got {other:?}"),
    }

    // 8. Receive Msg::IssueCreated -> closes overlay, pushes Detail of PROJ-1099, fetches full issue + refreshes list.
    let post = update(
        &mut app,
        Msg::IssueCreated {
            seq: 1,
            project: "PROJ".to_string(),
            issue_type_name: "Bug".to_string(),
            summary: "[Bug] Table wraps diacritics".to_string(),
            parent_key: None,
            result: Ok(Issue {
                id: "10099".to_string(),
                key: "PROJ-1099".to_string(),
                ..Issue::default()
            }),
        },
    );
    assert!(app.overlay.is_none());
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.key == "PROJ-1099"
    ));
    assert!(
        post.iter()
            .any(|e| matches!(e, Effect::FetchIssue { key, .. } if key == "PROJ-1099"))
    );
    assert!(
        post.iter()
            .any(|e| matches!(e, Effect::Search { append: false, .. }))
    );
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.level == ToastLevel::Info && t.message.contains("PROJ-1099"))
    );
}

#[test]
fn create_subtask_from_detail_auto_selects_single_subtask_handles_400_and_stacks_detail() {
    let mut app = build_app(DeploymentType::Cloud, true);

    // Open Detail for PROJ-1042.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.key == "PROJ-1042"
    ));

    // Press `N` on Detail -> fetches issue types for PROJ with parent_key = Some("PROJ-1042").
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT)),
    );
    assert_eq!(
        effects,
        vec![Effect::FetchCreateIssueTypes {
            seq: 1,
            project: "PROJ".to_string(),
        }]
    );

    // Single sub-task type (10003) and no sub-task templates -> skips picker straight to FetchCreateMeta!
    let meta_effects = update(
        &mut app,
        Msg::CreateIssueTypesLoaded {
            seq: 1,
            project: "PROJ".to_string(),
            result: Ok(sample_issue_types()),
        },
    );
    assert_eq!(
        meta_effects,
        vec![Effect::FetchCreateMeta {
            seq: 1,
            project: "PROJ".to_string(),
            issue_type_id: "10003".to_string(),
        }]
    );

    update(
        &mut app,
        Msg::CreateMetaLoaded {
            seq: 1,
            project: "PROJ".to_string(),
            issue_type_id: "10003".to_string(),
            result: Ok(sample_subtask_create_meta()),
        },
    );

    let sub_snap = render_to_string(&app, 140, 30);
    assert!(sub_snap.contains("New Sub-task (Sub-task) · Parent PROJ-1042"));
    assert!(sub_snap.contains("parent=PROJ-1042"));
    assert!(sub_snap.contains("[MODAL: SUB-TASK · PROJ-1042]"));
    insta::assert_snapshot!("create_subtask_form_140x30", sub_snap);

    // Submitting empty summary fails client-side validation without emitting effects.
    let invalid = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(invalid.is_empty());

    // Enter summary and submit.
    type_str(&mut app, "Verify diacritic width unit test");
    let submit = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert_eq!(submit.len(), 1);
    match &submit[0] {
        Effect::CreateIssue {
            parent_key, fields, ..
        } => {
            assert_eq!(parent_key.as_deref(), Some("PROJ-1042"));
            assert_eq!(fields["parent"], json!({ "key": "PROJ-1042" }));
            assert_eq!(fields["issuetype"], json!({ "id": "10003" }));
            assert_eq!(fields["summary"], json!("Verify diacritic width unit test"));
        }
        other => panic!("expected Effect::CreateIssue, got {other:?}"),
    }

    // Simulate HTTP 400 validation failure -> keeps modal open with inline error.
    let mut field_errors = BTreeMap::new();
    field_errors.insert("summary".to_string(), "Summary already exists.".to_string());
    update(
        &mut app,
        Msg::IssueCreated {
            seq: 1,
            project: "PROJ".to_string(),
            issue_type_name: "Sub-task".to_string(),
            summary: "Verify diacritic width unit test".to_string(),
            parent_key: Some("PROJ-1042".to_string()),
            result: Err(FormSubmitError {
                messages: Vec::new(),
                field_errors,
            }),
        },
    );
    assert!(app.overlay.is_some());
    assert_eq!(app.toast.as_ref().map(|t| t.level), Some(ToastLevel::Error));

    // Retry and succeed -> pushes PROJ-1100 on top of PROJ-1042 and refreshes both!
    let retry = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert_eq!(retry.len(), 1);

    let post = update(
        &mut app,
        Msg::IssueCreated {
            seq: 1,
            project: "PROJ".to_string(),
            issue_type_name: "Sub-task".to_string(),
            summary: "Verify diacritic width unit test".to_string(),
            parent_key: Some("PROJ-1042".to_string()),
            result: Ok(Issue {
                id: "10100".to_string(),
                key: "PROJ-1100".to_string(),
                ..Issue::default()
            }),
        },
    );
    assert!(app.overlay.is_none());
    assert_eq!(app.detail_breadcrumb_keys(), vec!["PROJ-1042", "PROJ-1100"]);
    assert!(
        post.iter()
            .any(|e| matches!(e, Effect::FetchIssue { key, .. } if key == "PROJ-1042"))
    );
    assert!(
        post.iter()
            .any(|e| matches!(e, Effect::FetchIssue { key, .. } if key == "PROJ-1100"))
    );
}

#[test]
fn create_issue_prompts_project_when_unset_and_dc_serializes_wiki_description() {
    // 1. No default project & empty list -> EnterProject step first.
    let mut app = build_app(DeploymentType::DataCenter, false);
    let open_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)),
    );
    assert!(open_effects.is_empty());
    assert!(matches!(
        app.overlay,
        Some(Overlay::CreateIssue(ref ci)) if matches!(ci.step, CreateIssueStep::EnterProject { .. })
    ));

    // Type `eng` (auto-uppercased to `ENG`) and press Enter -> fetches issue types for ENG.
    type_str(&mut app, "eng");
    let fetch_types = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(
        fetch_types,
        vec![Effect::FetchCreateIssueTypes {
            seq: 1,
            project: "ENG".to_string(),
        }]
    );

    // 2. Load DC types & use palette `:new Task` directly on a configured app -> wiki markup description!
    let mut dc_app = build_app(DeploymentType::DataCenter, true);
    update(
        &mut dc_app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut dc_app, "new Task");
    let pal_effects = update(
        &mut dc_app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(
        pal_effects,
        vec![Effect::FetchCreateIssueTypes {
            seq: 1,
            project: "PROJ".to_string(),
        }]
    );

    // Loading issue types immediately resolves `Task` (10002) via target_hint!
    let meta_req = update(
        &mut dc_app,
        Msg::CreateIssueTypesLoaded {
            seq: 1,
            project: "PROJ".to_string(),
            result: Ok(sample_issue_types()),
        },
    );
    assert_eq!(
        meta_req,
        vec![Effect::FetchCreateMeta {
            seq: 1,
            project: "PROJ".to_string(),
            issue_type_id: "10002".to_string(),
        }]
    );

    update(
        &mut dc_app,
        Msg::CreateMetaLoaded {
            seq: 1,
            project: "PROJ".to_string(),
            issue_type_id: "10002".to_string(),
            result: Ok(vec![
                FieldMeta {
                    key: "summary".to_string(),
                    name: "Summary".to_string(),
                    required: true,
                    schema_type: "string".to_string(),
                    schema_system: Some("summary".to_string()),
                    ..FieldMeta::default()
                },
                FieldMeta {
                    key: "description".to_string(),
                    name: "Description".to_string(),
                    required: false,
                    schema_type: "string".to_string(),
                    schema_system: Some("description".to_string()),
                    ..FieldMeta::default()
                },
            ]),
        },
    );

    type_str(&mut dc_app, "Rotate staging certificates");
    update(
        &mut dc_app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );
    type_str(&mut dc_app, "Check **TLS** with @[Lan Tran](lan)");
    let dc_submit = update(
        &mut dc_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert_eq!(dc_submit.len(), 1);
    match &dc_submit[0] {
        Effect::CreateIssue { fields, .. } => {
            assert_eq!(fields["description"], json!("Check *TLS* with [~lan]"));
        }
        other => panic!("expected Effect::CreateIssue, got {other:?}"),
    }
}
