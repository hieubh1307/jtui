//! Integration, runtime-isolation, and TestBackend snapshot tests for UX9 profile switching
//! and in-app profile creation.
//!
//! Strictly offline: uses local `wiremock` servers, temp `config.toml` files, and temp cache
//! directories — never reads `~/.config/jtui` or the platform jtui cache directory.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::runtime::RuntimeSession;
use jtui::app::{
    Action, AddProfileField, AddProfileFormState, App, ComposerOverlay, EditFieldOverlay, Effect,
    KeyContext, Keymap, Msg, Overlay, PaletteOverlay, ProfileOverlay, ProfilePickerState,
    ProfileTestStatus, Screen, TokenSourceKind, update,
};
use jtui::backend::connect_profile;
use jtui::cache::CacheStore;
use jtui::config::{
    AuthMode, Config, DeploymentMode, ProfileConfig, SavedFilter, config_backup_path,
};
use jtui::domain::{
    DeploymentType, FieldMeta, Issue, SearchPage, StatusCategory, User, parse_jira_timestamp_unix,
};
use jtui::media::DiskCache;
use jtui::ui;
use jtui::ui::form::FormState;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;
use unicode_width::UnicodeWidthStr;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn temp_test_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "jtui-ux9-{tag}-{}-{seq}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn render_text(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| ui::view(frame, app))
        .expect("render frame");
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..height {
        let mut line = String::new();
        let mut x = 0_u16;
        while x < width {
            let sym = buf[(x, y)].symbol();
            line.push_str(sym);
            let w = UnicodeWidthStr::width(sym).max(1) as u16;
            x = x.saturating_add(w);
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn sample_two_profile_config(cloud_url: &str, dc_url: &str) -> Config {
    let mut profiles = BTreeMap::new();
    profiles.insert(
        "cloud_a".to_string(),
        ProfileConfig {
            base_url: cloud_url.to_string(),
            email: Some("alice@example.com".to_string()),
            auth: AuthMode::Basic,
            token_command: Some("printf fake-cloud-token".to_string()),
            default_project: Some("PROJ".to_string()),
            deployment: DeploymentMode::Auto,
            filters: vec![SavedFilter {
                name: "My issues".to_string(),
                jql: "project = PROJ ORDER BY updated DESC".to_string(),
            }],
            ..ProfileConfig::default()
        },
    );
    profiles.insert(
        "dc_b".to_string(),
        ProfileConfig {
            base_url: dc_url.to_string(),
            auth: AuthMode::Bearer,
            token_command: Some("printf fake-dc-pat".to_string()),
            default_project: Some("OPS".to_string()),
            deployment: DeploymentMode::Auto,
            filters: vec![SavedFilter {
                name: "Ops queue".to_string(),
                jql: "project = OPS ORDER BY updated DESC".to_string(),
            }],
            ..ProfileConfig::default()
        },
    );
    Config {
        default_profile: Some("cloud_a".to_string()),
        profiles,
        ..Config::default()
    }
}

async fn mount_cloud_mocks(server: &MockServer, search_delay: Option<Duration>) {
    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "baseUrl": server.uri(),
            "version": "1001.0.0-SNAPSHOT",
            "deploymentType": "Cloud",
            "serverTitle": "Fake Cloud Site"
        })))
        .mount(server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/myself"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "accountId": "acc-alice",
            "displayName": "Alice Nguyen",
            "emailAddress": "alice@example.com",
            "active": true
        })))
        .mount(server)
        .await;

    let mut search_resp = ResponseTemplate::new(200).set_body_json(json!({
        "isLast": true,
        "issues": [{
            "id": "10001",
            "key": "PROJ-101",
            "fields": {
                "summary": "Cloud issue on profile A",
                "issuetype": { "name": "Bug" },
                "status": { "name": "In Progress", "statusCategory": { "key": "indeterminate" } },
                "priority": { "name": "High" },
                "updated": "2026-12-17T10:00:00.000+0000"
            }
        }]
    }));
    if let Some(delay) = search_delay {
        search_resp = search_resp.set_delay(delay);
    }

    Mock::given(method("POST"))
        .and(path("/rest/api/3/search/jql"))
        .respond_with(search_resp)
        .mount(server)
        .await;
}

