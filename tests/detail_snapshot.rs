//! TestBackend snapshot and TEA interaction tests for the M2 Detail screen and List preview.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{App, DetailTab, Effect, Msg, Screen, update};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::doc::adf::parse_adf;
use jtui::domain::{
    Attachment, Comment, DeploymentType, Issue, IssueLink, IssueStub, SearchPage, StatusCategory,
    User, parse_jira_timestamp_unix,
};
use jtui::ui;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::Value;

const CLOUD_ISSUE_JSON: &str = include_str!("fixtures/cloud/issue_detail.json");

fn build_rich_issue() -> Issue {
    let root: Value = serde_json::from_str(CLOUD_ISSUE_JSON).expect("valid cloud detail fixture");
    let description = parse_adf(&root["fields"]["description"]);

    let alice = User {
        id: "acc-alice".to_string(),
        display_name: "Alice Nguyen".to_string(),
        handle: Some("alice".to_string()),
        email: Some("alice@example.com".to_string()),
        active: true,
    };
    let minh = User {
        id: "acc-minh".to_string(),
        display_name: "Minh Pham".to_string(),
        handle: Some("minh".to_string()),
        email: Some("minh@example.com".to_string()),
        active: true,
    };
    let lan = User {
        id: "acc-lan".to_string(),
        display_name: "Lan Tran".to_string(),
        handle: Some("lan".to_string()),
        email: Some("lan@example.com".to_string()),
        active: true,
    };
    let bob = User {
        id: "acc-bob".to_string(),
        display_name: "Bob Wilson".to_string(),
        handle: Some("bob".to_string()),
        email: Some("bob@example.com".to_string()),
        active: true,
    };

    let comments: Vec<Comment> = root["fields"]["comment"]["comments"]
        .as_array()
        .expect("comments array")
        .iter()
        .enumerate()
        .map(|(idx, raw)| {
            let author = match idx {
                0 => alice.clone(),
                1 => lan.clone(),
                _ => minh.clone(),
            };
            Comment {
                id: raw["id"].as_str().unwrap_or_default().to_string(),
                author: Some(author),
                body: parse_adf(&raw["body"]),
                raw_body: Some(raw["body"].clone()),
                created: raw["created"].as_str().map(ToString::to_string),
                updated: None,
            }
        })
        .collect();

    Issue {
        key: "PROJ-1042".to_string(),
        id: "10042".to_string(),
        summary: "Sửa lỗi hiển thị danh sách khi tên dài có dấu".to_string(),
        issue_type: "Bug".to_string(),
        status: "In Progress".to_string(),
        status_id: Some("3".to_string()),
        status_category: StatusCategory::InProgress,
        priority: Some("High".to_string()),
        assignee: Some(minh),
        reporter: Some(alice.clone()),
        updated: Some("2026-12-17T10:08:00.000+0700".to_string()),
        created: Some("2026-12-16T08:15:00.000+0700".to_string()),
        labels: vec!["vi-i18n".to_string(), "regression".to_string()],
        components: vec!["frontend".to_string(), "ui-table".to_string()],
        epic_key: Some("PROJ-980".to_string()),
        epic_summary: Some("UX Polish Q4".to_string()),
        parent: Some(IssueStub {
            key: "PROJ-980".to_string(),
            summary: "UX Polish Q4".to_string(),
            issue_type: "Epic".to_string(),
            status: "In Progress".to_string(),
            status_category: StatusCategory::InProgress,
        }),
        sprint: Some("Sprint 24".to_string()),
        comment_count: comments.len(),
        image_count: 2,
        attachment_count: 3,
        description,
        raw_description: Some(root["fields"]["description"].clone()),
        comments,
        attachments: vec![
            Attachment {
                id: "att-101".to_string(),
                filename: "screenshot.png".to_string(),
                mime_type: "image/png".to_string(),
                size_bytes: 253_952,
                content_url:
                    "https://example-site.atlassian.net/rest/api/3/attachment/content/att-101"
                        .to_string(),
                author: Some(alice),
                created: Some("2026-12-17T08:20:00.000+0700".to_string()),
            },
            Attachment {
                id: "att-102".to_string(),
                filename: "mobile-overflow.png".to_string(),
                mime_type: "image/png".to_string(),
                size_bytes: 196_608,
                content_url:
                    "https://example-site.atlassian.net/rest/api/3/attachment/content/att-102"
                        .to_string(),
                author: Some(lan),
                created: Some("2026-12-17T09:35:00.000+0700".to_string()),
            },
            Attachment {
                id: "att-103".to_string(),
                filename: "api-trace.har".to_string(),
                mime_type: "application/json".to_string(),
                size_bytes: 86_016,
                content_url:
                    "https://example-site.atlassian.net/rest/api/3/attachment/content/att-103"
                        .to_string(),
                author: Some(bob),
                created: Some("2026-12-17T09:20:00.000+0700".to_string()),
            },
        ],
        subtasks: vec![
            IssueStub {
                key: "PROJ-1043".to_string(),
                summary: "Thêm unit test cho Unicode truncate helper".to_string(),
                issue_type: "Sub-task".to_string(),
                status: "Done".to_string(),
                status_category: StatusCategory::Done,
            },
            IssueStub {
                key: "PROJ-1044".to_string(),
                summary: "Verify table layout at 1280px & 390px".to_string(),
                issue_type: "Sub-task".to_string(),
                status: "In Progress".to_string(),
                status_category: StatusCategory::InProgress,
            },
        ],
        links: vec![IssueLink {
            relation: "Blocks".to_string(),
            target: IssueStub {
                key: "PROJ-1045".to_string(),
                summary: "Cập nhật bộ lọc tìm kiếm theo ngày nhận phòng".to_string(),
                issue_type: "Task".to_string(),
                status: "Ready for staging".to_string(),
                status_category: StatusCategory::Review,
            },
        }],
    }
}

