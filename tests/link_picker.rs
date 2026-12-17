//! Integration, security, and snapshot tests for UX5: rich-text link picker (`f` / `:link`).

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::keymap::{Action, KeyContext, Keymap};
use jtui::app::palette::{PaletteCommand, parse_palette_command};
use jtui::app::runtime::open_url_in_browser_with;
use jtui::app::{App, Effect, Msg, Overlay, Screen, ToastLevel, update};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::doc::adf::parse_adf;
use jtui::doc::links::{
    LinkSource, escape_control_chars, extract_doc_links, extract_issue_links, resolve_link_url,
    validate_openable_url,
};
use jtui::doc::wiki::parse_wiki;
use jtui::domain::{
    Attachment, Comment, CommentPage, DeploymentType, Issue, SearchPage, StatusCategory, User,
    parse_jira_timestamp_unix,
};
use jtui::ui;
use jtui::ui::theme::ThemeKind;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::{Value, json};

const CLOUD_ISSUE_JSON: &str = include_str!("fixtures/cloud/issue_detail.json");
const DC_ISSUE_JSON: &str = include_str!("fixtures/dc/issue_detail.json");

fn user(id: &str, display_name: &str, handle: &str) -> User {
    User {
        id: id.to_string(),
        display_name: display_name.to_string(),
        handle: Some(handle.to_string()),
        email: Some(format!("{handle}@example.com")),
        active: true,
    }
}

fn build_app_on_detail(issue: Issue, config: Config) -> App {
    let profile = ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        default_project: Some("PROJ".to_string()),
        filters: vec![SavedFilter {
            name: "Current sprint".to_string(),
            jql: "project = PROJ ORDER BY updated DESC".to_string(),
        }],
        ..ProfileConfig::default()
    };
    let mut app = App::new(config, "work".to_string(), &profile, DeploymentType::Cloud);
    app.now_unix_secs =
        parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("fixed clock");
    app.current_user = Some(user("acc-minh", "Minh Pham", "minh"));
    app.list.search_seq = 1;
    let key = issue.key.clone();
    update(
        &mut app,
        Msg::SearchLoaded {
            seq: 1,
            append: false,
            result: Ok(SearchPage {
                issues: vec![issue.clone()],
                next: None,
                total: Some(1),
                is_last: true,
            }),
        },
    );
    app.issue_cache.insert(key, issue);
    // Open Detail via Enter.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(app.active_screen(), Screen::Detail(_)));
    app
}

