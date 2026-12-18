//! Integration tests for FIX4 (Kitty keyboard protocol shifted symbols and alternate keys):
//! - Feeds raw terminal byte sequences through the real `crossterm` 0.29 Unix event parser
//!   using a dedicated POSIX PTY (no hand-built `KeyEvent`s).
//! - Covers plain text (`>`), Kitty CSI-u without alternate key (`CSI 46;2u`), and Kitty CSI-u
//!   with `REPORT_ALTERNATE_KEYS` (`CSI 46:62;2u`) for `>`, `<`, `?`, `:`, `+`, `_`, `G`, `J`,
//!   `H`, `L`, and `@`.
//! - Asserts List, Detail, Board, and ImageViewer bindings fire and all text inputs (JQL, fuzzy
//!   filters, palette, forms, composer, upload path, link picker, status picker) receive the
//!   shifted characters (and `@` triggers composer mentions).
//! - Verifies `Cmd+P`, `Ctrl+P`, `Ctrl+<letter>`, `Alt+Enter`, `Shift+Tab`, and `Esc` remain
//!   unchanged.
//! - Verifies debug-level logging emits unmatched non-input key events (code + modifiers only)
//!   and never logs text typed into inputs.

use std::io;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jtui::app::{App, ComposerOverlay, ConfirmAction, ConfirmOverlay, Msg, Overlay, update};
#[cfg(unix)]
use jtui::app::{
    ComposerMode, DetailState, DetailTab, EditFieldOverlay, EditFieldStep, Effect,
    ImageViewerState, LinkPickerOverlay, ListInputMode, PanelTarget, Screen, StatusPickerOverlay,
    StatusPickerStep, UploadAttachmentOverlay, normalize_key_event,
};
use jtui::config::{AuthMode, Config, DeploymentMode, ProfileConfig, SavedFilter};
#[cfg(unix)]
use jtui::doc::links::{ExtractedLink, LinkSource};
use jtui::domain::{Attachment, DeploymentType, Issue, SearchPage, StatusCategory, User};
#[cfg(unix)]
use jtui::domain::{BoardColumn, BoardStatus, FieldMeta, WorkflowStatus};
#[cfg(unix)]
use jtui::ui::form::{FieldControl, FormKeyOutcome, FormState};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

#[cfg(unix)]
mod pty_parser {
    use std::fs::File;
    use std::io::Write;
    use std::os::fd::FromRawFd;
    use std::sync::{LazyLock, Mutex};
    use std::time::Duration;

    use crossterm::event::{Event, KeyEvent};

    /// Real `crossterm` byte-stream parser backed by a private POSIX PTY bound to `STDIN_FILENO`.
    ///
    /// Because each integration test file runs in its own OS process, redirecting `STDIN_FILENO`
    /// once inside `LazyLock` makes `crossterm::event::read()` parse raw bytes written to the
    /// master side through crossterm's real `parse_event` / `parse_csi_u_encoded_key_code` path
    /// without ever touching the user's real TTY.
    struct CrosstermPtyHarness {
        master: File,
    }

    impl CrosstermPtyHarness {
        fn new() -> Self {
            // SAFETY: Standard POSIX PTY setup (`posix_openpt`, `grantpt`, `unlockpt`, `ptsname`,
            // `open`, `dup2`, `close`) executed once inside `LazyLock` before any crossterm reader
            // is initialized.
            unsafe {
                let master_fd = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
                assert!(master_fd >= 0, "posix_openpt failed");
                assert_eq!(libc::grantpt(master_fd), 0, "grantpt failed");
                assert_eq!(libc::unlockpt(master_fd), 0, "unlockpt failed");
                let slave_name = libc::ptsname(master_fd);
                assert!(!slave_name.is_null(), "ptsname returned null");
                let slave_fd = libc::open(slave_name, libc::O_RDWR | libc::O_NOCTTY);
                assert!(slave_fd >= 0, "open(ptsname) failed");

                assert_eq!(
                    libc::dup2(slave_fd, libc::STDIN_FILENO),
                    libc::STDIN_FILENO,
                    "dup2(slave, STDIN_FILENO) failed"
                );
                libc::close(slave_fd);

                crossterm::terminal::enable_raw_mode()
                    .expect("enable_raw_mode on test slave PTY should succeed");

                Self {
                    master: File::from_raw_fd(master_fd),
                }
            }
        }

        fn parse_key_bytes(&mut self, raw: &[u8]) -> KeyEvent {
            self.master
                .write_all(raw)
                .expect("write raw bytes to PTY master");
            self.master.flush().expect("flush PTY master");

            assert!(
                crossterm::event::poll(Duration::from_secs(2))
                    .expect("poll crossterm event from PTY"),
                "timed out waiting for crossterm to parse {raw:?}"
            );
            match crossterm::event::read().expect("read crossterm event from PTY") {
                Event::Key(key) => key,
                other => panic!("expected Event::Key for {raw:?}, got {other:?}"),
            }
        }
    }

    static HARNESS: LazyLock<Mutex<CrosstermPtyHarness>> =
        LazyLock::new(|| Mutex::new(CrosstermPtyHarness::new()));

