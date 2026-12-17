//! Integration, wiremock, and snapshot tests for UX1: "Mine · all statuses" quick filter (`m` / `:mine`).

use std::collections::BTreeMap;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, Effect, ImageViewerState, ListInputMode, MINE_FILTER_NAME, Msg, PaletteOverlay, Screen,
    update,
};
use jtui::backend::http::{AuthScheme, HttpClientConfig};
use jtui::backend::{DEFAULT_LIST_FIELDS, connect_with_http_config};
use jtui::cache::CacheStore;
use jtui::config::{Config, DeploymentMode, ProfileConfig, SavedFilter, SecretString};
use jtui::domain::{
    Attachment, DeploymentType, Issue, PageCursor, SearchPage, StatusCategory, User,
    parse_jira_timestamp_unix,
};
use jtui::ui;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CLOUD_SERVER_INFO: &str = include_str!("fixtures/cloud/server_info.json");
const DC_SERVER_INFO: &str = include_str!("fixtures/dc/server_info.json");

fn legacy_three_filter_profile(default_project: Option<&str>) -> ProfileConfig {
    let prefix = default_project
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| format!("project = {p} AND "))
        .unwrap_or_default();
    let recent_jql = match default_project.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => format!("project = {p} ORDER BY updated DESC"),
        None => "ORDER BY updated DESC".to_string(),
    };

    ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: default_project.map(ToString::to_string),
        filters: vec![
            SavedFilter {
                name: "My issues".to_string(),
                jql: format!(
                    "{prefix}assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"
                ),
            },
            SavedFilter {
                name: "In progress".to_string(),
                jql: format!("{prefix}statusCategory = \"In Progress\" ORDER BY updated DESC"),
            },
            SavedFilter {
                name: "Recently updated".to_string(),
                jql: recent_jql,
            },
        ],
        ..ProfileConfig::default()
    }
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
fn mine_filter_jql_with_and_without_default_project_and_toggle_restore() {
    // 1. Without default_project on an existing 3-filter config.
    let profile_no_proj = legacy_three_filter_profile(None);
    let mut app_no_proj = App::new(
        Config::default(),
        "work".to_string(),
        &profile_no_proj,
        DeploymentType::Cloud,
    );
    assert_eq!(app_no_proj.list.active_filter, Some(0));
    assert_eq!(app_no_proj.list.active_filter_name(), "My issues");

    let effects = update(
        &mut app_no_proj,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(app_no_proj.list.mine_filter_active);
    assert_eq!(app_no_proj.list.active_filter, None);
    assert_eq!(app_no_proj.list.active_filter_name(), MINE_FILTER_NAME);
    assert_eq!(
        app_no_proj.list.active_jql,
        "assignee = currentUser() ORDER BY updated DESC"
    );
    assert!(matches!(
        effects.as_slice(),
        [Effect::Search { jql, append: false, .. }]
            if jql == "assignee = currentUser() ORDER BY updated DESC"
    ));

    // Toggle off -> restores filter 0 ("My issues").
    let restore_effects = update(
        &mut app_no_proj,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(!app_no_proj.list.mine_filter_active);
    assert_eq!(app_no_proj.list.previous_before_mine, None);
    assert_eq!(app_no_proj.list.active_filter, Some(0));
    assert_eq!(app_no_proj.list.active_filter_name(), "My issues");
    assert_eq!(app_no_proj.list.active_jql, profile_no_proj.filters[0].jql);
    assert!(matches!(
        restore_effects.as_slice(),
        [Effect::Search { jql, append: false, .. }] if jql == &profile_no_proj.filters[0].jql
    ));

    // 2. With default_project = Some("PROJ") on an existing 3-filter config.
    let profile_proj = legacy_three_filter_profile(Some("PROJ"));
    let mut app = App::new(
        Config::default(),
        "work".to_string(),
        &profile_proj,
        DeploymentType::Cloud,
    );

    // Switch to filter 2 ("In progress"), then toggle m on & off.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
    );
    assert_eq!(app.list.active_filter, Some(1));

    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(app.list.mine_filter_active);
    assert_eq!(app.list.active_filter, None);
    assert_eq!(app.list.active_filter_name(), MINE_FILTER_NAME);
    assert_eq!(
        app.list.active_jql,
        "project = PROJ AND assignee = currentUser() ORDER BY updated DESC"
    );
    assert!(matches!(
        effects.as_slice(),
        [Effect::Search { jql, append: false, .. }]
            if jql == "project = PROJ AND assignee = currentUser() ORDER BY updated DESC"
    ));

    // Press J then Esc (cancel) -> does not clear mine_filter_active or previous state.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT)),
    );
    assert_eq!(app.list.input_mode, ListInputMode::JqlEdit);
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert!(app.list.mine_filter_active);
    assert!(app.list.previous_before_mine.is_some());

    // Press out-of-range filter digit `9` -> no-op, stays in Mine.
    let noop = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('9'), KeyModifiers::NONE)),
    );
    assert!(noop.is_empty());
    assert!(app.list.mine_filter_active);

    // Press `m` again -> restores filter 2 ("In progress").
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(!app.list.mine_filter_active);
    assert_eq!(app.list.active_filter, Some(1));
    assert_eq!(app.list.active_filter_name(), "In progress");
    assert_eq!(app.list.active_jql, profile_proj.filters[1].jql);

    // 3. Toggle on/off from a custom JQL query restores that custom JQL cleanly.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT)),
    );
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)),
    );
    type_str(&mut app, "priority = High ORDER BY created DESC");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(app.list.active_filter, None);
    assert_eq!(app.list.active_filter_name(), "Custom JQL");
    assert_eq!(app.list.active_jql, "priority = High ORDER BY created DESC");

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(app.list.mine_filter_active);
    assert_eq!(app.list.active_filter_name(), MINE_FILTER_NAME);

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(!app.list.mine_filter_active);
    assert_eq!(app.list.active_filter, None);
    assert_eq!(app.list.active_filter_name(), "Custom JQL");
    assert_eq!(app.list.active_jql, "priority = High ORDER BY created DESC");

    // 4. Switching with `1`-`9` or running JQL while Mine is on leaves it with no stale previous state.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE)),
    );
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(app.list.mine_filter_active);

    // Switch via `3` ("Recently updated") -> clears mine_filter_active and previous_before_mine.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE)),
    );
    assert!(!app.list.mine_filter_active);
    assert_eq!(app.list.previous_before_mine, None);
    assert_eq!(app.list.active_filter, Some(2));

    // Toggle `m` on then off -> returns to filter 3 ("Recently updated"), not stale filter 1!
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert_eq!(app.list.active_filter, Some(2));

    // Toggle `m` on then run custom JQL via J -> leaves Mine cleanly with no stale previous state.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(app.list.mine_filter_active);
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT)),
    );
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)),
    );
    type_str(&mut app, "labels = backend");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(!app.list.mine_filter_active);
    assert_eq!(app.list.previous_before_mine, None);
    assert_eq!(app.list.active_jql, "labels = backend");

    // 5. New default config (no explicit filters) has 4 saved filters ending with "All my issues".
    let new_profile = ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: Some("PROJ".to_string()),
        ..ProfileConfig::default()
    };
    let mut new_app = App::new(
        Config::default(),
        "work".to_string(),
        &new_profile,
        DeploymentType::Cloud,
    );
    assert_eq!(new_app.list.filters.len(), 4);
    assert_eq!(new_app.list.filters[0].name, "My issues");
    assert_eq!(new_app.list.filters[1].name, "In progress");
    assert_eq!(new_app.list.filters[2].name, "Recently updated");
    assert_eq!(new_app.list.filters[3].name, "All my issues");

    // Pressing `m` highlights the matching 4th saved filter pill and toggling off restores filter 1.
    let _ = update(
        &mut new_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(new_app.list.mine_filter_active);
    assert_eq!(new_app.list.active_filter, Some(3));
    assert_eq!(new_app.list.active_filter_name(), "All my issues");

    let _ = update(
        &mut new_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(!new_app.list.mine_filter_active);
    assert_eq!(new_app.list.active_filter, Some(0));
    assert_eq!(new_app.list.active_filter_name(), "My issues");
}

#[test]
fn palette_mine_command_and_key_override_work_from_any_screen() {
    let mut keys = BTreeMap::new();
    keys.insert("x".to_string(), "toggle_mine".to_string());
    let cfg = Config {
        keys,
        ..Config::default()
    };
    let profile = legacy_three_filter_profile(Some("PROJ"));
    let mut app = App::new(cfg, "work".to_string(), &profile, DeploymentType::Cloud);
    assert!(app.startup_warnings.is_empty());

    // Palette lists `:mine` with overridden shortcut `x`.
    let palette = PaletteOverlay::from_app(&app);
    let mine_entry = palette
        .entries
        .iter()
        .find(|e| e.label == ":mine")
        .expect(":mine should be listed in palette actions");
    assert_eq!(mine_entry.shortcut, "x");

    // Pressing `x` on List toggles Mine on, and `x` again toggles it off.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
    );
    assert!(app.list.mine_filter_active);
    assert_eq!(app.list.active_filter_name(), MINE_FILTER_NAME);

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
    );
    assert!(!app.list.mine_filter_active);
    assert_eq!(app.list.active_filter, Some(0));

    // Seed an issue and push Detail screen; run `:mine` from Detail -> switches back to List with Mine ON.
    app.list.issues = vec![Issue {
        key: "PROJ-1042".to_string(),
        summary: "Test issue".to_string(),
        status: "In Progress".to_string(),
        status_category: StatusCategory::InProgress,
        ..Issue::default()
    }];
    app.list.recompute_fuzzy();
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(app.active_screen(), Screen::Detail(_)));

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "mine");
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());
    assert_eq!(app.active_screen(), &Screen::List);
    assert!(app.list.mine_filter_active);
    assert!(matches!(
        effects.as_slice(),
        [Effect::Search { jql, append: false, .. }]
            if jql == "project = PROJ AND assignee = currentUser() ORDER BY updated DESC"
    ));

    // Push Board screen; run `:mine` from Board -> returns to List and toggles Mine OFF.
    app.screens.push(Screen::Board);
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "mine");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(app.active_screen(), &Screen::List);
    assert!(!app.list.mine_filter_active);
    assert_eq!(app.list.active_filter, Some(0));

    // Push ImageViewer screen; run `:mine` from ImageViewer -> returns to List and toggles Mine ON.
    let viewer = ImageViewerState::new(
        "PROJ-1042".to_string(),
        vec![Attachment {
            id: "att-1".to_string(),
            filename: "diagram.png".to_string(),
            mime_type: "image/png".to_string(),
            ..Attachment::default()
        }],
        None,
    )
    .expect("viewer initializes");
    app.screens.push(Screen::ImageViewer(Box::new(viewer)));

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "mine");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(app.active_screen(), &Screen::List);
    assert!(app.list.mine_filter_active);
}

