//! Terminal image protocol selection, bounded capability querying, config overrides,
//! and tmux passthrough hint detection.

use std::fmt;
use std::io::{self, IsTerminal};

use ratatui_image::FontSize;
use ratatui_image::picker::cap_parser::QueryStdioOptions;
use ratatui_image::picker::{Picker, ProtocolType};

/// Bounded timeout (in milliseconds) for terminal capability/font-size stdio queries.
pub const PICKER_QUERY_TIMEOUT_MS: i32 = 400;

/// Default fallback cell font size in pixels (`8x16`) when terminal queries time out or fail.
pub const DEFAULT_FALLBACK_FONT_SIZE: FontSize = FontSize::new(8, 16);

/// Parsed value of `ui.image_protocol` from `config.toml` (PLAN §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageProtocolConfig {
    /// Auto-detect protocol via bounded stdio capability query with halfblocks fallback.
    #[default]
    Auto,
    /// Force Kitty graphics protocol.
    Kitty,
    /// Force iTerm2 inline image protocol.
    Iterm2,
    /// Force Sixel graphics protocol.
    Sixel,
    /// Force Unicode half-blocks renderer (no terminal query required).
    Halfblocks,
    /// Disable image rendering entirely (placeholders only).
    Off,
}

impl ImageProtocolConfig {
    /// Parses a `ui.image_protocol` string (unknown values fall back to [`Self::Auto`]).
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "kitty" => Self::Kitty,
            "iterm2" | "iterm" => Self::Iterm2,
            "sixel" => Self::Sixel,
            "halfblocks" | "half-blocks" | "halfblock" => Self::Halfblocks,
            "off" | "none" | "disabled" => Self::Off,
            _ => Self::Auto,
        }
    }

    /// Maps an explicit protocol override to its [`ProtocolType`], or `None` for `Auto` / `Off`.
    #[must_use]
    pub const fn explicit_protocol_type(self) -> Option<ProtocolType> {
        match self {
            Self::Kitty => Some(ProtocolType::Kitty),
            Self::Iterm2 => Some(ProtocolType::Iterm2),
            Self::Sixel => Some(ProtocolType::Sixel),
            Self::Halfblocks => Some(ProtocolType::Halfblocks),
            Self::Auto | Self::Off => None,
        }
    }
}

/// Builds bounded [`QueryStdioOptions`] for startup image capability detection.
///
/// Explicitly disables optional cursor-position (`text_sizing_protocol`) and background-colour
/// (`terminal_background_color_osc`) probes and enforces [`PICKER_QUERY_TIMEOUT_MS`].
#[must_use]
pub fn picker_query_options() -> QueryStdioOptions {
    QueryStdioOptions {
        timeout_ms: PICKER_QUERY_TIMEOUT_MS,
        text_sizing_protocol: false,
        terminal_background_color_osc: false,
        ..QueryStdioOptions::default()
    }
}

/// Builds a Halfblocks fallback [`Picker`] with the default `8x16` cell font size.
#[must_use]
pub fn fallback_halfblocks_picker() -> Picker {
    // `ratatui-image` 12.0 only exposes custom fallback font sizing via `Picker::from_fontsize`
    // (`Picker::halfblocks` hardcodes 10x20). We immediately force `ProtocolType::Halfblocks`
    // so environment heuristics cannot select an untested graphics protocol after a failed query.
    #[allow(deprecated)]
    let mut picker = Picker::from_fontsize(DEFAULT_FALLBACK_FONT_SIZE);
    picker.set_protocol_type(ProtocolType::Halfblocks);
    picker
}

/// Result of initializing the terminal image protocol picker at startup.
#[derive(Debug, Clone)]
pub struct PickerInit {
    /// Configured protocol picker (`None` when `image_protocol = "off"`).
    pub picker: Option<Picker>,
    /// Parsed user configuration value.
    pub configured: ImageProtocolConfig,
    /// Resolved protocol type (`None` when disabled).
    pub resolved: Option<ProtocolType>,
    /// One-time toast warning when running in tmux and falling back to halfblocks.
    pub tmux_fallback_hint: Option<String>,
    /// Warning recorded when terminal capability querying timed out, failed, or was skipped.
    pub fallback_warning: Option<String>,
}

