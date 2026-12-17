//! Comprehensive tests for FIX2: lossless Cloud ADF & DC wiki editing (descriptions and comments),
//! server conflict detection, PUT failure preservation, form textarea cursor/scrolling, custom field
//! and duedate prefill via wiremock, and 80x24 / 140x36 description editor snapshots.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, ComposerMode, ComposerTarget, DetailTab, EditFieldStep, Effect, MENTION_SEARCH_FIELD_KEY,
    Msg, Overlay, ToastLevel, update,
};
use jtui::backend::cloud::CloudBackend;
use jtui::backend::dc::DcBackend;
use jtui::backend::http::{AuthScheme, HttpClient, HttpClientConfig};
use jtui::backend::{BackendError, JiraBackend};
use jtui::config::{Config, ProfileConfig, SavedFilter, SecretString};
use jtui::doc::adf::parse_adf;
use jtui::doc::lossless::{PlaceholderKind, RichTextEditSession, SavePlan};
use jtui::doc::wiki::parse_wiki;
use jtui::domain::{
    Comment, DeploymentType, FieldMeta, Issue, SearchPage, StatusCategory, User,
    parse_jira_timestamp_unix,
};
use jtui::ui;
use jtui::ui::form::{FieldControl, FormField, FormState, FormSubmitError};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Modifier;
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CLOUD_ISSUE_JSON: &str = include_str!("fixtures/cloud/issue_detail.json");
const DC_ISSUE_JSON: &str = include_str!("fixtures/dc/issue_detail.json");
const CLOUD_EDITMETA_JSON: &str = include_str!("fixtures/cloud/editmeta.json");
const DC_EDITMETA_JSON: &str = include_str!("fixtures/dc/editmeta.json");

