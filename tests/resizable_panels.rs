//! Integration, persistence, migration, media-refit, and snapshot tests for UX8 resizable panels.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, DetailTab, Effect, EncodeTarget, ImageLoadState, InlineProtoKey, Msg, Overlay,
    PanelVisibility, Screen, ToastLevel, update,
};
use jtui::cache::{CacheStore, PersistedPanelLayout, SCHEMA_VERSION, run_migrations_up_to};
use jtui::config::{Config, MAX_PANEL_SPLIT, MIN_PANEL_SPLIT, ProfileConfig, SavedFilter};
use jtui::doc::adf::parse_adf;
use jtui::domain::{
    Attachment, BlockNode, Comment, DeploymentType, Doc, Inline, Issue, IssueLink, IssueStub,
    SearchPage, StatusCategory, User, parse_jira_timestamp_unix,
};
use jtui::media::{DecodedImage, decode_image_bytes};
use jtui::ui;
use jtui::ui::detail::inline_media::{
    build_scrollable_overview, overview_pane_inner_size_with_panels,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use rusqlite::{Connection, params};
use serde_json::Value;

const CLOUD_ISSUE_JSON: &str = include_str!("fixtures/cloud/issue_detail.json");
const PROBE_PNG: &[u8] = include_bytes!("fixtures/probe.png");

fn unique_temp_db(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "jtui-ux8-{label}-{}-{}",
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

fn build_app_with_config(config: Config, width: u16, height: u16) -> App {
    let profile = sample_profile();
    let mut app = App::new(config, "work".to_string(), &profile, DeploymentType::Cloud);
    app.terminal_size = (width, height);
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

    let rich = build_rich_issue();
    let second = Issue {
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
    };

    app.issue_cache.insert(rich.key.clone(), rich.clone());
    app.list.search_seq = 1;
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: 1,
            append: false,
            result: Ok(SearchPage {
                issues: vec![rich, second],
                next: None,
                total: Some(2),
                is_last: true,
            }),
        },
    );
    app.toast = None;
    app
}

fn press_char(app: &mut App, c: char) -> Vec<Effect> {
    update(
        app,
        Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)),
    )
}

fn type_palette(app: &mut App, cmd: &str) -> Vec<Effect> {
    let _ = press_char(app, ':');
    for ch in cmd.chars() {
        let _ = press_char(app, ch);
    }
    update(
        app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    )
}

fn render_to_string(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test backend");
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

#[test]
fn list_and_detail_keys_resize_clamp_reset_and_keep_separate_ratios() {
    let mut cfg = Config::default();
    cfg.ui.list_split = 55;
    cfg.ui.detail_split = 60;
    let mut app = build_app_with_config(cfg, 180, 32);

    // List starts at configured default 55/45.
    assert_eq!(app.list_split_widths(180), Some((99, 81)));

    // `>` widens by 5 percentage points and shows a ratio toast.
    let _ = press_char(&mut app, '>');
    assert_eq!(
        app.toast.as_ref().map(|t| t.message.as_str()),
        Some("Panels 60 / 40")
    );
    assert_eq!(app.list_split_widths(180), Some((108, 72)));

    // Repeated `>` clamps to 84/16 at 180 cols so right panel stays >= 28 cols (29 >= 28).
    for _ in 0..10 {
        let _ = press_char(&mut app, '>');
    }
    assert_eq!(
        app.toast.as_ref().map(|t| t.message.as_str()),
        Some("Panels 84 / 16")
    );
    let (l, r) = app.list_split_widths(180).expect("split active");
    assert!(l >= 28 && r >= 28);
    assert_eq!(l + r, 180);

    // Repeated `<` clamps to 30/70.
    for _ in 0..15 {
        let _ = press_char(&mut app, '<');
    }
    assert_eq!(
        app.toast.as_ref().map(|t| t.message.as_str()),
        Some("Panels 30 / 70")
    );
    assert_eq!(app.list_split_widths(180), Some((54, 126)));

    // Open Detail: keeps its own independent ratio (60/40).
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(app.active_screen(), Screen::Detail(_)));
    assert_eq!(app.detail_split_widths(180), Some((108, 72)));

    // `>` twice on Detail -> 70/30.
    let _ = press_char(&mut app, '>');
    let _ = press_char(&mut app, '>');
    assert_eq!(
        app.toast.as_ref().map(|t| t.message.as_str()),
        Some("Panels 70 / 30")
    );
    assert_eq!(app.detail_split_widths(180), Some((126, 54)));

    // Non-Overview tab informs user instead of modifying layout.
    let _ = press_char(&mut app, '2');
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.tab == DetailTab::Comments
    ));
    let _ = press_char(&mut app, '>');
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.message.contains("Overview"))
    );
    assert_eq!(app.detail_split_widths(180), Some((126, 54)));

    // Return to Overview and reset with `=` -> returns to configured detail_split (60).
    let _ = press_char(&mut app, '1');
    let _ = press_char(&mut app, '=');
    assert_eq!(
        app.toast.as_ref().map(|t| t.message.as_str()),
        Some("Panels 60 / 40")
    );

    // Pop back to List: List still has its independent 30/70 until `=` resets it to 55/45.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert_eq!(app.list_split_widths(180), Some((54, 126)));
    let _ = press_char(&mut app, '=');
    assert_eq!(
        app.toast.as_ref().map(|t| t.message.as_str()),
        Some("Panels 55 / 45")
    );
}

