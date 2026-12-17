//! Terminal image protocol selection, config overrides, and tmux passthrough hint detection.

use std::io::{self, IsTerminal};

use ratatui_image::picker::{Picker, ProtocolType};

/// Parsed value of `ui.image_protocol` from `config.toml` (PLAN §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageProtocolConfig {
    /// Auto-detect protocol via `Picker::from_query_stdio()` with halfblocks fallback.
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
}

impl PickerInit {
    /// Creates a deterministic halfblocks picker for headless / `TestBackend` tests.
    #[must_use]
    pub fn halfblocks_for_test() -> Self {
        let picker = Picker::halfblocks();
        Self {
            resolved: Some(picker.protocol_type()),
            picker: Some(picker),
            configured: ImageProtocolConfig::Halfblocks,
            tmux_fallback_hint: None,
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
        }
    }

    /// Returns a human-readable protocol name for status headers and the image viewer footer.
    #[must_use]
    pub fn display_label(&self) -> &'static str {
        protocol_display_label(self.configured, self.resolved)
    }
}

/// Detects the terminal graphics protocol before entering the alternate screen.
#[must_use]
pub fn detect_picker(raw_config: &str) -> PickerInit {
    let is_tty = io::stdout().is_terminal() && io::stdin().is_terminal();
    let in_tmux = std::env::var_os("TMUX").is_some_and(|v| !v.is_empty());
    detect_picker_with(raw_config, is_tty, in_tmux, || {
        Picker::from_query_stdio().ok()
    })
}

/// Testable picker initialization helper with injected TTY, tmux, and stdio-query hooks.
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
    let configured = ImageProtocolConfig::parse(raw_config);
    if configured == ImageProtocolConfig::Off {
        return PickerInit::disabled();
    }

    if configured == ImageProtocolConfig::Halfblocks {
        let picker = Picker::halfblocks();
        return PickerInit {
            resolved: Some(picker.protocol_type()),
            picker: Some(picker),
            configured,
            tmux_fallback_hint: None,
        };
    }

    let mut picker = if is_tty {
        query_stdio().unwrap_or_else(Picker::halfblocks)
    } else {
        Picker::halfblocks()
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
    fn emits_tmux_passthrough_toast_only_on_auto_halfblocks_fallback() {
        let init = detect_picker_with("auto", true, true, || Some(Picker::halfblocks()));
        assert_eq!(init.resolved, Some(ProtocolType::Halfblocks));
        let hint = init
            .tmux_fallback_hint
            .expect("tmux fallback should emit passthrough hint");
        assert!(hint.contains("set -g allow-passthrough on"));

        // Explicit halfblocks config should not nag the user.
        let explicit = detect_picker_with("halfblocks", true, true, || {
            panic!("explicit halfblocks must not query stdio")
        });
        assert!(explicit.tmux_fallback_hint.is_none());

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