impl PickerInit {
    /// Creates a deterministic halfblocks picker for headless / `TestBackend` tests.
    #[must_use]
    pub fn halfblocks_for_test() -> Self {
        let picker = fallback_halfblocks_picker();
        Self {
            resolved: Some(picker.protocol_type()),
            picker: Some(picker),
            configured: ImageProtocolConfig::Halfblocks,
            tmux_fallback_hint: None,
            fallback_warning: None,
        }
    }

    /// Creates a disabled (`image_protocol = "off"`) picker state.
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            picker: None,
            configured: ImageProtocolConfig::Off,
            resolved: None,
            tmux_fallback_hint: None,
            fallback_warning: None,
        }
    }

    /// Returns a human-readable protocol name for status headers and the image viewer footer.
    #[must_use]
    pub fn display_label(&self) -> &'static str {
        protocol_display_label(self.configured, self.resolved)
    }
}

/// Detects the terminal graphics protocol before entering the alternate screen using a bounded
/// stdio query that never fails startup.
#[must_use]
pub fn detect_picker(raw_config: &str) -> PickerInit {
    let is_tty = io::stdout().is_terminal() && io::stdin().is_terminal();
    let in_tmux = std::env::var_os("TMUX").is_some_and(|v| !v.is_empty());
    detect_picker_with_result(raw_config, is_tty, in_tmux, query_picker_stdio_bounded)
}

fn query_picker_stdio_bounded() -> Result<Picker, String> {
    let picker = Picker::from_query_stdio_with_options(picker_query_options())
        .map_err(|err| err.to_string())?;
    // `ratatui-image` catches `NoStdinResponse` / `NoCap` internally and returns its built-in
    // `DEFAULT_PICKER` (Halfblocks, 10x20, empty capabilities) when ioctl also lacks pixel size.
    // Surface that silent timeout as a fallback error so we log a warning and use the 8x16 default.
    if picker.capabilities().is_empty() && picker.protocol_type() == ProtocolType::Halfblocks {
        let fs = picker.font_size();
        if fs.width == 0 || fs.height == 0 || (fs.width == 10 && fs.height == 20) {
            return Err(format!(
                "no terminal response within {PICKER_QUERY_TIMEOUT_MS}ms"
            ));
        }
    }
    Ok(picker)
}

/// Testable picker initialization helper with injected TTY, tmux, and optional stdio-query hooks.
#[must_use]
pub fn detect_picker_with<F>(
    raw_config: &str,
    is_tty: bool,
    in_tmux: bool,
    query_stdio: F,
) -> PickerInit
where
    F: FnOnce() -> Option<Picker>,
{
    detect_picker_with_result(raw_config, is_tty, in_tmux, || {
        query_stdio().ok_or("terminal did not answer capability query")
    })
}

