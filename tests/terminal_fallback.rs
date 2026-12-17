//! Integration tests verifying FIX1: `jtui` never crashes when the terminal fails to answer
//! cursor-position (`CSI 6n`), size, or image-capability queries, and reaches the first rendered
//! frame cleanly with documented fallbacks.

use std::io;

use jtui::app::App;
use jtui::app::terminal::{
    DEFAULT_TERMINAL_SIZE, ResilientBackend, init_fullscreen_terminal, resolve_cursor_position,
    resolve_fullscreen_viewport,
};
use jtui::config::{AuthMode, Config, DeploymentMode, ProfileConfig, SavedFilter};
use jtui::domain::DeploymentType;
use jtui::media::{
    DEFAULT_FALLBACK_FONT_SIZE, PICKER_QUERY_TIMEOUT_MS, detect_picker_with_result,
    picker_query_options,
};
use jtui::ui;
use ratatui::backend::{Backend, ClearType, TestBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};
use ratatui::{Terminal, TerminalOptions, Viewport};
use ratatui_image::picker::{Picker, ProtocolType};

/// Mock terminal backend where every query (`get_cursor_position`, `size`, `window_size`)
/// returns a timeout error while drawing writes into an in-memory [`TestBackend`].
struct NonResponsiveTerminalBackend {
    inner: TestBackend,
    cursor_query_attempts: usize,
    size_query_attempts: usize,
    fail_cursor: bool,
    fail_size: bool,
}

impl NonResponsiveTerminalBackend {
    fn completely_silent(width: u16, height: u16) -> Self {
        Self {
            inner: TestBackend::new(width, height),
            cursor_query_attempts: 0,
            size_query_attempts: 0,
            fail_cursor: true,
            fail_size: true,
        }
    }

    fn rendered_text(&self) -> String {
        self.inner
            .buffer()
            .content()
            .iter()
            .map(Cell::symbol)
            .collect()
    }
}

impl Backend for NonResponsiveTerminalBackend {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.inner.draw(content).map_err(io::Error::other)
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.inner.hide_cursor().map_err(io::Error::other)
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.inner.show_cursor().map_err(io::Error::other)
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.cursor_query_attempts += 1;
        if self.fail_cursor {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The cursor position could not be read within a normal duration",
            ))
        } else {
            self.inner.get_cursor_position().map_err(io::Error::other)
        }
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.inner
            .set_cursor_position(position)
            .map_err(io::Error::other)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.inner.clear().map_err(io::Error::other)
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.inner
            .clear_region(clear_type)
            .map_err(io::Error::other)
    }

    fn size(&self) -> io::Result<Size> {
        if self.fail_size {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "terminal size query timed out",
            ))
        } else {
            self.inner.size().map_err(io::Error::other)
        }
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.size_query_attempts += 1;
        if self.fail_size {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "terminal window_size query timed out",
            ))
        } else {
            self.inner.window_size().map_err(io::Error::other)
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush().map_err(io::Error::other)
    }
}