fn render_frame(app: &App, width: u16, height: u16) -> (String, bool) {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test backend initializes");
    terminal
        .draw(|frame| ui::view(frame, app))
        .expect("draw succeeds");
    let buf = terminal.backend().buffer();
    let mut lines = Vec::with_capacity(usize::from(height));
    let mut found_reversed_cursor = false;
    for y in 0..height {
        let mut row = String::new();
        let mut x = 0_u16;
        while x < width {
            let cell = &buf[(x, y)];
            if cell.modifier.contains(Modifier::REVERSED) {
                found_reversed_cursor = true;
            }
            let sym = cell.symbol();
            row.push_str(sym);
            let w = UnicodeWidthStr::width(sym).max(1) as u16;
            x = x.saturating_add(w);
        }
        lines.push(row.trim_end().to_string());
    }
    (lines.join("\n"), found_reversed_cursor)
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

fn build_app_with_fixture(deployment: DeploymentType, open_detail: bool) -> App {
    let profile = ProfileConfig {
        base_url: if deployment.is_cloud() {
            "https://example-site.atlassian.net".to_string()
        } else {
            "https://jira.example.internal".to_string()
        },
        default_project: Some("PROJ".to_string()),
        filters: vec![SavedFilter {
            name: "Current sprint".to_string(),
            jql: "project = PROJ ORDER BY updated DESC".to_string(),
        }],
        ..ProfileConfig::default()
    };

    let mut app = App::new(Config::default(), "work".to_string(), &profile, deployment);
    app.now_unix_secs =
        parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("fixed clock");

    let (issue, me) = if deployment.is_cloud() {
        let root: Value = serde_json::from_str(CLOUD_ISSUE_JSON).expect("cloud fixture");
        let minh = User {
            id: "5b10ac8d82e05b22cc7d4ef5".to_string(),
            display_name: "Minh Pham".to_string(),
            handle: Some("minh".to_string()),
            email: Some("minh@example.com".to_string()),
            active: true,
        };
        let alice = User {
            id: "5b10a2844c20165700ede21g".to_string(),
            display_name: "Alice Nguyen".to_string(),
            handle: Some("alice".to_string()),
            email: Some("alice@example.com".to_string()),
            active: true,
        };
        let comments: Vec<Comment> = root["fields"]["comment"]["comments"]
            .as_array()
            .expect("comments")
            .iter()
            .map(|raw| Comment {
                id: raw["id"].as_str().unwrap_or_default().to_string(),
                author: Some(User {
                    id: raw["author"]["accountId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    display_name: raw["author"]["displayName"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    handle: None,
                    email: raw["author"]["emailAddress"]
                        .as_str()
                        .map(ToString::to_string),
                    active: true,
                }),
                body: parse_adf(&raw["body"]),
                raw_body: Some(raw["body"].clone()),
                created: raw["created"].as_str().map(ToString::to_string),
                updated: None,
            })
            .collect();
        let issue = Issue {
            key: "PROJ-1042".to_string(),
            id: "10042".to_string(),
            summary: root["fields"]["summary"].as_str().unwrap().to_string(),
            issue_type: "Bug".to_string(),
            status: "In Progress".to_string(),
            status_category: StatusCategory::InProgress,
            priority: Some("High".to_string()),
            assignee: Some(minh.clone()),
            reporter: Some(alice),
            updated: Some("2026-12-17T10:08:00.000+0700".to_string()),
            comment_count: comments.len(),
            description: parse_adf(&root["fields"]["description"]),
            raw_description: Some(root["fields"]["description"].clone()),
            comments,
            ..Issue::default()
        };
        (issue, minh)
    } else {
        let root: Value = serde_json::from_str(DC_ISSUE_JSON).expect("dc fixture");
        let bob = User {
            id: "bob".to_string(),
            display_name: "Bob Wilson".to_string(),
            handle: Some("bob".to_string()),
            email: Some("bob@example.com".to_string()),
            active: true,
        };
        let comments: Vec<Comment> = root["fields"]["comment"]["comments"]
            .as_array()
            .expect("dc comments")
            .iter()
            .map(|raw| Comment {
                id: raw["id"].as_str().unwrap_or_default().to_string(),
                author: Some(User {
                    id: raw["author"]["name"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    display_name: raw["author"]["displayName"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    handle: raw["author"]["name"].as_str().map(ToString::to_string),
                    email: None,
                    active: true,
                }),
                body: parse_wiki(raw["body"].as_str().unwrap_or_default()),
                raw_body: Some(raw["body"].clone()),
                created: raw["created"].as_str().map(ToString::to_string),
                updated: None,
            })
            .collect();
        let issue = Issue {
            key: "PROJ-1039".to_string(),
            id: "20039".to_string(),
            summary: root["fields"]["summary"].as_str().unwrap().to_string(),
            issue_type: "Bug".to_string(),
            status: "In Progress".to_string(),
            status_category: StatusCategory::InProgress,
            priority: Some("High".to_string()),
            assignee: Some(bob.clone()),
            updated: Some("2026-12-17T08:20:00.000+0700".to_string()),
            comment_count: comments.len(),
            description: parse_wiki(root["fields"]["description"].as_str().unwrap_or_default()),
            raw_description: Some(root["fields"]["description"].clone()),
            comments,
            ..Issue::default()
        };
        (issue, bob)
    };

    app.current_user = Some(me);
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
    if open_detail {
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
    }
    app
}

fn backend_error_to_form(err: BackendError) -> FormSubmitError {
    match err {
        BackendError::JiraValidation {
            error_messages,
            field_errors,
            ..
        } => FormSubmitError {
            messages: error_messages,
            field_errors,
        },
        other => FormSubmitError::general(other.to_string()),
    }
}

/// Executes TEA effects against a real `JiraBackend` (backed by `wiremock`) and feeds resulting
/// `Msg`s back into `update(&mut app, msg)` until no further backend effects remain.
async fn pump_effects(app: &mut App, backend: &Arc<dyn JiraBackend>, initial: Vec<Effect>) {
    let mut queue = initial;
    while !queue.is_empty() {
        let mut next = Vec::new();
        for effect in queue {
            let msg = match effect {
                Effect::FetchEditMeta { seq, key } => {
                    let result = backend.edit_meta(&key).await.map_err(|e| e.to_string());
                    Some(Msg::EditMetaLoaded { seq, key, result })
                }
                Effect::FetchIssueField {
                    seq,
                    key,
                    field_key,
                } => {
                    let result = backend
                        .issue_fields(&key, &[field_key.as_str()])
                        .await
                        .map(|mut map| map.remove(&field_key).unwrap_or(Value::Null))
                        .map_err(|e| e.to_string());
                    Some(Msg::IssueFieldLoaded {
                        seq,
                        key,
                        field_key,
                        result,
                    })
                }
                Effect::FetchComment {
                    seq,
                    key,
                    comment_id,
                } => {
                    let result = backend
                        .comment(&key, &comment_id)
                        .await
                        .map_err(|e| e.to_string());
                    Some(Msg::CommentLoaded {
                        seq,
                        key,
                        comment_id,
                        result,
                    })
                }
                Effect::CheckDescriptionBeforeSave { seq, key } => {
                    let result = backend
                        .issue_fields(&key, &["description"])
                        .await
                        .map(|mut map| map.remove("description").unwrap_or(Value::Null))
                        .map_err(|e| e.to_string());
                    Some(Msg::DescriptionCheckedBeforeSave { seq, key, result })
                }
                Effect::CheckCommentBeforeSave {
                    seq,
                    key,
                    comment_id,
                } => {
                    let result = backend
                        .comment(&key, &comment_id)
                        .await
                        .map_err(|e| e.to_string());
                    Some(Msg::CommentCheckedBeforeSave {
                        seq,
                        key,
                        comment_id,
                        result,
                    })
                }
                Effect::EditIssue {
                    seq,
                    key,
                    field_label,
                    fields,
                } => {
                    let result = backend
                        .edit(&key, &fields)
                        .await
                        .map_err(backend_error_to_form);
                    Some(Msg::IssueEdited {
                        seq,
                        key,
                        field_label,
                        result,
                    })
                }
                Effect::UpdateComment {
                    seq,
                    key,
                    comment_id,
                    body,
                } => {
                    let result = backend
                        .update_comment(&key, &comment_id, &body)
                        .await
                        .map_err(|e| e.to_string());
                    Some(Msg::CommentSubmitted {
                        seq,
                        key,
                        is_edit: true,
                        result,
                    })
                }
                // Stop after refresh/non-edit background effects so tests control mock expectations.
                _ => None,
            };
            if let Some(m) = msg {
                next.extend(update(app, m));
            }
        }
        queue = next;
    }
}

fn make_cloud_backend(uri: &str) -> Arc<dyn JiraBackend> {
    let http = HttpClient::new(HttpClientConfig::new(
        uri.to_string(),
        AuthScheme::Basic {
            username: "minh@example.com".to_string(),
            secret: SecretString::new("fake-token"),
        },
    ))
    .expect("http client");
    Arc::new(CloudBackend::new(http))
}

fn make_dc_backend(uri: &str) -> Arc<dyn JiraBackend> {
    let http = HttpClient::new(HttpClientConfig::new(
        uri.to_string(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-pat"),
        },
    ))
    .expect("http client");
    Arc::new(DcBackend::new(http, DeploymentType::DataCenter))
}

#[tokio::test]
async fn cloud_description_round_trip_wiremock_unchanged_append_edit_move_delete_lookalike() {
    let server = MockServer::start().await;
    let backend = make_cloud_backend(&server.uri());
    let orig_fixture: Value = serde_json::from_str(CLOUD_ISSUE_JSON).expect("cloud fixture");
    let orig_desc = orig_fixture["fields"]["description"].clone();
    let orig_blocks = orig_desc["content"].as_array().unwrap().clone();

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/editmeta"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_EDITMETA_JSON, "application/json"),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .and(query_param("fields", "description"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "10042",
            "key": "PROJ-1042",
            "fields": { "description": orig_desc }
        })))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    // 1. Open from List via `:edit description` -> no change + Ctrl+S -> 0 PUT requests!
    let mut app = build_app_with_fixture(DeploymentType::Cloud, false);
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "edit description");
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;

    // Verify full composer opened with cursor at top (0, 0).
    match app.overlay.as_ref() {
        Some(Overlay::Composer(c)) => {
            assert_eq!(c.target, ComposerTarget::EditDescription);
            assert_eq!(c.textarea.cursor(), ratatui_textarea::DataCursor(0, 0));
            assert!(c.lossless.is_some());
        }
        other => panic!("expected EditDescription composer, got {other:?}"),
    }

    // Press Ctrl+S without editing -> closes without sending any PUT!
    let noop_eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(noop_eff.is_empty());
    assert!(app.overlay.is_none());
    let put_reqs: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(put_reqs.len(), 0, "unchanged edit must not send a PUT");

    // 2. Open from Detail via `e` -> Description -> append one word to paragraph 1 -> ONLY that paragraph differs!
    let mut app = build_app_with_fixture(DeploymentType::Cloud, true);
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;
    type_str(&mut app, "description");
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;

    if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
        let updated = c
            .markdown_text()
            .replace("Root Cause & Repro ", "Root Cause & Repro ZZZ ")
            .replace("Target milestone: ", "Target Q4 milestone: ")
            .replace(" — cc ", " — ping ");
        c.replace_text(updated);
    }
    let save_eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    pump_effects(&mut app, &backend, save_eff).await;
    assert!(app.overlay.is_none());

    let put_reqs: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(put_reqs.len(), 1);
    let sent: Value = serde_json::from_slice(&put_reqs[0].body).expect("put json");
    let sent_blocks = sent["fields"]["description"]["content"]
        .as_array()
        .expect("saved blocks");
    assert_eq!(sent_blocks.len(), orig_blocks.len());
    // Untouched blocks (3..10: codeBlock, table, panel, blockquote, rule, mediaSingle, customEmbeddedDiagram) byte-for-byte equal!
    for idx in 3..orig_blocks.len() {
        assert_eq!(sent_blocks[idx], orig_blocks[idx]);
    }
    // Emoji, date, status, mentions preserved verbatim!
    assert_eq!(sent_blocks[0]["content"][1], orig_blocks[0]["content"][1]);
    assert_eq!(sent_blocks[1]["content"][5], orig_blocks[1]["content"][5]);
    assert_eq!(sent_blocks[1]["content"][7], orig_blocks[1]["content"][7]);

    // 3. Append one word at the end of a paragraph -> ONLY that paragraph differs, all other nodes byte-for-byte equal!
    let mut app = build_app_with_fixture(DeploymentType::Cloud, true);
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;
    type_str(&mut app, "description");
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;
    if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
        let updated = c.markdown_text().replace(
            "Every table cell must honour min-width: 0 inside flex rows.",
            "Every table cell must honour min-width: 0 inside flex rows. Verified.",
        );
        c.replace_text(updated);
    }
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    pump_effects(&mut app, &backend, eff).await;
    let put_reqs: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(put_reqs.len(), 2);
    let sent2: Value = serde_json::from_slice(&put_reqs[1].body).expect("put json");
    let sent2_blocks = sent2["fields"]["description"]["content"]
        .as_array()
        .unwrap();
    assert_eq!(sent2_blocks.len(), orig_blocks.len());
    for idx in 0..orig_blocks.len() {
        if idx == 6 {
            assert_ne!(sent2_blocks[idx], orig_blocks[idx]);
        } else {
            assert_eq!(
                sent2_blocks[idx], orig_blocks[idx],
                "only blockquote (idx 6) may differ; block {idx} changed unexpectedly"
            );
        }
    }

    // 4. Move placeholder + delete another -> confirmation modal naming removed item -> cancel then confirm!
    let mut app = build_app_with_fixture(DeploymentType::Cloud, true);
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;
    type_str(&mut app, "description");
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;

    let (table_tok, img_tok) = match app.overlay.as_ref() {
        Some(Overlay::Composer(c)) => {
            let s = c.lossless.as_ref().unwrap();
            let t = s
                .placeholders()
                .into_iter()
                .find(|p| p.kind == PlaceholderKind::Table)
                .unwrap()
                .token
                .clone();
            let i = s
                .placeholders()
                .into_iter()
                .find(|p| p.kind == PlaceholderKind::Image)
                .unwrap()
                .token
                .clone();
            (t, i)
        }
        _ => panic!("expected composer"),
    };

    if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
        // Move table to top, delete image, and append a user-typed look-alike token.
        let mut text = c.markdown_text();
        text = text.replace(&format!("\n\n{table_tok}"), "");
        text = text.replace(&format!("\n\n{img_tok}"), "");
        text = format!("{table_tok}\n\n{text}\n\nUser typed {{{{panel#99: fake}}}}");
        c.replace_text(text);
    }

    // First Ctrl+S -> opens delete confirmation modal (no PUT yet!).
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(eff.is_empty());
    match app.overlay.as_ref() {
        Some(Overlay::Composer(c)) => {
            let confirm = c.confirm_delete.as_ref().expect("confirm_delete modal");
            assert_eq!(confirm.summary, "removes 1 image");
        }
        _ => panic!("expected composer"),
    }
    let (rendered_confirm, _) = render_frame(&app, 100, 26);
    assert!(rendered_confirm.contains("removes 1 image"));

    // Press `n` -> cancels confirmation and keeps draft open.
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.overlay.as_ref(),
        Some(Overlay::Composer(c)) if c.confirm_delete.is_none()
    ));

    // Press Ctrl+S again, then `y` -> confirms and sends PUT!
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    let confirm_eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, confirm_eff).await;
    assert!(app.overlay.is_none());

    let put_reqs: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(put_reqs.len(), 3);
    let sent3: Value = serde_json::from_slice(&put_reqs[2].body).expect("put json");
    let sent3_blocks = sent3["fields"]["description"]["content"]
        .as_array()
        .unwrap();
    // Moved table is now first block verbatim.
    assert_eq!(sent3_blocks[0], orig_blocks[4]);
    // Look-alike token typed by user is preserved as literal text!
    assert_eq!(
        sent3_blocks.last().unwrap(),
        &json!({
            "type": "paragraph",
            "content": [{ "type": "text", "text": "User typed {{panel#99: fake}}" }]
        })
    );
}

