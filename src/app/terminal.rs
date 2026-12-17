//! Resilient terminal backend wrapper and non-fatal viewport initialization.
//!
//! Some terminals, multiplexers, serial consoles, and slow SSH links do not answer
//! control-sequence queries (such as `CSI 6n` cursor-position reports) quickly or at all,
//! or fail terminal size queries. Wrapping the underlying [`Backend`] ensures terminal
//! queries are bounded/skipped when unnecessary and always fall back cleanly with a warning
//! log so startup reaches the first frame without crashing.

use std::cell::Cell;
use std::fmt;

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::Cell as BufferCell;
use ratatui::layout::{Position, Size};
use ratatui::{Terminal, TerminalOptions, Viewport};

/// Default terminal viewport size (`80x24`) used when size queries fail or report zero.
pub const DEFAULT_TERMINAL_SIZE: Size = Size::new(80, 24);

/// Result of resolving the initial fullscreen viewport dimensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewportInit {
    /// Viewport mode passed to [`Terminal::with_options`] (always [`Viewport::Fullscreen`]).
    pub viewport: Viewport,
    /// Initial terminal dimensions (or [`DEFAULT_TERMINAL_SIZE`] on query failure or zero).
    pub size: Size,
    /// `true` when the size query failed or reported zero and fell back to defaults.
    pub used_fallback: bool,
    /// Warning message recorded when a fallback was used.
    pub warning: Option<String>,
}

/// Resolves a fullscreen viewport via an injectable size-query function.
///
/// Always selects [`Viewport::Fullscreen`] (which never requires a `CSI 6n` cursor-position
/// query) and falls back to [`DEFAULT_TERMINAL_SIZE`] (`80x24`) with a warning log if
/// `query_size` returns an error or reports a zero width/height.
#[must_use]
pub fn resolve_fullscreen_viewport<F, E>(query_size: F) -> ViewportInit
where
    F: FnOnce() -> Result<Size, E>,
    E: fmt::Display,
{
    match query_size() {
        Ok(size) if size.width > 0 && size.height > 0 => ViewportInit {
            viewport: Viewport::Fullscreen,
            size,
            used_fallback: false,
            warning: None,
        },
        Ok(size) => {
            let msg = format!(
                "terminal reported empty size {}x{}; falling back to {}x{}",
                size.width, size.height, DEFAULT_TERMINAL_SIZE.width, DEFAULT_TERMINAL_SIZE.height
            );
            tracing::warn!("{msg}");
            ViewportInit {
                viewport: Viewport::Fullscreen,
                size: DEFAULT_TERMINAL_SIZE,
                used_fallback: true,
                warning: Some(msg),
            }
        }
        Err(err) => {
            let msg = format!(
                "terminal size query failed ({err}); falling back to {}x{}",
                DEFAULT_TERMINAL_SIZE.width, DEFAULT_TERMINAL_SIZE.height
            );
            tracing::warn!("{msg}");
            ViewportInit {
                viewport: Viewport::Fullscreen,
                size: DEFAULT_TERMINAL_SIZE,
                used_fallback: true,
                warning: Some(msg),
            }
        }
    }
}

/// Resolves a cursor position via an injectable query function, falling back to [`Position::ORIGIN`]
/// on error or timeout and logging a warning instead of returning an error.
#[must_use]
pub fn resolve_cursor_position<F, E>(query_cursor: F) -> (Position, Option<String>)
where
    F: FnOnce() -> Result<Position, E>,
    E: fmt::Display,
{
    match query_cursor() {
        Ok(pos) => (pos, None),
        Err(err) => {
            let msg = format!(
                "terminal cursor-position query failed ({err}); falling back to origin (0, 0)"
            );
            tracing::warn!("{msg}");
            (Position::ORIGIN, Some(msg))
        }
    }
}

/// [`Backend`] adapter that ensures terminal queries never fail startup or redraws.
///
/// - In fullscreen mode ([`Self::fullscreen`]), [`Backend::get_cursor_position`] returns
///   [`Position::ORIGIN`] immediately without emitting `CSI 6n`, so `Terminal::clear()`
///   never stalls or crashes on terminals that do not answer cursor-position queries.
/// - In cursor-fallback mode ([`Self::with_cursor_fallback`]), cursor-position query errors
///   and timeouts are caught, logged via `tracing::warn!`, and replaced with [`Position::ORIGIN`].
/// - [`Backend::size`] and [`Backend::window_size`] cache the last known valid non-zero size
///   and fall back to [`DEFAULT_TERMINAL_SIZE`] (`80x24`) on error or zero dimensions.
#[derive(Debug)]
pub struct ResilientBackend<B> {
    inner: B,
    fallback_size: Cell<Size>,
    skip_cursor_query: bool,
    size_fallback_warned: Cell<bool>,
    cursor_fallback_warned: Cell<bool>,
}