async fn mount_dc_mocks(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "baseUrl": server.uri(),
            "version": "9.12.4",
            "deploymentType": "DataCenter",
            "serverTitle": "Fake DC Site"
        })))
        .mount(server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/myself"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "minh",
            "key": "JIRAUSER1001",
            "displayName": "Minh Pham",
            "emailAddress": "minh@example.internal",
            "active": true
        })))
        .mount(server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/2/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "startAt": 0,
            "maxResults": 50,
            "total": 1,
            "issues": [{
                "id": "20001",
                "key": "OPS-501",
                "fields": {
                    "summary": "Data Center issue on profile B",
                    "issuetype": { "name": "Task" },
                    "status": { "name": "Open", "statusCategory": { "key": "new" } },
                    "priority": { "name": "Medium" },
                    "updated": "2026-12-17T11:00:00.000+0000"
                }
            }]
        })))
        .mount(server)
        .await;
}

async fn drain_messages_until(
    app: &mut App,
    session: &mut RuntimeSession,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>,
    timeout_ms: u64,
    mut pred: impl FnMut(&App) -> bool,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
    while !pred(app) {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::select! {
            _ = tokio::time::sleep(remaining) => break,
            Some(prepared) = session.recv_prepared_switch() => {
                let effs = session.commit_prepared_switch(app, prepared);
                session.spawn_effects(effs, app);
            }
            Some(msg) = rx.recv() => {
                let effs = update(app, msg);
                session.spawn_effects(effs, app);
            }
        }
    }
}