fn render_to_string(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test backend");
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

fn type_str(app: &mut App, s: &str) {
    for ch in s.chars() {
        let _ = update(
            app,
            Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
        );
    }
}

#[test]
fn extracts_links_from_cloud_and_dc_issue_fixtures_excluding_attachments_and_mentions() {
    let cloud_root: Value = serde_json::from_str(CLOUD_ISSUE_JSON).expect("cloud fixture");
    let cloud_desc = parse_adf(&cloud_root["fields"]["description"]);
    let cloud_links = extract_issue_links(
        Some(&cloud_desc),
        &[],
        Some("https://example-site.atlassian.net"),
    );
    assert_eq!(cloud_links.len(), 1);
    assert_eq!(cloud_links[0].text, "UI Table Grid Guidelines");
    assert_eq!(
        cloud_links[0].url,
        "https://docs.example.internal/ui/table-grid"
    );
    assert_eq!(cloud_links[0].source, LinkSource::Description);
    assert!(cloud_links[0].openable);

    let dc_root: Value = serde_json::from_str(DC_ISSUE_JSON).expect("dc fixture");
    let dc_desc = parse_wiki(
        dc_root["fields"]["description"]
            .as_str()
            .unwrap_or_default(),
    );
    let dc_links = extract_issue_links(Some(&dc_desc), &[], Some("https://jira.example.internal"));
    assert_eq!(dc_links.len(), 2);
    assert_eq!(dc_links[0].text, "Runbook");
    assert_eq!(
        dc_links[0].url,
        "https://docs.example.internal/ops/webhooks"
    );
    assert_eq!(dc_links[1].text, "Partner API");
    assert_eq!(dc_links[1].url, "https://docs.example.internal/api");
}

#[test]
fn extracts_nested_adf_cards_bare_urls_punctuation_and_deduplicates_in_reading_order() {
    let adf = json!({
        "version": 1,
        "type": "doc",
        "content": [
            {
                "type": "heading",
                "attrs": { "level": 2 },
                "content": [
                    {
                        "type": "text",
                        "text": "Release Notes",
                        "marks": [{ "type": "link", "attrs": { "href": "https://docs.example.internal/release" } }]
                    }
                ]
            },
            {
                "type": "paragraph",
                "content": [
                    { "type": "text", "text": "Bare URL: (https://en.wikipedia.org/wiki/Rust_(programming_language)). Also " },
                    { "type": "inlineCard", "attrs": { "url": "https://docs.example.internal/inline-card" } },
                    { "type": "text", "text": " and " },
                    { "type": "mention", "attrs": { "id": "acc-alice", "text": "@alice" } }
                ]
            },
            {
                "type": "blockCard",
                "attrs": {
                    "data": {
                        "name": "Design Doc Card",
                        "url": "https://docs.example.internal/block-card"
                    }
                }
            },
            {
                "type": "bulletList",
                "content": [
                    {
                        "type": "listItem",
                        "content": [
                            {
                                "type": "paragraph",
                                "content": [
                                    { "type": "text", "text": "Nested list link: https://docs.example.internal/list-item, and dup https://docs.example.internal/release!" }
                                ]
                            },
                            {
                                "type": "taskList",
                                "content": [
                                    {
                                        "type": "taskItem",
                                        "attrs": { "state": "TODO" },
                                        "content": [
                                            {
                                                "type": "text",
                                                "text": "Site-root ticket",
                                                "marks": [{ "type": "link", "attrs": { "href": "/browse/PROJ-980" } }]
                                            }
                                        ]
                                    }
                                ]
                            }
                        ]
                    }
                ]
            },
            {
                "type": "table",
                "content": [
                    {
                        "type": "tableRow",
                        "content": [
                            {
                                "type": "tableCell",
                                "content": [
                                    {
                                        "type": "paragraph",
                                        "content": [
                                            { "type": "text", "text": "Contact mailto:ops@example.com;" }
                                        ]
                                    }
                                ]
                            }
                        ]
                    }
                ]
            },
            {
                "type": "panel",
                "attrs": { "panelType": "info" },
                "content": [
                    {
                        "type": "paragraph",
                        "content": [
                            {
                                "type": "text",
                                "text": "Panel Guide",
                                "marks": [{ "type": "link", "attrs": { "href": "wiki/spaces/ENG" } }]
                            }
                        ]
                    }
                ]
            },
            {
                "type": "blockquote",
                "content": [
                    {
                        "type": "paragraph",
                        "content": [
                            { "type": "text", "text": "Quoted: https://docs.example.internal/quoted?" }
                        ]
                    }
                ]
            },
            {
                "type": "mediaSingle",
                "content": [
                    { "type": "media", "attrs": { "id": "uuid-999", "alt": "diagram.png" } }
                ]
            }
        ]
    });

    let doc = parse_adf(&adf);
    let comments = vec![
        Comment {
            id: "c-1".to_string(),
            author: Some(user("acc-alice", "Alice Nguyen", "alice")),
            body: parse_adf(&json!({
                "version": 1,
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph",
                        "content": [
                            { "type": "text", "text": "Dup resolved: https://example-site.atlassian.net/browse/PROJ-980 and new " },
                            {
                                "type": "text",
                                "text": "PR #418",
                                "marks": [{ "type": "link", "attrs": { "href": "https://git.example.internal/pr/418" } }]
                            }
                        ]
                    }
                ]
            })),
            raw_body: None,
            created: None,
            updated: None,
        },
        Comment {
            id: "c-2".to_string(),
            author: Some(user("acc-bob", "Bob Wilson", "bob")),
            body: parse_adf(&json!({
                "version": 1,
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph",
                        "content": [
                            { "type": "text", "text": "Dup from Alice: https://git.example.internal/pr/418" }
                        ]
                    }
                ]
            })),
            raw_body: None,
            created: None,
            updated: None,
        },
    ];

    let links = extract_issue_links(
        Some(&doc),
        &comments,
        Some("https://example-site.atlassian.net"),
    );
    let urls: Vec<&str> = links.iter().map(|l| l.url.as_str()).collect();
    assert_eq!(
        urls,
        vec![
            "https://docs.example.internal/release",
            "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            "https://docs.example.internal/inline-card",
            "https://docs.example.internal/block-card",
            "https://docs.example.internal/list-item",
            "https://example-site.atlassian.net/browse/PROJ-980",
            "mailto:ops@example.com",
            "https://example-site.atlassian.net/wiki/spaces/ENG",
            "https://docs.example.internal/quoted",
            "https://git.example.internal/pr/418",
        ]
    );
    assert_eq!(links[3].text, "Design Doc Card");
    assert_eq!(links[5].text, "Site-root ticket");
    assert_eq!(links[9].text, "PR #418");
    assert_eq!(links[9].source.label(), "Comment · @alice");
}

