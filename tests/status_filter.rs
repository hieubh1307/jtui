//! Integration, wiremock, and snapshot tests for UX6: Filter the issue list by status (`s` / `:status`).

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    Action, App, Effect, KeyContext, Keymap, ListInputMode, MINE_FILTER_NAME, Msg, Overlay,
    PaletteCommand, Screen, StatusFilterCmd, StatusPickerStep, combine_jql_with_statuses,
    escape_jql_string, parse_palette_command, update,
};
use jtui::backend::connect_with_http_config;
use jtui::backend::http::{AuthScheme, HttpClientConfig};
use jtui::config::{Config, DeploymentMode, ProfileConfig, SavedFilter, SecretString};
use jtui::domain::{
    DeploymentType, Issue, PageCursor, SearchPage, StatusCategory, User, WorkflowStatus,
    deduplicate_and_sort_statuses, parse_jira_timestamp_unix,
};
use jtui::ui;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CLOUD_SERVER_INFO: &str = include_str!("fixtures/cloud/server_info.json");
const CLOUD_PROJECT_STATUSES: &str = include_str!("fixtures/cloud/project_statuses.json");
const CLOUD_STATUSES: &str = include_str!("fixtures/cloud/statuses.json");
const DC_SERVER_INFO: &str = include_str!("fixtures/dc/server_info.json");
const DC_PROJECT_STATUSES: &str = include_str!("fixtures/dc/project_statuses.json");
const DC_STATUSES: &str = include_str!("fixtures/dc/statuses.json");

fn sample_profile(default_project: Option<&str>) -> ProfileConfig {
    ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: default_project.map(ToString::to_string),
        filters: vec![
            SavedFilter {
                name: "My issues".to_string(),
                jql: "project = PROJ AND assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC".to_string(),
            },
            SavedFilter {
                name: "In progress".to_string(),
                jql: "project = PROJ AND statusCategory = \"In Progress\" ORDER BY updated DESC"
                    .to_string(),
            },
            SavedFilter {
                name: "Recently updated".to_string(),
                jql: "project = PROJ ORDER BY updated DESC".to_string(),
            },
        ],
        ..ProfileConfig::default()
    }
}

fn sample_statuses() -> Vec<WorkflowStatus> {
    deduplicate_and_sort_statuses([
        WorkflowStatus {
            id: Some("10000".into()),
            name: "To Do".into(),
            category: StatusCategory::ToDo,
        },
        WorkflowStatus {
            id: Some("3".into()),
            name: "In Progress".into(),
            category: StatusCategory::InProgress,
        },
        WorkflowStatus {
            id: Some("10005".into()),
            name: "Code Review".into(),
            category: StatusCategory::Review,
        },
        WorkflowStatus {
            id: Some("10004".into()),
            name: "Ready for staging".into(),
            category: StatusCategory::Review,
        },
        WorkflowStatus {
            id: Some("10002".into()),
            name: "Done".into(),
            category: StatusCategory::Done,
        },
    ])
}

fn make_issue(key: &str, status: &str, cat: StatusCategory, summary: &str, handle: &str) -> Issue {
    Issue {
        key: key.to_string(),
        id: key.to_string(),
        summary: summary.to_string(),
        issue_type: "Bug".to_string(),
        status: status.to_string(),
        status_category: cat,
        priority: Some("High".to_string()),
        assignee: Some(User {
            id: format!("acc-{handle}"),
            display_name: handle.to_string(),
            handle: Some(handle.to_string()),
            email: Some(format!("{handle}@example.com")),
            active: true,
        }),
        updated: Some("2026-12-17T09:48:00.000+0000".to_string()),
        comment_count: 2,
        ..Issue::default()
    }
}