impl<B> ResilientBackend<B> {
    /// Wraps `inner` for fullscreen alternate-screen rendering without issuing `CSI 6n` queries.
    #[must_use]
    pub const fn fullscreen(inner: B) -> Self {
        Self {
            inner,
            fallback_size: Cell::new(DEFAULT_TERMINAL_SIZE),
            skip_cursor_query: true,
            size_fallback_warned: Cell::new(false),
            cursor_fallback_warned: Cell::new(false),
        }
    }

    /// Wraps `inner` while still calling `inner.get_cursor_position()` and falling back to
    /// [`Position::ORIGIN`] on error or timeout.
    #[must_use]
    pub const fn with_cursor_fallback(inner: B) -> Self {
        Self {
            inner,
            fallback_size: Cell::new(DEFAULT_TERMINAL_SIZE),
            skip_cursor_query: false,
            size_fallback_warned: Cell::new(false),
            cursor_fallback_warned: Cell::new(false),
        }
    }

    /// Returns a shared reference to the wrapped backend.
    #[must_use]
    pub const fn inner(&self) -> &B {
        &self.inner
    }

    /// Returns a mutable reference to the wrapped backend.
    #[must_use]
    pub const fn inner_mut(&mut self) -> &mut B {
        &mut self.inner
    }

    /// Updates the cached fallback size (for example when a `Resize` event arrives).
    pub fn set_fallback_size(&self, size: Size) {
        if size.width > 0 && size.height > 0 {
            self.fallback_size.set(size);
        }
    }

    /// Returns the currently cached fallback terminal size.
    #[must_use]
    pub fn fallback_size(&self) -> Size {
        self.fallback_size.get()
    }

    /// Marks the initial size fallback warning as already logged to prevent duplicate startup logs.
    fn mark_size_warned(&self) {
        self.size_fallback_warned.set(true);
    }
}