#[tokio::test]
async fn dc_description_and_comment_edit_raw_wiki_without_markdown_conversion() {
    let server = MockServer::start().await;
    let backend = make_dc_backend(&server.uri());
    let dc_fixture: Value = serde_json::from_str(DC_ISSUE_JSON).expect("dc fixture");
    let orig_wiki = dc_fixture["fields"]["description"]
        .as_str()
        .unwrap()
        .to_string();
    let orig_comment = dc_fixture["fields"]["comment"]["comments"][1].clone();

    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/PROJ-1039/editmeta"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(DC_EDITMETA_JSON, "application/json"))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/PROJ-1039"))
        .and(query_param("fields", "description"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "20039",
            "key": "PROJ-1039",
            "fields": { "description": orig_wiki }
        })))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/rest/api/2/issue/PROJ-1039"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/PROJ-1039/comment/dc-c-2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&orig_comment))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/rest/api/2/issue/PROJ-1039/comment/dc-c-2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "dc-c-2",
            "author": orig_comment["author"],
            "created": orig_comment["created"],
            "body": "Patched and load-tested at 500 req/s.\n!queue-timeline.png|thumbnail!\nVerified."
        })))
        .mount(&server)
        .await;

    // 1. DC Description edit -> raw wiki, no change = no PUT; append = exact raw wiki!
    let mut app = build_app_with_fixture(DeploymentType::DataCenter, true);
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;
    type_str(&mut app, "description");
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;

    if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
        assert!(c.is_raw_wiki());
        assert_eq!(c.markdown_text(), orig_wiki);
        // Preview in raw wiki mode renders real Jira wiki without Markdown mangling.
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
        );
        let (preview_out, _) = render_frame(&app, 120, 30);
        assert!(preview_out.contains("Preview (Wiki)"));
        assert!(preview_out.contains("Rollout Checklist"));
        // Toggle back to Write mode and append one line.
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
        );
    }

    if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
        let next = format!("{}\n\nVerified on staging.", c.markdown_text());
        c.replace_text(next);
    }
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    pump_effects(&mut app, &backend, eff).await;
    assert!(app.overlay.is_none());

    let put_desc: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method == "PUT" && r.url.path() == "/rest/api/2/issue/PROJ-1039")
        .collect();
    assert_eq!(put_desc.len(), 1);
    let sent_desc: Value = serde_json::from_slice(&put_desc[0].body).unwrap();
    assert_eq!(
        sent_desc["fields"]["description"],
        Value::String(format!("{orig_wiki}\n\nVerified on staging."))
    );

    // 2. DC Own Comment edit on Comments tab -> edits raw wiki directly!
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
    );
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;
    if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
        assert!(c.is_raw_wiki());
        assert_eq!(
            c.markdown_text(),
            "Patched and load-tested at 500 req/s.\n!queue-timeline.png|thumbnail!"
        );
        // Mentions in DC raw wiki mode insert `[~username] ` directly.
        let next = format!("{}\nVerified.", c.markdown_text());
        c.replace_text(next);
    }
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    pump_effects(&mut app, &backend, eff).await;
    assert!(app.overlay.is_none());

    let put_comment: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method == "PUT" && r.url.path().ends_with("/comment/dc-c-2"))
        .collect();
    assert_eq!(put_comment.len(), 1);
    let sent_c: Value = serde_json::from_slice(&put_comment[0].body).unwrap();
    assert_eq!(
        sent_c["body"],
        Value::String(
            "Patched and load-tested at 500 req/s.\n!queue-timeline.png|thumbnail!\nVerified."
                .to_string()
        )
    );
}