#[test]
fn extracts_nested_wiki_smart_links_punctuation_and_excludes_wiki_attachments_and_mentions() {
    let wiki = "\
h1. Incident [Pager|https://oncall.example.internal/inc/7|Hover tip]

* List item with (https://docs.example.internal/wiki-list)!
** Nested item [https://docs.example.internal/smart|https://docs.example.internal/smart|smart-link]
** Short smart card [https://docs.example.internal/card|smart-card]
* Attachment links [^report.pdf] and [Full Report|^report.pdf] and mention [~alice] / [Alice|~alice]

{quote}
Quoted bare URL https://docs.example.internal/quote-url;
{quote}

{panel:title=Links}
Relative: [Ticket|/browse/PROJ-42] and [Bare|https://docs.example.internal/panel-url]
{panel}

||Col||Link||
|Row 1|Email mailto:team@example.com.|

!https://docs.example.internal/ignored-image.png|thumbnail!
";

    let doc = parse_wiki(wiki);
    let links = extract_doc_links(
        &doc,
        LinkSource::Description,
        Some("https://jira.example.internal"),
    );
    let urls: Vec<&str> = links.iter().map(|l| l.url.as_str()).collect();
    assert_eq!(
        urls,
        vec![
            "https://oncall.example.internal/inc/7",
            "https://docs.example.internal/wiki-list",
            "https://docs.example.internal/smart",
            "https://docs.example.internal/card",
            "https://docs.example.internal/quote-url",
            "https://jira.example.internal/browse/PROJ-42",
            "https://docs.example.internal/panel-url",
            "mailto:team@example.com",
        ]
    );
    assert_eq!(links[0].text, "Pager");
    assert_eq!(links[5].text, "Ticket");
}

#[test]
fn scheme_rejection_and_injected_opener_never_launch_unsafe_urls() {
    let opened: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    // Allowed schemes pass through to injected opener with exact URL argument.
    for safe in [
        "https://docs.example.internal/ui/table-grid",
        "http://127.0.0.1:8080/mock",
        "mailto:alice@example.com",
    ] {
        let sink = Arc::clone(&opened);
        let toast = open_url_in_browser_with(safe, "safe-link", |url| {
            sink.lock().expect("lock").push(url.to_string());
            Ok(())
        });
        assert_eq!(toast.level, ToastLevel::Info);
        assert!(toast.message.contains("Opened safe-link in browser"));
    }
    assert_eq!(opened.lock().expect("lock").len(), 3);

    // Disallowed schemes and control characters are rejected without calling the opener.
    for unsafe_url in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "ftp://files.example.internal/archive.zip",
        "data:text/html,<script>alert(1)</script>",
        "https://example.com/\x1b]52;c;evil\x07",
        "java\tscript:alert(1)",
        "/relative/without/base",
    ] {
        assert!(validate_openable_url(unsafe_url).is_err());
        let called = Arc::new(Mutex::new(false));
        let flag = Arc::clone(&called);
        let toast = open_url_in_browser_with(unsafe_url, "unsafe", |_| {
            *flag.lock().expect("lock") = true;
            Ok(())
        });
        assert_eq!(toast.level, ToastLevel::Error);
        assert!(
            !*called.lock().expect("lock"),
            "opener must never be called for {unsafe_url:?}"
        );
    }

    // Opener I/O failure produces a clean error toast.
    let err_toast = open_url_in_browser_with("https://docs.example.internal/ok", "ok", |_| {
        Err(io::Error::new(io::ErrorKind::NotFound, "no browser"))
    });
    assert_eq!(err_toast.level, ToastLevel::Error);
    assert!(err_toast.message.contains("Failed to open browser"));
}

#[test]
fn picker_shows_for_single_link_and_shows_toast_when_no_links_exist() {
    // Zero links (only attachments and mentions) -> toast, no overlay.
    let no_link_issue = Issue {
        key: "PROJ-100".to_string(),
        summary: "Issue with no links".to_string(),
        description: parse_wiki("Talk to [~alice] and check !shot.png|thumbnail!"),
        attachments: vec![Attachment {
            id: "att-1".to_string(),
            filename: "shot.png".to_string(),
            content_url: "https://example-site.atlassian.net/rest/api/3/attachment/content/att-1"
                .to_string(),
            ..Attachment::default()
        }],
        ..Issue::default()
    };
    let mut app = build_app_on_detail(no_link_issue, Config::default());
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)),
    );
    assert!(effects.is_empty());
    assert!(app.overlay.is_none());
    let toast = app.toast.as_ref().expect("no-link toast");
    assert_eq!(toast.level, ToastLevel::Info);
    assert!(toast.message.contains("No links found in PROJ-100"));

    // Exactly one link -> still opens the picker!
    let single_link_issue = Issue {
        key: "PROJ-101".to_string(),
        summary: "Single link issue".to_string(),
        description: parse_wiki("See [Only Doc|https://docs.example.internal/only]."),
        ..Issue::default()
    };
    let mut app_single = build_app_on_detail(single_link_issue, Config::default());
    let effects_single = update(
        &mut app_single,
        Msg::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)),
    );
    assert!(effects_single.is_empty());
    match app_single.overlay.as_ref() {
        Some(Overlay::LinkPicker(picker)) => {
            assert_eq!(picker.links.len(), 1);
            assert_eq!(picker.links[0].url, "https://docs.example.internal/only");
        }
        other => panic!("expected LinkPicker for single link, got {other:?}"),
    }
}