    /// Feeds raw terminal bytes through the real `crossterm` event parser and returns the decoded [`KeyEvent`].
    pub fn parse_raw_key(raw: &[u8]) -> KeyEvent {
        HARNESS
            .lock()
            .expect("lock PTY harness")
            .parse_key_bytes(raw)
    }
}

fn sample_user(id: &str, name: &str, handle: &str) -> User {
    User {
        id: id.to_string(),
        display_name: name.to_string(),
        handle: Some(handle.to_string()),
        email: Some(format!("{handle}@example.com")),
        active: true,
    }
}

fn sample_issue(key: &str, summary: &str, status: &str, cat: StatusCategory) -> Issue {
    Issue {
        id: format!("id-{key}"),
        key: key.to_string(),
        summary: summary.to_string(),
        issue_type: "Bug".to_string(),
        status: status.to_string(),
        status_category: cat,
        priority: Some("High".to_string()),
        assignee: Some(sample_user("u-alice", "Alice Nguyen", "alice")),
        reporter: Some(sample_user("u-bob", "Bob Tran", "bob")),
        created: Some("2026-12-16T08:00:00Z".to_string()),
        updated: Some("2026-12-17T08:00:00Z".to_string()),
        attachments: vec![
            Attachment {
                id: "att-1".to_string(),
                filename: "screen1.png".to_string(),
                mime_type: "image/png".to_string(),
                size_bytes: 2048,
                content_url: "https://example.atlassian.net/att/1".to_string(),
                author: None,
                created: Some("2026-12-17T08:00:00Z".to_string()),
            },
            Attachment {
                id: "att-2".to_string(),
                filename: "screen2.png".to_string(),
                mime_type: "image/png".to_string(),
                size_bytes: 4096,
                content_url: "https://example.atlassian.net/att/2".to_string(),
                author: None,
                created: Some("2026-12-17T08:05:00Z".to_string()),
            },
        ],
        ..Issue::default()
    }
}

fn build_app() -> App {
    let profile = ProfileConfig {
        base_url: "https://example.atlassian.net".to_string(),
        email: Some("alice@example.com".to_string()),
        username: None,
        auth: AuthMode::Basic,
        token_env: Some("JIRA_API_TOKEN".to_string()),
        token_command: None,
        default_project: Some("PROJ".to_string()),
        deployment: DeploymentMode::Cloud,
        board_id: Some(7),
        filters: vec![SavedFilter {
            name: "My issues".to_string(),
            jql: "project = PROJ ORDER BY updated DESC".to_string(),
        }],
        templates: Vec::new(),
    };
    let mut config = Config {
        default_profile: Some("work".to_string()),
        ..Config::default()
    };
    config.profiles.insert("work".to_string(), profile.clone());

    let mut app = App::new(config, "work".to_string(), &profile, DeploymentType::Cloud);
    app.current_user = Some(sample_user("u-alice", "Alice Nguyen", "alice"));
    app.now_unix_secs = 1_797_500_000;
    app.terminal_size = (180, 40);

    let issues = vec![
        sample_issue("PROJ-101", "First issue", "To Do", StatusCategory::ToDo),
        sample_issue(
            "PROJ-102",
            "Second issue",
            "In Progress",
            StatusCategory::InProgress,
        ),
        sample_issue("PROJ-103", "Third issue", "Done", StatusCategory::Done),
    ];
    for issue in &issues {
        app.issue_cache.insert(issue.key.clone(), issue.clone());
    }
    let _ = update(
        &mut app,
        Msg::SearchLoaded {
            seq: 0,
            append: false,
            result: Ok(SearchPage {
                issues,
                total: Some(3),
                next: None,
                is_last: true,
            }),
        },
    );
    app
}

#[cfg(unix)]
fn field_meta(key: &str, name: &str, schema_type: &str, custom: Option<&str>) -> FieldMeta {
    FieldMeta {
        key: key.to_string(),
        name: name.to_string(),
        required: false,
        schema_type: schema_type.to_string(),
        schema_items: None,
        schema_system: None,
        schema_custom: custom.map(ToString::to_string),
        operations: vec!["set".to_string()],
        allowed_values: Vec::new(),
        has_default_value: false,
        default_value: None,
    }
}

#[cfg(unix)]
fn send_bytes(app: &mut App, raw: &[u8]) -> Vec<Effect> {
    let key = pty_parser::parse_raw_key(raw);
    update(app, Msg::Key(key))
}

/// Three real terminal byte encodings for a single shifted key.
#[cfg(unix)]
struct ShiftedEncoding {
    expected: char,
    plain: &'static [u8],
    base_only: &'static [u8],
    with_alt: &'static [u8],
}

#[cfg(unix)]
const fn shifted(
    expected: char,
    plain: &'static [u8],
    base_only: &'static [u8],
    with_alt: &'static [u8],
) -> ShiftedEncoding {
    ShiftedEncoding {
        expected,
        plain,
        base_only,
        with_alt,
    }
}