fn sample_issues() -> Vec<Issue> {
    vec![
        make_issue(
            "PROJ-1042",
            "In Progress",
            StatusCategory::InProgress,
            "Fix table column clipping with UTF-8",
            "minh",
        ),
        make_issue(
            "PROJ-1045",
            "Ready for staging",
            StatusCategory::Review,
            "Update booking search query filter",
            "lan",
        ),
        make_issue(
            "PROJ-1048",
            "To Do",
            StatusCategory::ToDo,
            "Add multi-currency rounding",
            "alice",
        ),
    ]
}

fn make_app(default_project: Option<&str>) -> App {
    let profile = sample_profile(default_project);
    let mut app = App::new(
        Config::default(),
        "work".to_string(),
        &profile,
        DeploymentType::Cloud,
    );
    app.now_unix_secs = parse_jira_timestamp_unix("2026-12-17T10:00:00Z").expect("valid timestamp");
    app.current_user = Some(User {
        id: "acc-minh".to_string(),
        display_name: "Minh Nguyen".to_string(),
        handle: Some("minh".to_string()),
        email: Some("minh@example.com".to_string()),
        active: true,
    });
    app
}

fn type_str(app: &mut App, text: &str) {
    for ch in text.chars() {
        let _ = update(
            app,
            Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
        );
    }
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
fn jql_combination_table_and_escaping() {
    assert_eq!(escape_jql_string("In Progress"), "In Progress");
    assert_eq!(
        escape_jql_string(r#"QA "Fast" \ Track"#),
        r#"QA \"Fast\" \\ Track"#
    );

    let table: &[(&str, &[&str], &str)] = &[
        ("", &["A", "B"], r#"status in ("A", "B")"#),
        (
            "ORDER BY updated DESC",
            &["A", "B"],
            r#"status in ("A", "B") ORDER BY updated DESC"#,
        ),
        (
            "order by priority asc",
            &["Done"],
            r#"status in ("Done") order by priority asc"#,
        ),
        (
            "project = PROJ AND resolution = Unresolved ORDER BY updated DESC",
            &["In Progress", "Code Review"],
            r#"(project = PROJ AND resolution = Unresolved) AND status in ("In Progress", "Code Review") ORDER BY updated DESC"#,
        ),
        (
            "project = PROJ order by created DESC",
            &["Open"],
            r#"(project = PROJ) AND status in ("Open") order by created DESC"#,
        ),
        (
            r#"summary ~ "sort order by date""#,
            &["To Do"],
            r#"(summary ~ "sort order by date") AND status in ("To Do")"#,
        ),
        (
            r#"summary ~ "ORDER BY date" ORDER BY updated DESC"#,
            &["Done"],
            r#"(summary ~ "ORDER BY date") AND status in ("Done") ORDER BY updated DESC"#,
        ),
        (
            "summary ~ 'ORDER BY rank' order by key ASC",
            &["Review"],
            r#"(summary ~ 'ORDER BY rank') AND status in ("Review") order by key ASC"#,
        ),
        (
            r#"summary ~ "trailing \\" ORDER BY updated DESC"#,
            &["Done"],
            r#"(summary ~ "trailing \\") AND status in ("Done") ORDER BY updated DESC"#,
        ),
        (
            "project = PROJ ORDER BY updated DESC",
            &[r#"In "QA""#, r#"Dev\Ops"#],
            r#"(project = PROJ) AND status in ("In \"QA\"", "Dev\\Ops") ORDER BY updated DESC"#,
        ),
    ];

    for (base, statuses, expected) in table {
        let owned: Vec<String> = statuses.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(
            combine_jql_with_statuses(base, &owned),
            *expected,
            "base={base:?}, statuses={statuses:?}"
        );
    }
}

#[test]
fn status_filter_persists_across_filters_mine_and_jql_without_overwriting_unfiltered_counts() {
    let mut app = make_app(Some("PROJ"));

    // Seed unfiltered counts for filter 0, filter 1, and Mine.
    let _ = app.startup_effects();
    let seq0 = app.list.search_seq;
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: seq0,
            append: false,
            result: Ok(SearchPage {
                issues: sample_issues(),
                next: None,
                total: Some(6),
                is_last: true,
            }),
        },
    );
    assert_eq!(app.list.filter_counts[0], Some(6));

    // Switch to filter 1 and load count 4.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
    );
    let seq1 = app.list.search_seq;
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: seq1,
            append: false,
            result: Ok(SearchPage {
                issues: sample_issues(),
                next: None,
                total: Some(4),
                is_last: true,
            }),
        },
    );
    assert_eq!(app.list.filter_counts[1], Some(4));

    // Toggle Mine and load count 10, then toggle off back to filter 1, then back to filter 0.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    let seq_m = app.list.search_seq;
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: seq_m,
            append: false,
            result: Ok(SearchPage {
                issues: sample_issues(),
                next: None,
                total: Some(10),
                is_last: true,
            }),
        },
    );
    assert_eq!(app.list.mine_filter_count, Some(10));
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE)),
    );
    assert_eq!(app.list.active_filter, Some(0));

    // Apply status filter ["In Progress", "Ready for staging"].
    let effects = app.apply_status_filter(vec![
        "In Progress".to_string(),
        "Ready for staging".to_string(),
    ]);
    assert!(matches!(
        effects.as_slice(),
        [Effect::Search { jql, append: false, .. }]
            if jql == r#"(project = PROJ AND assignee = currentUser() AND resolution = Unresolved) AND status in ("In Progress", "Ready for staging") ORDER BY updated DESC"#
    ));

    // Deliver filtered search result with total = 2 and a next page cursor.
    let filtered_seq = app.list.search_seq;
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: filtered_seq,
            append: false,
            result: Ok(SearchPage {
                issues: sample_issues()[..2].to_vec(),
                next: Some(PageCursor::Token("next-tok".to_string())),
                total: Some(2),
                is_last: false,
            }),
        },
    );
    // Filter 0 stays highlighted, its unfiltered count 6 is preserved, while table total is 2!
    assert_eq!(app.list.active_filter, Some(0));
    assert_eq!(app.list.filter_counts[0], Some(6));
    assert_eq!(app.list.total, Some(2));

    // Scrolling to end paginates using the COMBINED JQL!
    let page_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
    );
    assert!(page_effects.iter().any(|e| matches!(
        e,
        Effect::Search { jql, append: true, cursor: Some(PageCursor::Token(tok)), .. }
            if tok == "next-tok" && jql.contains(r#"status in ("In Progress", "Ready for staging")"#)
    )));

    // Switch to saved filter 2 -> status filter stays active, filter 2 stays highlighted, count stays 4!
    let f2_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
    );
    assert_eq!(app.list.active_filter, Some(1));
    assert_eq!(
        app.list.status_filter,
        vec!["In Progress".to_string(), "Ready for staging".to_string()]
    );
    assert!(matches!(
        f2_effects.as_slice(),
        [Effect::Search { jql, .. }]
            if jql == r#"(project = PROJ AND statusCategory = "In Progress") AND status in ("In Progress", "Ready for staging") ORDER BY updated DESC"#
    ));
    let f2_seq = app.list.search_seq;
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: f2_seq,
            append: false,
            result: Ok(SearchPage {
                issues: sample_issues()[..1].to_vec(),
                next: None,
                total: Some(1),
                is_last: true,
            }),
        },
    );
    assert_eq!(app.list.filter_counts[1], Some(4));

    // Toggle Mine (`m`) -> status filter stays active, Mine pill active, Mine count stays 10!
    let mine_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(app.list.mine_filter_active);
    assert_eq!(app.list.active_filter_name(), MINE_FILTER_NAME);
    assert_eq!(
        app.list.status_filter,
        vec!["In Progress".to_string(), "Ready for staging".to_string()]
    );
    assert!(matches!(
        mine_effects.as_slice(),
        [Effect::Search { jql, .. }]
            if jql == r#"(project = PROJ AND assignee = currentUser()) AND status in ("In Progress", "Ready for staging") ORDER BY updated DESC"#
    ));
    let mine_seq = app.list.search_seq;
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: mine_seq,
            append: false,
            result: Ok(SearchPage {
                issues: sample_issues()[..2].to_vec(),
                next: None,
                total: Some(2),
                is_last: true,
            }),
        },
    );
    assert_eq!(app.list.mine_filter_count, Some(10));

    // Pressing `J` opens the BASE query, NOT the combined status-filtered JQL!
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT)),
    );
    assert_eq!(app.list.input_mode, ListInputMode::JqlEdit);
    assert_eq!(
        app.list.jql_draft.as_str(),
        "project = PROJ AND assignee = currentUser() ORDER BY updated DESC"
    );
    assert!(!app.list.jql_draft.as_str().contains("status in"));

    // Submit a custom JQL query -> status filter STILL stays on and combines with custom JQL!
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)),
    );
    type_str(&mut app, "priority = High order by created asc");
    let custom_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(app.list.active_jql, "priority = High order by created asc");
    assert!(matches!(
        custom_effects.as_slice(),
        [Effect::Search { jql, .. }]
            if jql == r#"(priority = High) AND status in ("In Progress", "Ready for staging") order by created asc"#
    ));

    // Config was never mutated (session-only).
    assert_eq!(app.config, Config::default());
}