#[test]
fn too_narrow_toasts_and_hide_show_toggle_work_below_preview_min_width() {
    let mut app = build_app_with_config(Config::default(), 100, 26);
    // Remove PROJ-1042 from issue_cache so we can observe FetchPreview when `z` shows preview.
    app.issue_cache.clear();

    // At 100 cols (< 160 preview_min_width), List is single-column by default.
    assert!(!app.is_list_preview_visible(100));
    let _ = press_char(&mut app, '>');
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.message.contains("narrow") && t.message.contains('z'))
    );

    // `z` shows preview below preview_min_width because 100 >= 56, and fetches preview!
    let effects = press_char(&mut app, 'z');
    assert!(app.is_list_preview_visible(100));
    assert_eq!(app.panels.list_visibility, PanelVisibility::Shown);
    assert_eq!(app.list_split_widths(100), Some((58, 42)));
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::FetchPreview { key } if key == "PROJ-1042"))
    );

    // `z` again hides preview; moving selection while hidden does NOT fetch preview.
    app.preview_loading_key = None;
    let _ = press_char(&mut app, 'z');
    assert!(!app.is_list_preview_visible(100));
    assert_eq!(app.panels.list_visibility, PanelVisibility::Hidden);
    let move_effects = press_char(&mut app, 'j');
    assert!(
        !move_effects
            .iter()
            .any(|e| matches!(e, Effect::FetchPreview { .. }))
    );

    // Attempting `<` while hidden shows informative toast.
    let _ = press_char(&mut app, '<');
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.message.contains("hidden") && t.message.contains('z'))
    );

    // On a 50-col terminal (< 56), both panels cannot fit even with `z`.
    let _ = update(&mut app, Msg::Resize(50, 24));
    let _ = press_char(&mut app, 'z');
    assert!(!app.is_list_preview_visible(50));
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.message.contains("too narrow"))
    );
}

#[test]
fn palette_panels_command_and_footer_hint_work() {
    let mut app = build_app_with_config(Config::default(), 180, 28);

    // Wide terminal footer shows `</>/z panels` hint when no toast is active.
    let rendered = render_to_string(&app, 180, 28);
    let footer = rendered.lines().last().expect("footer line");
    assert!(footer.contains("</>/z panels"), "footer was: {footer}");

    // `:panels 70` updates split to 70/30.
    let _ = type_palette(&mut app, "panels 70");
    assert!(app.overlay.is_none());
    assert_eq!(app.list_split_widths(180), Some((126, 54)));
    assert_eq!(
        app.toast.as_ref().map(|t| t.message.as_str()),
        Some("Panels 70 / 30")
    );

    // `:panels reset` returns to 58/42.
    let _ = type_palette(&mut app, "panels reset");
    assert_eq!(app.list_split_widths(180), Some((104, 76)));
    assert_eq!(
        app.toast.as_ref().map(|t| t.message.as_str()),
        Some("Panels 58 / 42")
    );

    // `:panels toggle` hides preview.
    let _ = type_palette(&mut app, "panels toggle");
    assert!(!app.is_list_preview_visible(180));

    // Invalid argument keeps palette open with inline error.
    let _ = type_palette(&mut app, "panels sideways");
    assert!(matches!(
        app.overlay,
        Some(Overlay::Palette(ref p)) if p.error.is_some()
    ));
}

