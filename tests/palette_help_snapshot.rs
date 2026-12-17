//! Integration and snapshot tests for M6: Command Palette, `?` Help overlay, keymap overrides,
//! themes, toasts/spinners, error/empty states, and resize safety.

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{
    App, DetailTab, Effect, ImageViewerState, ListInputMode, Msg, Overlay, Screen, Toast,
    ToastLevel, update,
};
use jtui::config::{Config, ProfileConfig, SavedFilter};
use jtui::domain::{Attachment, DeploymentType, Issue, StatusCategory, User};
use jtui::ui;
use jtui::ui::theme::ThemeKind;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

const FIXED_NOW: i64 = 1_767_225_600; // 2026-01-01T00:00:00Z

fn render_to_string(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| ui::view(frame, app))
        .expect("draw frame");
    let buf = terminal.backend().buffer().clone();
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

fn sample_app_with_config(config: Config) -> App {
    let profile = ProfileConfig {
        base_url: "https://proj.atlassian.net".into(),
        default_project: Some("PROJ".into()),
        filters: vec![
            SavedFilter {
                name: "My issues".into(),
                jql: "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"
                    .into(),
            },
            SavedFilter {
                name: "In progress".into(),
                jql: "project = PROJ AND statusCategory = \"In Progress\" ORDER BY updated DESC"
                    .into(),
            },
            SavedFilter {
                name: "Current sprint".into(),
                jql: "project = PROJ AND sprint in openSprints() ORDER BY updated DESC".into(),
            },
        ],
        ..ProfileConfig::default()
    };

    let mut app = App::new(config, "work".into(), &profile, DeploymentType::Cloud);
    app.now_unix_secs = FIXED_NOW;
    app.current_user = Some(User {
        id: "acc-alice".into(),
        display_name: "Alice Nguyen".into(),
        email: Some("alice@example.com".into()),
        handle: Some("alice".into()),
        active: true,
    });
    app.list.active_filter = Some(2);
    app.list.active_jql = profile.filters[2].jql.clone();
    app.list.filter_counts = vec![Some(6), Some(4), Some(12)];
    app.list.issues = vec![
        Issue {
            key: "PROJ-1042".into(),
            summary: "Fix Vietnamese table column clipping on long titles".into(),
            issue_type: "Bug".into(),
            status: "In Progress".into(),
            status_category: StatusCategory::InProgress,
            priority: Some("High".into()),
            assignee: app.current_user.clone(),
            updated: Some("2025-12-31T23:48:00.000+0000".into()),
            image_count: 2,
            comment_count: 3,
            components: vec!["frontend".into(), "ui-table".into()],
            epic_key: Some("PROJ-980".into()),
            epic_summary: Some("UX Polish Q4".into()),
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1048".into(),
            summary: "Add multi-currency rounding for VND and USD".into(),
            issue_type: "Story".into(),
            status: "New".into(),
            status_category: StatusCategory::ToDo,
            priority: Some("Medium".into()),
            updated: Some("2025-12-31T23:32:00.000+0000".into()),
            image_count: 1,
            comment_count: 2,
            ..Issue::default()
        },
        Issue {
            key: "PROJ-1045".into(),
            summary: "Update booking search filter".into(),
            issue_type: "Task".into(),
            status: "Ready for staging".into(),
            status_category: StatusCategory::Review,
            priority: Some("High".into()),
            updated: Some("2025-12-31T23:00:00.000+0000".into()),
            comment_count: 4,
            ..Issue::default()
        },
    ];
    app.list.recompute_fuzzy();
    app.record_recent_issue(
        "PROJ-980",
        "UX Polish Q4 epic tracker",
        "In Progress",
        StatusCategory::InProgress,
    );
    app
}

fn type_str(app: &mut App, text: &str) {
    for ch in text.chars() {
        let _ = update(
            app,
            Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
        );
    }
}

