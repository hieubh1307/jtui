//! Resilient terminal backend wrapper and non-fatal viewport initialization.
//!
//! Some terminals, multiplexers, serial consoles, and slow SSH links do not answer
//! control-sequence queries (such as `CSI 6n` cursor-position reports) quickly or at all,
//! or fail terminal size queries. Wrapping the underlying [`Backend`] ensures terminal
//! queries are bounded/skipped when unnecessary and always fall back cleanly with a warning
//! log so startup reaches the first frame without crashing.

use std::cell::Cell;
use std::fmt;
use std::io::{self, IsTerminal};
use std::time::Duration;

use crossterm::event::KeyboardEnhancementFlags;
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::Cell as BufferCell;
use ratatui::layout::{Position, Size};
use ratatui::{Terminal, TerminalOptions, Viewport};

/// Default terminal viewport size (`80x24`) used when size queries fail or report zero.
pub const DEFAULT_TERMINAL_SIZE: Size = Size::new(80, 24);

/// Bounded timeout for probing Kitty keyboard protocol support at startup.
///
/// Kept short so silent terminals (slow SSH, serial consoles, minimal multiplexers) never
/// stall startup like crossterm's built-in 2 s `supports_keyboard_enhancement` probe.
pub const KEYBOARD_ENHANCEMENT_QUERY_TIMEOUT: Duration = Duration::from_millis(200);

/// Extra grace period when a partial CSI response is already in flight at timeout, so we finish
/// draining the sequence rather than splitting it and leaking trailing bytes into `EventStream`.
#[cfg(unix)]
const PARTIAL_SEQUENCE_DRAIN_GRACE: Duration = Duration::from_millis(50);

/// Kitty keyboard protocol flags pushed when the terminal confirms support.
///
/// Requests `DISAMBIGUATE_ESCAPE_CODES` together with `REPORT_ALTERNATE_KEYS` so `Cmd` (`SUPER`)
/// and modifier chords are disambiguated while terminals report the layout-accurate shifted
/// alternate key (e.g. `CSI 46:62;2u` → `>`) alongside the base keycode.
pub const KEYBOARD_ENHANCEMENT_FLAGS: KeyboardEnhancementFlags =
    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        .union(KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS);

/// Standard Kitty keyboard protocol support query (`CSI ? u`) followed by Primary Device
/// Attributes (`CSI c`) as a terminator so non-supporting terminals reply immediately.
#[cfg(unix)]
const KEYBOARD_ENHANCEMENT_QUERY: &[u8] = b"\x1b[?u\x1b[c";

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

/// Result of probing terminal support for the Kitty keyboard enhancement protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardEnhancementInit {
    /// `true` when the terminal confirmed Kitty keyboard protocol support.
    pub supported: bool,
    /// Optional warning recorded when probing timed out, failed, or was skipped.
    pub warning: Option<String>,
}