#[tokio::test]
async fn server_conflict_and_put_failure_keep_draft_intact_for_description_and_comment() {
    // --- 1. Description server conflict ---
    let server = MockServer::start().await;
    let backend = make_cloud_backend(&server.uri());
    let orig_fixture: Value = serde_json::from_str(CLOUD_ISSUE_JSON).unwrap();
    let orig_desc = orig_fixture["fields"]["description"].clone();
    let mutated_server_desc = json!({
        "type": "doc",
        "version": 1,
        "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Changed by Bob on server" }] }]
    });

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/editmeta"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_EDITMETA_JSON, "application/json"),
        )
        .mount(&server)
        .await;

    // First GET returns orig_desc; second GET (pre-save check) returns mutated_server_desc!
    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .and(query_param("fields", "description"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "10042",
            "key": "PROJ-1042",
            "fields": { "description": orig_desc }
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .and(query_param("fields", "description"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "10042",
            "key": "PROJ-1042",
            "fields": { "description": mutated_server_desc }
        })))
        .mount(&server)
        .await;

    let mut app = build_app_with_fixture(DeploymentType::Cloud, true);
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;
    type_str(&mut app, "description");
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;

    let draft_with_edit = match app.overlay.as_mut() {
        Some(Overlay::Composer(c)) => {
            let edited = format!("{}\n\nMy important local draft", c.markdown_text());
            c.replace_text(edited.clone());
            edited
        }
        _ => panic!("expected composer"),
    };

    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    pump_effects(&mut app, &backend, eff).await;

    // Conflict detected -> NO PUT sent, draft kept open and intact, user told!
    let puts: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(puts.len(), 0, "must not overwrite on server conflict");
    match app.overlay.as_ref() {
        Some(Overlay::Composer(c)) => {
            assert!(c.server_conflict);
            assert!(!c.submitting);
            assert_eq!(c.markdown_text(), draft_with_edit);
            assert!(c.error.as_deref().unwrap_or("").contains("changed on Jira"));
        }
        other => panic!("draft must stay open after conflict, got {other:?}"),
    }

    // --- 2. Comment server conflict & PUT failure ---
    let c_server = MockServer::start().await;
    let c_backend = make_cloud_backend(&c_server.uri());
    let rich_comment = json!({
        "id": "c-203",
        "author": {
            "accountId": "5b10ac8d82e05b22cc7d4ef5",
            "displayName": "Minh Pham",
            "emailAddress": "minh@example.com",
            "active": true
        },
        "created": "2026-12-17T10:08:00.000+0700",
        "body": {
            "version": 1,
            "type": "doc",
            "content": [
                {
                    "type": "paragraph",
                    "content": [
                        { "type": "text", "text": "Fix PR #418 " },
                        { "type": "status", "attrs": { "text": "MERGED", "color": "green" } }
                    ]
                },
                {
                    "type": "panel",
                    "attrs": { "panelType": "info" },
                    "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Staging notes" }] }]
                }
            ]
        }
    });
    let server_mutated_comment = json!({
        "id": "c-203",
        "author": rich_comment["author"],
        "created": rich_comment["created"],
        "body": {
            "version": 1,
            "type": "doc",
            "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Edited elsewhere" }] }]
        }
    });

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/comment/c-203"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&rich_comment))
        .up_to_n_times(1)
        .mount(&c_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/comment/c-203"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&server_mutated_comment))
        .up_to_n_times(1)
        .mount(&c_server)
        .await;
    // Subsequent GETs return matching rich_comment so we can test PUT failure next!
    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/comment/c-203"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&rich_comment))
        .mount(&c_server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/rest/api/3/issue/PROJ-1042/comment/c-203"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal server error"))
        .mount(&c_server)
        .await;

    let mut app = build_app_with_fixture(DeploymentType::Cloud, true);
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
    );
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &c_backend, eff).await;

    let edited_comment_draft = match app.overlay.as_mut() {
        Some(Overlay::Composer(c)) => {
            let next = c
                .markdown_text()
                .replace("Fix PR #418 ", "Fix PR #418 (verified) ");
            c.replace_text(next.clone());
            next
        }
        _ => panic!("expected comment edit composer"),
    };

    // First Ctrl+S hits server_mutated_comment -> conflict, no PUT, draft intact!
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    pump_effects(&mut app, &c_backend, eff).await;
    assert_eq!(
        c_server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.method == "PUT")
            .count(),
        0
    );
    assert!(matches!(
        app.overlay.as_ref(),
        Some(Overlay::Composer(c)) if c.server_conflict && c.markdown_text() == edited_comment_draft
    ));

    // Second Ctrl+S passes pre-save check, hits PUT 500 -> draft STILL open and intact!
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    pump_effects(&mut app, &c_backend, eff).await;
    assert_eq!(
        c_server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.method == "PUT")
            .count(),
        1
    );
    match app.overlay.as_ref() {
        Some(Overlay::Composer(c)) => {
            assert!(!c.submitting);
            assert_eq!(c.markdown_text(), edited_comment_draft);
            assert!(c.error.is_some());
        }
        other => panic!("comment draft must remain open on PUT failure, got {other:?}"),
    }
    assert_eq!(app.toast.as_ref().map(|t| t.level), Some(ToastLevel::Error));

    // --- 3. Description PUT failure keeps draft open and intact ---
    let fail_server = MockServer::start().await;
    let fail_backend = make_cloud_backend(&fail_server.uri());
    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/editmeta"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_EDITMETA_JSON, "application/json"),
        )
        .mount(&fail_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .and(query_param("fields", "description"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "10042",
            "key": "PROJ-1042",
            "fields": { "description": orig_desc }
        })))
        .mount(&fail_server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "errorMessages": ["Description rejected by validator"],
            "errors": {}
        })))
        .mount(&fail_server)
        .await;

    let mut app = build_app_with_fixture(DeploymentType::Cloud, true);
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &fail_backend, eff).await;
    type_str(&mut app, "description");
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &fail_backend, eff).await;
    let kept_text = match app.overlay.as_mut() {
        Some(Overlay::Composer(c)) => {
            let next = format!("{}\n\nKeep me on 400!", c.markdown_text());
            c.replace_text(next.clone());
            next
        }
        _ => panic!("expected composer"),
    };
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    pump_effects(&mut app, &fail_backend, eff).await;
    match app.overlay.as_ref() {
        Some(Overlay::Composer(c)) => {
            assert!(!c.submitting);
            assert_eq!(c.markdown_text(), kept_text);
            assert!(
                c.error
                    .as_deref()
                    .unwrap_or("")
                    .contains("Description rejected")
            );
        }
        other => panic!("description draft must stay open after PUT failure, got {other:?}"),
    }
}