#[tokio::test]
async fn integration_switch_cloud_to_dc_isolates_backends_caches_panel_layouts_and_drops_delayed_responses()
 {
    let temp = temp_test_dir("switch-e2e");
    let cache_root = temp.join("cache-root");
    let cfg_path = temp.join("config.toml");

    let cloud_server = MockServer::start().await;
    let dc_server = MockServer::start().await;
    mount_cloud_mocks(&cloud_server, None).await;
    mount_dc_mocks(&dc_server).await;

    let config = sample_two_profile_config(&cloud_server.uri(), &dc_server.uri());
    config.save_to_path(&cfg_path).expect("write temp config");

    let profile_a = config.profiles.get("cloud_a").unwrap().clone();
    let token_a = profile_a.resolve_token().expect("resolve fake token A");
    let backend_a = connect_profile(&profile_a, token_a)
        .await
        .expect("connect A");
    let cache_a = Arc::new(
        CacheStore::open_for_profile_in(&cache_root, "cloud_a", &profile_a.base_url)
            .expect("open cache A"),
    );
    let cache_a_path = cache_a.path().unwrap().to_path_buf();
    let disk_cache_a = Arc::new(DiskCache::new(
        cache_root.join("attachments").join("a"),
        1024 * 1024,
    ));

    let mut app = App::new(
        config.clone(),
        "cloud_a".to_string(),
        &profile_a,
        backend_a.deployment_type(),
    );
    app.config_path = Some(cfg_path.clone());
    app.terminal_size = (180, 40);
    app.cache_enabled = true;

    let (mut session, mut rx) = RuntimeSession::new(
        backend_a,
        disk_cache_a,
        Some(Arc::clone(&cache_a)),
        1024 * 1024,
        app.profile_gen,
    );
    session = session.with_cache_root(cache_root.clone());

    // Initial startup load on profile A.
    let init_effs = app.startup_effects();
    session.spawn_effects(init_effs, &app);
    drain_messages_until(&mut app, &mut session, &mut rx, 3000, |a| {
        a.current_user.is_some() && !a.list.issues.is_empty()
    })
    .await;

    assert_eq!(app.profile_name, "cloud_a");
    assert_eq!(app.deployment, DeploymentType::Cloud);
    assert_eq!(app.list.issues[0].key, "PROJ-101");
    assert_eq!(
        app.current_user.as_ref().unwrap().display_name,
        "Alice Nguyen"
    );

    // Customize panel split on profile A (`58 -> 63`) and wait briefly for SQLite write.
    let panel_effs_a = update(&mut app, Msg::Key(key(KeyCode::Char('>'))));
    assert_eq!(app.panels.list_split_override, Some(63));
    session.spawn_effects(panel_effs_a, &app);
    tokio::time::sleep(Duration::from_millis(80)).await;

    // Kick off an extra refresh on A (generation 1) right before switching to B.
    let gen_a = app.profile_gen;
    let extra_a_effs = update(&mut app, Msg::Key(key(KeyCode::Char('r'))));
    session.spawn_effects(extra_a_effs, &app);

    // Open profile picker with `P`, move down from `cloud_a` -> `dc_b`, press Enter.
    let _ = update(&mut app, Msg::Key(key(KeyCode::Char('P'))));
    assert!(matches!(app.overlay, Some(Overlay::Profile(_))));
    let _ = update(&mut app, Msg::Key(key(KeyCode::Char('j'))));
    let switch_effs = update(&mut app, Msg::Key(key(KeyCode::Enter)));
    assert!(switch_effs.iter().any(
        |e| matches!(e, Effect::SwitchProfile { profile_name, .. } if profile_name == "dc_b")
    ));
    session.spawn_effects(switch_effs, &app);

    // Wait for B to commit and load its own user + search results.
    drain_messages_until(&mut app, &mut session, &mut rx, 4000, |a| {
        a.profile_name == "dc_b"
            && a.current_user
                .as_ref()
                .is_some_and(|u| u.display_name == "Minh Pham")
            && a.list.issues.iter().any(|i| i.key == "OPS-501")
    })
    .await;

    assert_eq!(app.profile_name, "dc_b");
    assert_eq!(app.deployment, DeploymentType::DataCenter);
    assert_eq!(app.profile_gen, gen_a + 1);
    assert_eq!(app.list.issues.len(), 1);
    assert_eq!(app.list.issues[0].key, "OPS-501");
    assert_eq!(
        app.panels
            .list_split_override
            .unwrap_or(app.panels.default_list_split),
        58,
        "profile B uses its own default split"
    );

    // Verify caches are two distinct SQLite files.
    let cache_b_path = session
        .sqlite_cache()
        .and_then(|s| s.path().map(PathBuf::from))
        .expect("profile B opened its own SQLite cache");
    assert_ne!(cache_a_path, cache_b_path);
    assert!(cache_a_path.exists());
    assert!(cache_b_path.exists());

    // Record Cloud server A request count now; subsequent refresh on B MUST NOT touch A.
    let a_reqs_after_switch = cloud_server
        .received_requests()
        .await
        .expect("requests A")
        .len();
    let b_reqs_before_refresh = dc_server
        .received_requests()
        .await
        .expect("requests B")
        .len();
    assert!(
        b_reqs_before_refresh >= 3,
        "B hit serverInfo + myself + search"
    );

    let refresh_b = update(&mut app, Msg::Key(key(KeyCode::Char('r'))));
    session.spawn_effects(refresh_b, &app);
    tokio::time::sleep(Duration::from_millis(120)).await;
    drain_messages_until(&mut app, &mut session, &mut rx, 1500, |a| !a.list.loading).await;

    let a_reqs_final = cloud_server
        .received_requests()
        .await
        .expect("requests A final")
        .len();
    let b_reqs_final = dc_server
        .received_requests()
        .await
        .expect("requests B final")
        .len();
    assert_eq!(
        a_reqs_final, a_reqs_after_switch,
        "profile A server must receive zero requests after switching to B"
    );
    assert!(
        b_reqs_final > b_reqs_before_refresh,
        "profile B server must receive refresh requests"
    );

    // Simulate a delayed profile-A response arriving after the switch: must be dropped cleanly
    // and never mutate B's state or B's SQLite cache.
    let delayed_a_msg = Msg::ForProfile {
        profile_gen: gen_a,
        msg: Box::new(Msg::SearchLoaded {
            seq: app.list.search_seq,
            append: false,
            result: Ok(SearchPage {
                issues: vec![Issue {
                    key: "PROJ-STALE-999".to_string(),
                    summary: "Should be dropped".to_string(),
                    ..Issue::default()
                }],
                next: None,
                total: Some(1),
                is_last: true,
            }),
        }),
    };
    let stale_effs = update(&mut app, delayed_a_msg);
    assert!(stale_effs.is_empty());
    assert_eq!(app.list.issues[0].key, "OPS-501");
    let cache_b = session.sqlite_cache().unwrap();
    assert!(
        cache_b
            .get_issue("PROJ-STALE-999")
            .expect("query B cache")
            .is_none(),
        "stale A issue must never leak into B's cache"
    );

    // Customize profile B's panel split (`58 -> 73`), persist, then switch back to A and verify
    // A's persisted `63%` panel layout is restored from A's SQLite cache!
    for _ in 0..3 {
        let effs = update(&mut app, Msg::Key(key(KeyCode::Char('>'))));
        session.spawn_effects(effs, &app);
    }
    assert_eq!(app.panels.list_split_override, Some(73));
    tokio::time::sleep(Duration::from_millis(80)).await;

    let back_to_a = app.request_profile_switch("cloud_a");
    session.spawn_effects(back_to_a, &app);
    drain_messages_until(&mut app, &mut session, &mut rx, 3000, |a| {
        a.profile_name == "cloud_a"
    })
    .await;
    assert_eq!(
        app.panels.list_split_override,
        Some(63),
        "switching back to profile A restores A's persisted panel split"
    );

    let _ = fs::remove_dir_all(&temp);
}

