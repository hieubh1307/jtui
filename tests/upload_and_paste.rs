//! TEA integration and TestBackend snapshot tests for P1c attachment upload (`u` / `:upload`)
//! and composer clipboard image paste (`Ctrl+V`).

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, DetailTab, Effect, Msg, Overlay, Screen, ToastLevel, UploadAttachmentOverlay,
    UploadSource, update,
};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::doc::adf::parse_adf;
use jtui::domain::{
    Attachment, DeploymentType, Issue, IssueTypeMeta, SearchPage, StatusCategory, User,
    parse_jira_timestamp_unix,
};
use jtui::media::ClipboardPayload;
use jtui::ui;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::Value;

const CLOUD_ISSUE_JSON: &str = include_str!("fixtures/cloud/issue_detail.json");

fn render_to_string(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| ui::view(frame, app))
        .expect("draw succeeds");
    let buf = terminal.backend().buffer();
    let mut lines = Vec::with_capacity(usize::from(height));
    for y in 0..height {
        let mut row = String::new();
        for x in 0..width {
            row.push_str(buf[(x, y)].symbol());
        }
        lines.push(row.trim_end().to_string());
    }
    lines.join("\n")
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
    app.current_user = Some(User {
        id: if deployment.is_cloud() {
            "5b10ac8d82e05b22cc7d4ef5".to_string()
        } else {
            "minh".to_string()
        },
        display_name: "Minh Pham".to_string(),
        handle: Some("minh".to_string()),
        email: Some("minh@example.com".to_string()),
        active: true,
    });

    let root: Value = serde_json::from_str(CLOUD_ISSUE_JSON).expect("valid cloud fixture");
    let alice = User {
        id: "5b10ac8d82e05b22cc7d4ef6".to_string(),
        display_name: "Alice Nguyen".to_string(),
        handle: Some("alice".to_string()),
        email: Some("alice@example.com".to_string()),
        active: true,
    };
    let minh = app.current_user.clone().expect("current user");

    let attachments = vec![Attachment {
        id: "att-101".to_string(),
        filename: "screenshot.png".to_string(),
        mime_type: "image/png".to_string(),
        size_bytes: 253_952,
        content_url: "https://example-site.atlassian.net/rest/api/3/attachment/content/att-101"
            .to_string(),
        author: Some(alice.clone()),
        created: Some("2026-12-17T08:20:00.000+0700".to_string()),
    }];

    let issue = Issue {
        key: "PROJ-1042".to_string(),
        id: "10042".to_string(),
        summary: "Sửa lỗi hiển thị danh sách khi tên dài có dấu".to_string(),
        issue_type: "Bug".to_string(),
        status: "In Progress".to_string(),
        status_category: StatusCategory::InProgress,
        priority: Some("High".to_string()),
        assignee: Some(minh),
        reporter: Some(alice),
        updated: Some("2026-12-17T10:08:00.000+0700".to_string()),
        attachment_count: attachments.len(),
        image_count: 1,
        description: parse_adf(&root["fields"]["description"]),
        attachments,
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

fn type_str(app: &mut App, text: &str) -> Vec<Effect> {
    let mut all = Vec::new();
    for ch in text.chars() {
        let key = if ch == '\n' {
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
        } else {
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)
        };
        all.extend(update(app, Msg::Key(key)));
    }
    all
}

fn make_temp_upload_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "jtui-p1c-snap-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(dir.join("screenshots")).expect("create screenshots dir");
    fs::write(dir.join("screenshots/login-error.png"), vec![0_u8; 4096]).expect("write png 1");
    fs::write(dir.join("screenshots/login-mobile.png"), vec![0_u8; 8192]).expect("write png 2");
    fs::write(dir.join("trace.har"), vec![b'{', b'}']).expect("write har");
    dir
}