#[test]
fn unpreservable_content_refuses_save_and_offers_open_in_browser() {
    let mut app = build_app_with_fixture(DeploymentType::Cloud, true);
    // Simulate editmeta -> description -> server returns invalid non-doc JSON.
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    let edit_seq = match eff.as_slice() {
        [Effect::FetchEditMeta { seq, .. }] => *seq,
        other => panic!("expected FetchEditMeta, got {other:?}"),
    };
    update(
        &mut app,
        Msg::EditMetaLoaded {
            seq: edit_seq,
            key: "PROJ-1042".to_string(),
            result: Ok(vec![FieldMeta {
                key: "description".to_string(),
                name: "Description".to_string(),
                schema_type: "string".to_string(),
                schema_system: Some("description".to_string()),
                ..FieldMeta::default()
            }]),
        },
    );
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    update(
        &mut app,
        Msg::IssueFieldLoaded {
            seq: edit_seq,
            key: "PROJ-1042".to_string(),
            field_key: "description".to_string(),
            result: Ok(json!({ "type": "unsupportedRoot", "payload": 42 })),
        },
    );

    // Must show refusal notice, Ctrl+S must NOT emit any PUT, and `o` emits OpenBrowser!
    let (rendered, _) = render_frame(&app, 100, 26);
    assert!(rendered.contains("Cannot Save Losslessly"));
    assert!(rendered.contains("Open in browser"));

    let save_eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(save_eff.is_empty(), "must never fall back to lossy save");

    let open_eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)),
    );
    assert_eq!(
        open_eff,
        vec![Effect::OpenBrowser {
            url: "https://example-site.atlassian.net/browse/PROJ-1042".to_string(),
            key: "PROJ-1042".to_string(),
        }]
    );
}