#[tokio::test]
async fn missing_token_keeps_current_profile_active_with_error_in_picker() {
    let temp = temp_test_dir("missing-token");
    let cache_root = temp.join("cache-root");
    let cloud_server = MockServer::start().await;
    mount_cloud_mocks(&cloud_server, None).await;

    let mut profiles = BTreeMap::new();
    let profile_a = ProfileConfig {
        base_url: cloud_server.uri(),
        email: Some("alice@example.com".to_string()),
        auth: AuthMode::Basic,
        token_command: Some("printf fake-cloud-token".to_string()),
        default_project: Some("PROJ".to_string()),
        deployment: DeploymentMode::Cloud,
        ..ProfileConfig::default()
    };
    let profile_b = ProfileConfig {
        base_url: "https://unreachable.example.internal".to_string(),
        auth: AuthMode::Bearer,
        token_env: Some("JTUI_TEST_DEFINITELY_UNSET_TOKEN_VAR".to_string()),
        deployment: DeploymentMode::DataCenter,
        ..ProfileConfig::default()
    };
    profiles.insert("cloud_a".to_string(), profile_a.clone());
    profiles.insert("missing_b".to_string(), profile_b);
    let config = Config {
        default_profile: Some("cloud_a".to_string()),
        profiles,
        ..Config::default()
    };

    let token_a = profile_a.resolve_token().unwrap();
    let backend_a = connect_profile(&profile_a, token_a).await.unwrap();
    let disk_cache = Arc::new(DiskCache::new(cache_root.join("att"), 1024 * 1024));
    let mut app = App::new(
        config,
        "cloud_a".to_string(),
        &profile_a,
        DeploymentType::Cloud,
    );
    let initial_gen = app.profile_gen;

    let (mut session, mut rx) =
        RuntimeSession::new(backend_a, disk_cache, None, 1024 * 1024, app.profile_gen);
    session = session.with_cache_root(cache_root);

    let effs = app.request_profile_switch("missing_b");
    session.spawn_effects(effs, &app);

    drain_messages_until(&mut app, &mut session, &mut rx, 2000, |a| {
        matches!(
            a.overlay.as_ref(),
            Some(Overlay::Profile(po)) if matches!(po.as_ref(), ProfileOverlay::Picker(p) if p.error.is_some())
        )
    })
    .await;

    // Must remain on cloud_a with unchanged generation and helpful inline error in picker.
    assert_eq!(app.profile_name, "cloud_a");
    assert_eq!(app.profile_gen, initial_gen);
    match app.overlay.as_ref() {
        Some(Overlay::Profile(po)) => match po.as_ref() {
            ProfileOverlay::Picker(picker) => {
                let err = picker.error.as_deref().expect("inline error shown");
                assert!(err.contains("JTUI_TEST_DEFINITELY_UNSET_TOKEN_VAR"));
                assert!(err.contains("export JTUI_TEST_DEFINITELY_UNSET_TOKEN_VAR"));
                assert!(picker.connecting_to.is_none());
            }
            ProfileOverlay::AddForm(_) => panic!("expected picker overlay"),
        },
        other => panic!("expected Profile picker overlay with error, got {other:?}"),
    }

    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn switching_to_active_profile_is_noop_toast_and_dirty_draft_prompts_before_switching() {
    let config = sample_two_profile_config(
        "https://work.atlassian.net",
        "https://jira.example.internal",
    );
    let profile_a = config.profiles.get("cloud_a").unwrap().clone();
    let mut app = App::new(
        config,
        "cloud_a".to_string(),
        &profile_a,
        DeploymentType::Cloud,
    );

    // 1. Switching to the already active profile is a no-op toast.
    let noop_effs = app.request_profile_switch("cloud_a");
    assert!(noop_effs.is_empty());
    assert!(app.overlay.is_none());
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.message.contains("Already using profile cloud_a"))
    );

    // 2. Dirty comment composer prompts discard; `n` restores the exact draft; `y` switches.
    let mut composer =
        ComposerOverlay::new_comment(1, "PROJ-101".to_string(), DeploymentType::Cloud);
    composer.handle_key(key(KeyCode::Char('h')));
    composer.handle_key(key(KeyCode::Char('i')));
    assert!(composer.is_dirty());
    app.overlay = Some(Overlay::Composer(Box::new(composer)));

    let effs = app.request_profile_switch("dc_b");
    assert!(effs.is_empty(), "must wait for discard confirmation");
    assert!(matches!(app.overlay, Some(Overlay::Confirm(_))));

    // Cancel discard (`n`): composer draft is restored intact.
    let _ = update(&mut app, Msg::Key(key(KeyCode::Char('n'))));
    match app.overlay.as_ref() {
        Some(Overlay::Composer(restored)) => assert_eq!(restored.markdown_text(), "hi"),
        other => panic!("expected dirty composer restored on cancel, got {other:?}"),
    }

    // Request switch again and confirm discard (`y`): emits SwitchProfile.
    let _ = app.request_profile_switch("dc_b");
    assert!(matches!(app.overlay, Some(Overlay::Confirm(_))));
    let confirmed_effs = update(&mut app, Msg::Key(key(KeyCode::Char('y'))));
    assert!(confirmed_effs.iter().any(|e| matches!(
        e,
        Effect::SwitchProfile { profile_name, .. } if profile_name == "dc_b"
    )));

    // 3. Dirty field edit form also prompts discard before switching.
    let summary_meta = FieldMeta {
        key: "summary".to_string(),
        name: "Summary".to_string(),
        required: true,
        schema_type: "string".to_string(),
        schema_system: Some("summary".to_string()),
        ..FieldMeta::default()
    };
    let mut form = FormState::from_edit_fields(std::slice::from_ref(&summary_meta), None, None);
    form.handle_key(key(KeyCode::Char('X')));
    assert!(form.is_dirty());
    app.overlay = Some(Overlay::EditField(Box::new(EditFieldOverlay::direct_form(
        1,
        "PROJ-101".to_string(),
        "Old summary".to_string(),
        summary_meta,
        form,
    ))));
    let edit_effs = app.open_profile_picker();
    assert!(edit_effs.is_empty());
    assert!(matches!(app.overlay, Some(Overlay::Confirm(_))));
    let _ = update(&mut app, Msg::Key(key(KeyCode::Esc)));
    assert!(matches!(app.overlay, Some(Overlay::EditField(_))));
}

