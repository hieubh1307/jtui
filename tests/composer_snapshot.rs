//! TEA comment composer workflow tests and TestBackend snapshots.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, ComposerMode, DetailTab, Effect, MENTION_SEARCH_FIELD_KEY, Msg, Overlay, Screen,
    ToastLevel, update,
};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::doc::adf::parse_adf;
use jtui::doc::compose::markdown_to_adf;
use jtui::domain::{
    Comment, DeploymentType, Issue, SearchPage, StatusCategory, User, parse_jira_timestamp_unix,
};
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
        id: "5b10ac8d82e05b22cc7d4ef5".to_string(),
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
    let lan = User {
        id: "5b10ac8d82e05b22cc7d4ef7".to_string(),
        display_name: "Lan Tran".to_string(),
        handle: Some("lan".to_string()),
        email: Some("lan@example.com".to_string()),
        active: true,
    };
    let minh = app.current_user.clone().expect("current user");

    let comments: Vec<Comment> = root["fields"]["comment"]["comments"]
        .as_array()
        .expect("comments")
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
        comment_count: comments.len(),
        description: parse_adf(&root["fields"]["description"]),
        comments,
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

fn sample_mention_candidates() -> Vec<User> {
    vec![
        User {
            id: "5b10ac8d82e05b22cc7d4ef7".to_string(),
            display_name: "Lan Tran".to_string(),
            handle: Some("lan".to_string()),
            email: Some("lan@example.com".to_string()),
            active: true,
        },
        User {
            id: "5b10ac8d82e05b22cc7d4ef6".to_string(),
            display_name: "Alice Nguyen".to_string(),
            handle: Some("alice".to_string()),
            email: Some("alice@example.com".to_string()),
            active: true,
        },
        User {
            id: "5b10ac8d82e05b22cc7d4ef8".to_string(),
            display_name: "Bob Wilson".to_string(),
            handle: Some("bob".to_string()),
            email: Some("bob@example.com".to_string()),
            active: true,
        },
    ]
}

#[test]
fn composer_b4_write_mention_preview_dirty_confirm_and_submit() {
    let mut app = build_detail_app(DeploymentType::Cloud);

    // Press `c` from Overview -> switches to Comments tab and opens Composer overlay.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.tab == DetailTab::Comments
    ));
    if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
        // Pin detected editor for deterministic snapshot output.
        c.detected_editor = "nvim".to_string();
    } else {
        panic!("expected Composer overlay");
    }

    // Type B4 markdown draft ending in `@l`.
    let effects = type_str(
        &mut app,
        "### Staging Verification\n- Verified `Sửa lỗi hiển thị danh sách` on Chrome 131 & iOS Safari 18\n- Pinging @l",
    );

    // Verify debounced mention search effect was emitted for `@l`.
    let mention_seq = effects
        .iter()
        .rev()
        .find_map(|e| match e {
            Effect::SearchAssignableUsers {
                field_key,
                issue_key,
                query,
                seq,
                debounce_ms,
            } if field_key == MENTION_SEARCH_FIELD_KEY => {
                assert_eq!(issue_key, "PROJ-1042");
                assert_eq!(query, "l");
                assert_eq!(*debounce_ms, 300);
                Some(*seq)
            }
            _ => None,
        })
        .expect("debounced mention search effect");

    // Feed assignable users response into mention popup.
    update(
        &mut app,
        Msg::AssignableUsersLoaded {
            field_key: MENTION_SEARCH_FIELD_KEY.to_string(),
            seq: mention_seq,
            result: Ok(sample_mention_candidates()),
        },
    );

    // Snapshot B4 screen with mention popup + $EDITOR workflow card.
    let write_with_mention = render_to_string(&app, 140, 36);
    assert!(write_with_mention.contains("Compose Comment · PROJ-1042"));
    assert!(write_with_mention.contains("Mention User"));
    assert!(write_with_mention.contains("$EDITOR Workflow (Ctrl+E)"));
    assert!(write_with_mention.contains("[PAGE: COMMENTS · COMPOSE]"));
    insta::assert_snapshot!("composer_b4_mention_140x36", write_with_mention);

    // Press Enter to insert `@[Lan Tran](5b10ac8d82e05b22cc7d4ef7) `.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    type_str(&mut app, "for final QA sign-off.");
    if let Some(Overlay::Composer(c)) = app.overlay.as_ref() {
        assert!(c.mention.is_none());
        assert!(
            c.markdown_text()
                .contains("@[Lan Tran](5b10ac8d82e05b22cc7d4ef7) for final QA sign-off.")
        );
    }

    // Toggle live ADF preview with `Ctrl+P` and snapshot it.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
    );
    assert!(matches!(
        app.overlay.as_ref(),
        Some(Overlay::Composer(c)) if c.mode == ComposerMode::Preview
    ));
    let preview_snap = render_to_string(&app, 140, 36);
    assert!(preview_snap.contains("● Preview (ADF)"));
    assert!(preview_snap.contains("@Lan Tran"));
    insta::assert_snapshot!("composer_b4_preview_adf_140x36", preview_snap);

    // Press Esc while dirty -> opens Discard Comment Draft confirmation dialog.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    let confirm_snap = render_to_string(&app, 140, 36);
    assert!(confirm_snap.contains("Discard Comment Draft?"));
    insta::assert_snapshot!("composer_discard_confirm_140x36", confirm_snap);

    // Press `n` to keep editing, then `Ctrl+E` to verify external editor effect.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)),
    );
    let editor_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL)),
    );
    assert!(matches!(
        editor_effects.as_slice(),
        [Effect::OpenExternalEditor { issue_key, .. }] if issue_key == "PROJ-1042"
    ));

    // Submit with `Ctrl+S` -> emits Effect::AddComment with composed ADF payload.
    let submit_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    let (seq, body) = match submit_effects.as_slice() {
        [Effect::AddComment { seq, key, body }] => {
            assert_eq!(key, "PROJ-1042");
            assert_eq!(body.payload["type"], "doc");
            (*seq, body.clone())
        }
        other => panic!("expected AddComment effect, got {other:?}"),
    };

    // Complete submission -> closes overlay, updates Detail comments, shows toast.
    let created = Comment {
        id: "c-999".to_string(),
        author: app.current_user.clone(),
        body: parse_adf(&markdown_to_adf(&body.markdown)),
        raw_body: Some(markdown_to_adf(&body.markdown)),
        created: Some("2026-12-17T10:19:30.000+0700".to_string()),
        updated: None,
    };
    let post_effects = update(
        &mut app,
        Msg::CommentSubmitted {
            seq,
            key: "PROJ-1042".to_string(),
            is_edit: false,
            result: Ok(created),
        },
    );
    assert!(app.overlay.is_none());
    assert!(matches!(
        app.toast.as_ref(),
        Some(t) if t.level == ToastLevel::Info && t.message.contains("Posted comment on PROJ-1042")
    ));
    assert!(matches!(
        post_effects.as_slice(),
        [Effect::FetchIssue { key, .. }] if key == "PROJ-1042"
    ));
    if let Screen::Detail(d) = app.active_screen() {
        assert_eq!(d.effective_comment_count(), 4);
        assert!(d.effective_comments().iter().any(|c| c.id == "c-999"));
    }
}