#[test]
fn randomized_adf_comments_never_lose_a_node_on_unchanged_or_append() {
    let mut seed: u64 = 0xC0FF_EE42_9911_AABB;
    let mut next_u64 = || -> u64 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        seed
    };

    for case in 0..80 {
        let n = (next_u64() % 6) as usize + 1;
        let mut content = Vec::with_capacity(n);
        for i in 0..n {
            let block = match next_u64() % 7 {
                0 => json!({
                    "type": "paragraph",
                    "content": [
                        { "type": "text", "text": format!("Comment {case}-{i} Tiếng Việt 中文 🎉 ") },
                        { "type": "mention", "attrs": { "id": "acc-lan", "text": "@lan", "accessLevel": "CONTAINER" } }
                    ]
                }),
                1 => json!({
                    "type": "mediaSingle",
                    "content": [{ "type": "media", "attrs": { "id": format!("uuid-{i}"), "type": "file", "alt": "cap.png" } }]
                }),
                2 => json!({
                    "type": "panel",
                    "attrs": { "panelType": "warning" },
                    "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Heads up" }] }]
                }),
                3 => json!({
                    "type": "customCommentExtension",
                    "attrs": { "k": i }
                }),
                4 => json!({
                    "type": "taskList",
                    "attrs": { "localId": format!("tl-{i}") },
                    "content": [{
                        "type": "taskItem",
                        "attrs": { "localId": format!("ti-{i}"), "state": "DONE" },
                        "content": [{ "type": "text", "text": "Check staging" }]
                    }]
                }),
                5 => json!({
                    "type": "paragraph",
                    "content": [
                        { "type": "inlineCard", "attrs": { "url": "https://docs.example.internal/spec" } }
                    ]
                }),
                _ => json!({
                    "type": "table",
                    "content": [{
                        "type": "tableRow",
                        "content": [{
                            "type": "tableCell",
                            "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "v" }] }]
                        }]
                    }]
                }),
            };
            content.push(block);
        }

        let doc = json!({ "type": "doc", "version": 1, "content": content });
        let orig_blocks = doc["content"].as_array().unwrap().clone();
        let session = RichTextEditSession::from_raw(doc, DeploymentType::Cloud).unwrap();
        assert_eq!(
            session.prepare_save(session.initial_text(), false).unwrap(),
            SavePlan::Unchanged
        );

        let appended = format!("{}\n\nFollow-up {case}", session.initial_text());
        let saved = match session.prepare_save(&appended, false).unwrap() {
            SavePlan::Ready(v) => v,
            other => panic!("expected Ready, got {other:?}"),
        };
        let saved_blocks = saved["content"].as_array().unwrap();
        assert_eq!(saved_blocks.len(), orig_blocks.len() + 1);
        for (idx, orig) in orig_blocks.iter().enumerate() {
            assert_eq!(&saved_blocks[idx], orig);
        }
    }
}

#[test]
fn description_editor_snapshots_at_80x24_and_140x36_show_cursor_and_scroll_after_typing_at_end() {
    let orig_fixture: Value = serde_json::from_str(CLOUD_ISSUE_JSON).unwrap();
    let orig_desc = orig_fixture["fields"]["description"].clone();

    let open_and_type_at_end = |width: u16, height: u16| -> (String, (u16, u16), bool) {
        let mut app = build_app_with_fixture(DeploymentType::Cloud, true);
        let eff = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
        );
        let seq = match eff.as_slice() {
            [Effect::FetchEditMeta { seq, .. }] => *seq,
            other => panic!("expected FetchEditMeta, got {other:?}"),
        };
        update(
            &mut app,
            Msg::EditMetaLoaded {
                seq,
                key: "PROJ-1042".to_string(),
                result: Ok(vec![FieldMeta {
                    key: "description".to_string(),
                    name: "Description".to_string(),
                    schema_type: "string".to_string(),
                    schema_system: Some("description".to_string()),
                    ..FieldMeta::default()
                }]),
            },
        );
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        update(
            &mut app,
            Msg::IssueFieldLoaded {
                seq,
                key: "PROJ-1042".to_string(),
                field_key: "description".to_string(),
                result: Ok(orig_desc.clone()),
            },
        );
        if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
            c.detected_editor = "nvim".to_string();
            // Verify cursor starts at the top (0, 0).
            assert_eq!(c.textarea.cursor(), ratatui_textarea::DataCursor(0, 0));
        }

        // First render at top so viewport dimensions are initialized.
        let _ = render_frame(&app, width, height);

        // Jump to the very end with Ctrl+End, press Enter twice, and type Vietnamese + CJK + emoji!
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL)),
        );
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        type_str(
            &mut app,
            "Kiểm tra cuối: 日本語テスト & emoji 🚀 — typing visible at end!",
        );
        // Move Left twice so the REVERSED cursor sits visibly on the `!` / `d` character.
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
        );

        let (rendered, has_cursor) = render_frame(&app, width, height);
        let scroll = match app.overlay.as_ref() {
            Some(Overlay::Composer(c)) => c.textarea.scroll_offset(),
            _ => (0, 0),
        };
        (rendered, scroll, has_cursor)
    };

    // 80x24 snapshot: scrolled down to the bottom, cursor visible, newly typed Unicode text on screen!
    let (snap_80x24, scroll_80, cursor_80) = open_and_type_at_end(80, 24);
    assert!(cursor_80, "visible REVERSED cursor must appear at 80x24");
    assert!(
        scroll_80.0 > 0,
        "editor viewport must scroll to follow cursor at 80x24, got scroll={scroll_80:?}"
    );
    assert!(snap_80x24.contains("Edit Description · PROJ-1042"));
    assert!(
        snap_80x24.contains("Kiểm tra cuối"),
        "expected Vietnamese text in 80x24:\n{snap_80x24}"
    );
    assert!(
        snap_80x24.contains("日本語テスト"),
        "expected CJK text in 80x24:\n{snap_80x24}"
    );
    assert!(
        snap_80x24.contains("typing visible at end!"),
        "expected typed end text in 80x24:\n{snap_80x24}"
    );
    insta::assert_snapshot!("description_editor_end_80x24", snap_80x24);

    // 140x36 snapshot: shows description editor + $EDITOR workflow panel + scrolled end + visible cursor!
    let (snap_140x36, scroll_140, cursor_140) = open_and_type_at_end(140, 36);
    assert!(cursor_140, "visible REVERSED cursor must appear at 140x36");
    assert!(
        scroll_140.0 > 0,
        "editor viewport must scroll at 140x36 with wrapped content, got scroll={scroll_140:?}"
    );
    assert!(snap_140x36.contains("Edit Description · PROJ-1042"));
    assert!(snap_140x36.contains("Kiểm tra cuối: 日本語テスト"));
    assert!(snap_140x36.contains("typing visible at end!"));
    insta::assert_snapshot!("description_editor_end_140x36", snap_140x36);
}