#[test]
fn attachments_tab_u_upload_path_completion_progress_toast_and_snapshots() {
    let temp_dir = make_temp_upload_dir();
    let mut app = build_detail_app(DeploymentType::Cloud);

    // Switch to Attachments tab (`3`).
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.tab == DetailTab::Attachments
    ));

    // Press `u` -> opens UploadAttachment overlay.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.overlay.as_ref(),
        Some(Overlay::UploadAttachment(_))
    ));

    // Anchor overlay to our temp directory for deterministic path completion & snapshot.
    app.overlay = Some(Overlay::UploadAttachment(Box::new(
        UploadAttachmentOverlay::with_base_dir(
            1,
            "PROJ-1042".to_string(),
            temp_dir.clone(),
            String::new(),
        ),
    )));

    // Type `scr` + Tab -> completes `screenshots/` and lists the two PNGs.
    type_str(&mut app, "scr");
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );

    // Pin displayed base_dir label for deterministic cross-platform snapshot output.
    if let Some(Overlay::UploadAttachment(u)) = app.overlay.as_mut() {
        u.base_dir = PathBuf::from("/workspace/demo-uploads");
    }
    let modal_rendered = render_to_string(&app, 140, 26);
    if let Some(Overlay::UploadAttachment(u)) = app.overlay.as_mut() {
        u.base_dir = temp_dir.clone();
    }
    assert!(modal_rendered.contains("Upload Attachment · PROJ-1042"));
    assert!(modal_rendered.contains("screenshots/"));
    assert!(modal_rendered.contains("login-error.png"));
    assert!(modal_rendered.contains("login-mobile.png"));
    assert!(modal_rendered.contains("[MODAL: UPLOAD · PROJ-1042]"));
    insta::assert_snapshot!("upload_attachment_modal_140x26", modal_rendered);

    // Ensure upload modal survives narrow/small terminal resizes without panicking.
    for (w, h) in [(24, 8), (40, 12), (80, 24)] {
        let _ = render_to_string(&app, w, h);
    }

    // Tab completes LCP `screenshots/login-`, Down + Tab chooses `screenshots/login-mobile.png`, Enter uploads.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );

    assert!(app.overlay.is_none());
    assert_eq!(app.active_uploads, 1);
    assert!(app.is_loading());
    assert!(
        app.toast_expires_at.is_none(),
        "progress toast stays visible while uploading"
    );

    let (upload_seq, upload_path, upload_name) = match effects.as_slice() {
        [
            Effect::UploadAttachment {
                seq,
                key,
                path,
                filename,
                source,
            },
        ] => {
            assert_eq!(key, "PROJ-1042");
            assert_eq!(*source, UploadSource::AttachmentTab);
            (*seq, path.clone(), filename.clone())
        }
        other => panic!("expected UploadAttachment effect, got {other:?}"),
    };
    assert_eq!(upload_name, "login-mobile.png");
    assert_eq!(upload_path, temp_dir.join("screenshots/login-mobile.png"));

    let progress_snap = render_to_string(&app, 140, 20);
    assert!(progress_snap.contains("Uploading login-mobile.png (8 KB) to PROJ-1042…"));
    insta::assert_snapshot!("upload_progress_toast_140x20", progress_snap);

    // Complete upload -> attachment added & selected, completion toast shown, FetchIssue emitted.
    let uploaded_att = Attachment {
        id: "att-204".to_string(),
        filename: "login-mobile.png".to_string(),
        mime_type: "image/png".to_string(),
        size_bytes: 8192,
        content_url: "https://example-site.atlassian.net/rest/api/3/attachment/content/att-204"
            .to_string(),
        author: app.current_user.clone(),
        created: Some("2026-12-17T10:20:00.000+0700".to_string()),
    };
    let done_effects = update(
        &mut app,
        Msg::AttachmentUploaded {
            seq: upload_seq,
            key: "PROJ-1042".to_string(),
            filename: upload_name,
            source: UploadSource::AttachmentTab,
            result: Ok(uploaded_att),
        },
    );
    assert_eq!(app.active_uploads, 0);
    assert!(app.toast_expires_at.is_some());
    assert!(matches!(
        app.toast.as_ref(),
        Some(t) if t.level == ToastLevel::Info && t.message.contains("Uploaded login-mobile.png (8 KB) to PROJ-1042")
    ));
    assert!(
        done_effects
            .iter()
            .any(|e| matches!(e, Effect::FetchIssue { key, .. } if key == "PROJ-1042"))
    );
    if let Screen::Detail(d) = app.active_screen() {
        let issue = d.issue.as_ref().expect("issue loaded");
        assert_eq!(issue.attachments.len(), 2);
        assert_eq!(d.attachment_selected, 1);
    } else {
        panic!("expected Detail screen");
    }
    assert_eq!(app.list.issues[0].attachment_count, 2);
    assert_eq!(app.list.issues[0].image_count, 2);

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn composer_ctrl_v_image_paste_works_for_cloud_dc_text_and_create_guard() {
    // 1. Jira Cloud: Ctrl+V clipboard image -> uploads PNG -> inserts Markdown image ref ->
    //    composes to clean ADF text reference `[Attachment: ...]` (documenting REST UUID limitation).
    let mut cloud_app = build_detail_app(DeploymentType::Cloud);
    update(
        &mut cloud_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE)),
    );
    if let Some(Overlay::Composer(c)) = cloud_app.overlay.as_mut() {
        c.detected_editor = "nvim".to_string();
    }
    type_str(&mut cloud_app, "Reproduced on staging:\n\n");

    let paste_effects = update(
        &mut cloud_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL)),
    );
    let composer_seq = match paste_effects.as_slice() {
        [Effect::ReadClipboardForComposer { seq, issue_key }] => {
            assert_eq!(issue_key, "PROJ-1042");
            *seq
        }
        other => panic!("expected ReadClipboardForComposer, got {other:?}"),
    };

    let upload_effects = update(
        &mut cloud_app,
        Msg::ComposerClipboardRead {
            seq: composer_seq,
            issue_key: "PROJ-1042".to_string(),
            result: Ok(ClipboardPayload::Image {
                temp_path: PathBuf::from("/tmp/jtui-paste-1/pasted-20261217-120758.png"),
                filename: "pasted-20261217-120758.png".to_string(),
                width: 640,
                height: 360,
                byte_len: 14_336,
            }),
        },
    );
    assert!(matches!(
        cloud_app.overlay.as_ref(),
        Some(Overlay::Composer(c)) if c.uploading_image
    ));
    let (upload_seq, source) = match upload_effects.as_slice() {
        [
            Effect::UploadAttachment {
                seq,
                key,
                filename,
                source,
                ..
            },
        ] => {
            assert_eq!(key, "PROJ-1042");
            assert_eq!(filename, "pasted-20261217-120758.png");
            assert_eq!(
                *source,
                UploadSource::Composer {
                    composer_seq,
                    delete_temp_after: true,
                }
            );
            (*seq, source.clone())
        }
        other => panic!("expected UploadAttachment from composer paste, got {other:?}"),
    };

    let uploaded = Attachment {
        id: "att-301".to_string(),
        filename: "pasted-20261217-120758.png".to_string(),
        mime_type: "image/png".to_string(),
        size_bytes: 14_336,
        content_url: "https://example-site.atlassian.net/rest/api/3/attachment/content/att-301"
            .to_string(),
        author: cloud_app.current_user.clone(),
        created: Some("2026-12-17T10:20:00.000+0700".to_string()),
    };
    update(
        &mut cloud_app,
        Msg::AttachmentUploaded {
            seq: upload_seq,
            key: "PROJ-1042".to_string(),
            filename: uploaded.filename.clone(),
            source,
            result: Ok(uploaded),
        },
    );

    if let Some(Overlay::Composer(c)) = cloud_app.overlay.as_ref() {
        assert!(!c.uploading_image);
        assert!(
            c.markdown_text()
                .contains("![pasted-20261217-120758.png](pasted-20261217-120758.png)")
        );
    } else {
        panic!("expected Composer overlay to remain open after paste");
    }
    assert!(matches!(
        cloud_app.toast.as_ref(),
        Some(t) if t.message.contains("Cloud REST lacks media UUID")
    ));

    // Toggle live ADF preview (`Ctrl+P`) and verify `[Attachment: `pasted-20261217-120758.png`]`.
    update(
        &mut cloud_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
    );
    let cloud_preview = render_to_string(&cloud_app, 140, 32);
    assert!(cloud_preview.contains("[Attachment: `pasted-20261217-120758.png`]"));
    insta::assert_snapshot!("composer_pasted_image_cloud_preview_140x32", cloud_preview);

    // Submit (`Ctrl+S`) -> verify ADF JSON body includes the text reference cleanly.
    let submit_effects = update(
        &mut cloud_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    match submit_effects.as_slice() {
        [Effect::AddComment { body, .. }] => {
            let serialized = body.payload.to_string();
            assert!(serialized.contains("[Attachment: "));
            assert!(serialized.contains("pasted-20261217-120758.png"));
        }
        other => panic!("expected AddComment on Cloud, got {other:?}"),
    }

    // 2. Jira Data Center: Ctrl+V clipboard image composes to native `!name.png|thumbnail!`.
    let mut dc_app = build_detail_app(DeploymentType::DataCenter);
    update(
        &mut dc_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE)),
    );
    let dc_paste = update(
        &mut dc_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL)),
    );
    let dc_seq = match dc_paste.as_slice() {
        [Effect::ReadClipboardForComposer { seq, .. }] => *seq,
        other => panic!("expected ReadClipboardForComposer on DC, got {other:?}"),
    };
    let dc_upload = update(
        &mut dc_app,
        Msg::ComposerClipboardRead {
            seq: dc_seq,
            issue_key: "PROJ-1042".to_string(),
            result: Ok(ClipboardPayload::Image {
                temp_path: PathBuf::from("/tmp/jtui-paste-2/pasted-20261217-120758.png"),
                filename: "pasted-20261217-120758.png".to_string(),
                width: 320,
                height: 240,
                byte_len: 5120,
            }),
        },
    );
    let (dc_up_seq, dc_source) = match dc_upload.as_slice() {
        [Effect::UploadAttachment { seq, source, .. }] => (*seq, source.clone()),
        other => panic!("expected UploadAttachment on DC, got {other:?}"),
    };
    let dc_user = dc_app.current_user.clone();
    update(
        &mut dc_app,
        Msg::AttachmentUploaded {
            seq: dc_up_seq,
            key: "PROJ-1042".to_string(),
            filename: "pasted-20261217-120758.png".to_string(),
            source: dc_source,
            result: Ok(Attachment {
                id: "dc-att-302".to_string(),
                filename: "pasted-20261217-120758.png".to_string(),
                mime_type: "image/png".to_string(),
                size_bytes: 5120,
                content_url: "/secure/attachment/dc-att-302/pasted-20261217-120758.png".to_string(),
                author: dc_user,
                created: None,
            }),
        },
    );
    assert!(matches!(
        dc_app.toast.as_ref(),
        Some(t) if t.message.contains("!pasted-20261217-120758.png|thumbnail!")
    ));
    let dc_submit = update(
        &mut dc_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    match dc_submit.as_slice() {
        [Effect::AddComment { body, .. }] => {
            assert_eq!(
                body.payload.as_str(),
                Some("!pasted-20261217-120758.png|thumbnail!")
            );
        }
        other => panic!("expected AddComment on DC, got {other:?}"),
    }

    // 3. Clipboard text fallback inserts directly without uploading.
    let mut text_app = build_detail_app(DeploymentType::Cloud);
    update(
        &mut text_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE)),
    );
    let text_paste = update(
        &mut text_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL)),
    );
    let t_seq = match text_paste.as_slice() {
        [Effect::ReadClipboardForComposer { seq, .. }] => *seq,
        other => panic!("expected ReadClipboardForComposer, got {other:?}"),
    };
    let no_upload = update(
        &mut text_app,
        Msg::ComposerClipboardRead {
            seq: t_seq,
            issue_key: "PROJ-1042".to_string(),
            result: Ok(ClipboardPayload::Text("line 1\nline 2".to_string())),
        },
    );
    assert!(no_upload.is_empty());
    if let Some(Overlay::Composer(c)) = text_app.overlay.as_ref() {
        assert_eq!(c.markdown_text(), "line 1\nline 2");
    }

    // 4. Create-issue description composer cleans up temp PNG instead of uploading without an issue key.
    let mut create_app = build_detail_app(DeploymentType::Cloud);
    let create_fx = update(
        &mut create_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)),
    );
    let create_seq = match create_fx.as_slice() {
        [Effect::FetchCreateIssueTypes { seq, .. }] => *seq,
        other => panic!("expected FetchCreateIssueTypes, got {other:?}"),
    };
    update(
        &mut create_app,
        Msg::CreateIssueTypesLoaded {
            seq: create_seq,
            project: "PROJ".to_string(),
            result: Ok(vec![IssueTypeMeta {
                id: "10001".to_string(),
                name: "Bug".to_string(),
                description: None,
                subtask: false,
            }]),
        },
    );
    update(
        &mut create_app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    update(
        &mut create_app,
        Msg::CreateMetaLoaded {
            seq: create_seq,
            project: "PROJ".to_string(),
            issue_type_id: "10001".to_string(),
            result: Ok(vec![
                jtui::domain::FieldMeta {
                    key: "summary".to_string(),
                    name: "Summary".to_string(),
                    required: true,
                    schema_type: "string".to_string(),
                    schema_system: Some("summary".to_string()),
                    ..jtui::domain::FieldMeta::default()
                },
                jtui::domain::FieldMeta {
                    key: "description".to_string(),
                    name: "Description".to_string(),
                    required: false,
                    schema_type: "string".to_string(),
                    schema_system: Some("description".to_string()),
                    ..jtui::domain::FieldMeta::default()
                },
            ]),
        },
    );
    // Ctrl+E opens embedded description composer.
    update(
        &mut create_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL)),
    );
    let desc_paste = update(
        &mut create_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL)),
    );
    let desc_seq = match desc_paste.as_slice() {
        [Effect::ReadClipboardForComposer { seq, .. }] => *seq,
        other => panic!("expected ReadClipboardForComposer in description composer, got {other:?}"),
    };
    let guard_fx = update(
        &mut create_app,
        Msg::ComposerClipboardRead {
            seq: desc_seq,
            issue_key: "PROJ".to_string(),
            result: Ok(ClipboardPayload::Image {
                temp_path: PathBuf::from("/tmp/jtui-paste-guard/pasted.png"),
                filename: "pasted.png".to_string(),
                width: 100,
                height: 100,
                byte_len: 1024,
            }),
        },
    );
    assert!(matches!(
        guard_fx.as_slice(),
        [Effect::CleanupTempFile { path }] if path.ends_with("pasted.png")
    ));
    assert!(matches!(
        create_app.toast.as_ref(),
        Some(t) if t.message.contains("Create the issue first")
    ));
}

#[test]
fn palette_upload_command_opens_modal_and_uploads_direct_file() {
    let temp_dir = make_temp_upload_dir();
    let trace_path = temp_dir.join("trace.har");
    let mut app = build_detail_app(DeploymentType::Cloud);

    // `:upload` with no path opens UploadAttachment modal.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "upload");
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.overlay.as_ref(),
        Some(Overlay::UploadAttachment(_))
    ));
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );

    // `:upload <existing-file>` uploads directly with progress toast.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, &format!("upload {}", trace_path.display()));
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());
    assert_eq!(app.active_uploads, 1);
    assert!(matches!(
        effects.as_slice(),
        [Effect::UploadAttachment { key, filename, .. }] if key == "PROJ-1042" && filename == "trace.har"
    ));

    let _ = fs::remove_dir_all(&temp_dir);
}