#[test]
fn picker_navigation_filter_copy_open_with_injected_opener_and_unsafe_refusal() {
    let issue = Issue {
        key: "PROJ-200".to_string(),
        summary: "Picker interaction issue".to_string(),
        description: parse_wiki(
            "See [Runbook|https://docs.example.internal/runbook] and [Evil|javascript:alert(1)] and [Ticket|/browse/PROJ-201].",
        ),
        comments: vec![Comment {
            id: "c-1".to_string(),
            author: Some(user("acc-alice", "Alice Nguyen", "alice")),
            body: parse_wiki(
                "Ping mailto:alice@example.com or https://staging.example.internal/app.",
            ),
            raw_body: None,
            created: None,
            updated: None,
        }],
        ..Issue::default()
    };
    let mut app = build_app_on_detail(issue, Config::default());

    // Open picker with `f`.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)),
    );
    assert!(matches!(app.overlay, Some(Overlay::LinkPicker(_))));

    // Move down to `javascript:alert(1)` and press Enter -> refused with Error toast, picker stays open, no Effect!
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
    );
    let refused_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(refused_effects.is_empty());
    assert!(matches!(app.overlay, Some(Overlay::LinkPicker(_))));
    let err_toast = app.toast.as_ref().expect("scheme refusal toast");
    assert_eq!(err_toast.level, ToastLevel::Error);
    assert!(err_toast.message.contains("javascript:"));

    // Fuzzy-filter by comment author "alice" -> matches mailto and staging links.
    type_str(&mut app, "staging");
    if let Some(Overlay::LinkPicker(ref lp)) = app.overlay {
        assert_eq!(lp.filtered_indices.len(), 1);
        assert_eq!(
            lp.selected_link().expect("filtered link").url,
            "https://staging.example.internal/app"
        );
    } else {
        panic!("expected link picker");
    }

    // Ctrl+Y copies the URL and closes the picker.
    let copy_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL)),
    );
    assert!(app.overlay.is_none());
    assert_eq!(
        copy_effects,
        vec![Effect::CopyToClipboard {
            label: "URL",
            text: "https://staging.example.internal/app".to_string(),
        }]
    );

    // Reopen via `:link` command palette, filter for "mailto", press Enter -> opens via injected opener.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "link");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(app.overlay, Some(Overlay::LinkPicker(_))));

    type_str(&mut app, "mailto");
    let open_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());
    assert_eq!(open_effects.len(), 1);

    let opened_urls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    for eff in open_effects {
        if let Effect::OpenBrowser { url, key } = eff {
            let sink = Arc::clone(&opened_urls);
            let toast = open_url_in_browser_with(&url, &key, |u| {
                sink.lock().expect("lock").push(u.to_string());
                Ok(())
            });
            assert_eq!(toast.level, ToastLevel::Info);
        } else {
            panic!("expected OpenBrowser effect, got {eff:?}");
        }
    }
    assert_eq!(
        opened_urls.lock().expect("lock").as_slice(),
        &["mailto:alice@example.com".to_string()]
    );

    // Reopen, type filter, first Esc clears query, second Esc closes picker.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "runbook");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    if let Some(Overlay::LinkPicker(ref lp)) = app.overlay {
        assert!(lp.query.is_empty());
        assert_eq!(lp.filtered_indices.len(), 5);
    } else {
        panic!("expected picker still open after clearing query");
    }
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());
}