#[test]
fn palette_fuzzy_completes_profile_names_and_key_override_works_without_leaking_into_inputs() {
    let mut config = sample_two_profile_config(
        "https://work.atlassian.net",
        "https://jira.example.internal",
    );
    config
        .keys
        .insert("ctrl+g".to_string(), "profile_switch".to_string());
    let profile_a = config.profiles.get("cloud_a").unwrap().clone();
    let mut app = App::new(
        config,
        "cloud_a".to_string(),
        &profile_a,
        DeploymentType::Cloud,
    );

    // Keymap override works across List, Detail, Board, and ImageViewer and shows in `?` help.
    for ctx in [
        KeyContext::List,
        KeyContext::Detail,
        KeyContext::Board,
        KeyContext::ImageViewer,
    ] {
        assert_eq!(
            app.keymap.resolve(ctx, ctrl('g')),
            Some(Action::ProfileSwitch)
        );
    }
    let sections = app.keymap.help_sections(KeyContext::List, 1);
    assert!(
        sections
            .iter()
            .flat_map(|s| s.rows.iter())
            .any(|r| r.description.contains("Switch Jira profile"))
    );

    // Default keymap binds `P` across all 4 screens.
    let default_km = Keymap::default();
    for ctx in [
        KeyContext::List,
        KeyContext::Detail,
        KeyContext::Board,
        KeyContext::ImageViewer,
    ] {
        assert_eq!(
            default_km.resolve(ctx, key(KeyCode::Char('P'))),
            Some(Action::ProfileSwitch)
        );
    }

    // Pressing `P` inside `/` fuzzy filter types 'P' and does NOT open profile switcher.
    let _ = update(&mut app, Msg::Key(key(KeyCode::Char('/'))));
    let _ = update(&mut app, Msg::Key(key(KeyCode::Char('P'))));
    assert!(app.overlay.is_none());
    assert_eq!(app.list.fuzzy_query.as_str(), "P");
    let _ = update(&mut app, Msg::Key(key(KeyCode::Esc)));

    // Palette entry "Switch profile…" opens picker; `:profile d` fuzzy-completes `dc_b`.
    let mut palette = PaletteOverlay::from_app(&app);
    assert!(
        palette
            .entries
            .iter()
            .any(|e| e.label == ":profile" && e.description.contains("Switch profile…"))
    );
    palette.query.set_text("profile d");
    palette.recompute_fuzzy();
    assert_eq!(
        palette.selected_entry().map(|e| e.label.as_str()),
        Some(":profile dc_b")
    );
    assert!(palette.autocomplete_selected());
    assert_eq!(palette.query.as_str(), "profile dc_b");
}