/// Testable picker initialization helper taking a fallible stdio-query function.
///
/// If `query_stdio` returns an error (such as a timeout or I/O failure) or `is_tty` is `false`,
/// logs a warning and falls back cleanly to Unicode half-blocks with the default `8x16` cell
/// font size instead of returning an error.
#[must_use]
pub fn detect_picker_with_result<F, E>(
    raw_config: &str,
    is_tty: bool,
    in_tmux: bool,
    query_stdio: F,
) -> PickerInit
where
    F: FnOnce() -> Result<Picker, E>,
    E: fmt::Display,
{
    let configured = ImageProtocolConfig::parse(raw_config);
    if configured == ImageProtocolConfig::Off {
        return PickerInit::disabled();
    }

    if configured == ImageProtocolConfig::Halfblocks {
        let picker = fallback_halfblocks_picker();
        return PickerInit {
            resolved: Some(picker.protocol_type()),
            picker: Some(picker),
            configured,
            tmux_fallback_hint: None,
            fallback_warning: None,
        };
    }

    let mut fallback_warning = None;
    let mut picker = if is_tty {
        match query_stdio() {
            Ok(picker) => {
                let fs = picker.font_size();
                if fs.width == 0 || fs.height == 0 {
                    let msg = "terminal reported invalid 0x0 cell font size; falling back to halfblocks (8x16)".to_string();
                    tracing::warn!("{msg}");
                    fallback_warning = Some(msg);
                    fallback_halfblocks_picker()
                } else {
                    picker
                }
            }
            Err(err) => {
                let msg = format!(
                    "terminal image capability query failed ({err}); falling back to halfblocks ({}x{})",
                    DEFAULT_FALLBACK_FONT_SIZE.width, DEFAULT_FALLBACK_FONT_SIZE.height
                );
                tracing::warn!("{msg}");
                fallback_warning = Some(msg);
                fallback_halfblocks_picker()
            }
        }
    } else {
        let msg = format!(
            "stdio is not a TTY; skipping terminal image capability query and using halfblocks ({}x{})",
            DEFAULT_FALLBACK_FONT_SIZE.width, DEFAULT_FALLBACK_FONT_SIZE.height
        );
        tracing::warn!("{msg}");
        fallback_warning = Some(msg);
        fallback_halfblocks_picker()
    };

    if let Some(forced) = configured.explicit_protocol_type() {
        picker.set_protocol_type(forced);
    }

    let resolved = Some(picker.protocol_type());
    let effective_tmux = in_tmux || picker.tmux_detected();
    let tmux_fallback_hint = tmux_fallback_toast(configured, resolved, effective_tmux);

    PickerInit {
        picker: Some(picker),
        configured,
        resolved,
        tmux_fallback_hint,
        fallback_warning,
    }
}

/// Produces the one-time tmux passthrough hint toast when auto-detection falls back to halfblocks.
#[must_use]
pub fn tmux_fallback_toast(
    configured: ImageProtocolConfig,
    resolved: Option<ProtocolType>,
    in_tmux: bool,
) -> Option<String> {
    if in_tmux
        && configured == ImageProtocolConfig::Auto
        && resolved == Some(ProtocolType::Halfblocks)
    {
        Some(
            "Images fell back to halfblocks in tmux — add `set -g allow-passthrough on` to ~/.tmux.conf"
                .to_string(),
        )
    } else {
        None
    }
}

