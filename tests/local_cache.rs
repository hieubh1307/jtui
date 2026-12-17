//! Integration and snapshot tests for P1e SQLite local cache, migrations, offline banner,
//! and "changed since last seen" list dots & detail highlights.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{App, Effect, Msg, Screen, update};
use jtui::cache::{
    CacheError, CacheStore, LastSeenRecord, SCHEMA_VERSION, detect_detail_changes,
    is_issue_changed_since_seen, run_migrations_up_to,
};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::domain::{
    Attachment, BlockNode, Comment, DeploymentType, Doc, Inline, Issue, IssueLink, IssueStub,
    SearchPage, StatusCategory, User, parse_jira_timestamp_unix,
};
use jtui::ui;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use rusqlite::{Connection, params};

fn unique_temp_db(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "jtui-sqlite-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir.join("cache.sqlite")
}

fn cleanup_db_dir(db_path: &Path) {
    if let Some(parent) = db_path.parent() {
        let _ = fs::remove_dir_all(parent);
    }
}

fn make_user(id: &str, name: &str, handle: &str) -> User {
    User {
        id: id.to_string(),
        display_name: name.to_string(),
        handle: Some(handle.to_string()),
        email: Some(format!("{handle}@example.com")),
        active: true,
    }
}

fn make_comment(id: &str, author: User, text: &str, created: &str) -> Comment {
    Comment {
        id: id.to_string(),
        author: Some(author),
        body: Doc::new(vec![BlockNode::Paragraph(vec![Inline::plain(text)])]),
        raw_body: None,
        created: Some(created.to_string()),
        updated: None,
    }
}

fn sample_profile() -> ProfileConfig {
    ProfileConfig {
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
    }
}