#[test]
fn status_picker_fuzzy_toggle_clear_all_cancel_and_session_cache() {
    let mut app = make_app(Some("PROJ"));

    // Pressing `s` fetches statuses using default_project = Some("PROJ").
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
    );
    assert!(app.is_loading());
    assert!(matches!(
        effects.as_slice(),
        [Effect::FetchStatuses { seq: 1, project_key: Some(p) }] if p == "PROJ"
    ));
    assert!(matches!(
        app.overlay,
        Some(Overlay::StatusPicker(ref sp)) if matches!(sp.step, StatusPickerStep::Loading)
    ));

    // Deliver loaded statuses -> transitions to Pick and caches for the session.
    let _ = update(
        &mut app,
        Msg::StatusesLoaded {
            seq: 1,
            result: Ok(sample_statuses()),
        },
    );
    assert!(app.cached_statuses.is_some());
    assert!(!app.is_loading());

    // Fuzzy type "prog", toggle with Space, first Esc clears query, second Esc cancels without applying!
    type_str(&mut app, "prog");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );
    if let Some(Overlay::StatusPicker(sp)) = &app.overlay
        && let StatusPickerStep::Pick(picker) = &sp.step
    {
        assert_eq!(picker.checked_names(&sp.statuses), vec!["In Progress"]);
    } else {
        panic!("expected StatusPicker Pick step");
    }

    // First Esc clears query, keeps picker open.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert!(matches!(app.overlay, Some(Overlay::StatusPicker(_))));

    // Second Esc closes picker and cancels uncommitted changes.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());
    assert!(app.list.status_filter.is_empty());

    // Reopen with `s`: uses session cache immediately (NO FetchStatuses effect!).
    let reopen_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
    );
    assert!(reopen_effects.is_empty());
    assert!(matches!(
        app.overlay,
        Some(Overlay::StatusPicker(ref sp)) if matches!(sp.step, StatusPickerStep::Pick(_))
    ));

    // Toggle first two statuses, then Ctrl+X clears all!
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
    );
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );
    if let Some(Overlay::StatusPicker(sp)) = &app.overlay
        && let StatusPickerStep::Pick(picker) = &sp.step
    {
        assert_eq!(picker.checked.len(), 2);
    }

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)),
    );
    if let Some(Overlay::StatusPicker(sp)) = &app.overlay
        && let StatusPickerStep::Pick(picker) = &sp.step
    {
        assert!(picker.checked.is_empty());
    }

    // Toggle highlighted ("In Progress") and press Enter -> applies and runs server search!
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
    );
    let apply_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());
    assert_eq!(app.list.status_filter, vec!["In Progress"]);
    assert!(matches!(
        apply_effects.as_slice(),
        [Effect::Search { jql, .. }] if jql.contains(r#"status in ("In Progress")"#)
    ));
}