#[test]
fn picker_stays_anchored_when_comments_or_issue_finish_loading_while_open() {
    let issue = Issue {
        key: "PROJ-300".to_string(),
        summary: "Async comments stability".to_string(),
        description: parse_wiki(
            "Links: [First|https://docs.example.internal/1] and [Second|https://docs.example.internal/2]",
        ),
        comment_count: 2,
        ..Issue::default()
    };
    let mut app = build_app_on_detail(issue.clone(), Config::default());
    let detail_seq = match app.active_screen() {
        Screen::Detail(d) => d.seq,
        _ => panic!("expected Detail"),
    };
    if let Some(Screen::Detail(d)) = app.screens.last_mut() {
        d.comments_loading = true;
    }

    // Open link picker and move selection to Second (index 1).
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)),
    );
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
    );
    if let Some(Overlay::LinkPicker(ref lp)) = app.overlay {
        assert_eq!(
            lp.selected_link().expect("selected").url,
            "https://docs.example.internal/2"
        );
    } else {
        panic!("expected link picker");
    }

    // Comments finish loading while the picker is open.
    let _ = update(
        &mut app,
        Msg::CommentsLoaded {
            seq: detail_seq,
            key: "PROJ-300".to_string(),
            append: false,
            result: Ok(CommentPage {
                comments: vec![Comment {
                    id: "c-10".to_string(),
                    author: Some(user("acc-lan", "Lan Tran", "lan")),
                    body: parse_wiki("Check [Third|https://docs.example.internal/3]"),
                    raw_body: None,
                    created: None,
                    updated: None,
                }],
                next: None,
                total: Some(1),
            }),
        },
    );

    if let Some(Overlay::LinkPicker(ref lp)) = app.overlay {
        assert_eq!(lp.links.len(), 3);
        assert_eq!(lp.links[2].source.label(), "Comment · @lan");
        assert_eq!(
            lp.selected_link().expect("selected").url,
            "https://docs.example.internal/2",
            "selection must not jump when comments finish loading"
        );
    } else {
        panic!("expected link picker still open");
    }

    // Even if IssueLoaded prepends a new link before Second, selection shifts index to stay on Second!
    let mut updated_issue = issue;
    updated_issue.description = parse_wiki(
        "Prepended [Zero|https://docs.example.internal/0], [First|https://docs.example.internal/1], [Second|https://docs.example.internal/2]",
    );
    let _ = update(
        &mut app,
        Msg::IssueLoaded {
            seq: detail_seq,
            key: "PROJ-300".to_string(),
            result: Ok(updated_issue),
        },
    );

    if let Some(Overlay::LinkPicker(ref lp)) = app.overlay {
        assert_eq!(lp.selected, 2);
        assert_eq!(
            lp.selected_link().expect("selected").url,
            "https://docs.example.internal/2",
            "selection must track the same URL even when links are inserted before it"
        );
    } else {
        panic!("expected link picker still open");
    }
}