#[test]
fn detail_resize_rewraps_keeps_scroll_near_content_and_refits_kitty_and_sixel_images() {
    let mut cfg = Config::default();
    cfg.ui.image_protocol = "kitty".to_string();
    let mut app = build_app_with_config(cfg, 140, 32);

    // Build an issue with several long paragraphs, a target heading, and an inline image.
    let long_para = "Vietnamese text Sửa lỗi hiển thị danh sách khi tên dài có dấu ".repeat(10);
    let mut issue = build_rich_issue();
    issue.description = Doc::new(vec![
        BlockNode::Paragraph(vec![Inline::plain(long_para.clone())]),
        BlockNode::Paragraph(vec![Inline::plain(long_para)]),
        BlockNode::Heading {
            level: 2,
            content: vec![Inline::plain("Scroll Anchor Heading")],
        },
        BlockNode::Image {
            filename: "screenshot.png".to_string(),
            alt: Some("screenshot".to_string()),
            width: Some(800),
            height: Some(600),
        },
        BlockNode::Paragraph(vec![Inline::plain(
            "Trailing body text after the inline image.",
        )]),
    ]);
    app.issue_cache.insert(issue.key.clone(), issue);

    // Pre-decode probe PNG into MediaState so EncodeImage effects are emitted immediately.
    let (img, w, h) = decode_image_bytes(PROBE_PNG).expect("decode probe png");
    app.media.images.insert(
        "att-101".to_string(),
        ImageLoadState::Ready(DecodedImage {
            image: img,
            width: w,
            height: h,
            cache_path: PathBuf::from("/tmp/probe.png"),
        }),
    );

    // Open Detail Overview.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    let _ = app.take_needs_terminal_clear();

    // Find the line index of "Scroll Anchor Heading" at the default 65/35 width (140 cols).
    let (old_w, old_h) = overview_pane_inner_size_with_panels(app.terminal_size, &app.panels);
    let theme = app.theme();
    let old_heading_line = {
        let Screen::Detail(detail) = app.active_screen() else {
            panic!("expected Detail");
        };
        let content = build_scrollable_overview(
            detail.issue.as_ref().expect("issue"),
            detail.effective_comments(),
            old_w,
            app.now_unix_secs,
            &app.media,
            &theme,
            3,
            None,
        );
        content
            .lines
            .iter()
            .position(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    .contains("Scroll Anchor Heading")
            })
            .expect("heading exists")
    };
    assert!(old_heading_line > 4);
    if let Some(Screen::Detail(detail)) = app.screens.last_mut() {
        detail.overview_scroll = old_heading_line;
    }

    // Hide the right sidebar (`z`) so the description pane widens from 91 -> 140 cols!
    let effects = press_char(&mut app, 'z');
    assert!(
        app.take_needs_terminal_clear(),
        "Kitty graphics must request terminal clear on panel resize/toggle"
    );

    // Verify scroll remapped to the heading's NEW (smaller) line index!
    let (new_w, new_h) = overview_pane_inner_size_with_panels(app.terminal_size, &app.panels);
    assert!(new_w > old_w);
    let (remapped_scroll, new_heading_line) = {
        let Screen::Detail(detail) = app.active_screen() else {
            panic!("expected Detail");
        };
        let content = build_scrollable_overview(
            detail.issue.as_ref().expect("issue"),
            detail.effective_comments(),
            new_w,
            app.now_unix_secs,
            &app.media,
            &theme,
            3,
            None,
        );
        let pos = content
            .lines
            .iter()
            .position(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    .contains("Scroll Anchor Heading")
            })
            .expect("heading exists after resize");
        (detail.overview_scroll, pos)
    };
    assert!(new_heading_line < old_heading_line);
    assert_eq!(remapped_scroll, new_heading_line);
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::EncodeImage { target: EncodeTarget::Inline(InlineProtoKey { attachment_id, .. }) } if attachment_id == "att-101")),
        "inline image must re-encode after panel resize: {effects:?}"
    );
    let _ = (old_h, new_h);

    // Now test Sixel narrowing so image box width shrinks below 72 cols and re-fits!
    app.media = jtui::app::MediaState::from_config_headless("sixel");
    let (img2, w2, h2) = decode_image_bytes(PROBE_PNG).expect("decode probe png");
    app.media.images.insert(
        "att-101".to_string(),
        ImageLoadState::Ready(DecodedImage {
            image: img2,
            width: w2,
            height: h2,
            cache_path: PathBuf::from("/tmp/probe.png"),
        }),
    );
    let _ = press_char(&mut app, 'z'); // show sidebar again (65/35 -> 91 cols)
    let _ = app.take_needs_terminal_clear();
    let narrow_effects = type_palette(&mut app, "panels 35");
    assert!(
        app.take_needs_terminal_clear(),
        "Sixel graphics must request terminal clear on panel resize"
    );
    // At 35% of 140 = 49 cols -> inner_w = 45 -> box_w = 45 -> canvas_width = 41 (< 68).
    let encoded_width = narrow_effects.iter().find_map(|e| match e {
        Effect::EncodeImage {
            target:
                EncodeTarget::Inline(InlineProtoKey {
                    attachment_id,
                    width,
                    ..
                }),
        } if attachment_id == "att-101" => Some(*width),
        _ => None,
    });
    assert_eq!(encoded_width, Some(41));
}

