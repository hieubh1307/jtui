//! Integration, TEA lazy-loading, LRU cache, and TestBackend snapshot tests for M3 Images.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, DetailTab, Effect, EncodeTarget, EncodedImage, ImageLoadState, Msg, Screen, ZoomMode,
    update,
};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::doc::adf::parse_adf;
use jtui::doc::wiki::parse_wiki;
use jtui::domain::{
    Attachment, BlockNode, Comment, DeploymentType, Issue, SearchPage, StatusCategory, User,
    parse_jira_timestamp_unix,
};
use jtui::media::{
    AttachmentIndex, DecodedImage, DiskCache, decode_image_bytes, detect_picker_with,
    encode_inline_sliced, encode_thumbnail, encode_viewer,
};
use jtui::ui;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui_image::picker::Picker;
use serde_json::Value;

const CLOUD_ISSUE_JSON: &str = include_str!("fixtures/cloud/issue_detail.json");
const DC_ISSUE_JSON: &str = include_str!("fixtures/dc/issue_detail.json");

fn load_probe_png_bytes() -> Vec<u8> {
    fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/probe.png"))
        .expect("tests/fixtures/probe.png should exist")
}

fn build_rich_cloud_issue() -> Issue {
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
        status_category: StatusCategory::InProgress,
        priority: Some("High".to_string()),
        assignee: Some(minh),
        reporter: Some(alice.clone()),
        updated: Some("2026-12-17T10:08:00.000+0700".to_string()),
        created: Some("2026-12-16T08:15:00.000+0700".to_string()),
        labels: vec!["vi-i18n".to_string(), "regression".to_string()],
        components: vec!["frontend".to_string(), "ui-table".to_string()],
        sprint: Some("Sprint 24".to_string()),
        comment_count: comments.len(),
        image_count: 2,
        attachment_count: 3,
        description,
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
        ..Issue::default()
    }
}

fn build_app(terminal_size: (u16, u16)) -> App {
    let profile = ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: Some("PROJ".to_string()),
        filters: vec![SavedFilter {
            name: "Current sprint".to_string(),
            jql: "project = PROJ ORDER BY updated DESC".to_string(),
        }],
        ..ProfileConfig::default()
    };
    let mut app = App::new(
        Config::default(),
        "work".to_string(),
        &profile,
        DeploymentType::Cloud,
    );
    app.terminal_size = terminal_size;
    app.now_unix_secs =
        parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("fixed clock");
    app.current_user = Some(User {
        id: "acc-minh".to_string(),
        display_name: "Minh Pham".to_string(),
        handle: Some("minh".to_string()),
        email: Some("minh@example.com".to_string()),
        active: true,
    });
    app.list.search_seq = 1;

    let rich = build_rich_cloud_issue();
    update(
        &mut app,
        Msg::SearchLoaded {
            seq: 1,
            append: false,
            result: Ok(SearchPage {
                issues: vec![rich.clone()],
                next: None,
                total: Some(1),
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
fn attachment_index_maps_cloud_adf_and_dc_wiki_fixtures() {
    // Cloud ADF fixture
    let issue = build_rich_cloud_issue();
    let cloud_index = AttachmentIndex::from_attachments(&issue.attachments);
    let desc_img = issue
        .description
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockNode::Image { filename, .. } => Some(filename.as_str()),
            _ => None,
        })
        .expect("cloud description should contain media node");
    let resolved_desc = cloud_index
        .resolve(desc_img, 0)
        .expect("cloud description image should resolve by attrs.alt");
    assert_eq!(resolved_desc.id, "att-101");
    assert_eq!(resolved_desc.filename, "screenshot.png");

    let comment_img = issue.comments[1]
        .body
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockNode::Image { filename, .. } => Some(filename.as_str()),
            _ => None,
        })
        .expect("cloud comment 2 should contain media node");
    let resolved_comment = cloud_index
        .resolve(comment_img, 1)
        .expect("cloud comment image should resolve by attrs.alt");
    assert_eq!(resolved_comment.id, "att-102");
    assert_eq!(resolved_comment.filename, "mobile-overflow.png");

    // DC wiki fixture
    let dc_root: Value = serde_json::from_str(DC_ISSUE_JSON).expect("valid dc detail fixture");
    let dc_desc = parse_wiki(dc_root["fields"]["description"].as_str().expect("wiki str"));
    let dc_att = Attachment {
        id: "dc-att-1".to_string(),
        filename: "queue-timeline.png".to_string(),
        mime_type: "image/png".to_string(),
        size_bytes: 145_408,
        content_url: "https://jira.example.internal/secure/attachment/dc-att-1/queue-timeline.png"
            .to_string(),
        author: None,
        created: None,
    };
    let dc_index = AttachmentIndex::from_attachments(&[dc_att]);
    let dc_img = dc_desc
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockNode::Image { filename, .. } => Some(filename.as_str()),
            _ => None,
        })
        .expect("dc description should contain wiki !image! node");
    assert_eq!(dc_img, "queue-timeline.png");
    let resolved_dc = dc_index
        .resolve(dc_img, 0)
        .expect("dc wiki image should resolve by filename");
    assert_eq!(resolved_dc.id, "dc-att-1");
}