#[tokio::test]
async fn in_app_set_default_and_add_profile_test_connection_and_atomic_save_preserve_comments() {
    let temp = temp_test_dir("add-and-default");
    let cache_root = temp.join("cache-root");
    let cfg_path = temp.join("config.toml");

    let cloud_server = MockServer::start().await;
    let dc_server = MockServer::start().await;
    mount_cloud_mocks(&cloud_server, None).await;
    mount_dc_mocks(&dc_server).await;

    let initial_toml = format!(
        "\
# Top comment must stay intact
default_profile = \"cloud_a\" # keep inline comment

# Profile A comment
[profiles.cloud_a]
base_url = \"{}\"
email = \"alice@example.com\"
auth = \"basic\"
token_command = \"printf fake-cloud-token\"
default_project = \"PROJ\"
deployment = \"cloud\"

# UI preferences comment
[ui]
theme = \"dark\"
",
        cloud_server.uri()
    );
    fs::write(&cfg_path, &initial_toml).expect("write initial config");

    let config = Config::load_from_path(&cfg_path).expect("load temp config");
    let profile_a = config.profiles.get("cloud_a").unwrap().clone();
    let token_a = profile_a.resolve_token().unwrap();
    let backend_a = connect_profile(&profile_a, token_a).await.unwrap();
    let disk_cache = Arc::new(DiskCache::new(cache_root.join("att"), 1024 * 1024));

    let mut app = App::new(
        config,
        "cloud_a".to_string(),
        &profile_a,
        DeploymentType::Cloud,
    );
    app.config_path = Some(cfg_path.clone());
    let (mut session, mut rx) =
        RuntimeSession::new(backend_a, disk_cache, None, 1024 * 1024, app.profile_gen);
    session = session.with_cache_root(cache_root);

    // Open picker (`P`), press `a` to open Add Profile form.
    let _ = update(&mut app, Msg::Key(key(KeyCode::Char('P'))));
    let _ = update(&mut app, Msg::Key(key(KeyCode::Char('a'))));
    assert!(matches!(
        app.overlay.as_ref(),
        Some(Overlay::Profile(po)) if matches!(po.as_ref(), ProfileOverlay::AddForm(_))
    ));

    // Populate Add Profile form for DC profile pointing at `dc_server`.
    if let Some(Overlay::Profile(po)) = app.overlay.as_mut()
        && let ProfileOverlay::AddForm(form) = po.as_mut()
    {
        form.name.set_text("dc_new");
        form.focused = AddProfileField::Deployment;
        form.toggle_focused(); // Cloud -> Data Center (auto-switches Auth -> Bearer)
        form.base_url.set_text(dc_server.uri());
        form.token_source = TokenSourceKind::Command;
        form.token_command.set_text("printf fake-dc-pat");
        form.default_project.set_text("ops");
        form.board_id.set_text("42");
    }

    // Run "Test connection" (`Ctrl+T`) against wiremock DC server.
    let test_effs = update(&mut app, Msg::Key(ctrl('t')));
    assert!(
        test_effs
            .iter()
            .any(|e| matches!(e, Effect::TestProfileConnection { .. }))
    );
    session.spawn_effects(test_effs, &app);

    drain_messages_until(&mut app, &mut session, &mut rx, 3000, |a| {
        matches!(
            a.overlay.as_ref(),
            Some(Overlay::Profile(po))
                if matches!(po.as_ref(), ProfileOverlay::AddForm(f) if matches!(f.test_status, ProfileTestStatus::Passed { .. }))
        )
    })
    .await;

    if let Some(Overlay::Profile(po)) = app.overlay.as_ref()
        && let ProfileOverlay::AddForm(form) = po.as_ref()
    {
        match &form.test_status {
            ProfileTestStatus::Passed { summary } => {
                assert!(summary.contains("Minh Pham"));
                assert!(summary.contains("Jira Data Center"));
            }
            other => panic!("expected Passed test status, got {other:?}"),
        }
    }

    // Save profile (`Ctrl+S`): writes atomically, preserves comments, creates config.toml.bak,
    // and prompts to switch to `dc_new`.
    let save_effs = update(&mut app, Msg::Key(ctrl('s')));
    assert!(save_effs.iter().any(
        |e| matches!(e, Effect::SaveNewProfile { profile_name, .. } if profile_name == "dc_new")
    ));
    session.spawn_effects(save_effs, &app);

    drain_messages_until(&mut app, &mut session, &mut rx, 3000, |a| {
        matches!(a.overlay, Some(Overlay::Confirm(_)))
    })
    .await;

    let bak_path = config_backup_path(&cfg_path);
    assert!(
        bak_path.exists(),
        "first in-app write creates config.toml.bak"
    );
    assert_eq!(fs::read_to_string(&bak_path).unwrap(), initial_toml);

    let after_save = fs::read_to_string(&cfg_path).unwrap();
    assert!(
        after_save.starts_with(&initial_toml),
        "existing comments, ordering, and profiles stay byte-identical"
    );
    assert!(after_save.contains("[profiles.dc_new]"));
    assert!(after_save.contains("[[profiles.dc_new.filters]]"));

    // Decline immediate switch (`n`), re-open picker (`P`), press `d` on `dc_new` to set default.
    let _ = update(&mut app, Msg::Key(key(KeyCode::Char('n'))));
    assert_eq!(app.profile_name, "cloud_a");
    let _ = update(&mut app, Msg::Key(key(KeyCode::Char('P'))));
    let _ = update(&mut app, Msg::Key(key(KeyCode::Char('j')))); // cloud_a -> dc_new
    let def_effs = update(&mut app, Msg::Key(key(KeyCode::Char('d'))));
    session.spawn_effects(def_effs, &app);

    drain_messages_until(&mut app, &mut session, &mut rx, 3000, |a| {
        a.config.default_profile.as_deref() == Some("dc_new")
    })
    .await;

    // Backup file must still equal the original before the first write.
    assert_eq!(fs::read_to_string(&bak_path).unwrap(), initial_toml);
    let after_default = fs::read_to_string(&cfg_path).unwrap();
    assert!(after_default.contains("default_profile = \"dc_new\" # keep inline comment"));
    assert!(after_default.contains("# UI preferences comment"));

    let _ = fs::remove_dir_all(&temp);
}