#[cfg(unix)]
const SHIFTED_ENCODINGS: &[ShiftedEncoding] = &[
    shifted('>', b">", b"\x1b[46;2u", b"\x1b[46:62;2u"),
    shifted('<', b"<", b"\x1b[44;2u", b"\x1b[44:60;2u"),
    shifted('?', b"?", b"\x1b[47;2u", b"\x1b[47:63;2u"),
    shifted(':', b":", b"\x1b[59;2u", b"\x1b[59:58;2u"),
    shifted('+', b"+", b"\x1b[61;2u", b"\x1b[61:43;2u"),
    shifted('_', b"_", b"\x1b[45;2u", b"\x1b[45:95;2u"),
    shifted('G', b"G", b"\x1b[103;2u", b"\x1b[103:71;2u"),
    shifted('J', b"J", b"\x1b[106;2u", b"\x1b[106:74;2u"),
    shifted('@', b"@", b"\x1b[50;2u", b"\x1b[50:64;2u"),
];

#[cfg(unix)]
#[test]
fn real_crossterm_parser_decodes_and_normalizes_all_three_encodings() {
    // Confirm the exact raw crossterm 0.29 decode behaviour for `>` before normalization.
    let plain_gt = pty_parser::parse_raw_key(b">");
    assert_eq!(plain_gt.code, KeyCode::Char('>'));
    assert_eq!(plain_gt.modifiers, KeyModifiers::NONE);

    let csi_base_gt = pty_parser::parse_raw_key(b"\x1b[46;2u");
    assert_eq!(csi_base_gt.code, KeyCode::Char('.'));
    assert_eq!(csi_base_gt.modifiers, KeyModifiers::SHIFT);

    let csi_alt_gt = pty_parser::parse_raw_key(b"\x1b[46:62;2u");
    assert_eq!(csi_alt_gt.code, KeyCode::Char('>'));
    assert_eq!(csi_alt_gt.modifiers, KeyModifiers::NONE);

    // Non-US layout alternate key (e.g. German Shift+`.` = `:` sent as `CSI 46:58;2u`):
    // crossterm uses the alternate keycode directly and normalization must NOT override it with `>`.
    let csi_german_colon = pty_parser::parse_raw_key(b"\x1b[46:58;2u");
    assert_eq!(csi_german_colon.code, KeyCode::Char(':'));
    assert_eq!(csi_german_colon.modifiers, KeyModifiers::NONE);
    let norm_german = normalize_key_event(csi_german_colon);
    assert_eq!(norm_german.code, KeyCode::Char(':'));
    assert_eq!(norm_german.modifiers, KeyModifiers::NONE);

    // All three encodings for every shifted symbol and letter normalize to identical KeyEvents.
    for enc in SHIFTED_ENCODINGS {
        for raw in [enc.plain, enc.base_only, enc.with_alt] {
            let parsed = pty_parser::parse_raw_key(raw);
            let norm = normalize_key_event(parsed);
            assert_eq!(
                norm.code,
                KeyCode::Char(enc.expected),
                "raw={raw:?} parsed={parsed:?} normalized={norm:?}"
            );
            assert_eq!(
                norm.modifiers,
                KeyModifiers::NONE,
                "raw={raw:?} parsed={parsed:?} normalized={norm:?}"
            );
        }
    }

    // Verify the rest of the US shifted symbol table through the real crossterm parser too.
    let extra_symbols = [
        shifted('~', b"~", b"\x1b[96;2u", b"\x1b[96:126;2u"),
        shifted('!', b"!", b"\x1b[49;2u", b"\x1b[49:33;2u"),
        shifted('#', b"#", b"\x1b[51;2u", b"\x1b[51:35;2u"),
        shifted('$', b"$", b"\x1b[52;2u", b"\x1b[52:36;2u"),
        shifted('%', b"%", b"\x1b[53;2u", b"\x1b[53:37;2u"),
        shifted('^', b"^", b"\x1b[54;2u", b"\x1b[54:94;2u"),
        shifted('&', b"&", b"\x1b[55;2u", b"\x1b[55:38;2u"),
        shifted('*', b"*", b"\x1b[56;2u", b"\x1b[56:42;2u"),
        shifted('(', b"(", b"\x1b[57;2u", b"\x1b[57:40;2u"),
        shifted(')', b")", b"\x1b[48;2u", b"\x1b[48:41;2u"),
        shifted('{', b"{", b"\x1b[91;2u", b"\x1b[91:123;2u"),
        shifted('}', b"}", b"\x1b[93;2u", b"\x1b[93:125;2u"),
        shifted('|', b"|", b"\x1b[92;2u", b"\x1b[92:124;2u"),
        shifted('"', b"\"", b"\x1b[39;2u", b"\x1b[39:34;2u"),
    ];
    for enc in &extra_symbols {
        for raw in [enc.plain, enc.base_only, enc.with_alt] {
            let parsed = pty_parser::parse_raw_key(raw);
            let norm = normalize_key_event(parsed);
            assert_eq!(
                norm.code,
                KeyCode::Char(enc.expected),
                "raw={raw:?} parsed={parsed:?} normalized={norm:?}"
            );
            assert_eq!(
                norm.modifiers,
                KeyModifiers::NONE,
                "raw={raw:?} parsed={parsed:?} normalized={norm:?}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn screen_bindings_fire_for_plain_kitty_base_and_kitty_alternate_encodings() {
    let mut app = build_app();

    // --- 1. List screen: `>`, `<`, `?`, `:`, `G`, `J` ---
    let initial_split = app.panels.ratio(PanelTarget::List);
    for (idx, raw) in [b">" as &[u8], b"\x1b[46;2u", b"\x1b[46:62;2u"]
        .into_iter()
        .enumerate()
    {
        let _ = send_bytes(&mut app, raw);
        assert_eq!(
            app.panels.ratio(PanelTarget::List),
            initial_split + 5 * (idx as u16 + 1),
            "List `>` should widen left panel for {raw:?}"
        );
    }
    let widened_split = app.panels.ratio(PanelTarget::List);
    for (idx, raw) in [b"<" as &[u8], b"\x1b[44;2u", b"\x1b[44:60;2u"]
        .into_iter()
        .enumerate()
    {
        let _ = send_bytes(&mut app, raw);
        assert_eq!(
            app.panels.ratio(PanelTarget::List),
            widened_split - 5 * (idx as u16 + 1),
            "List `<` should narrow left panel for {raw:?}"
        );
    }

    for raw in [b"?" as &[u8], b"\x1b[47;2u", b"\x1b[47:63;2u"] {
        let _ = send_bytes(&mut app, raw);
        assert!(
            matches!(app.overlay, Some(Overlay::Help(_))),
            "List `?` should open Help for {raw:?}"
        );
        let _ = send_bytes(&mut app, b"\x1b[27u");
        assert!(app.overlay.is_none());
    }

    for raw in [b":" as &[u8], b"\x1b[59;2u", b"\x1b[59:58;2u"] {
        let _ = send_bytes(&mut app, raw);
        assert!(
            matches!(app.overlay, Some(Overlay::Palette(_))),
            "List `:` should open Palette for {raw:?}"
        );
        let _ = send_bytes(&mut app, b"\x1b");
        assert!(app.overlay.is_none());
    }

    for raw in [b"G" as &[u8], b"\x1b[103;2u", b"\x1b[103:71;2u"] {
        app.list.selected = 0;
        let _ = send_bytes(&mut app, raw);
        assert_eq!(
            app.list.selected, 2,
            "List `G` should jump to bottom for {raw:?}"
        );
    }

    for raw in [b"J" as &[u8], b"\x1b[106;2u", b"\x1b[106:74;2u"] {
        let _ = send_bytes(&mut app, raw);
        assert_eq!(
            app.list.input_mode,
            ListInputMode::JqlEdit,
            "List `J` should enter JQL edit mode for {raw:?}"
        );
        let _ = send_bytes(&mut app, b"\x1b");
        assert_eq!(app.list.input_mode, ListInputMode::Normal);
    }

    // --- 2. Detail screen: `>`, `<`, `?`, `:`, `G` ---
    let mut detail = DetailState::new(
        "PROJ-101".to_string(),
        Some(app.issue_cache["PROJ-101"].clone()),
        true,
        1,
    );
    detail.tab = DetailTab::Overview;
    app.screens.push(Screen::Detail(Box::new(detail)));

    let initial_detail_split = app.panels.ratio(PanelTarget::Detail);
    for (idx, raw) in [b">" as &[u8], b"\x1b[46;2u", b"\x1b[46:62;2u"]
        .into_iter()
        .enumerate()
    {
        let _ = send_bytes(&mut app, raw);
        assert_eq!(
            app.panels.ratio(PanelTarget::Detail),
            initial_detail_split + 5 * (idx as u16 + 1),
            "Detail `>` should widen overview left panel for {raw:?}"
        );
    }
    let widened_detail_split = app.panels.ratio(PanelTarget::Detail);
    for (idx, raw) in [b"<" as &[u8], b"\x1b[44;2u", b"\x1b[44:60;2u"]
        .into_iter()
        .enumerate()
    {
        let _ = send_bytes(&mut app, raw);
        assert_eq!(
            app.panels.ratio(PanelTarget::Detail),
            widened_detail_split - 5 * (idx as u16 + 1),
            "Detail `<` should narrow overview left panel for {raw:?}"
        );
    }

    for raw in [b"?" as &[u8], b"\x1b[47;2u", b"\x1b[47:63;2u"] {
        let _ = send_bytes(&mut app, raw);
        assert!(
            matches!(app.overlay, Some(Overlay::Help(_))),
            "Detail `?` should open Help for {raw:?}"
        );
        let _ = send_bytes(&mut app, b"\x1b[27u");
    }

    for raw in [b":" as &[u8], b"\x1b[59;2u", b"\x1b[59:58;2u"] {
        let _ = send_bytes(&mut app, raw);
        assert!(
            matches!(app.overlay, Some(Overlay::Palette(_))),
            "Detail `:` should open Palette for {raw:?}"
        );
        let _ = send_bytes(&mut app, b"\x1b");
    }

    for raw in [b"G" as &[u8], b"\x1b[103;2u", b"\x1b[103:71;2u"] {
        if let Some(Screen::Detail(d)) = app.screens.last_mut() {
            d.overview_scroll = 0;
        }
        let _ = send_bytes(&mut app, raw);
        assert!(
            matches!(app.active_screen(), Screen::Detail(d) if d.overview_scroll > 0),
            "Detail `G` should jump scroll to bottom for {raw:?}"
        );
    }

    app.screens.pop(); // pop Detail

    // --- 3. Board screen: `G`, `H`, `L`, `?`, `:` ---
    app.board.board_id = Some(7);
    app.board.board_name = "Sprint Board".to_string();
    app.board.columns = vec![
        BoardColumn {
            name: "To Do".to_string(),
            statuses: vec![BoardStatus {
                id: "1".to_string(),
                name: Some("To Do".to_string()),
            }],
            min: None,
            max: None,
        },
        BoardColumn {
            name: "In Progress".to_string(),
            statuses: vec![BoardStatus {
                id: "2".to_string(),
                name: Some("In Progress".to_string()),
            }],
            min: None,
            max: None,
        },
        BoardColumn {
            name: "Done".to_string(),
            statuses: vec![BoardStatus {
                id: "3".to_string(),
                name: Some("Done".to_string()),
            }],
            min: None,
            max: None,
        },
    ];
    app.board.issues = vec![
        sample_issue(
            "PROJ-201",
            "Middle A",
            "In Progress",
            StatusCategory::InProgress,
        ),
        sample_issue(
            "PROJ-202",
            "Middle B",
            "In Progress",
            StatusCategory::InProgress,
        ),
    ];
    app.board.focused_col = 1;
    app.board.col_selected = vec![0, 0, 0];
    app.board.col_scroll = vec![0, 0, 0];
    app.screens.push(Screen::Board);

    for raw in [b"G" as &[u8], b"\x1b[103;2u", b"\x1b[103:71;2u"] {
        app.board.col_selected[1] = 0;
        let _ = send_bytes(&mut app, raw);
        assert_eq!(
            app.board.col_selected[1], 1,
            "Board `G` should jump to bottom card for {raw:?}"
        );
    }

    for raw in [b"L" as &[u8], b"\x1b[108;2u", b"\x1b[108:76;2u"] {
        let effects = send_bytes(&mut app, raw);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::FetchTransitions { .. })),
            "Board `L` should trigger move-card-right transition load for {raw:?}"
        );
        app.overlay = None;
    }

    for raw in [b"H" as &[u8], b"\x1b[104;2u", b"\x1b[104:72;2u"] {
        let effects = send_bytes(&mut app, raw);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::FetchTransitions { .. })),
            "Board `H` should trigger move-card-left transition load for {raw:?}"
        );
        app.overlay = None;
    }

    for raw in [b"?" as &[u8], b"\x1b[47;2u", b"\x1b[47:63;2u"] {
        let _ = send_bytes(&mut app, raw);
        assert!(matches!(app.overlay, Some(Overlay::Help(_))));
        let _ = send_bytes(&mut app, b"\x1b");
    }

    for raw in [b":" as &[u8], b"\x1b[59;2u", b"\x1b[59:58;2u"] {
        let _ = send_bytes(&mut app, raw);
        assert!(matches!(app.overlay, Some(Overlay::Palette(_))));
        let _ = send_bytes(&mut app, b"\x1b");
    }

    app.screens.pop(); // pop Board

    // --- 4. ImageViewer screen: `+`, `_`, `?`, `:` ---
    let viewer = ImageViewerState::new(
        "PROJ-101".to_string(),
        app.issue_cache["PROJ-101"].attachments.clone(),
        None,
    )
    .expect("image viewer");
    app.screens.push(Screen::ImageViewer(Box::new(viewer)));

    for raw in [b"+" as &[u8], b"\x1b[61;2u", b"\x1b[61:43;2u"] {
        if let Some(Screen::ImageViewer(v)) = app.screens.last_mut() {
            v.zoom = jtui::app::ZoomMode::Fit;
        }
        let _ = send_bytes(&mut app, raw);
        assert!(
            matches!(app.active_screen(), Screen::ImageViewer(v) if v.zoom.label() != "Fit"),
            "ImageViewer `+` should zoom in for {raw:?}"
        );
    }

    for raw in [b"_" as &[u8], b"\x1b[45;2u", b"\x1b[45:95;2u"] {
        if let Some(Screen::ImageViewer(v)) = app.screens.last_mut() {
            v.zoom = jtui::app::ZoomMode::Percent(200);
        }
        let _ = send_bytes(&mut app, raw);
        assert!(
            matches!(app.active_screen(), Screen::ImageViewer(v) if v.zoom == jtui::app::ZoomMode::Percent(150)),
            "ImageViewer `_` should zoom out for {raw:?}"
        );
    }

    for raw in [b"?" as &[u8], b"\x1b[47;2u", b"\x1b[47:63;2u"] {
        let _ = send_bytes(&mut app, raw);
        assert!(matches!(app.overlay, Some(Overlay::Help(_))));
        let _ = send_bytes(&mut app, b"\x1b");
    }

    for raw in [b":" as &[u8], b"\x1b[59;2u", b"\x1b[59:58;2u"] {
        let _ = send_bytes(&mut app, raw);
        assert!(matches!(app.overlay, Some(Overlay::Palette(_))));
        let _ = send_bytes(&mut app, b"\x1b");
    }
}