#[tokio::test]
async fn wiremock_mine_filter_keeps_resolved_issues_and_reuses_search_and_cache_pipeline() {
    let expected_jql = "project = PROJ AND assignee = currentUser() ORDER BY updated DESC";

    // --- Jira Cloud ---
    let cloud_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_SERVER_INFO, "application/json"),
        )
        .expect(1)
        .mount(&cloud_server)
        .await;

    let cloud_page1_body = json!({
        "issues": [
            {
                "id": "10042",
                "key": "PROJ-1042",
                "fields": {
                    "summary": "Fix table wrapping",
                    "issuetype": { "name": "Bug" },
                    "status": {
                        "name": "In Progress",
                        "statusCategory": { "key": "indeterminate" }
                    },
                    "priority": { "name": "High" },
                    "assignee": {
                        "accountId": "acc-minh",
                        "displayName": "Minh Pham",
                        "emailAddress": "minh@example.com",
                        "active": true
                    },
                    "updated": "2026-12-17T10:08:00.000+0700"
                }
            },
            {
                "id": "10033",
                "key": "PROJ-1033",
                "fields": {
                    "summary": "Ship Q4 cache migration",
                    "issuetype": { "name": "Task" },
                    "status": {
                        "name": "Done",
                        "statusCategory": { "key": "done" }
                    },
                    "resolution": { "name": "Done" },
                    "priority": { "name": "Low" },
                    "assignee": {
                        "accountId": "acc-minh",
                        "displayName": "Minh Pham",
                        "emailAddress": "minh@example.com",
                        "active": true
                    },
                    "updated": "2026-12-15T10:20:00.000+0700"
                }
            }
        ],
        "nextPageToken": "mine-page-2",
        "isLast": false
    });

    let cloud_page2_body = json!({
        "issues": [
            {
                "id": "10020",
                "key": "PROJ-1020",
                "fields": {
                    "summary": "Archive legacy webhook endpoint",
                    "issuetype": { "name": "Story" },
                    "status": {
                        "name": "Closed",
                        "statusCategory": { "key": "done" }
                    },
                    "resolution": { "name": "Fixed" },
                    "assignee": {
                        "accountId": "acc-minh",
                        "displayName": "Minh Pham",
                        "emailAddress": "minh@example.com",
                        "active": true
                    },
                    "updated": "2026-12-10T08:00:00.000+0700"
                }
            }
        ],
        "isLast": true
    });

    Mock::given(method("POST"))
        .and(path("/rest/api/3/search/jql"))
        .and(body_partial_json(json!({ "jql": expected_jql })))
        .respond_with(ResponseTemplate::new(200).set_body_json(cloud_page1_body))
        .up_to_n_times(1)
        .expect(1)
        .mount(&cloud_server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/3/search/jql"))
        .and(body_partial_json(json!({
            "jql": expected_jql,
            "nextPageToken": "mine-page-2"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(cloud_page2_body))
        .expect(1)
        .mount(&cloud_server)
        .await;

    let mut http_cfg = HttpClientConfig::new(
        cloud_server.uri(),
        AuthScheme::Basic {
            username: "minh@example.com".to_string(),
            secret: SecretString::new("fake-token"),
        },
    );
    http_cfg.initial_backoff = Duration::from_millis(5);
    let backend = connect_with_http_config(http_cfg, DeploymentMode::Auto)
        .await
        .expect("cloud backend connects");

    let profile = legacy_three_filter_profile(Some("PROJ"));
    let mut app = App::new(
        Config::default(),
        "work".to_string(),
        &profile,
        DeploymentType::Cloud,
    );

    // Toggle `m` -> execute emitted Effect::Search against wiremock backend.
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    let (seq1, jql1, cursor1) = match effects.as_slice() {
        [
            Effect::Search {
                seq,
                jql,
                cursor,
                append: false,
            },
        ] => (*seq, jql.clone(), cursor.clone()),
        other => panic!("expected fresh Search effect, got {other:?}"),
    };
    assert_eq!(jql1, expected_jql);

    // Stale response with wrong seq must be ignored.
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: seq1.saturating_sub(1),
            append: false,
            result: Ok(SearchPage {
                issues: vec![Issue {
                    key: "STALE-1".to_string(),
                    ..Issue::default()
                }],
                next: None,
                total: Some(1),
                is_last: true,
            }),
        },
    );
    assert!(app.list.issues.is_empty());

    // Execute live search against mock Cloud server and feed into App.
    let page1 = backend
        .search(&jql1, DEFAULT_LIST_FIELDS, cursor1.as_ref())
        .await
        .expect("cloud page 1 loads");
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: seq1,
            append: false,
            result: Ok(page1.clone()),
        },
    );

    // Both unresolved and resolved/Done issues must be present.
    assert_eq!(app.list.issues.len(), 2);
    assert_eq!(app.list.issues[0].key, "PROJ-1042");
    assert_eq!(
        app.list.issues[0].status_category,
        StatusCategory::InProgress
    );
    assert_eq!(app.list.issues[1].key, "PROJ-1033");
    assert_eq!(app.list.issues[1].status, "Done");
    assert_eq!(app.list.issues[1].status_category, StatusCategory::Done);
    assert_eq!(app.list.mine_filter_count, Some(2));

    // Scroll down triggers page 2 append search with the same Mine JQL.
    let page2_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
    );
    let (seq2, jql2, cursor2) = match page2_effects.as_slice() {
        [
            Effect::Search {
                seq,
                jql,
                cursor,
                append: true,
            },
            ..,
        ] => (*seq, jql.clone(), cursor.clone()),
        other => panic!("expected append Search effect, got {other:?}"),
    };
    assert_eq!(jql2, expected_jql);
    assert_eq!(cursor2, Some(PageCursor::Token("mine-page-2".to_string())));

    let page2 = backend
        .search(&jql2, DEFAULT_LIST_FIELDS, cursor2.as_ref())
        .await
        .expect("cloud page 2 loads");
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: seq2,
            append: true,
            result: Ok(page2),
        },
    );
    assert_eq!(app.list.issues.len(), 3);
    assert_eq!(app.list.issues[2].key, "PROJ-1020");
    assert_eq!(app.list.issues[2].status_category, StatusCategory::Done);
    assert!(app.list.is_last);

    // SQLite cache hydration + offline fallback for an existing 3-filter config.
    let store = CacheStore::open_in_memory().expect("in-memory sqlite cache opens");
    store
        .save_search_results(
            Some(MINE_FILTER_NAME),
            expected_jql,
            &app.list.issues,
            Some(3),
            true,
            1_767_225_600,
        )
        .expect("cache saves mine results");

    let mut hydrated_app = App::new(
        Config::default(),
        "work".to_string(),
        &profile,
        DeploymentType::Cloud,
    );
    let mut hydration_filters = hydrated_app.list.filters.clone();
    hydration_filters.push(SavedFilter {
        name: MINE_FILTER_NAME.to_string(),
        jql: hydrated_app.list.mine_filter_jql.clone(),
    });
    let hydration = store
        .load_hydration(&hydration_filters, &hydrated_app.list.active_jql)
        .expect("hydration loads");
    hydrated_app.hydrate_from_cache(hydration);
    assert_eq!(hydrated_app.list.mine_filter_count, Some(3));

    // Pressing `m` offline immediately hydrates the cached resolved + unresolved issues.
    let offline_effects = update(
        &mut hydrated_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    assert!(hydrated_app.list.from_cache);
    assert_eq!(hydrated_app.list.issues.len(), 3);
    assert_eq!(
        hydrated_app.list.issues[1].status_category,
        StatusCategory::Done
    );

    let offline_seq = match offline_effects.as_slice() {
        [Effect::Search { seq, .. }] => *seq,
        other => panic!("expected Search effect, got {other:?}"),
    };
    let _ = update(
        &mut hydrated_app,
        Msg::SearchLoaded {
            seq: offline_seq,
            append: false,
            result: Err("connection refused".to_string()),
        },
    );
    assert!(hydrated_app.offline.is_offline);
    assert_eq!(hydrated_app.list.issues.len(), 3);

    // --- Jira Data Center ---
    let dc_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(DC_SERVER_INFO, "application/json"))
        .expect(1)
        .mount(&dc_server)
        .await;

    let dc_page_body = json!({
        "startAt": 0,
        "maxResults": 50,
        "total": 2,
        "issues": [
            {
                "id": "20001",
                "key": "PROJ-2001",
                "fields": {
                    "summary": "Investigate DC connection pool",
                    "issuetype": { "name": "Bug" },
                    "status": {
                        "name": "In Progress",
                        "statusCategory": { "key": "indeterminate" }
                    },
                    "updated": "2026-12-17T10:08:00.000+0700"
                }
            },
            {
                "id": "20002",
                "key": "PROJ-2002",
                "fields": {
                    "summary": "Upgrade proxy certificates",
                    "issuetype": { "name": "Task" },
                    "status": {
                        "name": "Done",
                        "statusCategory": { "key": "done" }
                    },
                    "resolution": { "name": "Done" },
                    "updated": "2026-12-14T10:00:00.000+0700"
                }
            }
        ]
    });

    Mock::given(method("POST"))
        .and(path("/rest/api/2/search"))
        .and(body_partial_json(json!({ "jql": expected_jql })))
        .respond_with(ResponseTemplate::new(200).set_body_json(dc_page_body))
        .expect(1)
        .mount(&dc_server)
        .await;

    let mut dc_http = HttpClientConfig::new(
        dc_server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-pat"),
        },
    );
    dc_http.initial_backoff = Duration::from_millis(5);
    let dc_backend = connect_with_http_config(dc_http, DeploymentMode::Auto)
        .await
        .expect("dc backend connects");

    let dc_page = dc_backend
        .search(expected_jql, DEFAULT_LIST_FIELDS, None)
        .await
        .expect("dc search loads");
    assert_eq!(dc_page.issues.len(), 2);
    assert_eq!(dc_page.issues[1].key, "PROJ-2002");
    assert_eq!(dc_page.issues[1].status_category, StatusCategory::Done);
}