fn snapshot_fixture_app() -> App {
    let mut profiles = BTreeMap::new();
    let work = ProfileConfig {
        base_url: "https://example-site.atlassian.net".to_string(),
        email: Some("minh@example.com".to_string()),
        auth: AuthMode::Basic,
        token_env: Some("JIRA_API_TOKEN".to_string()),
        default_project: Some("PROJ".to_string()),
        deployment: DeploymentMode::Cloud,
        filters: vec![
            SavedFilter {
                name: "My issues".to_string(),
                jql: "assignee = currentUser() ORDER BY updated DESC".to_string(),
            },
            SavedFilter {
                name: "In progress".to_string(),
                jql: "statusCategory = \"In Progress\" ORDER BY updated DESC".to_string(),
            },
        ],
        ..ProfileConfig::default()
    };
    let dc_ops = ProfileConfig {
        base_url: "https://jira.example.internal".to_string(),
        auth: AuthMode::Bearer,
        token_env: Some("JIRA_DC_PAT".to_string()),
        default_project: Some("OPS".to_string()),
        deployment: DeploymentMode::DataCenter,
        ..ProfileConfig::default()
    };
    let staging = ProfileConfig {
        base_url: "https://staging-eu.atlassian.net".to_string(),
        email: Some("alice@example.com".to_string()),
        auth: AuthMode::Basic,
        token_env: Some("STAGING_TOKEN".to_string()),
        default_project: Some("STG".to_string()),
        deployment: DeploymentMode::Cloud,
        ..ProfileConfig::default()
    };
    profiles.insert("work".to_string(), work.clone());
    profiles.insert("dc_ops".to_string(), dc_ops);
    profiles.insert("staging".to_string(), staging);

    let config = Config {
        default_profile: Some("work".to_string()),
        profiles,
        ..Config::default()
    };
    let mut app = App::new(config, "work".to_string(), &work, DeploymentType::Cloud);
    app.now_unix_secs =
        parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("valid fixed clock");
    app.current_user = Some(User {
        id: "acc-minh".to_string(),
        display_name: "Minh Pham".to_string(),
        handle: Some("minh".to_string()),
        email: Some("minh@example.com".to_string()),
        active: true,
    });
    app.list.issues = vec![Issue {
        key: "PROJ-1042".to_string(),
        summary: "Verify profile switcher header chip across widths".to_string(),
        issue_type: "Task".to_string(),
        status: "In Progress".to_string(),
        status_category: StatusCategory::InProgress,
        priority: Some("High".to_string()),
        updated: Some("2026-12-17T10:08:00.000+0700".to_string()),
        ..Issue::default()
    }];
    app.list.recompute_fuzzy();
    app
}