#[test]
fn palette_status_commands_open_fuzzy_match_and_clear() {
    assert_eq!(
        parse_palette_command(":status"),
        Ok(Some(PaletteCommand::StatusFilter(
            StatusFilterCmd::OpenPicker
        )))
    );
    assert_eq!(
        parse_palette_command("status clear"),
        Ok(Some(PaletteCommand::StatusFilter(StatusFilterCmd::Clear)))
    );
    assert_eq!(
        parse_palette_command(":status stag"),
        Ok(Some(PaletteCommand::StatusFilter(
            StatusFilterCmd::ApplyOne("stag".to_string())
        )))
    );

    let mut app = make_app(Some("PROJ"));

    // `:status stag` before statuses are cached fetches statuses first, then applies match on arrival.
    let effects = app.execute_palette_command(PaletteCommand::StatusFilter(
        StatusFilterCmd::ApplyOne("stag".to_string()),
    ));
    assert!(matches!(
        effects.as_slice(),
        [Effect::FetchStatuses { seq: 1, .. }]
    ));

    let search_effects = update(
        &mut app,
        Msg::StatusesLoaded {
            seq: 1,
            result: Ok(sample_statuses()),
        },
    );
    assert!(app.overlay.is_none());
    assert_eq!(app.list.status_filter, vec!["Ready for staging"]);
    assert!(matches!(
        search_effects.as_slice(),
        [Effect::Search { jql, .. }] if jql.contains(r#"status in ("Ready for staging")"#)
    ));

    // `:status done` now uses session cache immediately!
    let done_effects = app.execute_palette_command(PaletteCommand::StatusFilter(
        StatusFilterCmd::ApplyOne("done".to_string()),
    ));
    assert_eq!(app.list.status_filter, vec!["Done"]);
    assert!(matches!(
        done_effects.as_slice(),
        [Effect::Search { jql, .. }] if jql.contains(r#"status in ("Done")"#)
    ));

    // `:status clear` clears status filter and reloads unfiltered query.
    let clear_effects =
        app.execute_palette_command(PaletteCommand::StatusFilter(StatusFilterCmd::Clear));
    assert!(app.list.status_filter.is_empty());
    assert!(matches!(
        clear_effects.as_slice(),
        [Effect::Search { jql, .. }] if !jql.contains("status in")
    ));

    // `:status` opens picker directly from cache.
    let open_effects =
        app.execute_palette_command(PaletteCommand::StatusFilter(StatusFilterCmd::OpenPicker));
    assert!(open_effects.is_empty());
    assert!(matches!(app.overlay, Some(Overlay::StatusPicker(_))));
    assert!(matches!(app.active_screen(), Screen::List));
}

#[test]
fn keymap_override_help_and_footer_hint_for_filter_status() {
    let mut overrides = BTreeMap::new();
    overrides.insert("list.F".to_string(), "filter_status".to_string());
    let (km, errors) = Keymap::from_config_overrides_checked(&overrides);
    assert!(errors.is_empty(), "unexpected keymap errors: {errors:?}");
    assert_eq!(
        km.resolve(
            KeyContext::List,
            KeyEvent::new(KeyCode::Char('F'), KeyModifiers::SHIFT)
        ),
        Some(Action::FilterStatus)
    );

    let hints = km.hints_for(KeyContext::List, 3);
    assert!(
        hints.iter().any(|h| h.keys == "F" && h.label == "status"),
        "expected overridden status hint in {hints:?}"
    );

    let sections = km.help_sections(KeyContext::List, 3);
    let list_section = sections
        .iter()
        .find(|s| s.title == "Issue List")
        .expect("Issue List section");
    assert!(
        list_section
            .rows
            .iter()
            .any(|r| r.keys.contains('F') && r.description.contains("workflow status")),
        "expected filter_status row in help: {:?}",
        list_section.rows
    );
    let palette_section = sections
        .iter()
        .find(|s| s.title.starts_with("Command Palette"))
        .expect("Command Palette section");
    assert!(
        palette_section
            .rows
            .iter()
            .any(|r| r.keys.contains("status [<name>|clear]")),
        "expected status command in palette help"
    );
}

#[tokio::test]
async fn wiremock_cloud_and_dc_statuses_both_endpoints_and_deduplication() {
    // 1. Jira Cloud: project-scoped AND global endpoints.
    let cloud_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .respond_with(ResponseTemplate::new(200).set_body_string(CLOUD_SERVER_INFO))
        .mount(&cloud_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/3/project/PROJ/statuses"))
        .respond_with(ResponseTemplate::new(200).set_body_string(CLOUD_PROJECT_STATUSES))
        .expect(1)
        .mount(&cloud_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/3/status"))
        .respond_with(ResponseTemplate::new(200).set_body_string(CLOUD_STATUSES))
        .expect(1)
        .mount(&cloud_server)
        .await;

    let cloud_cfg = HttpClientConfig::new(
        cloud_server.uri(),
        AuthScheme::Basic {
            username: "alice@example.com".to_string(),
            secret: SecretString::new("fake-cloud-token"),
        },
    );
    let cloud = connect_with_http_config(cloud_cfg, DeploymentMode::Auto)
        .await
        .expect("cloud backend connects");

    let proj_statuses = cloud
        .statuses(Some("PROJ"))
        .await
        .expect("cloud project statuses");
    let proj_names: Vec<&str> = proj_statuses.iter().map(|s| s.name.as_str()).collect();
    // Deduplicated across Bug + Story, ordered by StatusCategory (ToDo, InProgress, Review, Done).
    assert_eq!(
        proj_names,
        vec![
            "To Do",
            "In Progress",
            "Code Review",
            "Ready for staging",
            "Done"
        ]
    );

    let global_statuses = cloud.statuses(None).await.expect("cloud global statuses");
    let global_names: Vec<&str> = global_statuses.iter().map(|s| s.name.as_str()).collect();
    // Duplicate "In Progress" collapsed into one.
    assert_eq!(
        global_names,
        vec!["Backlog", "In Progress", "Code Review", "Done"]
    );

    // 2. Jira Data Center: project-scoped AND global endpoints.
    let dc_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .respond_with(ResponseTemplate::new(200).set_body_string(DC_SERVER_INFO))
        .mount(&dc_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/2/project/PROJ/statuses"))
        .respond_with(ResponseTemplate::new(200).set_body_string(DC_PROJECT_STATUSES))
        .expect(1)
        .mount(&dc_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/2/status"))
        .respond_with(ResponseTemplate::new(200).set_body_string(DC_STATUSES))
        .expect(1)
        .mount(&dc_server)
        .await;

    let dc_cfg = HttpClientConfig::new(
        dc_server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-dc-pat"),
        },
    );
    let dc = connect_with_http_config(dc_cfg, DeploymentMode::Auto)
        .await
        .expect("dc backend connects");

    let dc_proj = dc
        .statuses(Some("PROJ"))
        .await
        .expect("dc project statuses");
    let dc_proj_names: Vec<&str> = dc_proj.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        dc_proj_names,
        vec![
            "Open",
            "In Progress",
            "QA Verification",
            "Closed",
            "Resolved"
        ]
    );

    let dc_global = dc.statuses(None).await.expect("dc global statuses");
    let dc_global_names: Vec<&str> = dc_global.iter().map(|s| s.name.as_str()).collect();
    // Case-insensitive duplicate "open" collapsed into "Open".
    assert_eq!(dc_global_names, vec!["Open", "In Progress", "Closed"]);
}

#[tokio::test]
async fn wiremock_status_endpoint_failure_and_fallback_to_loaded_issues() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/3/status"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
        .mount(&server)
        .await;

    let cfg = HttpClientConfig::new(
        server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-token"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::Cloud)
        .await
        .expect("cloud backend initializes");

    let err = backend
        .statuses(None)
        .await
        .expect_err("500 fails status fetch");

    // Feed that failure into App with loaded issues -> falls back to loaded issue statuses + retryable notice!
    let mut app = make_app(None);
    app.list.issues = sample_issues();
    app.list.recompute_fuzzy();

    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        effects.as_slice(),
        [Effect::FetchStatuses {
            seq: 1,
            project_key: None
        }]
    ));

    let _ = update(
        &mut app,
        Msg::StatusesLoaded {
            seq: 1,
            result: Err(err.to_string()),
        },
    );

    match &app.overlay {
        Some(Overlay::StatusPicker(sp)) => match &sp.step {
            StatusPickerStep::Pick(picker) => {
                assert!(picker.fallback_notice.is_some());
                let names: Vec<&str> = sp.statuses.iter().map(|s| s.name.as_str()).collect();
                assert_eq!(names, vec!["To Do", "In Progress", "Ready for staging"]);
            }
            other => panic!("expected Pick fallback, got {other:?}"),
        },
        other => panic!("expected StatusPicker, got {other:?}"),
    }

    // Pressing Ctrl+R retries Jira fetch with an incremented seq!
    let retry_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL)),
    );
    assert!(matches!(
        retry_effects.as_slice(),
        [Effect::FetchStatuses {
            seq: 2,
            project_key: None
        }]
    ));

    // When no issues are loaded and fetch fails, shows LoadError with `r` retry.
    let mut empty_app = make_app(Some("PROJ"));
    let _ = update(
        &mut empty_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
    );
    let _ = update(
        &mut empty_app,
        Msg::StatusesLoaded {
            seq: 1,
            result: Err("HTTP 500 Internal Server Error".to_string()),
        },
    );
    assert!(matches!(
        empty_app.overlay,
        Some(Overlay::StatusPicker(ref sp)) if matches!(sp.step, StatusPickerStep::LoadError(_))
    ));
    let retry_err_effects = update(
        &mut empty_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        retry_err_effects.as_slice(),
        [Effect::FetchStatuses { seq: 2, project_key: Some(p) }] if p == "PROJ"
    ));

    // When already offline, pressing `s` immediately offers statuses from loaded issues without network call.
    let mut offline_app = make_app(Some("PROJ"));
    offline_app.list.issues = sample_issues();
    offline_app.list.recompute_fuzzy();
    offline_app.mark_offline("connection refused");
    let offline_effects = update(
        &mut offline_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
    );
    assert!(offline_effects.is_empty());
    assert!(matches!(
        offline_app.overlay,
        Some(Overlay::StatusPicker(ref sp))
            if matches!(sp.step, StatusPickerStep::Pick(ref p) if p.fallback_notice.is_some())
    ));
}