#[test]
fn palette_dispatch_works_from_list_detail_and_image_viewer() {
    let mut app = sample_app_with_config(Config::default());

    // 1. Open palette via `Ctrl+P`, type `open PROJ-999`, press Enter -> pushes Detail from List.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
    );
    assert!(matches!(app.overlay, Some(Overlay::Palette(_))));
    type_str(&mut app, "open proj-999");
    let effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(app.overlay.is_none());
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.key == "PROJ-999"
    ));
    assert!(matches!(
        effects.as_slice(),
        [Effect::FetchIssue { key, .. }] if key == "PROJ-999"
    ));

    // 2. From Detail, open palette via `:`, type bare `PROJ-1048`, press Enter -> stacks PROJ-1048.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "PROJ-1048");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.key == "PROJ-1048"
    ));
    assert_eq!(app.detail_breadcrumb_keys(), vec!["PROJ-999", "PROJ-1048"]);

    // 3. Push ImageViewer and run `open PROJ-1045` from ImageViewer via palette.
    let viewer = ImageViewerState::new(
        "PROJ-1048".into(),
        vec![Attachment {
            id: "att-1".into(),
            filename: "screen.png".into(),
            mime_type: "image/png".into(),
            ..Attachment::default()
        }],
        None,
    )
    .expect("viewer");
    app.screens.push(Screen::ImageViewer(Box::new(viewer)));

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    assert!(matches!(app.overlay, Some(Overlay::Palette(_))));
    type_str(&mut app, "open PROJ-1045");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.key == "PROJ-1045"
    ));

    // 4. `move Ready for staging` opens transition modal targeting Ready for staging.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "move Ready for staging");
    let move_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.overlay,
        Some(Overlay::Transition(ref tr)) if tr.issue_key == "PROJ-1045" && tr.target_status.as_deref() == Some("Ready for staging")
    ));
    assert!(matches!(
        move_effects.as_slice(),
        [Effect::FetchTransitions { key, .. }] if key == "PROJ-1045"
    ));
    // Close transition modal.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
    );

    // 5. `copy key`, `copy url`, and `browser` emit expected effects.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "copy url");
    let copy_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(
        copy_effects.as_slice(),
        [Effect::CopyToClipboard { label: "URL", text }] if text == "https://proj.atlassian.net/browse/PROJ-1045"
    ));

    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "browser");
    let browser_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(
        browser_effects.as_slice(),
        [Effect::OpenBrowser { key, .. }] if key == "PROJ-1045"
    ));

    // 6. `filter In progress` switches back to List and searches that filter.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "filter In progress");
    let filter_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(app.active_screen(), &Screen::List);
    assert_eq!(app.list.active_filter, Some(1));
    assert!(matches!(filter_effects.as_slice(), [Effect::Search { .. }]));

    // 7. `jql project = PROJ ORDER BY created DESC` runs custom JQL directly.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "jql project = PROJ ORDER BY created DESC");
    let jql_effects = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(app.list.active_jql, "project = PROJ ORDER BY created DESC");
    assert!(app.list.active_filter.is_none());
    assert!(matches!(jql_effects.as_slice(), [Effect::Search { .. }]));

    // 8. `theme light` and `theme toggle` update active theme live.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "theme light");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert_eq!(app.theme_kind, ThemeKind::Light);

    // 9. `quit` exits cleanly.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    type_str(&mut app, "quit");
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(app.should_quit);
}

#[test]
fn palette_tab_autocomplete_and_recent_issue_fuzzy_search_work() {
    let mut app = sample_app_with_config(Config::default());
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );

    // Fuzzy match recent issue PROJ-980 by summary keyword "tracker".
    type_str(&mut app, "tracker");
    if let Some(Overlay::Palette(ref p)) = app.overlay {
        let sel = p.selected_entry().expect("matched recent issue");
        assert_eq!(sel.label, "PROJ-980");
    } else {
        panic!("expected palette overlay");
    }

    // Tab autocompletes `open PROJ-980`.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
    );
    if let Some(Overlay::Palette(ref p)) = app.overlay {
        assert_eq!(p.query, "open PROJ-980");
    } else {
        panic!("expected palette overlay");
    }

    // Enter executes `open PROJ-980`.
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    assert!(matches!(
        app.active_screen(),
        Screen::Detail(d) if d.key == "PROJ-980"
    ));
}

#[test]
fn startup_surfaces_keymap_validation_errors_and_toast_expires_on_tick() {
    let mut keys = BTreeMap::new();
    keys.insert("ctrl+k".to_string(), "palette".to_string());
    keys.insert("bad_scope.x".to_string(), "refresh".to_string());
    keys.insert("list.z".to_string(), "nonexistent".to_string());

    let mut cfg = Config {
        keys,
        ..Config::default()
    };
    cfg.ui.theme = "neon".to_string();

    let mut app = sample_app_with_config(cfg);
    assert_eq!(app.startup_warnings.len(), 3);
    assert_eq!(app.theme_kind, ThemeKind::Dark);

    let _ = app.startup_effects();
    let toast = app.toast.as_ref().expect("startup validation toast");
    assert_eq!(toast.level, ToastLevel::Error);
    assert!(toast.message.contains("Config warnings (3)"));

    // Toast stays before expiry and clears on Tick at/after expiry.
    let _ = update(
        &mut app,
        Msg::Tick {
            now_unix_secs: FIXED_NOW + 2,
        },
    );
    assert!(app.toast.is_some());
    let _ = update(
        &mut app,
        Msg::Tick {
            now_unix_secs: FIXED_NOW + 10,
        },
    );
    assert!(app.toast.is_none());

    // Spinner advances while loading.
    app.list.loading = true;
    let first = app.spinner_frame();
    let _ = update(&mut app, Msg::SpinnerTick);
    assert_ne!(app.spinner_frame(), first);
}