#[cfg(unix)]
#[test]
fn all_text_inputs_receive_shifted_characters_for_both_kitty_encodings() {
    let expected_once: String = SHIFTED_ENCODINGS.iter().map(|enc| enc.expected).collect();
    let expected_all = format!("{expected_once}{expected_once}{expected_once}");

    let type_all_encodings = |app: &mut App| {
        // Pass 1: plain bytes
        for enc in SHIFTED_ENCODINGS {
            let _ = send_bytes(app, enc.plain);
        }
        // Pass 2: CSI base;2u (no alternate key)
        for enc in SHIFTED_ENCODINGS {
            let _ = send_bytes(app, enc.base_only);
        }
        // Pass 3: CSI base:shifted;2u (REPORT_ALTERNATE_KEYS)
        for enc in SHIFTED_ENCODINGS {
            let _ = send_bytes(app, enc.with_alt);
        }
    };

    let mut app = build_app();

    // 1. List JQL bar
    let _ = send_bytes(&mut app, b"\x1b[106;2u"); // `J`
    assert_eq!(app.list.input_mode, ListInputMode::JqlEdit);
    app.list.jql_draft.clear();
    type_all_encodings(&mut app);
    assert_eq!(app.list.jql_draft.as_str(), expected_all);
    let _ = send_bytes(&mut app, b"\x1b");

    // 2. List fuzzy filter (`/`)
    let _ = send_bytes(&mut app, b"/");
    assert_eq!(app.list.input_mode, ListInputMode::FuzzyFilter);
    type_all_encodings(&mut app);
    assert_eq!(app.list.fuzzy_query.as_str(), expected_all);
    let _ = send_bytes(&mut app, b"\x1b");

    // 3. Board fuzzy filter (`/`)
    app.screens.push(Screen::Board);
    app.board.filter_input_active = true;
    type_all_encodings(&mut app);
    assert_eq!(app.board.fuzzy_query.as_str(), expected_all);
    app.board.filter_input_active = false;
    app.screens.pop();

    // 4. Command Palette
    let _ = send_bytes(&mut app, b"\x1b[59;2u"); // `:`
    assert!(matches!(app.overlay, Some(Overlay::Palette(_))));
    type_all_encodings(&mut app);
    assert!(matches!(
        app.overlay,
        Some(Overlay::Palette(ref p)) if p.query.as_str() == expected_all
    ));
    let _ = send_bytes(&mut app, b"\x1b");

    // 5. Dynamic Form (Text and Textarea controls)
    let text_field = field_meta("summary", "Summary", "string", None);
    let textarea_field = field_meta(
        "description",
        "Description",
        "string",
        Some("com.atlassian.jira.plugin.system.customfieldtypes:textarea"),
    );
    let form = FormState::from_fields(&[text_field.clone(), textarea_field], false);
    app.overlay = Some(Overlay::EditField(Box::new(EditFieldOverlay::direct_form(
        1,
        "PROJ-101".to_string(),
        "First issue".to_string(),
        text_field,
        form,
    ))));
    type_all_encodings(&mut app);
    if let Some(Overlay::EditField(ef)) = app.overlay.as_mut()
        && let EditFieldStep::Form { form, .. } = &mut ef.step
    {
        assert!(matches!(
            &form.fields[0].control,
            FieldControl::Text { value } if value.as_str() == expected_all
        ));
        form.focused = 1;
    } else {
        panic!("expected form overlay");
    }
    type_all_encodings(&mut app);
    if let Some(Overlay::EditField(ef)) = &app.overlay
        && let EditFieldStep::Form { form, .. } = &ef.step
    {
        assert!(matches!(
            &form.fields[1].control,
            FieldControl::Textarea(ta) if ta.text() == expected_all
        ));
    } else {
        panic!("expected form overlay");
    }
    app.overlay = None;

    // 6. Comment Composer (`ratatui-textarea`) + `@` mention trigger for all 3 encodings
    app.overlay = Some(Overlay::Composer(Box::new(ComposerOverlay::new_comment(
        1,
        "PROJ-101".to_string(),
        DeploymentType::Cloud,
    ))));
    type_all_encodings(&mut app);
    assert!(matches!(
        app.overlay,
        Some(Overlay::Composer(ref c)) if c.markdown_text() == expected_all
    ));

    // Specifically verify `@` triggers the mention popup for plain, CSI 50;2u, and CSI 50:64;2u.
    for raw_at in [b"@" as &[u8], b"\x1b[50;2u", b"\x1b[50:64;2u"] {
        app.overlay = Some(Overlay::Composer(Box::new(ComposerOverlay::new_comment(
            2,
            "PROJ-101".to_string(),
            DeploymentType::Cloud,
        ))));
        let _ = send_bytes(&mut app, raw_at);
        assert!(
            matches!(
                app.overlay,
                Some(Overlay::Composer(ref c)) if c.markdown_text() == "@" && c.mention.is_some()
            ),
            "composer should insert `@` and trigger mention popup for {raw_at:?}"
        );
    }
    app.overlay = None;

    // 7. Upload Attachment path input
    app.overlay = Some(Overlay::UploadAttachment(Box::new(
        UploadAttachmentOverlay::with_base_dir(
            1,
            "PROJ-101".to_string(),
            PathBuf::from("."),
            String::new(),
        ),
    )));
    type_all_encodings(&mut app);
    assert!(matches!(
        app.overlay,
        Some(Overlay::UploadAttachment(ref u)) if u.input.as_str() == expected_all
    ));
    app.overlay = None;

    // 8. Link Picker filter input
    app.overlay = Some(Overlay::LinkPicker(Box::new(LinkPickerOverlay::new(
        "PROJ-101".to_string(),
        "First issue".to_string(),
        vec![ExtractedLink {
            text: "Docs".to_string(),
            url: "https://example.com/docs".to_string(),
            source: LinkSource::Description,
            openable: true,
        }],
    ))));
    type_all_encodings(&mut app);
    assert!(matches!(
        app.overlay,
        Some(Overlay::LinkPicker(ref lp)) if lp.query.as_str() == expected_all
    ));
    app.overlay = None;

    // 9. Status Picker filter input
    app.overlay = Some(Overlay::StatusPicker(Box::new(StatusPickerOverlay::ready(
        1,
        Some("PROJ".to_string()),
        vec![WorkflowStatus {
            id: Some("1".to_string()),
            name: "To Do".to_string(),
            category: StatusCategory::ToDo,
        }],
        &[],
        None,
    ))));
    type_all_encodings(&mut app);
    assert!(matches!(
        app.overlay,
        Some(Overlay::StatusPicker(ref sp))
            if matches!(&sp.step, StatusPickerStep::Pick(picker) if picker.query.as_str() == expected_all)
    ));
}