#[test]
fn snapshots_header_chip_narrow_and_wide() {
    let app = snapshot_fixture_app();
    let wide = render_text(&app, 140, 14);
    assert!(wide.contains("⇄ work · example-site.atlassian.net"));
    assert!(wide.contains("P profile"));
    insta::assert_snapshot!("profile_header_wide_140x14", wide);

    let narrow = render_text(&app, 72, 14);
    assert!(
        narrow.contains("⇄ work"),
        "profile name must never be truncated"
    );
    assert!(
        !narrow.contains("example-site.atlassian.net"),
        "host must be truncated/dropped on narrow header"
    );
    insta::assert_snapshot!("profile_header_narrow_72x14", narrow);

    // Ensure profile chip stays visible on Board screen too.
    let mut board_app = snapshot_fixture_app();
    board_app.screens.push(Screen::Board);
    board_app.board.board_name = "Core Board".to_string();
    let board_narrow = render_text(&board_app, 72, 14);
    assert!(board_narrow.contains("⇄ work"));
}

#[test]
fn snapshots_profile_picker_narrow_and_wide() {
    let mut app = snapshot_fixture_app();
    let picker = ProfilePickerState::from_config(&app.config, &app.profile_name, app.deployment);
    app.overlay = Some(Overlay::Profile(Box::new(ProfileOverlay::Picker(picker))));

    let wide = render_text(&app, 140, 26);
    assert!(wide.contains("Switch Profile"));
    assert!(wide.contains("＋ Add profile…"));
    insta::assert_snapshot!("profile_picker_wide_140x26", wide);

    let narrow = render_text(&app, 76, 20);
    assert!(narrow.contains("Switch Profile"));
    assert!(narrow.contains("＋ Add profile…"));
    insta::assert_snapshot!("profile_picker_narrow_76x20", narrow);
}

#[test]
fn snapshots_add_profile_form_narrow_and_wide() {
    let mut app = snapshot_fixture_app();
    let mut form = AddProfileFormState::new();
    form.name.set_text("client_eu");
    form.base_url.set_text("https://client-eu.atlassian.net");
    form.email.set_text("alice@example.com");
    form.default_project.set_text("EU");
    form.test_status = ProfileTestStatus::Passed {
        summary: "Connected as Alice Nguyen (@alice) · Jira Cloud".to_string(),
    };
    app.overlay = Some(Overlay::Profile(Box::new(ProfileOverlay::AddForm(
        Box::new(form),
    ))));

    let wide = render_text(&app, 140, 28);
    assert!(wide.contains("Add Jira Profile"));
    assert!(wide.contains("Test connection"));
    insta::assert_snapshot!("profile_add_form_wide_140x28", wide);

    let narrow = render_text(&app, 76, 22);
    assert!(narrow.contains("Add Jira Profile"));
    insta::assert_snapshot!("profile_add_form_narrow_76x22", narrow);
}