fn build_app_with_loaded_detail() -> App {
    let profile = ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: Some("PROJ".to_string()),
        filters: vec![
            SavedFilter {
                name: "My issues".to_string(),
                jql: "assignee = currentUser() ORDER BY updated DESC".to_string(),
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
        parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("fixed clock");
    app.current_user = Some(User {
        id: "acc-minh".to_string(),
        display_name: "Minh Pham".to_string(),
        handle: Some("minh".to_string()),
        email: Some("minh@example.com".to_string()),
        active: true,
    });
    app.list.active_filter = Some(1);
    app.list.active_jql = profile.filters[1].jql.clone();
    app.list.search_seq = 1;

    let rich = build_rich_issue();
    let second = Issue {
        key: "PROJ-1048".to_string(),
        summary: "Add multi-currency rounding for VNĐ & USD".to_string(),
        issue_type: "Story".to_string(),
        status: "New".to_string(),
        status_category: StatusCategory::ToDo,
        priority: Some("High".to_string()),
        updated: Some("2026-12-17T09:52:00.000+0700".to_string()),
        ..Issue::default()
    };

    update(
        &mut app,
        Msg::SearchLoaded {
            seq: 1,
            append: false,
            result: Ok(SearchPage {
                issues: vec![rich.clone(), second],
                next: None,
                total: Some(2),
                is_last: true,
            }),
        },
    );
    app.issue_cache.insert(rich.key.clone(), rich);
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
fn detail_overview_tab_snapshot() {
    let mut app = build_app_with_loaded_detail();
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    let rendered = render_to_string(&app, 140, 36);
    insta::assert_snapshot!("detail_overview_140x36", rendered);
}

#[test]
fn detail_comments_attachments_links_snapshots() {
    let mut app = build_app_with_loaded_detail();
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );

    // Tab 2: Comments
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
    );
    insta::assert_snapshot!("detail_comments_140x26", render_to_string(&app, 140, 26));

    // Tab 3: Attachments
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE)),
    );
    insta::assert_snapshot!("detail_attachments_140x18", render_to_string(&app, 140, 18));

    // Tab 4: Links & Subtasks
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::NONE)),
    );
    insta::assert_snapshot!("detail_links_140x18", render_to_string(&app, 140, 18));
}

#[test]
fn list_screen_responsive_preview_snapshot_at_165_cols() {
    let app = build_app_with_loaded_detail();
    let rendered = render_to_string(&app, 165, 28);
    assert!(rendered.contains("Preview · PROJ-1042"));
    assert!(rendered.contains("Root Cause & Repro"));
    insta::assert_snapshot!("list_responsive_preview_165x28", rendered);
}

#[test]
fn detail_navigation_stack_tabs_scroll_and_external_actions() {
    let mut app = build_app_with_loaded_detail();

    // Open PROJ-1042 from List.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(app.detail_breadcrumb_keys(), vec!["PROJ-1042"]);

    // Tab cycling via Tab and '['.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.tab == DetailTab::Comments
    ));
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('['), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.tab == DetailTab::Overview
    ));

    // Scroll Overview down (j, Ctrl+d) and jump top (g) / bottom (G).
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.overview_scroll == 11
    ));
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.overview_scroll == 0
    ));
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.overview_scroll == usize::MAX
    ));

    // Open browser (`o`), copy key (`y`), copy URL (`Y`).
    let eff_o = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)),
    );
    assert_eq!(
        eff_o,
        vec![Effect::OpenBrowser {
            url: "https://example-site.atlassian.net/browse/PROJ-1042".to_string(),
            key: "PROJ-1042".to_string(),
        }]
    );

    let eff_y = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)),
    );
    assert_eq!(
        eff_y,
        vec![Effect::CopyToClipboard {
            label: "key",
            text: "PROJ-1042".to_string(),
        }]
    );

    let eff_cap_y = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT)),
    );
    assert_eq!(
        eff_cap_y,
        vec![Effect::CopyToClipboard {
            label: "URL",
            text: "https://example-site.atlassian.net/browse/PROJ-1042".to_string(),
        }]
    );

    // Switch to Links tab (4), move down to first subtask (PROJ-1043), press Enter -> pushes onto stack!
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
    );
    let jump_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(app.detail_breadcrumb_keys(), vec!["PROJ-1042", "PROJ-1043"]);
    assert!(matches!(
        jump_effects.as_slice(),
        [Effect::FetchIssue { key, .. }] if key == "PROJ-1043"
    ));

    // Esc pops back to PROJ-1042, second Esc pops back to List.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert_eq!(app.detail_breadcrumb_keys(), vec!["PROJ-1042"]);
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert_eq!(app.active_screen(), &Screen::List);
}