#[test]
fn disk_cache_reopen_hits_and_evicts_lru_on_cap() {
    let dir = std::env::temp_dir().join(format!(
        "jtui-m3-cache-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let png = load_probe_png_bytes();
    let cap = (png.len() as u64) * 2 + 100;
    let t0 = UNIX_EPOCH + Duration::from_secs(1_750_000_000);

    {
        let cache = DiskCache::new(dir.clone(), cap);
        cache
            .put_with_time("att-101", &png, t0)
            .expect("put att-101");
        cache
            .put_with_time("att-102", &png, t0 + Duration::from_secs(10))
            .expect("put att-102");
        // Promote att-101 as most recently used.
        cache
            .touch("att-101", t0 + Duration::from_secs(20))
            .expect("touch att-101");
        // Insert att-103 -> exceeds cap -> evicts att-102 (oldest).
        cache
            .put_with_time("att-103", &png, t0 + Duration::from_secs(30))
            .expect("put att-103");
    }

    // Reopen cache on the same directory -> att-101 and att-103 hit immediately, att-102 evicted.
    let reopened = DiskCache::new(dir.clone(), cap);
    assert!(reopened.get("att-102").expect("get att-102").is_none());
    let (hit_101, _) = reopened
        .get("att-101")
        .expect("get att-101")
        .expect("att-101 cache hit on reopen");
    assert_eq!(hit_101, png);
    let (hit_103, _) = reopened
        .get("att-103")
        .expect("get att-103")
        .expect("att-103 cache hit on reopen");
    assert_eq!(hit_103, png);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lazy_inline_image_loads_only_when_scrolled_into_view_and_renders() {
    let mut app = build_app((140, 26));

    // Open Detail screen: at 140x26, description viewport is 16 rows tall, so screenshot.png (further down)
    // is NOT yet in view and must NOT be downloaded eagerly.
    let open_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(
        open_effects
            .iter()
            .all(|e| !matches!(e, Effect::LoadAttachmentImage { .. })),
        "image below viewport should stay unloaded until scrolled into view, got {open_effects:?}"
    );

    // Scroll down by 2 pages (Ctrl+d twice) so screenshot.png enters the visible viewport.
    let mut load_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)),
    );
    load_effects.extend(update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)),
    ));
    assert!(
        load_effects
            .iter()
            .any(|e| matches!(e, Effect::LoadAttachmentImage { attachment } if attachment.id == "att-101")),
        "scrolling image into view should trigger LoadAttachmentImage for att-101"
    );

    // While loading, view renders a fixed-height loading placeholder without panicking.
    let loading_view = render_to_string(&app, 140, 26);
    assert!(loading_view.contains("Loading image…"));
    assert!(loading_view.contains("screenshot.png"));

    // Deliver decoded probe.png -> TEA emits EncodeImage(Inline).
    let png = load_probe_png_bytes();
    let (img, w, h) = decode_image_bytes(&png).expect("decode probe.png");
    let encode_effects = update(
        &mut app,
        Msg::AttachmentDecoded {
            attachment_id: "att-101".to_string(),
            result: Ok(DecodedImage {
                image: img.clone(),
                width: w,
                height: h,
                cache_path: PathBuf::from("/tmp/att-101"),
            }),
        },
    );
    let inline_target = encode_effects
        .into_iter()
        .find_map(|e| match e {
            Effect::EncodeImage {
                target: target @ EncodeTarget::Inline(_),
            } => Some(target),
            _ => None,
        })
        .expect("AttachmentDecoded should emit EncodeImage(Inline)");

    let EncodeTarget::Inline(ref key) = inline_target else {
        unreachable!();
    };
    let picker = Picker::halfblocks();
    let sliced = encode_inline_sliced(
        &picker,
        &img,
        key.width,
        key.height,
        app.image_encode_options(),
    )
    .expect("halfblocks sliced encode");
    update(
        &mut app,
        Msg::ImageEncoded {
            target: inline_target,
            result: Ok(EncodedImage::Inline(sliced)),
        },
    );

    // Rendered frame now draws real halfblock pixels (▄ or ▀) inside the inline image box!
    let rendered = render_to_string(&app, 140, 26);
    assert!(
        rendered.contains('▀') || rendered.contains('▄'),
        "rendered inline image should contain halfblock graphics cells:\n{rendered}"
    );
    assert!(rendered.contains("screenshot.png"));
    assert!(!rendered.contains("Loading image…"));

    // Verify error placeholder rendering on a failed attachment.
    app.media.images.insert(
        "att-101".to_string(),
        ImageLoadState::Failed("HTTP 404".to_string()),
    );
    app.media.clear_encoded_for("att-101");
    let err_view = render_to_string(&app, 140, 26);
    assert!(err_view.contains("Failed to load image: HTTP 404"));
}