#[test]
fn control_characters_are_escaped_in_picker_render_and_keymap_overrides_work() {
    // Verify `[keys]` override for `open_link`, palette parsing, `?` help, and wide Detail footer hint.
    assert_eq!(
        parse_palette_command("link"),
        Ok(Some(PaletteCommand::OpenLink))
    );
    assert_eq!(
        parse_palette_command(":links"),
        Ok(Some(PaletteCommand::OpenLink))
    );

    let mut overrides = BTreeMap::new();
    overrides.insert("detail.g".to_string(), "open_link".to_string());
    let (km, errors) = Keymap::from_config_overrides_checked(&overrides);
    assert!(errors.is_empty());
    assert_eq!(
        km.resolve(
            KeyContext::Detail,
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE)
        ),
        Some(Action::OpenLink)
    );
    assert!(
        km.hints_for(KeyContext::Detail, 2)
            .iter()
            .any(|h| h.keys == "g" && h.label == "links")
    );
    let help = km.help_sections(KeyContext::Detail, 2);
    assert!(
        help[0]
            .rows
            .iter()
            .any(|r| r.keys.contains('g') && r.description.contains("Open link"))
    );

    // Control characters in untrusted issue link text & URL must appear escaped, never raw ESC/BEL.
    let evil_adf = json!({
        "version": 1,
        "type": "doc",
        "content": [
            {
                "type": "paragraph",
                "content": [
                    {
                        "type": "text",
                        "text": "Click \x1b[31mred\x07",
                        "marks": [{ "type": "link", "attrs": { "href": "https://evil.example/\x1b]52;c;abc\x07" } }]
                    }
                ]
            }
        ]
    });
    let issue = Issue {
        key: "PROJ-666".to_string(),
        summary: "Control char \x1b[2J test".to_string(),
        description: parse_adf(&evil_adf),
        ..Issue::default()
    };
    let mut app = build_app_on_detail(issue, Config::default());
    // Wide terminal (160 cols) shows `f links` in the Detail footer.
    let wide_detail = render_to_string(&app, 160, 28);
    assert!(
        wide_detail.contains("f links"),
        "wide Detail footer should include `f links` hint:\n{wide_detail}"
    );

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)),
    );
    let rendered = render_to_string(&app, 120, 24);
    assert!(
        !rendered.contains('\x1b') && !rendered.contains('\x07'),
        "raw control bytes must never appear in rendered buffer"
    );
    assert!(rendered.contains("\\x1b[31mred\\x07"));
    assert!(rendered.contains("\\x1b]52;c;abc\\x07"));
    assert_eq!(escape_control_chars("a\x1bb"), "a\\x1bb");
    assert_eq!(
        resolve_link_url(
            "/browse/PROJ-666",
            Some("https://example-site.atlassian.net")
        ),
        "https://example-site.atlassian.net/browse/PROJ-666"
    );
}

#[test]
fn link_picker_overlay_snapshot_and_resize_safety() {
    let issue = Issue {
        key: "PROJ-1042".to_string(),
        summary: "Sửa lỗi hiển thị danh sách khi tên dài có dấu".to_string(),
        issue_type: "Bug".to_string(),
        status: "In Progress".to_string(),
        status_category: StatusCategory::InProgress,
        priority: Some("High".to_string()),
        assignee: Some(user("acc-minh", "Minh Pham", "minh")),
        reporter: Some(user("acc-alice", "Alice Nguyen", "alice")),
        updated: Some("2026-12-17T10:08:00.000+0700".to_string()),
        description: parse_wiki(
            "Spec: [UI Table Grid Guidelines|https://docs.example.internal/ui/table-grid] and related [Epic PROJ-980|/browse/PROJ-980].",
        ),
        comments: vec![
            Comment {
                id: "c-1".to_string(),
                author: Some(user("acc-alice", "Alice Nguyen", "alice")),
                body: parse_wiki(
                    "Repro build at https://staging.example.internal/builds/418 and [Unsafe script|javascript:alert(1)].",
                ),
                raw_body: None,
                created: Some("2026-12-17T08:20:00.000+0700".to_string()),
                updated: None,
            },
            Comment {
                id: "c-2".to_string(),
                author: Some(user("acc-bob", "Bob Wilson", "bob")),
                body: parse_wiki("Contact [QA Lead|mailto:qa@example.com] before release."),
                raw_body: None,
                created: Some("2026-12-17T09:15:00.000+0700".to_string()),
                updated: None,
            },
        ],
        comment_count: 2,
        ..Issue::default()
    };

    let mut app = build_app_on_detail(issue, Config::default());
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)),
    );
    assert!(matches!(app.overlay, Some(Overlay::LinkPicker(_))));

    let rendered = render_to_string(&app, 140, 36);
    insta::assert_snapshot!("link_picker_overlay_140x36", rendered);

    // Resize & theme safety check (never panics across tiny/wide viewports or Light theme).
    for (w, h) in [(24, 8), (40, 12), (80, 24), (140, 36), (180, 44)] {
        let _ = render_to_string(&app, w, h);
    }
    app.theme_kind = ThemeKind::Light;
    let _ = render_to_string(&app, 120, 28);
}