/// Formats the resolved protocol for display in the UI.
#[must_use]
pub const fn protocol_display_label(
    configured: ImageProtocolConfig,
    resolved: Option<ProtocolType>,
) -> &'static str {
    if matches!(configured, ImageProtocolConfig::Off) {
        return "Off";
    }
    match resolved {
        Some(ProtocolType::Kitty) => "Kitty",
        Some(ProtocolType::Iterm2) => "iTerm2",
        Some(ProtocolType::Sixel) => "Sixel",
        Some(ProtocolType::Halfblocks) => "Halfblocks",
        None => "Off",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_protocol_config_variants() {
        assert_eq!(
            ImageProtocolConfig::parse("auto"),
            ImageProtocolConfig::Auto
        );
        assert_eq!(
            ImageProtocolConfig::parse("KITTY"),
            ImageProtocolConfig::Kitty
        );
        assert_eq!(
            ImageProtocolConfig::parse("iterm2"),
            ImageProtocolConfig::Iterm2
        );
        assert_eq!(
            ImageProtocolConfig::parse("sixel"),
            ImageProtocolConfig::Sixel
        );
        assert_eq!(
            ImageProtocolConfig::parse("halfblocks"),
            ImageProtocolConfig::Halfblocks
        );
        assert_eq!(ImageProtocolConfig::parse("off"), ImageProtocolConfig::Off);
        assert_eq!(
            ImageProtocolConfig::parse("unknown"),
            ImageProtocolConfig::Auto
        );
    }

    #[test]
    fn query_options_enforce_bounded_timeout_without_cursor_or_bg_queries() {
        let opts = picker_query_options();
        assert_eq!(opts.timeout_ms, PICKER_QUERY_TIMEOUT_MS);
        assert!(opts.timeout_ms > 0 && opts.timeout_ms <= 1000);
        assert!(!opts.text_sizing_protocol);
        assert!(!opts.terminal_background_color_osc);
    }

    #[test]
    fn timeout_error_falls_back_to_halfblocks_with_8x16_font_size() {
        let init = detect_picker_with_result("auto", true, false, || {
            Err::<Picker, _>(io::Error::new(
                io::ErrorKind::TimedOut,
                "terminal capability query timed out",
            ))
        });
        assert_eq!(init.resolved, Some(ProtocolType::Halfblocks));
        let picker = init.picker.expect("fallback picker must be present");
        assert_eq!(picker.protocol_type(), ProtocolType::Halfblocks);
        let fs = picker.font_size();
        assert_eq!(
            (fs.width, fs.height),
            (
                DEFAULT_FALLBACK_FONT_SIZE.width,
                DEFAULT_FALLBACK_FONT_SIZE.height
            )
        );
        assert_eq!((fs.width, fs.height), (8, 16));
        assert!(
            init.fallback_warning
                .as_deref()
                .is_some_and(|w| w.contains("timed out") && w.contains("8x16"))
        );
    }

    #[test]
    fn non_tty_skips_query_and_uses_halfblocks_8x16() {
        let init = detect_picker_with_result("auto", false, false, || -> Result<Picker, String> {
            panic!("non-TTY must not query stdio")
        });
        assert_eq!(init.resolved, Some(ProtocolType::Halfblocks));
        let picker = init.picker.expect("fallback picker must be present");
        let fs = picker.font_size();
        assert_eq!((fs.width, fs.height), (8, 16));
        assert!(
            init.fallback_warning
                .as_deref()
                .is_some_and(|w| w.contains("not a TTY"))
        );
    }

    #[test]
    fn emits_tmux_passthrough_toast_only_on_auto_halfblocks_fallback() {
        let init = detect_picker_with("auto", true, true, || Some(Picker::halfblocks()));
        assert_eq!(init.resolved, Some(ProtocolType::Halfblocks));
        let hint = init
            .tmux_fallback_hint
            .expect("tmux fallback should emit passthrough hint");
        assert!(hint.contains("set -g allow-passthrough on"));

        // Timeout fallback inside tmux also emits the passthrough hint with 8x16 font size.
        let timed_out_tmux = detect_picker_with_result("auto", true, true, || {
            Err::<Picker, _>(io::Error::new(io::ErrorKind::TimedOut, "no answer"))
        });
        assert_eq!(timed_out_tmux.resolved, Some(ProtocolType::Halfblocks));
        assert_eq!(
            timed_out_tmux
                .picker
                .as_ref()
                .map(|p| (p.font_size().width, p.font_size().height)),
            Some((8, 16))
        );
        assert!(timed_out_tmux.tmux_fallback_hint.is_some());

        // Explicit halfblocks config should not nag the user.
        let explicit = detect_picker_with("halfblocks", true, true, || {
            panic!("explicit halfblocks must not query stdio")
        });
        assert!(explicit.tmux_fallback_hint.is_none());
        assert_eq!(
            explicit
                .picker
                .as_ref()
                .map(|p| (p.font_size().width, p.font_size().height)),
            Some((8, 16))
        );

        // Forced kitty override sets protocol type cleanly.
        let forced = detect_picker_with("kitty", true, true, || Some(Picker::halfblocks()));
        assert_eq!(forced.resolved, Some(ProtocolType::Kitty));
        assert!(forced.tmux_fallback_hint.is_none());

        // Off disables picker completely.
        let off = detect_picker_with("off", true, true, || panic!("off must not query stdio"));
        assert!(off.picker.is_none());
        assert_eq!(off.display_label(), "Off");
    }
}