#[test]
fn stale_status_and_search_responses_are_discarded() {
    let mut app = make_app(Some("PROJ"));

    // 1. Stale StatusesLoaded after cancel + reopen is ignored.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
    );
    // Cancel seq=1, reopen as seq=2.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
    );

    // Late arrival for seq=1 must be ignored (overlay stays Loading, cache stays None).
    let _ = update(
        &mut app,
        Msg::StatusesLoaded {
            seq: 1,
            result: Ok(sample_statuses()),
        },
    );
    assert!(app.cached_statuses.is_none());
    assert!(matches!(
        app.overlay,
        Some(Overlay::StatusPicker(ref sp)) if sp.seq == 2 && matches!(sp.step, StatusPickerStep::Loading)
    ));

    // 2. Stale SearchLoaded from older query seq is ignored after status filter applied.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    let _ = app.startup_effects();
    let old_seq = app.list.search_seq;

    let _ = app.apply_status_filter(vec!["Done".to_string()]);
    let new_seq = app.list.search_seq;
    assert!(new_seq > old_seq);

    // Deliver stale response for old_seq -> must NOT overwrite issues or clear loading!
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: old_seq,
            append: false,
            result: Ok(SearchPage {
                issues: sample_issues(),
                next: None,
                total: Some(99),
                is_last: true,
            }),
        },
    );
    assert!(app.list.loading);
    assert!(app.list.issues.is_empty());
    assert_eq!(app.list.filter_counts[0], None);
}