/// Incremental CSI parser for `\x1b[?u\x1b[c` Kitty keyboard enhancement probe responses.
#[derive(Debug, Default, Clone)]
pub struct KeyboardProbeParser {
    state: ProbeParseState,
    saw_kitty_flags: bool,
    saw_da1: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ProbeParseState {
    #[default]
    Idle,
    Esc,
    CsiParams {
        prefix: Option<u8>,
        digits_only: bool,
        has_digits: bool,
        saw_any_param: bool,
    },
}

impl KeyboardProbeParser {
    /// Creates a new parser ready to consume raw terminal response bytes.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: ProbeParseState::Idle,
            saw_kitty_flags: false,
            saw_da1: false,
        }
    }

    /// Feeds raw bytes read from the terminal into the parser.
    pub fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.push_byte(byte);
        }
    }

    fn push_byte(&mut self, byte: u8) {
        match self.state {
            ProbeParseState::Idle => {
                if byte == 0x1b {
                    self.state = ProbeParseState::Esc;
                }
            }
            ProbeParseState::Esc => {
                if byte == b'[' {
                    self.state = ProbeParseState::CsiParams {
                        prefix: None,
                        digits_only: true,
                        has_digits: false,
                        saw_any_param: false,
                    };
                } else if byte == 0x1b {
                    self.state = ProbeParseState::Esc;
                } else {
                    self.state = ProbeParseState::Idle;
                }
            }
            ProbeParseState::CsiParams {
                mut prefix,
                mut digits_only,
                mut has_digits,
                mut saw_any_param,
            } => {
                if byte == 0x1b {
                    self.state = ProbeParseState::Esc;
                    return;
                }
                if (0x40..=0x7e).contains(&byte) {
                    if byte == b'u' && prefix == Some(b'?') && digits_only && has_digits {
                        self.saw_kitty_flags = true;
                    } else if byte == b'c' && matches!(prefix, None | Some(b'?')) {
                        self.saw_da1 = true;
                    }
                    self.state = ProbeParseState::Idle;
                    return;
                }
                if (0x20..=0x3f).contains(&byte) {
                    if !saw_any_param && matches!(byte, b'?' | b'>' | b'<' | b'=') {
                        prefix = Some(byte);
                    } else if byte.is_ascii_digit() {
                        has_digits = true;
                    } else {
                        digits_only = false;
                    }
                    saw_any_param = true;
                    self.state = ProbeParseState::CsiParams {
                        prefix,
                        digits_only,
                        has_digits,
                        saw_any_param,
                    };
                } else {
                    self.state = ProbeParseState::Idle;
                }
            }
        }
    }

    /// Returns `true` once the trailing Primary Device Attributes (`CSI ... c`) reply arrived.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.saw_da1
    }

    /// Returns `true` if a valid Kitty keyboard flags response (`CSI ? <n> u`) was observed.
    #[must_use]
    pub const fn supported(&self) -> bool {
        self.saw_kitty_flags
    }

    /// Returns `true` when the parser is mid-way through an incomplete escape sequence.
    #[must_use]
    pub const fn in_escape_sequence(&self) -> bool {
        !matches!(self.state, ProbeParseState::Idle)
    }
}

/// Resolves Kitty keyboard protocol support via an injectable probe function.
///
/// Obeys the FIX1 rule: errors, timeouts, and non-TTY stdio never fail startup — they log a
/// warning and fall back cleanly to `supported = false`.
#[must_use]
pub fn detect_keyboard_enhancement_with<F, E>(
    is_tty: bool,
    query_support: F,
) -> KeyboardEnhancementInit
where
    F: FnOnce() -> Result<bool, E>,
    E: fmt::Display,
{
    if !is_tty {
        let msg = "stdio is not a TTY; skipping keyboard enhancement query".to_string();
        tracing::warn!("{msg}");
        return KeyboardEnhancementInit {
            supported: false,
            warning: Some(msg),
        };
    }

    match query_support() {
        Ok(supported) => KeyboardEnhancementInit {
            supported,
            warning: None,
        },
        Err(err) => {
            let msg = format!(
                "keyboard enhancement query failed ({err}); continuing without enhanced keyboard flags"
            );
            tracing::warn!("{msg}");
            KeyboardEnhancementInit {
                supported: false,
                warning: Some(msg),
            }
        }
    }
}

/// Probes whether the active terminal supports the Kitty keyboard protocol within a bounded timeout.
#[must_use]
pub fn detect_keyboard_enhancement() -> KeyboardEnhancementInit {
    let is_tty = io::stdin().is_terminal() && io::stdout().is_terminal();
    detect_keyboard_enhancement_with(is_tty, || {
        query_keyboard_enhancement_bounded(KEYBOARD_ENHANCEMENT_QUERY_TIMEOUT)
    })
}

#[cfg(unix)]
fn query_keyboard_enhancement_bounded(timeout: Duration) -> io::Result<bool> {
    use std::os::fd::AsRawFd;

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    query_keyboard_enhancement_on_fd(stdin.as_raw_fd(), &mut stdout, timeout)
}

#[cfg(not(unix))]
fn query_keyboard_enhancement_bounded(_timeout: Duration) -> io::Result<bool> {
    crossterm::terminal::supports_keyboard_enhancement()
}