#[test]
fn own_comment_edit_and_delete_flows() {
    let mut app = build_detail_app(DeploymentType::Cloud);
    // Switch to Comments tab (`2`).
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
    );

    // Press `e` to edit Minh's latest comment (`c-203` in cloud/issue_detail.json) -> fetches fresh comment.
    let fetch_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    let (edit_seq, edit_cid) = match fetch_effects.as_slice() {
        [
            Effect::FetchComment {
                seq,
                key,
                comment_id,
            },
        ] => {
            assert_eq!(key, "PROJ-1042");
            (*seq, comment_id.clone())
        }
        other => panic!("expected FetchComment effect, got {other:?}"),
    };
    let root: Value = serde_json::from_str(CLOUD_ISSUE_JSON).expect("valid cloud fixture");
    let raw_body = root["fields"]["comment"]["comments"][2]["body"].clone();
    let author = app.current_user.clone();
    update(
        &mut app,
        Msg::CommentLoaded {
            seq: edit_seq,
            key: "PROJ-1042".to_string(),
            comment_id: edit_cid.clone(),
            result: Ok(Comment {
                id: edit_cid,
                author,
                body: parse_adf(&raw_body),
                raw_body: Some(raw_body),
                created: Some("2026-12-17T10:08:00.000+0700".to_string()),
                updated: None,
            }),
        },
    );
    assert!(matches!(
        app.overlay.as_ref(),
        Some(Overlay::Composer(c)) if c.is_edit() && !c.loading_source && !c.markdown_text().is_empty()
    ));

    // Close without changes (`Esc` closes immediately when clean).
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());

    // Press `d` to delete latest own comment -> opens Confirm overlay.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)),
    );
    assert!(matches!(app.overlay.as_ref(), Some(Overlay::Confirm(_))));

    // Confirm with `y` -> emits Effect::DeleteComment.
    let del_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());
    let deleted_id = match del_effects.as_slice() {
        [Effect::DeleteComment { key, comment_id }] => {
            assert_eq!(key, "PROJ-1042");
            comment_id.clone()
        }
        other => panic!("expected DeleteComment effect, got {other:?}"),
    };

    update(
        &mut app,
        Msg::CommentDeleted {
            key: "PROJ-1042".to_string(),
            comment_id: deleted_id.clone(),
            result: Ok(()),
        },
    );
    if let Screen::Detail(d) = app.active_screen() {
        assert!(!d.effective_comments().iter().any(|c| c.id == deleted_id));
        assert_eq!(d.effective_comment_count(), 2);
    }
}

#[cfg(unix)]
#[test]
fn external_editor_helper_round_trips_temp_markdown_file() {
    use jtui::app::runtime::edit_markdown_with_command;

    let edited = edit_markdown_with_command(
        "/bin/sh -c 'printf \"\\n- Added from editor\" >> \"$1\"' _",
        "PROJ-1042",
        42,
        "Initial line",
    )
    .expect("helper script should edit temp markdown file");
    assert_eq!(edited, "Initial line\n- Added from editor");
}