#[test]
fn mine_filter_active_list_snapshot() {
    let profile = legacy_three_filter_profile(Some("PROJ"));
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
    app.list.filter_counts = vec![Some(3), Some(2), Some(8)];

    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
    );
    let seq = match effects.as_slice() {
        [Effect::Search { seq, .. }] => *seq,
        other => panic!("expected Search effect, got {other:?}"),
    };

    let current_user = app.current_user.clone();
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq,
            append: false,
            result: Ok(SearchPage {
                issues: vec![
                    Issue {
                        key: "PROJ-1042".to_string(),
                        id: "10042".to_string(),
                        summary: "Fix Vietnamese table column clipping on long titles".to_string(),
                        issue_type: "Bug".to_string(),
                        status: "In Progress".to_string(),
                        status_category: StatusCategory::InProgress,
                        priority: Some("High".to_string()),
                        assignee: current_user.clone(),
                        updated: Some("2026-12-17T10:08:00.000+0700".to_string()),
                        image_count: 1,
                        comment_count: 3,
                        ..Issue::default()
                    },
                    Issue {
                        key: "PROJ-1033".to_string(),
                        id: "10033".to_string(),
                        summary: "Migrate CI cache key to Cargo.lock v4 hash".to_string(),
                        issue_type: "Task".to_string(),
                        status: "Done".to_string(),
                        status_category: StatusCategory::Done,
                        priority: Some("Low".to_string()),
                        assignee: current_user,
                        updated: Some("2026-12-15T10:20:00.000+0700".to_string()),
                        comment_count: 2,
                        ..Issue::default()
                    },
                ],
                next: None,
                total: Some(2),
                is_last: true,
            }),
        },
    );

    let rendered = render_to_string(&app, 140, 22);
    assert!(rendered.contains(MINE_FILTER_NAME));
    assert!(!rendered.contains("Custom JQL"));
    assert!(rendered.contains("PROJ-1033"));
    assert!(rendered.contains("Done"));
    insta::assert_snapshot!("list_screen_mine_all_statuses_140x22", rendered);
}