#[test]
fn palette_b6_and_help_and_light_theme_snapshots() {
    // 1. Command palette (full list + recent issues) matching mockup B6.
    let mut app = sample_app_with_config(Config::default());
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
    );
    insta::assert_snapshot!("palette_b6_default_140x36", render_to_string(&app, 140, 36));

    // 2. Command palette fuzzy-filtered on "trans" matching mockup B6.
    type_str(&mut app, "trans");
    insta::assert_snapshot!(
        "palette_b6_fuzzy_trans_140x36",
        render_to_string(&app, 140, 36)
    );

    // 3. `?` Help overlay generated from keymap including custom `[keys]` override & warning.
    let mut cfg = Config::default();
    cfg.keys.insert("ctrl+k".to_string(), "palette".to_string());
    cfg.keys.insert("list.n".to_string(), "refresh".to_string());
    let mut help_app = sample_app_with_config(cfg);
    let _ = update(
        &mut help_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE)),
    );
    assert!(matches!(help_app.overlay, Some(Overlay::Help(_))));
    insta::assert_snapshot!(
        "help_overlay_custom_keymap_140x36",
        render_to_string(&help_app, 140, 36)
    );

    // Close help with `?`.
    let _ = update(
        &mut help_app,
        Msg::Key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE)),
    );
    assert!(help_app.overlay.is_none());

    // 4. Light theme List snapshot.
    let mut light_cfg = Config::default();
    light_cfg.ui.theme = "light".to_string();
    let light_app = sample_app_with_config(light_cfg);
    assert_eq!(light_app.theme_kind, ThemeKind::Light);
    insta::assert_snapshot!(
        "list_light_theme_140x28",
        render_to_string(&light_app, 140, 28)
    );
}

#[test]
fn all_screens_overlays_and_error_states_survive_extreme_resizes() {
    let mut app = sample_app_with_config(Config::default());
    let sizes = [(24, 8), (40, 12), (80, 24), (140, 36), (180, 44)];

    // List error state
    app.list.issues.clear();
    app.list.recompute_fuzzy();
    app.list.last_error = Some("HTTP 503 Service Unavailable".into());
    for (w, h) in sizes {
        let _ = update(&mut app, Msg::Resize(w, h));
        let _ = render_to_string(&app, w, h);
    }

    // List with items + preview error state + toast
    app = sample_app_with_config(Config::default());
    app.preview_error = Some(("PROJ-1042".into(), "timeout".into()));
    app.set_toast(Toast {
        message: "Preview failed".into(),
        level: ToastLevel::Error,
    });
    for (w, h) in sizes {
        let _ = update(&mut app, Msg::Resize(w, h));
        let _ = render_to_string(&app, w, h);
    }

    // Detail screen across all 4 tabs in error state & loaded state
    let _ = update(
        &mut app,
        Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    if let Some(Screen::Detail(d)) = app.screens.last_mut() {
        d.error = Some("HTTP 404 Issue Does Not Exist".into());
        d.comments_error = Some("HTTP 500 Internal Server Error".into());
        d.loading = false;
    }
    for tab in [
        DetailTab::Overview,
        DetailTab::Comments,
        DetailTab::Attachments,
        DetailTab::Links,
    ] {
        if let Some(Screen::Detail(d)) = app.screens.last_mut() {
            d.tab = tab;
        }
        for (w, h) in sizes {
            let _ = render_to_string(&app, w, h);
        }
    }

    // Overlays: Palette & Help at all sizes
    app.open_palette();
    for (w, h) in sizes {
        let _ = render_to_string(&app, w, h);
    }
    app.open_help();
    for (w, h) in sizes {
        let _ = render_to_string(&app, w, h);
    }

    // List JQL edit mode at tiny size
    app.overlay = None;
    app.screens.truncate(1);
    app.list.input_mode = ListInputMode::JqlEdit;
    let _ = render_to_string(&app, 30, 10);
}