impl<B> Backend for ResilientBackend<B>
where
    B: Backend,
{
    type Error = B::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a BufferCell)>,
    {
        self.inner.draw(content)
    }

    fn append_lines(&mut self, n: u16) -> Result<(), Self::Error> {
        self.inner.append_lines(n)
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        if self.skip_cursor_query {
            return Ok(Position::ORIGIN);
        }
        match self.inner.get_cursor_position() {
            Ok(pos) => {
                self.cursor_fallback_warned.set(false);
                Ok(pos)
            }
            Err(err) => {
                if !self.cursor_fallback_warned.replace(true) {
                    tracing::warn!(
                        error = %err,
                        "terminal cursor-position query failed; falling back to origin (0, 0)"
                    );
                }
                Ok(Position::ORIGIN)
            }
        }
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Result<(), Self::Error> {
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> Result<(), Self::Error> {
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> Result<Size, Self::Error> {
        match self.inner.size() {
            Ok(size) if size.width > 0 && size.height > 0 => {
                self.fallback_size.set(size);
                self.size_fallback_warned.set(false);
                Ok(size)
            }
            Ok(size) => {
                let fallback = self.fallback_size.get();
                if !self.size_fallback_warned.replace(true) {
                    tracing::warn!(
                        reported_width = size.width,
                        reported_height = size.height,
                        fallback_width = fallback.width,
                        fallback_height = fallback.height,
                        "terminal reported empty size; falling back to default viewport dimensions"
                    );
                }
                Ok(fallback)
            }
            Err(err) => {
                let fallback = self.fallback_size.get();
                if !self.size_fallback_warned.replace(true) {
                    tracing::warn!(
                        error = %err,
                        fallback_width = fallback.width,
                        fallback_height = fallback.height,
                        "terminal size query failed; falling back to default viewport dimensions"
                    );
                }
                Ok(fallback)
            }
        }
    }

    fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
        match self.inner.window_size() {
            Ok(ws) if ws.columns_rows.width > 0 && ws.columns_rows.height > 0 => {
                self.fallback_size.set(ws.columns_rows);
                self.size_fallback_warned.set(false);
                Ok(ws)
            }
            Ok(ws) => {
                let fallback = self.fallback_size.get();
                if !self.size_fallback_warned.replace(true) {
                    tracing::warn!(
                        reported_width = ws.columns_rows.width,
                        reported_height = ws.columns_rows.height,
                        fallback_width = fallback.width,
                        fallback_height = fallback.height,
                        "terminal window-size query reported empty cells; falling back"
                    );
                }
                Ok(WindowSize {
                    columns_rows: fallback,
                    pixels: Size::new(0, 0),
                })
            }
            Err(err) => {
                let fallback = self.fallback_size.get();
                if !self.size_fallback_warned.replace(true) {
                    tracing::warn!(
                        error = %err,
                        fallback_width = fallback.width,
                        fallback_height = fallback.height,
                        "terminal window-size query failed; falling back"
                    );
                }
                Ok(WindowSize {
                    columns_rows: fallback,
                    pixels: Size::new(0, 0),
                })
            }
        }
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.inner.flush()
    }
}

/// Initializes a fullscreen [`Terminal`] backed by [`ResilientBackend`] without requiring
/// cursor-position (`CSI 6n`) or size queries to succeed.
pub fn init_fullscreen_terminal<B>(
    backend: B,
) -> Result<(Terminal<ResilientBackend<B>>, ViewportInit), B::Error>
where
    B: Backend,
{
    let viewport_init = resolve_fullscreen_viewport(|| backend.size());
    let resilient = ResilientBackend::fullscreen(backend);
    resilient.set_fallback_size(viewport_init.size);
    if viewport_init.used_fallback {
        resilient.mark_size_warned();
    }

    let mut terminal = Terminal::with_options(
        resilient,
        TerminalOptions {
            viewport: viewport_init.viewport.clone(),
        },
    )?;
    terminal.clear()?;
    Ok((terminal, viewport_init))
}

#[cfg(test)]
mod tests {
    use std::io;

    use ratatui::backend::TestBackend;

    use super::*;

    /// Mock backend whose terminal queries (`get_cursor_position`, `size`, `window_size`)
    /// all fail with timeout errors while rendering still delegates to an inner [`TestBackend`].
    struct SilentQueryBackend {
        inner: TestBackend,
        fail_cursor: bool,
        fail_size: bool,
        cursor_queries: usize,
    }

    impl SilentQueryBackend {
        fn new(width: u16, height: u16, fail_cursor: bool, fail_size: bool) -> Self {
            Self {
                inner: TestBackend::new(width, height),
                fail_cursor,
                fail_size,
                cursor_queries: 0,
            }
        }
    }

    impl Backend for SilentQueryBackend {
        type Error = io::Error;

        fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a BufferCell)>,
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
            self.cursor_queries += 1;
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
            if self.fail_size {
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "terminal window size query timed out",
                ))
            } else {
                self.inner.window_size().map_err(io::Error::other)
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush().map_err(io::Error::other)
        }
    }

    #[test]
    fn resolve_fullscreen_viewport_falls_back_on_timeout_error() {
        let init = resolve_fullscreen_viewport(|| {
            Err::<Size, _>(io::Error::new(
                io::ErrorKind::TimedOut,
                "terminal size query timed out",
            ))
        });
        assert_eq!(init.viewport, Viewport::Fullscreen);
        assert_eq!(init.size, DEFAULT_TERMINAL_SIZE);
        assert!(init.used_fallback);
        assert!(
            init.warning
                .as_deref()
                .is_some_and(|w| w.contains("timed out") && w.contains("80x24"))
        );
    }

    #[test]
    fn resolve_fullscreen_viewport_falls_back_on_zero_size() {
        let init = resolve_fullscreen_viewport(|| Ok::<Size, io::Error>(Size::new(0, 0)));
        assert_eq!(init.viewport, Viewport::Fullscreen);
        assert_eq!(init.size, DEFAULT_TERMINAL_SIZE);
        assert!(init.used_fallback);
        assert!(init.warning.is_some());
    }

    #[test]
    fn resolve_cursor_position_falls_back_to_origin_on_timeout() {
        let (pos, warning) = resolve_cursor_position(|| {
            Err::<Position, _>(io::Error::new(
                io::ErrorKind::TimedOut,
                "The cursor position could not be read within a normal duration",
            ))
        });
        assert_eq!(pos, Position::ORIGIN);
        assert!(warning.as_deref().is_some_and(|w| w.contains("origin")));
    }

    #[test]
    fn fullscreen_terminal_reaches_first_frame_when_all_queries_timeout() {
        let backend = SilentQueryBackend::new(80, 24, true, true);
        let (mut terminal, init) = init_fullscreen_terminal(backend)
            .expect("fullscreen init must succeed when cursor and size queries time out");

        assert_eq!(init.viewport, Viewport::Fullscreen);
        assert_eq!(init.size, DEFAULT_TERMINAL_SIZE);
        assert!(init.used_fallback);
        assert_eq!(
            terminal.backend().inner().cursor_queries,
            0,
            "fullscreen mode should never issue CSI 6n cursor queries"
        );

        terminal
            .draw(|frame| {
                frame.render_widget("jtui first frame", frame.area());
            })
            .expect("first frame draw must succeed even when backend size queries fail");

        let rendered: String = terminal
            .backend()
            .inner()
            .inner
            .buffer()
            .content()
            .iter()
            .map(BufferCell::symbol)
            .collect();
        assert!(rendered.contains("jtui first frame"));
    }

    #[test]
    fn cursor_fallback_mode_catches_csi_6n_timeout() {
        let backend = SilentQueryBackend::new(80, 24, true, false);
        let mut resilient = ResilientBackend::with_cursor_fallback(backend);
        let pos = resilient
            .get_cursor_position()
            .expect("cursor query timeout must fall back cleanly");
        assert_eq!(pos, Position::ORIGIN);
        assert_eq!(resilient.inner().cursor_queries, 1);

        let mut terminal = Terminal::with_options(
            resilient,
            TerminalOptions {
                viewport: Viewport::Fullscreen,
            },
        )
        .expect("terminal should initialize");
        terminal
            .clear()
            .expect("terminal.clear() must not fail when cursor query times out");
    }
}