fn sample_app() -> App {
    let profile = ProfileConfig {
        base_url: "https://example.atlassian.net".to_string(),
        email: Some("alice@example.com".to_string()),
        username: None,
        auth: AuthMode::Basic,
        token_env: Some("JIRA_API_TOKEN".to_string()),
        token_command: None,
        default_project: Some("PROJ".to_string()),
        deployment: DeploymentMode::Cloud,
        board_id: None,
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
    App::new(config, "work".to_string(), &profile, DeploymentType::Cloud)
}

#[test]
fn startup_reaches_first_frame_when_terminal_answers_no_queries() {
    // 1. Picker query times out -> non-fatal fallback to Halfblocks + 8x16 font size.
    let picker_init = detect_picker_with_result("auto", true, false, || {
        Err::<Picker, _>(io::Error::new(
            io::ErrorKind::TimedOut,
            "terminal did not respond to capability query",
        ))
    });
    assert_eq!(picker_init.resolved, Some(ProtocolType::Halfblocks));
    let picker = picker_init
        .picker
        .as_ref()
        .expect("fallback picker must be present");
    assert_eq!(picker.protocol_type(), ProtocolType::Halfblocks);
    let fs = picker.font_size();
    assert_eq!((fs.width, fs.height), (8, 16));
    assert_eq!(
        (fs.width, fs.height),
        (
            DEFAULT_FALLBACK_FONT_SIZE.width,
            DEFAULT_FALLBACK_FONT_SIZE.height
        )
    );
    assert!(
        picker_init
            .fallback_warning
            .as_deref()
            .is_some_and(|w| w.contains("8x16"))
    );

    // 2. Fullscreen terminal setup succeeds even when cursor-position AND size queries time out.
    let silent_backend = NonResponsiveTerminalBackend::completely_silent(80, 24);
    let (mut terminal, viewport_init) = init_fullscreen_terminal(silent_backend)
        .expect("startup must not crash when terminal answers no queries");

    assert_eq!(viewport_init.viewport, Viewport::Fullscreen);
    assert_eq!(viewport_init.size, DEFAULT_TERMINAL_SIZE);
    assert!(viewport_init.used_fallback);
    assert_eq!(
        terminal.backend().inner().cursor_query_attempts,
        0,
        "fullscreen startup must not send CSI 6n cursor queries"
    );

    // 3. App initializes with fallback picker + viewport size and renders the first full UI frame.
    let mut app = sample_app();
    app.set_picker_init(picker_init);
    app.terminal_size = (viewport_init.size.width, viewport_init.size.height);
    let _effects = app.startup_effects();

    terminal
        .draw(|frame| ui::view(frame, &app))
        .expect("first frame render must succeed on silent terminal");

    let rendered = terminal.backend().inner().rendered_text();
    assert!(
        rendered.contains("My issues"),
        "expected first rendered frame to show active filter pill, got:\n{rendered}"
    );
    assert!(
        rendered.contains("PROJ"),
        "expected first rendered frame to show project breadcrumb, got:\n{rendered}"
    );
}

#[test]
fn cursor_and_viewport_query_fallbacks_handle_timeout_errors_cleanly() {
    // Injectable viewport size query returning a timeout error.
    let vp = resolve_fullscreen_viewport(|| {
        Err::<Size, _>(io::Error::new(
            io::ErrorKind::TimedOut,
            "size query timed out",
        ))
    });
    assert_eq!(vp.viewport, Viewport::Fullscreen);
    assert_eq!(vp.size, Size::new(80, 24));
    assert!(vp.used_fallback);
    assert!(vp.warning.is_some());

    // Injectable cursor-position query returning crossterm's exact timeout message.
    let (pos, warning) = resolve_cursor_position(|| {
        Err::<Position, _>(io::Error::other(
            "The cursor position could not be read within a normal duration",
        ))
    });
    assert_eq!(pos, Position::ORIGIN);
    assert!(warning.is_some());

    // ResilientBackend in cursor-fallback mode catches CSI 6n timeouts during Terminal::clear().
    let silent = NonResponsiveTerminalBackend::completely_silent(100, 30);
    let resilient = ResilientBackend::with_cursor_fallback(silent);
    resilient.set_fallback_size(Size::new(100, 30));

    let mut terminal = Terminal::with_options(
        resilient,
        TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
    )
    .expect("terminal should initialize with fallback size");
    terminal
        .clear()
        .expect("Terminal::clear() must recover from CSI 6n timeout");
    assert_eq!(terminal.backend().inner().cursor_query_attempts, 1);

    let ws = terminal
        .backend_mut()
        .window_size()
        .expect("window_size must fall back on timeout");
    assert_eq!(ws.columns_rows, Size::new(100, 30));
    assert_eq!(ws.pixels, Size::new(0, 0));

    let app = sample_app();
    terminal
        .draw(|frame| ui::view(frame, &app))
        .expect("draw must succeed after cursor-query timeout fallback");
    assert!(terminal.backend().inner().rendered_text().contains("JIRA"));
}

#[test]
fn picker_query_options_are_bounded_and_tmux_timeout_surfaces_passthrough_hint() {
    let opts = picker_query_options();
    assert_eq!(opts.timeout_ms, PICKER_QUERY_TIMEOUT_MS);
    assert!(opts.timeout_ms > 0 && opts.timeout_ms <= 1000);
    assert!(!opts.text_sizing_protocol);
    assert!(!opts.terminal_background_color_osc);

    let init = detect_picker_with_result("auto", true, true, || {
        Err::<Picker, _>(io::Error::new(
            io::ErrorKind::TimedOut,
            "tmux blocked capability response",
        ))
    });
    assert_eq!(init.resolved, Some(ProtocolType::Halfblocks));
    assert_eq!(
        init.picker
            .as_ref()
            .map(|p| (p.font_size().width, p.font_size().height)),
        Some((8, 16))
    );
    assert!(
        init.tmux_fallback_hint
            .as_deref()
            .is_some_and(|h| h.contains("set -g allow-passthrough on"))
    );
}
