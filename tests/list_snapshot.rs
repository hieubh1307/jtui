//! TestBackend snapshot tests for the M1 issue list screen.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{App, Msg, update};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::domain::{
    DeploymentType, Issue, PageCursor, SearchPage, StatusCategory, User, parse_jira_timestamp_unix,
};
use jtui::ui;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn build_fixture_app() -> App {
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
    app.list.filter_counts = vec![Some(6), Some(4), Some(4)];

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
            components: vec!["frontend".to_string(), "ui-table".to_string()],
            epic_key: Some("PROJ-980".to_string()),
            epic_summary: Some("UX Polish Q4".to_string()),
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
            image_count: 0,
            comment_count: 4,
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
            assignee: Some(User {
                id: "acc-bob".to_string(),
                display_name: "Bob Wilson".to_string(),
                handle: Some("bob".to_string()),
                ..User::default()
            }),
            updated: Some("2026-12-15T10:20:00.000+0700".to_string()),
            image_count: 0,
            comment_count: 2,
            ..Issue::default()
        },
    ];

    app.list.search_seq = 1;
    update(
        &mut app,
        Msg::SearchLoaded {
            seq: 1,
            append: false,
            result: Ok(SearchPage {
                issues,
                next: Some(PageCursor::Token("next-page-token".to_string())),
                total: Some(12),
                is_last: false,
            }),
        },
    );

    app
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
fn list_screen_full_width_snapshot() {
    let app = build_fixture_app();
    let rendered = render_to_string(&app, 140, 22);
    insta::assert_snapshot!("list_screen_140x22", rendered);
}

#[test]
fn list_screen_fuzzy_filter_snapshot() {
    let mut app = build_fixture_app();
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)),
    );
    for ch in "staging".chars() {
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
        );
    }

    let rendered = render_to_string(&app, 140, 20);
    insta::assert_snapshot!("list_screen_fuzzy_140x20", rendered);
}

#[test]
fn list_screen_jql_edit_and_narrow_snapshot() {
    let mut app = build_fixture_app();
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT)),
    );

    let rendered = render_to_string(&app, 90, 20);
    insta::assert_snapshot!("list_screen_jql_90x20", rendered);
}