#[test]
fn form_textarea_has_visible_cursor_arrow_movement_and_scrolling_for_unicode() {
    let mut form = FormState::from_fields(
        &[FieldMeta {
            key: "customfield_notes".to_string(),
            name: "Release Notes".to_string(),
            schema_type: "string".to_string(),
            schema_custom: Some(
                "com.atlassian.jira.plugin.system.customfieldtypes:textarea".to_string(),
            ),
            ..FieldMeta::default()
        }],
        true,
    );

    // Type 8 lines including Vietnamese, CJK, and emoji into the custom textarea field.
    for idx in 1..=8 {
        if idx > 1 {
            form.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
        let line = format!("Line {idx}: Tiếng Việt 日本語 🎯");
        for ch in line.chars() {
            form.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
    }

    // Render into a small 60x10 area so the 3-row textarea viewport must scroll to follow the cursor!
    let backend = TestBackend::new(60, 10);
    let mut terminal = Terminal::new(backend).unwrap();
    let theme = jtui::ui::theme::Theme::dark();
    terminal
        .draw(|frame| jtui::ui::form::render_form_fields(frame, frame.area(), &form, &theme))
        .unwrap();

    let (row, col, scroll_row) = match &form.fields[0].control {
        FieldControl::Textarea(ta) => {
            let (r, c) = ta.cursor();
            (r, c, ta.scroll_offset().0)
        }
        other => panic!("expected FormTextarea, got {other:?}"),
    };
    assert_eq!(row, 7);
    assert!(col > 0);
    assert!(scroll_row > 0, "form textarea must scroll to follow cursor");

    // Arrow Up + Home + insert prefix edits the previous line (NOT stuck at end!).
    form.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    form.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    for ch in "EDIT ".chars() {
        form.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    match &form.fields[0].control {
        FieldControl::Textarea(ta) => {
            assert_eq!(ta.cursor().0, 6);
            assert!(ta.text().contains("EDIT Line 7: Tiếng Việt 日本語 🎯"));
        }
        _ => unreachable!(),
    }

    // Verify REVERSED cursor rendered in buffer!
    terminal
        .draw(|frame| jtui::ui::form::render_form_fields(frame, frame.area(), &form, &theme))
        .unwrap();
    let buf = terminal.backend().buffer();
    let has_cursor = buf
        .content()
        .iter()
        .any(|c| c.modifier.contains(Modifier::REVERSED));
    assert!(
        has_cursor,
        "focused FormTextarea must render a visible cursor"
    );
}

#[tokio::test]
async fn custom_field_and_duedate_prefill_load_failure_and_unsupported_type_via_wiremock() {
    let server = MockServer::start().await;
    let backend = make_cloud_backend(&server.uri());

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/editmeta"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_EDITMETA_JSON, "application/json"),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .and(query_param("fields", "duedate"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "10042",
            "key": "PROJ-1042",
            "fields": { "duedate": "2026-12-25" }
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .and(query_param("fields", "customfield_10010"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "10042",
            "key": "PROJ-1042",
            "fields": { "customfield_10010": 5 }
        })))
        .mount(&server)
        .await;

    // 1. Due Date prefill through wiremock!
    let mut app = build_app_with_fixture(DeploymentType::Cloud, true);
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;
    type_str(&mut app, "due");
    let fetch_due = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    // While loading, spinner is active and loading step is rendered!
    assert!(app.is_loading());
    let (loading_view, _) = render_frame(&app, 100, 26);
    assert!(loading_view.contains("Loading current value of Due Date"));

    pump_effects(&mut app, &backend, fetch_due).await;
    match app.overlay.as_ref() {
        Some(Overlay::EditField(ef)) => match &ef.step {
            EditFieldStep::Form { field_meta, form } => {
                assert_eq!(field_meta.key, "duedate");
                assert!(matches!(
                    &form.fields[0].control,
                    FieldControl::Date { raw, .. } if raw == "2026-12-25"
                ));
            }
            other => panic!("expected prefilled duedate Form, got {other:?}"),
        },
        other => panic!("expected EditField overlay, got {other:?}"),
    }

    // 2. Custom field (`customfield_10010` Story Points) prefill through wiremock!
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    type_str(&mut app, "story");
    let fetch_story = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, fetch_story).await;
    match app.overlay.as_ref() {
        Some(Overlay::EditField(ef)) => match &ef.step {
            EditFieldStep::Form { field_meta, form } => {
                assert_eq!(field_meta.key, "customfield_10010");
                assert!(matches!(
                    &form.fields[0].control,
                    FieldControl::Number { raw } if raw == "5"
                ));
            }
            other => panic!("expected prefilled customfield_10010 Form, got {other:?}"),
        },
        other => panic!("expected EditField overlay, got {other:?}"),
    }

    // 3. Field load failure (HTTP 500) -> refuses to show blank form, Ctrl+S does NOT send PUT, `o` opens browser!
    let err_server = MockServer::start().await;
    let err_backend = make_cloud_backend(&err_server.uri());
    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/editmeta"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_EDITMETA_JSON, "application/json"),
        )
        .mount(&err_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .and(query_param("fields", "duedate"))
        .respond_with(ResponseTemplate::new(500).set_body_string("backend down"))
        .mount(&err_server)
        .await;

    let mut err_app = build_app_with_fixture(DeploymentType::Cloud, true);
    let eff = update(
        &mut err_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut err_app, &err_backend, eff).await;
    type_str(&mut err_app, "due");
    let fetch_err = update(
        &mut err_app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    pump_effects(&mut err_app, &err_backend, fetch_err).await;
    assert!(matches!(
        err_app.overlay.as_ref(),
        Some(Overlay::EditField(ef)) if matches!(ef.step, EditFieldStep::FieldLoadError { retryable: true, .. })
    ));
    // Ctrl+S must NOT submit a blank value over existing data!
    let blocked = update(
        &mut err_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(blocked.is_empty());
    let (err_view, _) = render_frame(&err_app, 100, 26);
    assert!(err_view.contains("saving is disabled"));
    // `o` opens issue in browser!
    let open_eff = update(
        &mut err_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)),
    );
    assert_eq!(
        open_eff,
        vec![Effect::OpenBrowser {
            url: "https://example-site.atlassian.net/browse/PROJ-1042".to_string(),
            key: "PROJ-1042".to_string(),
        }]
    );

    // 4. Unsupported field type (e.g. `timetracking`) -> refuses immediately without opening blank form!
    let mut unsup_app = build_app_with_fixture(DeploymentType::Cloud, true);
    let eff = update(
        &mut unsup_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    let seq = match eff.as_slice() {
        [Effect::FetchEditMeta { seq, .. }] => *seq,
        _ => panic!("expected FetchEditMeta"),
    };
    update(
        &mut unsup_app,
        Msg::EditMetaLoaded {
            seq,
            key: "PROJ-1042".to_string(),
            result: Ok(vec![FieldMeta {
                key: "timetracking".to_string(),
                name: "Time Tracking".to_string(),
                schema_type: "timetracking".to_string(),
                ..FieldMeta::default()
            }]),
        },
    );
    let choose_eff = update(
        &mut unsup_app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(choose_eff.is_empty());
    assert!(matches!(
        unsup_app.overlay.as_ref(),
        Some(Overlay::EditField(ef)) if matches!(ef.step, EditFieldStep::FieldLoadError { retryable: false, .. })
    ));
    let blocked2 = update(
        &mut unsup_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(blocked2.is_empty());
    // Ensure FormField helper test still sees clean mention lookup on description editor too.
    assert_eq!(MENTION_SEARCH_FIELD_KEY, "__composer_mention__");
    let _ = FormField::transition_comment();
    let _ = ComposerMode::Write;
    let _ = DetailTab::Overview;
}

#[tokio::test]
async fn cloud_comment_round_trip_wiremock_unchanged_edit_move_delete_lookalike() {
    let server = MockServer::start().await;
    let backend = make_cloud_backend(&server.uri());

    let orig_body = json!({
        "version": 1,
        "type": "doc",
        "content": [
            {
                "type": "paragraph",
                "content": [
                    { "type": "text", "text": "Verified with " },
                    { "type": "mention", "attrs": { "id": "5b10ac8d82e05b22cc7d4ef9", "text": "@lan" } },
                    { "type": "text", "text": " on " },
                    { "type": "date", "attrs": { "timestamp": "1766016000000" } },
                    { "type": "text", "text": " " },
                    { "type": "status", "attrs": { "text": "READY", "color": "green" } },
                    { "type": "text", "text": " " },
                    { "type": "emoji", "attrs": { "shortName": ":rocket:", "text": "🚀" } }
                ]
            },
            {
                "type": "mediaSingle",
                "content": [
                    {
                        "type": "media",
                        "attrs": { "id": "media-uuid-0002", "type": "file", "alt": "mobile-overflow.png" }
                    }
                ]
            },
            {
                "type": "table",
                "content": [
                    {
                        "type": "tableRow",
                        "content": [
                            { "type": "tableHeader", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Device" }] }] },
                            { "type": "tableHeader", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Pass" }] }] }
                        ]
                    }
                ]
            }
        ]
    });
    let orig_blocks = orig_body["content"].as_array().unwrap().clone();
    let comment_json = json!({
        "id": "c-203",
        "author": {
            "accountId": "5b10ac8d82e05b22cc7d4ef5",
            "displayName": "Minh Pham",
            "emailAddress": "minh@example.com",
            "active": true
        },
        "created": "2026-12-17T10:08:00.000+0700",
        "body": orig_body
    });

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/comment/c-203"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&comment_json))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/rest/api/3/issue/PROJ-1042/comment/c-203"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&comment_json))
        .mount(&server)
        .await;

    // 1. Open own comment -> unchanged + Ctrl+S -> 0 PUT requests!
    let mut app = build_app_with_fixture(DeploymentType::Cloud, true);
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
    );
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;
    let noop = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(noop.is_empty());
    assert!(app.overlay.is_none());
    assert_eq!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.method == "PUT")
            .count(),
        0
    );

    // 2. Edit text next to mention/date/status/emoji + type look-alike -> only paragraph 0 & new paragraph change; media & table byte-for-byte equal!
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;
    if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
        let next = format!(
            "{}\n\nLookalike {{{{table#99: 1x1}}}}",
            c.markdown_text()
                .replace("Verified with ", "Re-verified with ")
        );
        c.replace_text(next);
    }
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    pump_effects(&mut app, &backend, eff).await;
    assert!(app.overlay.is_none());

    let puts: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(puts.len(), 1);
    let sent: Value = serde_json::from_slice(&puts[0].body).unwrap();
    let sent_blocks = sent["body"]["content"].as_array().unwrap();
    assert_eq!(sent_blocks.len(), 4);
    assert_eq!(sent_blocks[0]["content"][1], orig_blocks[0]["content"][1]); // mention
    assert_eq!(sent_blocks[0]["content"][3], orig_blocks[0]["content"][3]); // date
    assert_eq!(sent_blocks[0]["content"][5], orig_blocks[0]["content"][5]); // status
    assert_eq!(sent_blocks[0]["content"][7], orig_blocks[0]["content"][7]); // emoji
    assert_eq!(sent_blocks[1], orig_blocks[1]); // mediaSingle verbatim
    assert_eq!(sent_blocks[2], orig_blocks[2]); // table verbatim
    assert_eq!(
        sent_blocks[3],
        json!({ "type": "paragraph", "content": [{ "type": "text", "text": "Lookalike {{table#99: 1x1}}" }] })
    );

    // 3. Move table before media and delete image -> confirmation modal ("removes 1 image") -> confirm saves moved table verbatim!
    let eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, eff).await;
    let (img_tok, tbl_tok) = match app.overlay.as_ref() {
        Some(Overlay::Composer(c)) => {
            let s = c.lossless.as_ref().unwrap();
            let img = s
                .placeholders()
                .into_iter()
                .find(|p| p.kind == PlaceholderKind::Image)
                .unwrap()
                .token
                .clone();
            let tbl = s
                .placeholders()
                .into_iter()
                .find(|p| p.kind == PlaceholderKind::Table)
                .unwrap()
                .token
                .clone();
            (img, tbl)
        }
        _ => panic!("expected composer"),
    };
    if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
        let stripped = c
            .markdown_text()
            .replace(&format!("\n\n{img_tok}"), "")
            .replace(&format!("\n\n{tbl_tok}"), "");
        c.replace_text(format!("{tbl_tok}\n\n{stripped}"));
    }
    update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    match app.overlay.as_ref() {
        Some(Overlay::Composer(c)) => {
            assert_eq!(
                c.confirm_delete.as_ref().unwrap().summary,
                "removes 1 image"
            );
        }
        _ => panic!("expected delete confirmation"),
    }
    let confirm_eff = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)),
    );
    pump_effects(&mut app, &backend, confirm_eff).await;
    let puts: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(puts.len(), 2);
    let sent2: Value = serde_json::from_slice(&puts[1].body).unwrap();
    let sent2_blocks = sent2["body"]["content"].as_array().unwrap();
    assert_eq!(sent2_blocks.len(), 2);
    assert_eq!(sent2_blocks[0], orig_blocks[2]); // moved table verbatim at index 0
}