fn make_full_issue(
    key: &str,
    summary: &str,
    status: &str,
    category: StatusCategory,
    updated: &str,
    comments: Vec<Comment>,
) -> Issue {
    let alice = make_user("acc-alice", "Alice Nguyen", "alice");
    let minh = make_user("acc-minh", "Minh Pham", "minh");
    Issue {
        key: key.to_string(),
        id: format!("id-{key}"),
        summary: summary.to_string(),
        issue_type: "Bug".to_string(),
        status: status.to_string(),
        status_id: Some("3".to_string()),
        status_category: category,
        priority: Some("High".to_string()),
        assignee: Some(minh),
        reporter: Some(alice.clone()),
        updated: Some(updated.to_string()),
        created: Some("2026-12-16T08:00:00.000+0700".to_string()),
        labels: vec!["cache".to_string(), "vi-i18n".to_string()],
        components: vec!["frontend".to_string()],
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
        image_count: 1,
        attachment_count: 1,
        description: Doc::new(vec![
            BlockNode::Heading {
                level: 2,
                content: vec![Inline::plain("Summary")],
            },
            BlockNode::Paragraph(vec![Inline::plain(
                "Cached rich description supporting Vietnamese diacritics: Sửa lỗi hiển thị.",
            )]),
        ]),
        raw_description: None,
        comments,
        attachments: vec![Attachment {
            id: "att-101".to_string(),
            filename: "trace.png".to_string(),
            mime_type: "image/png".to_string(),
            size_bytes: 64_000,
            content_url: "https://example-site.atlassian.net/rest/api/3/attachment/content/att-101"
                .to_string(),
            author: Some(alice),
            created: Some("2026-12-16T09:00:00.000+0700".to_string()),
        }],
        subtasks: vec![IssueStub {
            key: "PROJ-1043".to_string(),
            summary: "Add cache migration tests".to_string(),
            issue_type: "Sub-task".to_string(),
            status: "Done".to_string(),
            status_category: StatusCategory::Done,
        }],
        links: vec![IssueLink {
            relation: "Blocks".to_string(),
            target: IssueStub {
                key: "PROJ-1045".to_string(),
                summary: "Ship offline-first startup".to_string(),
                issue_type: "Task".to_string(),
                status: "To Do".to_string(),
                status_category: StatusCategory::ToDo,
            },
        }],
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
fn sqlite_cache_round_trips_issues_filters_comments_metadata_and_last_seen() {
    let db_path = unique_temp_db("roundtrip");
    let profile = sample_profile();
    let alice = make_user("acc-alice", "Alice Nguyen", "alice");
    let lan = make_user("acc-lan", "Lan Tran", "lan");
    let minh = make_user("acc-minh", "Minh Pham", "minh");

    let c1 = make_comment(
        "c-101",
        alice.clone(),
        "Reproduced on narrow terminal.",
        "2026-12-17T08:15:00.000+0700",
    );
    let c2 = make_comment(
        "c-102",
        lan.clone(),
        "Confirmed fix works with Vietnamese labels.",
        "2026-12-17T09:10:00.000+0700",
    );
    let c3 = make_comment(
        "c-103",
        minh.clone(),
        "Merged into release branch.",
        "2026-12-17T09:45:00.000+0700",
    );

    let full_1042 = make_full_issue(
        "PROJ-1042",
        "Sửa lỗi hiển thị danh sách khi tên dài có dấu",
        "In Progress",
        StatusCategory::InProgress,
        "2026-12-17T09:45:00.000+0700",
        vec![c1.clone(), c2.clone()],
    );
    let summary_1048 = Issue {
        key: "PROJ-1048".to_string(),
        id: "10048".to_string(),
        summary: "Add multi-currency rounding for VNĐ & USD".to_string(),
        issue_type: "Story".to_string(),
        status: "New".to_string(),
        status_category: StatusCategory::ToDo,
        priority: Some("Medium".to_string()),
        assignee: Some(lan.clone()),
        updated: Some("2026-12-17T09:20:00.000+0700".to_string()),
        comment_count: 1,
        ..Issue::default()
    };
    let summary_1050 = Issue {
        key: "PROJ-1050".to_string(),
        id: "10050".to_string(),
        summary: "Audit attachment cache eviction".to_string(),
        issue_type: "Task".to_string(),
        status: "Done".to_string(),
        status_category: StatusCategory::Done,
        updated: Some("2026-12-16T18:00:00.000+0700".to_string()),
        ..Issue::default()
    };

    let t_sync = 1_797_477_600_i64;
    {
        let store = CacheStore::open(&db_path).expect("open sqlite cache");
        assert_eq!(store.schema_version().expect("version"), SCHEMA_VERSION);

        store
            .save_deployment_type(DeploymentType::Cloud, t_sync)
            .expect("save deployment");
        store
            .save_current_user(&minh, t_sync)
            .expect("save current user");
        store
            .upsert_issue_full(&full_1042, t_sync)
            .expect("upsert full issue");

        // Filter 1: page 1 + page 2 append.
        store
            .save_search_results(
                Some(&profile.filters[0].name),
                &profile.filters[0].jql,
                std::slice::from_ref(&full_1042),
                Some(2),
                false,
                t_sync,
            )
            .expect("save filter 1 page 1");
        store
            .append_search_results(
                &profile.filters[0].jql,
                std::slice::from_ref(&summary_1048),
                Some(2),
                true,
                t_sync + 5,
            )
            .expect("append filter 1 page 2");

        // Filter 2: separate search results.
        store
            .save_search_results(
                Some(&profile.filters[1].name),
                &profile.filters[1].jql,
                std::slice::from_ref(&summary_1050),
                Some(1),
                true,
                t_sync + 10,
            )
            .expect("save filter 2");

        // Append extra paginated comment c3 onto PROJ-1042.
        store
            .append_comments("PROJ-1042", std::slice::from_ref(&c3), Some(3), t_sync + 15)
            .expect("append comments");

        let seen_record = LastSeenRecord {
            issue_key: "PROJ-1042".to_string(),
            seen_at: t_sync,
            last_updated: Some("2026-12-17T09:10:00.000+0700".to_string()),
            last_status: Some("To Do".to_string()),
            last_comment_count: 2,
            seen_comment_ids: vec!["c-101".to_string(), "c-102".to_string()],
        };
        store
            .upsert_last_seen(&seen_record)
            .expect("upsert last seen");
    }

    // Reopen the SQLite file from scratch to verify full on-disk durability.
    let reopened = CacheStore::open(&db_path).expect("reopen sqlite cache");
    assert_eq!(reopened.schema_version().expect("version"), SCHEMA_VERSION);
    assert_eq!(
        reopened.get_deployment_type().expect("deployment"),
        Some(DeploymentType::Cloud)
    );
    assert_eq!(
        reopened.get_current_user().expect("user"),
        Some(minh.clone())
    );
    assert_eq!(
        reopened.get_last_synced_at().expect("last synced"),
        Some(t_sync + 15)
    );

    let cached_issue = reopened
        .get_issue("PROJ-1042")
        .expect("get issue")
        .expect("PROJ-1042 exists");
    assert!(cached_issue.is_full);
    assert_eq!(cached_issue.issue.summary, full_1042.summary);
    assert_eq!(cached_issue.issue.description, full_1042.description);
    assert_eq!(cached_issue.issue.attachments.len(), 1);
    assert_eq!(cached_issue.issue.subtasks.len(), 1);
    assert_eq!(cached_issue.issue.links.len(), 1);

    let filter1 = reopened
        .get_search_results(&profile.filters[0].jql)
        .expect("get filter 1")
        .expect("filter 1 cached");
    assert_eq!(filter1.issues.len(), 2);
    assert_eq!(filter1.issues[0].key, "PROJ-1042");
    assert_eq!(filter1.issues[1].key, "PROJ-1048");
    assert_eq!(filter1.total, Some(2));
    assert!(filter1.is_last);

    let filter2 = reopened
        .get_search_results(&profile.filters[1].jql)
        .expect("get filter 2")
        .expect("filter 2 cached");
    assert_eq!(filter2.issues.len(), 1);
    assert_eq!(filter2.issues[0].key, "PROJ-1050");

    let cached_comments = reopened
        .get_comments("PROJ-1042")
        .expect("get comments")
        .expect("comments cached");
    assert_eq!(cached_comments.total, Some(3));
    let comment_ids: Vec<&str> = cached_comments
        .comments
        .iter()
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(comment_ids, vec!["c-101", "c-102", "c-103"]);

    let seen = reopened
        .get_last_seen("PROJ-1042")
        .expect("get last seen")
        .expect("last seen exists");
    assert_eq!(seen.last_status.as_deref(), Some("To Do"));
    assert_eq!(seen.seen_comment_ids, vec!["c-101", "c-102"]);

    let hydration = reopened
        .load_hydration(&profile.filters, &profile.filters[0].jql)
        .expect("load hydration");
    assert_eq!(hydration.deployment_type, Some(DeploymentType::Cloud));
    assert_eq!(hydration.current_user, Some(minh));
    assert_eq!(hydration.filter_searches.len(), 2);
    assert!(hydration.full_issues.contains_key("PROJ-1042"));
    assert!(hydration.comments_by_issue.contains_key("PROJ-1042"));
    assert!(hydration.last_seen.contains_key("PROJ-1042"));

    cleanup_db_dir(&db_path);
}

#[test]
fn sqlite_cache_migrates_v1_database_preserving_data_and_rejects_future_versions() {
    let db_path = unique_temp_db("migration");
    let alice = make_user("acc-alice", "Alice Nguyen", "alice");
    let c1 = make_comment("c-1", alice.clone(), "Initial note", "2026-12-17T08:00:00Z");
    let issue = make_full_issue(
        "PROJ-200",
        "Legacy v1 cached issue",
        "In Progress",
        StatusCategory::InProgress,
        "2026-12-17T08:00:00Z",
        vec![c1.clone()],
    );

    // 1. Seed a genuine v1 database (without `seen_comment_ids_json` or `comment_meta`).
    {
        let mut conn = Connection::open(&db_path).expect("open raw sqlite");
        let ver = run_migrations_up_to(&mut conn, 1).expect("migrate to v1");
        assert_eq!(ver, 1);

        let issue_json = serde_json::to_string(&issue).expect("serialize issue");
        let comment_json = serde_json::to_string(&c1).expect("serialize comment");
        conn.execute(
            "INSERT INTO profile_meta (key, value, updated_at) VALUES (?1, ?2, ?3)",
            params!["deployment_type", "\"DataCenter\"", 1_700_000_000_i64],
        )
        .expect("insert v1 meta");
        conn.execute(
            "INSERT INTO issues (issue_key, issue_json, updated, is_full, cached_at) VALUES (?1, ?2, ?3, 1, ?4)",
            params!["PROJ-200", issue_json, "2026-12-17T08:00:00Z", 1_700_000_000_i64],
        )
        .expect("insert v1 issue");
        conn.execute(
            "INSERT INTO search_results (filter_key, filter_name, jql, issue_keys_json, total, is_last, cached_at) VALUES (?1, ?2, ?3, ?4, 1, 1, ?5)",
            params![
                "project = PROJ",
                "All",
                "project = PROJ",
                "[\"PROJ-200\"]",
                1_700_000_000_i64
            ],
        )
        .expect("insert v1 search");
        conn.execute(
            "INSERT INTO comments (issue_key, comment_id, position, comment_json, created, updated, cached_at) VALUES (?1, ?2, 0, ?3, ?4, NULL, ?5)",
            params![
                "PROJ-200",
                "c-1",
                comment_json,
                "2026-12-17T08:00:00Z",
                1_700_000_000_i64
            ],
        )
        .expect("insert v1 comment");
        conn.execute(
            "INSERT INTO last_seen (issue_key, seen_at, last_updated, last_status, last_comment_count) VALUES (?1, ?2, ?3, ?4, 1)",
            params![
                "PROJ-200",
                1_700_000_000_i64,
                "2026-12-17T08:00:00Z",
                "To Do"
            ],
        )
        .expect("insert v1 last_seen");
    }

    // 2. Open with CacheStore -> upgrades automatically from v1 -> v2 preserving every row.
    {
        let store = CacheStore::open(&db_path).expect("migrate v1 -> v2");
        assert_eq!(store.schema_version().expect("version"), SCHEMA_VERSION);
        assert_eq!(
            store.get_deployment_type().expect("deployment"),
            Some(DeploymentType::DataCenter)
        );
        let cached_issue = store
            .get_issue("PROJ-200")
            .expect("get issue")
            .expect("issue survived migration");
        assert_eq!(cached_issue.issue.summary, "Legacy v1 cached issue");

        let search = store
            .get_search_results("project = PROJ")
            .expect("get search")
            .expect("search survived migration");
        assert_eq!(search.issues.len(), 1);

        let comments = store
            .get_comments("PROJ-200")
            .expect("get comments")
            .expect("comments survived migration");
        assert_eq!(comments.comments.len(), 1);
        assert_eq!(comments.comments[0].id, "c-1");

        let seen = store
            .get_last_seen("PROJ-200")
            .expect("get last_seen")
            .expect("last_seen survived migration");
        assert_eq!(seen.last_status.as_deref(), Some("To Do"));
        assert_eq!(seen.last_comment_count, 1);
        assert!(seen.seen_comment_ids.is_empty());

        // Migrated v1 record detects status change + new comment via timestamp fallback!
        let c2 = make_comment(
            "c-2",
            alice,
            "Follow-up after migration",
            "2026-12-17T10:00:00Z",
        );
        let mut updated_issue = issue.clone();
        updated_issue.updated = Some("2026-12-17T10:00:00Z".to_string());
        updated_issue.comments = vec![c1, c2];
        updated_issue.comment_count = 2;
        assert!(is_issue_changed_since_seen(&updated_issue, &seen));
        let diff = detect_detail_changes(&updated_issue, &updated_issue.comments, Some(&seen));
        assert_eq!(diff.previous_status.as_deref(), Some("To Do"));
        assert_eq!(diff.new_comment_count, 1);
        assert!(diff.is_new_comment("c-2"));
        assert!(!diff.is_new_comment("c-1"));

        // Writing new v2 columns works cleanly.
        let mut upgraded_seen = seen;
        upgraded_seen.seen_comment_ids = vec!["c-1".to_string(), "c-2".to_string()];
        store
            .upsert_last_seen(&upgraded_seen)
            .expect("upsert upgraded last_seen");
    }

    // 3. Reopening is idempotent.
    {
        let store = CacheStore::open(&db_path).expect("reopen v2");
        assert_eq!(store.schema_version().expect("version"), SCHEMA_VERSION);
        let seen = store
            .get_last_seen("PROJ-200")
            .expect("get seen")
            .expect("seen exists");
        assert_eq!(seen.seen_comment_ids, vec!["c-1", "c-2"]);
    }

    // 4. Rejects a future unsupported schema version gracefully with a typed error.
    {
        let conn = Connection::open(&db_path).expect("open raw");
        conn.execute_batch("PRAGMA user_version = 99;")
            .expect("bump version");
    }
    let err = CacheStore::open(&db_path).expect_err("future version must fail");
    assert!(matches!(
        err,
        CacheError::UnsupportedSchemaVersion {
            found: 99,
            supported: SCHEMA_VERSION
        }
    ));

    cleanup_db_dir(&db_path);
}

#[test]
fn startup_hydration_offline_banner_and_changed_since_last_seen_snapshots() {
    let profile = sample_profile();
    let fixed_now = parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("fixed clock");
    let alice = make_user("acc-alice", "Alice Nguyen", "alice");
    let lan = make_user("acc-lan", "Lan Tran", "lan");
    let minh = make_user("acc-minh", "Minh Pham", "minh");

    let c1 = make_comment(
        "c-1",
        alice.clone(),
        "Initial stack trace from mobile viewport.",
        "2026-12-17T08:30:00.000+0700",
    );
    let c2 = make_comment(
        "c-2",
        lan.clone(),
        "Reproduced on 120-column terminal as well.",
        "2026-12-17T09:15:00.000+0700",
    );
    let c3 = make_comment(
        "c-3",
        alice.clone(),
        "Status moved to In Review — please verify the updated truncation logic.",
        "2026-12-17T10:12:00.000+0700",
    );

    // Issue 1 (PROJ-1042): seen at 09:15 (In Progress, 2 comments), now updated at 10:12 (In Review, 3 comments).
    let issue_1042_v2 = make_full_issue(
        "PROJ-1042",
        "Sửa lỗi hiển thị danh sách khi tên dài có dấu",
        "In Review",
        StatusCategory::Review,
        "2026-12-17T10:12:00.000+0700",
        vec![c1.clone(), c2.clone(), c3.clone()],
    );

    // Issue 2 (PROJ-1048): seen at 09:20, UNCHANGED since last seen -> no dot.
    let issue_1048 = Issue {
        key: "PROJ-1048".to_string(),
        id: "10048".to_string(),
        summary: "Add multi-currency rounding for VNĐ & USD".to_string(),
        issue_type: "Story".to_string(),
        status: "In Progress".to_string(),
        status_category: StatusCategory::InProgress,
        priority: Some("Medium".to_string()),
        assignee: Some(lan.clone()),
        updated: Some("2026-12-17T09:20:00.000+0700".to_string()),
        comment_count: 1,
        ..Issue::default()
    };

    // Issue 3 (PROJ-1045): NEVER opened before -> no dot.
    let issue_1045 = Issue {
        key: "PROJ-1045".to_string(),
        id: "10045".to_string(),
        summary: "Cập nhật bộ lọc tìm kiếm theo ngày nhận phòng".to_string(),
        issue_type: "Task".to_string(),
        status: "To Do".to_string(),
        status_category: StatusCategory::ToDo,
        priority: Some("Low".to_string()),
        assignee: Some(minh.clone()),
        updated: Some("2026-12-17T08:00:00.000+0700".to_string()),
        ..Issue::default()
    };

    // Filter 2 cached issue for offline filter-switching check.
    let sprint_issue = Issue {
        key: "PROJ-1090".to_string(),
        id: "10090".to_string(),
        summary: "Sprint board cache smoke check".to_string(),
        issue_type: "Task".to_string(),
        status: "Done".to_string(),
        status_category: StatusCategory::Done,
        updated: Some("2026-12-17T07:00:00.000+0700".to_string()),
        ..Issue::default()
    };

    // Populate in-memory SQLite cache representing a previous session.
    let store = CacheStore::open_in_memory().expect("in-memory cache");
    store
        .save_current_user(&minh, fixed_now - 900)
        .expect("save user");
    store
        .upsert_issue_full(&issue_1042_v2, fixed_now - 900)
        .expect("cache full issue");
    store
        .save_search_results(
            Some(&profile.filters[0].name),
            &profile.filters[0].jql,
            &[
                issue_1042_v2.clone(),
                issue_1048.clone(),
                issue_1045.clone(),
            ],
            Some(3),
            true,
            fixed_now - 900, // synced 15m ago
        )
        .expect("save filter 1");
    store
        .save_search_results(
            Some(&profile.filters[1].name),
            &profile.filters[1].jql,
            std::slice::from_ref(&sprint_issue),
            Some(1),
            true,
            fixed_now - 900,
        )
        .expect("save filter 2");
    store
        .upsert_last_seen(&LastSeenRecord {
            issue_key: "PROJ-1042".to_string(),
            seen_at: fixed_now - 3600,
            last_updated: Some("2026-12-17T09:15:00.000+0700".to_string()),
            last_status: Some("In Progress".to_string()),
            last_comment_count: 2,
            seen_comment_ids: vec!["c-1".to_string(), "c-2".to_string()],
        })
        .expect("save last_seen 1042");
    store
        .upsert_last_seen(&LastSeenRecord {
            issue_key: "PROJ-1048".to_string(),
            seen_at: fixed_now - 1800,
            last_updated: Some("2026-12-17T09:20:00.000+0700".to_string()),
            last_status: Some("In Progress".to_string()),
            last_comment_count: 1,
            seen_comment_ids: Vec::new(),
        })
        .expect("save last_seen 1048");

    // 1. Startup hydrates immediately BEFORE network responds.
    let mut app = App::new(
        Config::default(),
        "work".to_string(),
        &profile,
        DeploymentType::Cloud,
    );
    app.now_unix_secs = fixed_now;
    let hydration = store
        .load_hydration(&app.list.filters, &app.list.active_jql)
        .expect("load hydration");
    app.hydrate_from_cache(hydration);

    assert_eq!(app.list.issues.len(), 3);
    assert!(app.list.from_cache);
    assert_eq!(app.list.filter_counts, vec![Some(3), Some(1)]);
    assert_eq!(
        app.current_user.as_ref().map(|u| u.short_handle()),
        Some("minh")
    );
    assert!(app.is_issue_changed(&app.list.issues[0])); // PROJ-1042 changed!
    assert!(!app.is_issue_changed(&app.list.issues[1])); // PROJ-1048 unchanged!
    assert!(!app.is_issue_changed(&app.list.issues[2])); // PROJ-1045 never seen!

    // Startup kicks off background refresh while showing cached rows + `[⠋ refreshing…]`.
    let startup_effects = app.startup_effects();
    assert_eq!(startup_effects.len(), 2);
    assert!(app.list.loading);
    let refreshing_frame = render_to_string(&app, 140, 28);
    assert!(refreshing_frame.contains("refreshing…"));
    assert!(refreshing_frame.contains("PROJ-1042"));

    // 2. Network fails -> offline banner appears while cached rows remain fully usable!
    let seq = app.list.search_seq;
    update(
        &mut app,
        Msg::SearchLoaded {
            seq,
            append: false,
            result: Err(
                "HTTP request error: error sending request (connection refused)".to_string(),
            ),
        },
    );
    assert!(app.offline.is_offline);
    assert_eq!(app.list.issues.len(), 3);

    let offline_list_rendered = render_to_string(&app, 140, 28);
    assert!(offline_list_rendered.contains("⚠ OFFLINE"));
    assert!(offline_list_rendered.contains("Showing cached data"));
    assert!(offline_list_rendered.contains("● 1 updated"));
    assert!(offline_list_rendered.contains("●▶"));
    insta::assert_snapshot!(
        "list_offline_cached_updated_dots_140x28",
        offline_list_rendered
    );

    // 3. Switching to Filter 2 while offline immediately shows cached Filter 2 issues!
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
    );
    assert_eq!(app.list.issues.len(), 1);
    assert_eq!(app.list.issues[0].key, "PROJ-1090");

    // Switch back to Filter 1 and simulate network coming back online.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE)),
    );
    let online_seq = app.list.search_seq;
    update(
        &mut app,
        Msg::SearchLoaded {
            seq: online_seq,
            append: false,
            result: Ok(SearchPage {
                issues: vec![issue_1042_v2.clone(), issue_1048, issue_1045],
                next: None,
                total: Some(3),
                is_last: true,
            }),
        },
    );
    assert!(!app.offline.is_offline);
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.message.contains("Back online"))
    );
    app.clear_toast();

    // 4. Open PROJ-1042 -> Detail shows cached issue + highlights changed status & new comment c-3!
    let open_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    // Because PROJ-1042 came from disk cache, it persists updated last_seen AND triggers background FetchIssue.
    assert!(
        open_effects
            .iter()
            .any(|e| matches!(e, Effect::PersistLastSeen(rec) if rec.issue_key == "PROJ-1042"))
    );
    let detail_seq = open_effects
        .iter()
        .find_map(|e| match e {
            Effect::FetchIssue { seq, key } if key == "PROJ-1042" => Some(*seq),
            _ => None,
        })
        .expect("disk-cached detail triggers background FetchIssue");

    // Background FetchIssue resolves with latest issue -> clears loading, keeps previous_seen highlights!
    let loaded_effects = update(
        &mut app,
        Msg::IssueLoaded {
            seq: detail_seq,
            key: "PROJ-1042".to_string(),
            result: Ok(issue_1042_v2),
        },
    );
    assert!(
        loaded_effects
            .iter()
            .any(|e| matches!(e, Effect::PersistLastSeen(rec) if rec.last_status.as_deref() == Some("In Review")))
    );

    let overview_rendered = render_to_string(&app, 140, 32);
    assert!(overview_rendered.contains("In Progress →"));
    assert!(overview_rendered.contains("In Review"));
    assert!(overview_rendered.contains("2 Comments (3 · +1 new)"));
    assert!(overview_rendered.contains("NEW"));
    insta::assert_snapshot!("detail_changed_overview_140x32", overview_rendered);

    // Switch to Comments tab (key 2) -> highlights ONLY c-3 as NEW, not c-1 or c-2!
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
    );
    let comments_rendered = render_to_string(&app, 140, 26);
    assert!(comments_rendered.contains("1 new comment since last open"));
    assert_eq!(comments_rendered.matches(" NEW ").count(), 1);
    insta::assert_snapshot!("detail_changed_comments_140x26", comments_rendered);

    // 5. Press Esc back to List -> PROJ-1042 dot is now CLEARED because last_seen was updated!
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert_eq!(app.active_screen(), &Screen::List);
    assert!(!app.is_issue_changed(&app.list.issues[0]));

    // 6. Re-opening PROJ-1042 shows NO stale change highlights.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    if let Screen::Detail(detail) = app.active_screen() {
        assert!(!detail.change_highlight().has_changes());
    } else {
        panic!("expected Detail screen");
    }
}