#[test]
fn empty_state_suggests_mine_only_when_base_query_restricts_resolution_or_status() {
    let mut app = make_app(Some("PROJ"));
    app.cached_statuses = Some(sample_statuses());
    app.list.filter_counts[0] = Some(6);

    // Filter 0 ("My issues") has `resolution = Unresolved`; picking "Done" returns 0 issues.
    let _ = app.apply_status_filter(vec!["Done".to_string()]);
    let seq = app.list.search_seq;
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq,
            append: false,
            result: Ok(SearchPage {
                issues: Vec::new(),
                next: None,
                total: Some(0),
                is_last: true,
            }),
        },
    );

    let rendered_conflict = render_to_string(&app, 140, 24);
    assert!(
        rendered_conflict.contains("press m for all statuses"),
        "expected Mine suggestion in empty state:\n{rendered_conflict}"
    );
    insta::assert_snapshot!(
        "list_empty_status_conflict_mine_hint_140x24",
        rendered_conflict
    );

    // Switching to `m` (Mine · all statuses) removes the resolution restriction; empty state should NOT suggest pressing `m`.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    let mine_seq = app.list.search_seq;
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: mine_seq,
            append: false,
            result: Ok(SearchPage {
                issues: Vec::new(),
                next: None,
                total: Some(0),
                is_last: true,
            }),
        },
    );
    let rendered_mine_empty = render_to_string(&app, 140, 24);
    assert!(
        !rendered_mine_empty.contains("press m for all statuses"),
        "Mine base query does not restrict status/resolution:\n{rendered_mine_empty}"
    );
}