#[test]
fn sqlite_persistence_round_trip_and_v2_to_v3_migration() {
    let db_path = unique_temp_db("migration");
    let profile = sample_profile();
    let issue = build_rich_issue();

    // 1. Create a genuine v2 SQLite database (prior schema without `panel_layout`).
    {
        let mut conn = Connection::open(&db_path).expect("open raw sqlite");
        let ver = run_migrations_up_to(&mut conn, 2).expect("migrate to v2");
        assert_eq!(ver, 2);

        let issue_json = serde_json::to_string(&issue).expect("serialize issue");
        conn.execute(
            "INSERT INTO profile_meta (key, value, updated_at) VALUES (?1, ?2, ?3)",
            params!["deployment_type", "\"Cloud\"", 1_700_000_000_i64],
        )
        .expect("insert meta");
        conn.execute(
            "INSERT INTO issues (issue_key, issue_json, updated, is_full, cached_at) VALUES (?1, ?2, ?3, 1, ?4)",
            params!["PROJ-1042", issue_json, "2026-12-17T10:08:00.000+0700", 1_700_000_000_i64],
        )
        .expect("insert issue");
    }

    // 2. Opening with CacheStore migrates v2 -> v3 preserving existing rows.
    let store = CacheStore::open(&db_path).expect("migrate v2 -> v3");
    assert_eq!(store.schema_version().expect("version"), SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 3);
    assert!(
        store.get_issue("PROJ-1042").expect("get issue").is_some(),
        "v2 issue must survive v2 -> v3 migration"
    );
    assert_eq!(store.load_panel_layout().expect("load empty"), None);

    // 3. Resize List and hide Detail sidebar in App with cache enabled -> emits PersistPanelLayout.
    let mut app = build_app_with_config(Config::default(), 180, 32);
    app.cache_enabled = true;
    let list_effects = type_palette(&mut app, "panels 72");
    let persisted = list_effects
        .iter()
        .find_map(|e| match e {
            Effect::PersistPanelLayout(layout) => Some(*layout),
            _ => None,
        })
        .expect("PersistPanelLayout emitted for List");
    assert_eq!(
        persisted,
        PersistedPanelLayout {
            list_split: Some(72),
            detail_split: None,
            list_visible: None,
            detail_visible: None,
        }
    );

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    let detail_effects = press_char(&mut app, 'z');
    let persisted2 = detail_effects
        .iter()
        .find_map(|e| match e {
            Effect::PersistPanelLayout(layout) => Some(*layout),
            _ => None,
        })
        .expect("PersistPanelLayout emitted for Detail toggle");
    assert_eq!(
        persisted2,
        PersistedPanelLayout {
            list_split: Some(72),
            detail_split: None,
            list_visible: None,
            detail_visible: Some(false),
        }
    );

    store
        .save_panel_layout(&persisted2, 1_700_000_500)
        .expect("save panel layout");
    drop(store);

    // 4. Reopen store and hydrate a fresh App -> ratios and hidden state survive restart!
    let reopened = CacheStore::open(&db_path).expect("reopen v3");
    let hydration = reopened
        .load_hydration(&profile.filters, &profile.filters[0].jql)
        .expect("load hydration");
    assert_eq!(hydration.panel_layout, Some(persisted2));

    let mut restarted = App::new(
        Config::default(),
        "work".to_string(),
        &profile,
        DeploymentType::Cloud,
    );
    restarted.hydrate_from_cache(hydration);
    assert_eq!(restarted.panels.list_split_override, Some(72));
    assert_eq!(restarted.panels.detail_visibility, PanelVisibility::Hidden);
    assert_eq!(restarted.list_split_widths(180), Some((130, 50)));
    assert_eq!(restarted.detail_split_widths(180), None);

    cleanup_db_dir(&db_path);
}