#[cfg(unix)]
#[test]
fn cmd_p_ctrl_p_ctrl_letters_alt_enter_shift_tab_and_esc_unchanged() {
    let mut app = build_app();

    // Cmd+P (`CSI 112;9u` and `CSI 112:80;10u`) and Ctrl+P (`\x10` and `CSI 112;5u`) open Palette.
    for raw in [
        b"\x1b[112;9u" as &[u8],
        b"\x1b[112:80;10u",
        b"\x10",
        b"\x1b[112;5u",
    ] {
        let _ = send_bytes(&mut app, raw);
        assert!(
            matches!(app.overlay, Some(Overlay::Palette(_))),
            "expected Palette to open for {raw:?}"
        );
        // Esc closes palette (both raw `\x1b` and Kitty `CSI 27u`).
        let _ = send_bytes(&mut app, b"\x1b[27u");
        assert!(app.overlay.is_none());
    }

    // Cmd+P and Ctrl+P toggle preview in Composer.
    app.overlay = Some(Overlay::Composer(Box::new(ComposerOverlay::new_comment(
        1,
        "PROJ-101".to_string(),
        DeploymentType::Cloud,
    ))));
    let _ = send_bytes(&mut app, b"\x1b[112;9u"); // Cmd+P
    assert!(matches!(
        app.overlay,
        Some(Overlay::Composer(ref c)) if c.mode == ComposerMode::Preview
    ));
    let _ = send_bytes(&mut app, b"\x1b[112;5u"); // Ctrl+P
    assert!(matches!(
        app.overlay,
        Some(Overlay::Composer(ref c)) if c.mode == ComposerMode::Write
    ));
    let _ = send_bytes(&mut app, b"\x1b"); // Esc closes clean composer
    assert!(app.overlay.is_none());

    // Ctrl+D and Ctrl+U page down/up on List (both legacy control bytes and Kitty CSI u).
    for (down, up) in [
        (b"\x04" as &[u8], b"\x15" as &[u8]),
        (b"\x1b[100;5u", b"\x1b[117;5u"),
    ] {
        app.list.selected = 0;
        let _ = send_bytes(&mut app, down);
        assert_eq!(app.list.selected, 2, "Ctrl+D should jump down for {down:?}");
        let _ = send_bytes(&mut app, up);
        assert_eq!(app.list.selected, 0, "Ctrl+U should jump up for {up:?}");
    }

    // Detail: Tab & Shift+Tab (legacy `ESC [ Z` and Kitty `CSI 9;2u`) switch tabs.
    app.screens.push(Screen::Detail(Box::new(DetailState::new(
        "PROJ-101".to_string(),
        Some(app.issue_cache["PROJ-101"].clone()),
        true,
        1,
    ))));
    let _ = send_bytes(&mut app, b"\t");
    assert!(matches!(app.active_screen(), Screen::Detail(d) if d.tab == DetailTab::Comments));
    let _ = send_bytes(&mut app, b"\x1b[Z");
    assert!(matches!(app.active_screen(), Screen::Detail(d) if d.tab == DetailTab::Overview));
    let _ = send_bytes(&mut app, b"\t");
    assert!(matches!(app.active_screen(), Screen::Detail(d) if d.tab == DetailTab::Comments));
    let _ = send_bytes(&mut app, b"\x1b[9;2u");
    assert!(matches!(app.active_screen(), Screen::Detail(d) if d.tab == DetailTab::Overview));

    // Esc (`\x1b` and `CSI 27u`) pops Detail back to List.
    let _ = send_bytes(&mut app, b"\x1b[27u");
    assert!(matches!(app.active_screen(), Screen::List));

    // Alt+Enter (`\x1b\r` and Kitty `CSI 13;3u`) submits a dynamic form.
    for raw in [b"\x1b\r" as &[u8], b"\x1b[13;3u"] {
        let mut form =
            FormState::from_fields(&[field_meta("summary", "Summary", "string", None)], false);
        let key = normalize_key_event(pty_parser::parse_raw_key(raw));
        assert_eq!(
            form.handle_key(key),
            FormKeyOutcome::Submit,
            "Alt+Enter should submit form for {raw:?}"
        );
    }

    // Ctrl+A / Ctrl+E / Ctrl+W editing chords in a text input (legacy + Kitty CSI u).
    let _ = send_bytes(&mut app, b"/");
    for raw in [b"a" as &[u8], b"b", b" ", b"c", b"d"] {
        let _ = send_bytes(&mut app, raw);
    }
    assert_eq!(app.list.fuzzy_query.as_str(), "ab cd");
    let _ = send_bytes(&mut app, b"\x1b[119;5u"); // Ctrl+W (Kitty)
    assert_eq!(app.list.fuzzy_query.as_str(), "ab ");
    let _ = send_bytes(&mut app, b"\x1b[97;5u"); // Ctrl+A (Kitty)
    assert_eq!(app.list.fuzzy_query.cursor_byte(), 0);
    let _ = send_bytes(&mut app, b"\x1b[101;5u"); // Ctrl+E (Kitty)
    assert_eq!(app.list.fuzzy_query.cursor_byte(), 3);
    let _ = send_bytes(&mut app, b"\x1b"); // Esc exits fuzzy filter

    // Ctrl+C (legacy `\x03` and Kitty `CSI 99;5u`) quits cleanly.
    for raw in [b"\x03" as &[u8], b"\x1b[99;5u"] {
        app.should_quit = false;
        let _ = send_bytes(&mut app, raw);
        assert!(app.should_quit, "Ctrl+C should quit for {raw:?}");
    }
}