#[test]
fn status_picker_and_active_chip_snapshots() {
    let mut app = make_app(Some("PROJ"));
    app.cached_statuses = Some(sample_statuses());
    app.list.filter_counts[0] = Some(6);
    app.list.filter_counts[1] = Some(4);
    app.list.filter_counts[2] = Some(12);
    app.list.issues = sample_issues()[..2].to_vec();
    app.list.total = Some(2);
    app.list.recompute_fuzzy();

    // 1. Active status filter chip near JQL bar (filter 0 stays highlighted with unfiltered count 6).
    app.list.status_filter = vec!["In Progress".to_string(), "Ready for staging".to_string()];
    let rendered_chip = render_to_string(&app, 140, 24);
    insta::assert_snapshot!("list_with_active_status_chip_140x24", rendered_chip);

    // 2. Multi-select status picker modal open with 2 pre-checked statuses grouped by category.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
    );
    let rendered_picker = render_to_string(&app, 140, 30);
    insta::assert_snapshot!("status_picker_modal_140x30", rendered_picker);

    // 3. Fallback notice picker modal (offline/error fallback to loaded issues).
    let mut fb_app = make_app(None);
    fb_app.list.issues = sample_issues();
    fb_app.list.recompute_fuzzy();
    let _ = update(
        &mut fb_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
    );
    let _ = update(
        &mut fb_app,
        Msg::StatusesLoaded {
            seq: 1,
            result: Err("Jira returned HTTP 503: Service Unavailable".to_string()),
        },
    );
    let rendered_fallback = render_to_string(&fb_app, 140, 30);
    insta::assert_snapshot!("status_picker_fallback_error_140x30", rendered_fallback);
}