/// Sends `\x1b[?u\x1b[c]` to `writer` and polls `read_fd` for up to `timeout` using `libc::poll`.
///
/// Drains the full DA1 reply so no partial escape sequence is left in the TTY buffer for
/// `EventStream` to misinterpret as typed characters.
#[cfg(unix)]
pub fn query_keyboard_enhancement_on_fd<W: io::Write>(
    read_fd: std::os::fd::RawFd,
    writer: &mut W,
    timeout: Duration,
) -> io::Result<bool> {
    use std::time::Instant;

    writer.write_all(KEYBOARD_ENHANCEMENT_QUERY)?;
    writer.flush()?;

    let mut parser = KeyboardProbeParser::new();
    let mut deadline = Instant::now() + timeout;
    let mut extended_for_partial = false;
    let mut buf = [0_u8; 64];

    loop {
        let now = Instant::now();
        let remaining = deadline.saturating_duration_since(now);
        if remaining.is_zero() {
            if parser.in_escape_sequence() && !extended_for_partial {
                extended_for_partial = true;
                deadline = now + PARTIAL_SEQUENCE_DRAIN_GRACE;
                continue;
            }
            if parser.supported() {
                return Ok(true);
            }
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "no keyboard enhancement response within {}ms",
                    timeout.as_millis()
                ),
            ));
        }

        let wait_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd: read_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` is a valid single-element `pollfd` pointing to `read_fd` for the duration
        // of the syscall.
        let ready = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
        if ready < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if ready == 0 {
            if parser.in_escape_sequence() && !extended_for_partial {
                extended_for_partial = true;
                deadline = Instant::now() + PARTIAL_SEQUENCE_DRAIN_GRACE;
                continue;
            }
            if parser.supported() {
                return Ok(true);
            }
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "no keyboard enhancement response within {}ms",
                    timeout.as_millis()
                ),
            ));
        }

        if (pfd.revents & (libc::POLLERR | libc::POLLNVAL)) != 0 {
            return Err(io::Error::other("terminal fd poll error"));
        }

        if (pfd.revents & (libc::POLLIN | libc::POLLHUP)) != 0 {
            // SAFETY: `buf` is a valid writable byte slice of length `buf.len()`.
            let n = unsafe { libc::read(read_fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if n == 0 {
                if parser.supported() {
                    return Ok(true);
                }
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "terminal closed while probing keyboard enhancement",
                ));
            }
            parser.feed(&buf[..n as usize]);
            if parser.is_complete() {
                return Ok(parser.supported());
            }
        }
    }
}

/// Terminal lifecycle hooks executed around suspending the TUI for an external `$EDITOR`.
pub trait TerminalSuspendOps {
    /// Disables bracketed paste mode before leaving the alternate screen.
    fn disable_bracketed_paste(&mut self);
    /// Pops Kitty keyboard enhancement flags while still on the alternate screen.
    fn pop_keyboard_enhancement(&mut self);
    /// Leaves the alternate screen and restores cursor visibility.
    fn leave_alternate_screen(&mut self);
    /// Disables terminal raw mode before handing the TTY to `$EDITOR`.
    fn disable_raw_mode(&mut self);
    /// Re-enables terminal raw mode after `$EDITOR` returns.
    fn enable_raw_mode(&mut self);
    /// Re-enters the alternate screen and hides the cursor.
    fn enter_alternate_screen(&mut self);
    /// Re-pushes Kitty keyboard enhancement flags after re-entering the alternate screen.
    fn push_keyboard_enhancement(&mut self);
    /// Re-enables bracketed paste mode after re-entering the alternate screen.
    fn enable_bracketed_paste(&mut self);
    /// Clears and resynchronizes the terminal buffer after returning from `$EDITOR`.
    fn clear_terminal(&mut self);
}

/// Suspends the TUI, runs `run_editor`, and always restores terminal state in the exact required order.
///
/// Disables bracketed paste and (when `keyboard_enhanced` is `true`) pops enhancement flags
/// *before* leaving the alternate screen, and re-pushes flags and re-enables bracketed paste
/// *after* re-entering the alternate screen (even if `run_editor` fails).
pub fn suspend_for_editor_with<O, F, T>(ops: &mut O, keyboard_enhanced: bool, run_editor: F) -> T
where
    O: TerminalSuspendOps,
    F: FnOnce() -> T,
{
    ops.disable_bracketed_paste();
    if keyboard_enhanced {
        ops.pop_keyboard_enhancement();
    }
    ops.leave_alternate_screen();
    ops.disable_raw_mode();

    let result = run_editor();

    ops.enable_raw_mode();
    ops.enter_alternate_screen();
    if keyboard_enhanced {
        ops.push_keyboard_enhancement();
    }
    ops.enable_bracketed_paste();
    ops.clear_terminal();

    result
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

    #[test]
    fn keyboard_enhancement_flags_enables_disambiguate_and_alternate_keys_and_timeout_is_bounded() {
        assert_eq!(
            KEYBOARD_ENHANCEMENT_FLAGS,
            KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
        );
        assert!(KEYBOARD_ENHANCEMENT_QUERY_TIMEOUT >= Duration::from_millis(50));
        assert!(KEYBOARD_ENHANCEMENT_QUERY_TIMEOUT <= Duration::from_millis(500));
    }

    #[test]
    fn keyboard_probe_parser_handles_supported_unsupported_and_chunked_replies() {
        // Supported terminal replying with flags + DA1 in split chunks.
        let mut parser = KeyboardProbeParser::new();
        parser.feed(b"\x1b[?0");
        assert!(parser.in_escape_sequence());
        assert!(!parser.supported());
        assert!(!parser.is_complete());

        parser.feed(b"u\x1b[?62;");
        assert!(parser.supported());
        assert!(!parser.is_complete());
        assert!(parser.in_escape_sequence());

        parser.feed(b"1;2;4c");
        assert!(parser.supported());
        assert!(parser.is_complete());
        assert!(!parser.in_escape_sequence());

        // Unsupported terminal replying with only DA1.
        let mut unsupported = KeyboardProbeParser::new();
        unsupported.feed(b"\x1b[?1;2c");
        assert!(unsupported.is_complete());
        assert!(!unsupported.supported());

        // Ordinary CSI u keystroke (without leading `?`) must not be mistaken for flags query reply.
        let mut keystroke = KeyboardProbeParser::new();
        keystroke.feed(b"\x1b[112;9u\x1b[?1;2c");
        assert!(keystroke.is_complete());
        assert!(!keystroke.supported());
    }

    #[test]
    fn detect_keyboard_enhancement_with_handles_all_fallback_cases() {
        let supported = detect_keyboard_enhancement_with(true, || Ok::<bool, io::Error>(true));
        assert!(supported.supported);
        assert!(supported.warning.is_none());

        let unsupported = detect_keyboard_enhancement_with(true, || Ok::<bool, io::Error>(false));
        assert!(!unsupported.supported);
        assert!(unsupported.warning.is_none());

        let errored = detect_keyboard_enhancement_with(true, || {
            Err::<bool, _>(io::Error::other("broken tty"))
        });
        assert!(!errored.supported);
        assert!(
            errored
                .warning
                .as_deref()
                .is_some_and(|w| w.contains("broken tty"))
        );

        let timed_out = detect_keyboard_enhancement_with(true, || {
            Err::<bool, _>(io::Error::new(
                io::ErrorKind::TimedOut,
                "no keyboard enhancement response within 200ms",
            ))
        });
        assert!(!timed_out.supported);
        assert!(
            timed_out
                .warning
                .as_deref()
                .is_some_and(|w| w.contains("200ms"))
        );

        let non_tty = detect_keyboard_enhancement_with(false, || -> Result<bool, io::Error> {
            panic!("non-TTY must skip keyboard enhancement query")
        });
        assert!(!non_tty.supported);
        assert!(
            non_tty
                .warning
                .as_deref()
                .is_some_and(|w| w.contains("not a TTY"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn query_keyboard_enhancement_on_fd_drains_da1_and_bounds_silent_timeout() {
        use std::io::{Read, Write};
        use std::os::fd::AsRawFd;
        use std::os::unix::net::UnixStream;
        use std::thread;
        use std::time::Instant;

        // 1. Supported terminal sending flags + delayed DA1: both sequences are fully drained.
        let (mut app_side, mut term_side) = UnixStream::pair().expect("socket pair");
        let writer_handle = thread::spawn(move || {
            let mut req = [0_u8; 16];
            let n = term_side.read(&mut req).expect("read query");
            assert_eq!(&req[..n], KEYBOARD_ENHANCEMENT_QUERY);
            term_side.write_all(b"\x1b[?0u").expect("write flags");
            term_side.flush().expect("flush flags");
            thread::sleep(Duration::from_millis(10));
            term_side.write_all(b"\x1b[?62;1;2c").expect("write da1");
            term_side.flush().expect("flush da1");
            term_side
        });

        let mut writer = app_side.try_clone().expect("clone stream");
        let supported = query_keyboard_enhancement_on_fd(
            app_side.as_raw_fd(),
            &mut writer,
            Duration::from_millis(200),
        )
        .expect("supported reply should succeed");
        assert!(supported);
        let _term_side = writer_handle.join().expect("join writer");

        // Verify zero unread bytes remain in the socket after draining DA1.
        app_side.set_nonblocking(true).expect("set nonblocking");
        let mut leftover = [0_u8; 16];
        let leftover_res = app_side.read(&mut leftover);
        assert!(
            matches!(leftover_res, Err(ref e) if e.kind() == io::ErrorKind::WouldBlock),
            "expected no leftover reply bytes, got {leftover_res:?}"
        );

        // 2. Unsupported terminal answering only DA1 returns false immediately.
        let (app_side, mut term_side) = UnixStream::pair().expect("socket pair");
        let unsupported_handle = thread::spawn(move || {
            let mut req = [0_u8; 16];
            let _ = term_side.read(&mut req);
            term_side.write_all(b"\x1b[?1;2c").expect("write da1");
            term_side.flush().expect("flush da1");
        });
        let mut writer = app_side.try_clone().expect("clone stream");
        let supported = query_keyboard_enhancement_on_fd(
            app_side.as_raw_fd(),
            &mut writer,
            Duration::from_millis(200),
        )
        .expect("unsupported DA1 reply should return Ok(false)");
        assert!(!supported);
        unsupported_handle.join().expect("join unsupported");

        // 3. Silent terminal times out boundedly (nowhere near crossterm's ~2s stall).
        let (app_side, _silent_term) = UnixStream::pair().expect("socket pair");
        let mut writer = app_side.try_clone().expect("clone stream");
        let started = Instant::now();
        let err = query_keyboard_enhancement_on_fd(
            app_side.as_raw_fd(),
            &mut writer,
            Duration::from_millis(40),
        )
        .expect_err("silent terminal must time out");
        let elapsed = started.elapsed();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(
            elapsed < Duration::from_millis(500),
            "timeout should be bounded, took {elapsed:?}"
        );
    }

    #[test]
    fn suspend_for_editor_orders_pop_before_leave_and_push_after_enter() {
        #[derive(Default)]
        struct MockSuspendOps {
            events: Vec<&'static str>,
        }

        impl TerminalSuspendOps for MockSuspendOps {
            fn disable_bracketed_paste(&mut self) {
                self.events.push("disable_paste");
            }
            fn pop_keyboard_enhancement(&mut self) {
                self.events.push("pop_kb");
            }
            fn leave_alternate_screen(&mut self) {
                self.events.push("leave_alt");
            }
            fn disable_raw_mode(&mut self) {
                self.events.push("disable_raw");
            }
            fn enable_raw_mode(&mut self) {
                self.events.push("enable_raw");
            }
            fn enter_alternate_screen(&mut self) {
                self.events.push("enter_alt");
            }
            fn push_keyboard_enhancement(&mut self) {
                self.events.push("push_kb");
            }
            fn enable_bracketed_paste(&mut self) {
                self.events.push("enable_paste");
            }
            fn clear_terminal(&mut self) {
                self.events.push("clear");
            }
        }

        // Enhanced terminal + successful editor run.
        let mut ops = MockSuspendOps::default();
        let res = suspend_for_editor_with(&mut ops, true, || Ok::<_, String>("edited"));
        assert_eq!(res, Ok("edited"));
        assert_eq!(
            ops.events,
            vec![
                "disable_paste",
                "pop_kb",
                "leave_alt",
                "disable_raw",
                "enable_raw",
                "enter_alt",
                "push_kb",
                "enable_paste",
                "clear",
            ]
        );

        // Enhanced terminal + failed editor run still restores and re-pushes flags.
        let mut ops_err = MockSuspendOps::default();
        let res_err = suspend_for_editor_with(&mut ops_err, true, || {
            Err::<String, _>("editor failed".to_string())
        });
        assert_eq!(res_err, Err("editor failed".to_string()));
        assert_eq!(
            ops_err.events,
            vec![
                "disable_paste",
                "pop_kb",
                "leave_alt",
                "disable_raw",
                "enable_raw",
                "enter_alt",
                "push_kb",
                "enable_paste",
                "clear",
            ]
        );

        // Non-enhanced terminal never emits pop or push, but still toggles bracketed paste.
        let mut ops_plain = MockSuspendOps::default();
        let res_plain = suspend_for_editor_with(&mut ops_plain, false, || Ok::<_, String>("ok"));
        assert_eq!(res_plain, Ok("ok"));
        assert_eq!(
            ops_plain.events,
            vec![
                "disable_paste",
                "leave_alt",
                "disable_raw",
                "enable_raw",
                "enter_alt",
                "enable_paste",
                "clear"
            ]
        );
    }
}