#[test]
fn attachments_tab_thumbnails_os_actions_and_image_viewer_flow() {
    let mut app = build_app((140, 24));
    let png = load_probe_png_bytes();
    let (img, w, h) = decode_image_bytes(&png).expect("decode probe.png");
    let picker = Picker::halfblocks();

    // Open Detail -> switch to Attachments tab (key 3).
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    let tab_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.tab == DetailTab::Attachments
    ));
    assert!(tab_effects.iter().any(|e| matches!(
        e,
        Effect::LoadAttachmentImage { attachment } if attachment.id == "att-101"
    )));

    // Complete decode & encode for thumbnail.
    let thumb_effects = update(
        &mut app,
        Msg::AttachmentDecoded {
            attachment_id: "att-101".to_string(),
            result: Ok(DecodedImage {
                image: img.clone(),
                width: w,
                height: h,
                cache_path: PathBuf::from("/tmp/att-101"),
            }),
        },
    );
    let thumb_target = thumb_effects
        .into_iter()
        .find_map(|e| match e {
            Effect::EncodeImage {
                target: target @ EncodeTarget::Thumbnail(_),
            } => Some(target),
            _ => None,
        })
        .expect("Attachments tab should request Thumbnail encode");
    let EncodeTarget::Thumbnail(ref tk) = thumb_target else {
        unreachable!();
    };
    let thumb_proto = encode_thumbnail(
        &picker,
        &img,
        tk.width,
        tk.height,
        app.image_encode_options(),
    )
    .expect("thumb encode succeeds");
    update(
        &mut app,
        Msg::ImageEncoded {
            target: thumb_target,
            result: Ok(EncodedImage::Fixed(thumb_proto)),
        },
    );

    let att_rendered = render_to_string(&app, 140, 24);
    assert!(att_rendered.contains("Thumbnail"));
    assert!(att_rendered.contains('▀') || att_rendered.contains('▄'));
    insta::assert_snapshot!("detail_attachments_thumb_140x24", att_rendered);

    // `o` opens selected attachment with OS app; `s` saves to Downloads.
    let open_eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        open_eff.as_slice(),
        [Effect::OpenAttachmentFile { attachment }] if attachment.id == "att-101"
    ));

    let save_eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        save_eff.as_slice(),
        [Effect::SaveAttachmentToDownloads { attachment }] if attachment.id == "att-101"
    ));

    // Resize to 140x32, then press Enter on image attachment -> pushes Screen::ImageViewer & requests Viewer encode.
    update(&mut app, Msg::Resize(140, 32));
    let viewer_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::ImageViewer(v) if v.active_image_idx == 0 && v.zoom == ZoomMode::Fit
    ));
    let viewer_target = viewer_effects
        .into_iter()
        .find_map(|e| match e {
            Effect::EncodeImage {
                target: target @ EncodeTarget::Viewer(_),
            } => Some(target),
            _ => None,
        })
        .expect("ImageViewer should emit Viewer encode");
    let EncodeTarget::Viewer(ref vk) = viewer_target else {
        unreachable!();
    };
    let viewer_proto = encode_viewer(
        &picker,
        &img,
        vk.width,
        vk.height,
        vk.zoom_pct,
        app.image_encode_options(),
    )
    .expect("viewer encode succeeds");
    update(
        &mut app,
        Msg::ImageEncoded {
            target: viewer_target,
            result: Ok(EncodedImage::Fixed(viewer_proto)),
        },
    );

    let viewer_rendered = render_to_string(&app, 140, 32);
    assert!(viewer_rendered.contains("screenshot.png (1/2)"));
    assert!(viewer_rendered.contains("[PAGE: IMAGE 1/2]"));
    assert!(viewer_rendered.contains("Protocol: Halfblocks"));
    insta::assert_snapshot!("image_viewer_140x32", viewer_rendered);

    // Zoom in (`+`), zoom in again (`+`), zoom out (`-`), reset fit (`z`).
    let zoom1 = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::ImageViewer(v) if v.zoom == ZoomMode::Percent(100)
    ));
    assert!(zoom1.iter().any(|e| matches!(
        e,
        Effect::EncodeImage { target: EncodeTarget::Viewer(k) } if k.zoom_pct == 100
    )));

    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::ImageViewer(v) if v.zoom == ZoomMode::Percent(125)
    ));
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('-'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::ImageViewer(v) if v.zoom == ZoomMode::Percent(100)
    ));
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::ImageViewer(v) if v.zoom == ZoomMode::Fit
    ));

    // `l` moves to next image (2/2), `h` moves back (1/2).
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::ImageViewer(v) if v.active_image_idx == 1
    ));
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::ImageViewer(v) if v.active_image_idx == 0
    ));

    // `o` and `s` inside ImageViewer emit OpenAttachmentFile / SaveAttachmentToDownloads.
    let v_open = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        v_open.as_slice(),
        [Effect::OpenAttachmentFile { attachment }] if attachment.id == "att-101"
    ));
    let v_save = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        v_save.as_slice(),
        [Effect::SaveAttachmentToDownloads { attachment }] if attachment.id == "att-101"
    ));

    // `Esc` pops ImageViewer back to Detail.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert!(matches!(app.active_screen(), Screen::Detail(_)));
}

#[test]
fn tmux_passthrough_hint_toast_is_emitted_once_on_startup() {
    let mut app = build_app((120, 40));
    let init = detect_picker_with("auto", true, true, || Some(Picker::halfblocks()));
    app.set_picker_init(init);

    let _ = app.startup_effects();
    let toast = app
        .toast
        .as_ref()
        .expect("tmux fallback should set one-time startup toast");
    assert!(toast.message.contains("set -g allow-passthrough on"));

    // Clearing toast and calling startup_effects again must NOT re-emit the one-time toast.
    app.toast = None;
    let _ = app.startup_effects();
    assert!(app.toast.is_none());
}