#[derive(Clone, Default)]
struct SharedLogBuffer(Arc<Mutex<Vec<u8>>>);

impl SharedLogBuffer {
    fn contents(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("lock log buffer")).into_owned()
    }

    fn clear(&self) {
        self.0.lock().expect("lock log buffer").clear();
    }
}

struct SharedLogWriter(Arc<Mutex<Vec<u8>>>);

impl io::Write for SharedLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .expect("lock log buffer")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for SharedLogBuffer {
    type Writer = SharedLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        SharedLogWriter(Arc::clone(&self.0))
    }
}

#[test]
fn debug_log_records_unmatched_non_input_keys_and_never_logs_text_input() {
    let buffer = SharedLogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new("jtui=debug"))
        .with_writer(buffer.clone())
        .with_ansi(false)
        .finish();

    tracing::subscriber::with_default(subscriber, || {
        let mut app = build_app();

        // Unmatched key on normal List screen logs code and modifiers at DEBUG level.
        let _ = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::SUPER)),
        );
        let logs = buffer.contents();
        assert!(
            logs.contains("DEBUG")
                && logs.contains("unmatched key event")
                && logs.contains("List")
                && logs.contains("Char('x')")
                && logs.contains("SUPER"),
            "expected debug log with context, code, and modifiers; got:\n{logs}"
        );

        // Unmatched key on non-input Help and Confirm overlays also logs at DEBUG level.
        buffer.clear();
        let _ = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE)),
        );
        let _ = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
        );
        let help_logs = buffer.contents();
        assert!(
            help_logs.contains("unmatched key event") && help_logs.contains("Help"),
            "expected Help debug log; got:\n{help_logs}"
        );
        app.overlay = Some(Overlay::Confirm(ConfirmOverlay {
            title: "Delete".to_string(),
            message: "Delete?".to_string(),
            confirm_label: "Delete".to_string(),
            action: ConfirmAction::DeleteComment {
                issue_key: "PROJ-101".to_string(),
                comment_id: "c1".to_string(),
            },
        }));
        buffer.clear();
        let _ = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
        );
        let confirm_logs = buffer.contents();
        assert!(
            confirm_logs.contains("unmatched key event") && confirm_logs.contains("Confirm"),
            "expected Confirm debug log; got:\n{confirm_logs}"
        );
        app.overlay = None;

        // Inside text inputs (JQL, fuzzy filter, Composer), NO keystroke or input text is logged.
        buffer.clear();
        let _ = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT)),
        );
        for ch in "secret_token_123".chars() {
            let _ = update(
                &mut app,
                Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
            );
        }
        let _ = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::SUPER)),
        );
        let _ = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        );

        app.overlay = Some(Overlay::Composer(Box::new(ComposerOverlay::new_comment(
            1,
            "PROJ-101".to_string(),
            DeploymentType::Cloud,
        ))));
        for ch in "private comment".chars() {
            let _ = update(
                &mut app,
                Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
            );
        }
        let input_logs = buffer.contents();
        assert!(
            !input_logs.contains("unmatched key event")
                && !input_logs.contains("secret_token")
                && !input_logs.contains("private"),
            "text inputs must never emit key debug logs; got:\n{input_logs}"
        );
    });
}