#[test]
fn bad_config_split_values_clamp_and_surface_startup_warnings() {
    let raw = r#"
default_profile = "work"

[profiles.work]
base_url = "https://example-site.atlassian.net"
token_env = "EXAMPLE_TOKEN_VAR"

[ui]
list_split = 10
detail_split = 99
"#;
    let cfg = Config::from_toml_str(raw).expect("parse config");
    let (_, profile) = cfg.resolve_profile(None).expect("profile");
    let mut app = App::new(
        cfg.clone(),
        "work".to_string(),
        profile,
        DeploymentType::Cloud,
    );
    assert_eq!(app.panels.default_list_split, MIN_PANEL_SPLIT);
    assert_eq!(app.panels.default_detail_split, MAX_PANEL_SPLIT);
    assert_eq!(app.startup_warnings.len(), 2);
    assert!(app.startup_warnings[0].contains("list_split"));
    assert!(app.startup_warnings[1].contains("detail_split"));

    let _ = app.startup_effects();
    let toast = app.toast.as_ref().expect("startup warning toast");
    assert_eq!(toast.level, ToastLevel::Error);
    assert!(toast.message.contains("Config warnings (2)"));
}

#[test]
fn resizable_panel_snapshots_at_100_140_and_180_cols() {
    for width in [100_u16, 140, 180] {
        // --- List: default, wide, hidden ---
        let list_default = build_app_with_config(Config::default(), width, 26);
        insta::assert_snapshot!(
            format!("list_{width}_default"),
            render_to_string(&list_default, width, 26)
        );

        let mut list_wide = build_app_with_config(Config::default(), width, 26);
        if !list_wide.is_list_preview_visible(width) {
            let _ = press_char(&mut list_wide, 'z');
        }
        // Widen left panel noticeably while respecting 28-col minimum on right.
        for _ in 0..4 {
            let _ = press_char(&mut list_wide, '>');
        }
        list_wide.toast = None;
        insta::assert_snapshot!(
            format!("list_{width}_wide"),
            render_to_string(&list_wide, width, 26)
        );

        let mut list_hidden = build_app_with_config(Config::default(), width, 26);
        if list_hidden.is_list_preview_visible(width) {
            let _ = press_char(&mut list_hidden, 'z');
        } else {
            list_hidden.panels.list_visibility = PanelVisibility::Hidden;
        }
        list_hidden.toast = None;
        insta::assert_snapshot!(
            format!("list_{width}_hidden"),
            render_to_string(&list_hidden, width, 26)
        );

        // --- Detail Overview: default, wide, hidden ---
        let mut detail_default = build_app_with_config(Config::default(), width, 32);
        let _ = update(
            &mut detail_default,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        detail_default.toast = None;
        insta::assert_snapshot!(
            format!("detail_{width}_default"),
            render_to_string(&detail_default, width, 32)
        );

        let mut detail_wide = build_app_with_config(Config::default(), width, 32);
        let _ = update(
            &mut detail_wide,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        if detail_wide.detail_split_widths(width).is_none() {
            let _ = press_char(&mut detail_wide, 'z');
        }
        for _ in 0..3 {
            let _ = press_char(&mut detail_wide, '>');
        }
        detail_wide.toast = None;
        insta::assert_snapshot!(
            format!("detail_{width}_wide"),
            render_to_string(&detail_wide, width, 32)
        );

        let mut detail_hidden = build_app_with_config(Config::default(), width, 32);
        let _ = update(
            &mut detail_hidden,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        if detail_hidden.detail_split_widths(width).is_some() {
            let _ = press_char(&mut detail_hidden, 'z');
        } else {
            detail_hidden.panels.detail_visibility = PanelVisibility::Hidden;
        }
        detail_hidden.toast = None;
        insta::assert_snapshot!(
            format!("detail_{width}_hidden"),
            render_to_string(&detail_hidden, width, 32)
        );
    }
}
