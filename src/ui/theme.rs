//! Colour palette, terminal colour-depth detection, and theme tokens for ratatui widgets,
//! rich text, and status badges.

use ratatui::style::{Color, Modifier, Style};

use crate::domain::{PanelKind, StatusCategory};

/// Supported UI colour themes selectable via `config.toml` `[ui].theme` or `:theme`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeKind {
    /// Default dark terminal theme (truecolor blue-slate, xterm-256 map, or ANSI-16 fallback).
    #[default]
    Dark,
    /// Light terminal theme tuned for high contrast on light backgrounds.
    Light,
}

impl ThemeKind {
    /// Parses a theme name from configuration or palette input (`"dark"` or `"light"`).
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "dark" => Ok(Self::Dark),
            "light" => Ok(Self::Light),
            other => Err(format!(
                "unknown theme \"{other}\" (expected \"dark\" or \"light\"); falling back to dark"
            )),
        }
    }

    /// Returns the canonical lowercase name of this theme.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    /// Toggles between [`ThemeKind::Dark`] and [`ThemeKind::Light`].
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

/// Terminal colour capability level detected from `COLORTERM` and `TERM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorDepth {
    /// 24-bit truecolor (`COLORTERM` advertises `truecolor` or `24bit`).
    Rgb,
    /// 256-colour xterm indexed palette (`TERM` contains `256color`).
    Indexed256,
    /// Portable 16-colour ANSI palette (keeps the terminal's own background).
    #[default]
    Ansi16,
}

/// Detects terminal colour depth from the current process environment (`COLORTERM`, `TERM`).
#[must_use]
pub fn detect_color_depth() -> ColorDepth {
    detect_color_depth_from_env(|key| std::env::var(key).ok())
}

/// Pure, injectable terminal colour-depth detector reading `COLORTERM` and `TERM`.
///
/// - `COLORTERM` containing `truecolor` or `24bit` (case-insensitive) -> [`ColorDepth::Rgb`]
/// - Otherwise `TERM` containing `256color` (case-insensitive) -> [`ColorDepth::Indexed256`]
/// - Otherwise -> [`ColorDepth::Ansi16`]
#[must_use]
pub fn detect_color_depth_from_env<F>(get_env: F) -> ColorDepth
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(colorterm) = get_env("COLORTERM") {
        let lower = colorterm.trim().to_ascii_lowercase();
        if lower.contains("truecolor") || lower.contains("24bit") {
            return ColorDepth::Rgb;
        }
    }
    if let Some(term) = get_env("TERM") {
        let lower = term.trim().to_ascii_lowercase();
        if lower.contains("256color") {
            return ColorDepth::Indexed256;
        }
    }
    ColorDepth::Ansi16
}

/// Xterm 6x6x6 colour-cube channel intensities.
const XTERM_CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// Returns the standard xterm sRGB triple `(r, g, b)` for a 256-colour palette index.
#[must_use]
pub const fn xterm256_to_rgb(index: u8) -> (u8, u8, u8) {
    if index < 16 {
        // Standard 16 ANSI fallback table (only used when inspecting indices 0..16).
        const ANSI16: [(u8, u8, u8); 16] = [
            (0x00, 0x00, 0x00),
            (0x80, 0x00, 0x00),
            (0x00, 0x80, 0x00),
            (0x80, 0x80, 0x00),
            (0x00, 0x00, 0x80),
            (0x80, 0x00, 0x80),
            (0x00, 0x80, 0x80),
            (0xc0, 0xc0, 0xc0),
            (0x80, 0x80, 0x80),
            (0xff, 0x00, 0x00),
            (0x00, 0xff, 0x00),
            (0xff, 0xff, 0x00),
            (0x00, 0x00, 0xff),
            (0xff, 0x00, 0xff),
            (0x00, 0xff, 0xff),
            (0xff, 0xff, 0xff),
        ];
        ANSI16[index as usize]
    } else if index < 232 {
        let offset = (index - 16) as usize;
        let r = offset / 36;
        let g = (offset % 36) / 6;
        let b = offset % 6;
        (
            XTERM_CUBE_LEVELS[r],
            XTERM_CUBE_LEVELS[g],
            XTERM_CUBE_LEVELS[b],
        )
    } else {
        let gray = 8 + (index - 232) * 10;
        (gray, gray, gray)
    }
}

/// Maps an sRGB triple to the nearest fixed xterm-256 index in `16..=255` (skipping theme-dependent `0..=15`).
#[must_use]
pub const fn rgb_to_xterm256(r: u8, g: u8, b: u8) -> u8 {
    let mut best_idx: u8 = 16;
    let mut best_dist: u32 = u32::MAX;
    let mut idx: u16 = 16;
    while idx <= 255 {
        let (cr, cg, cb) = xterm256_to_rgb(idx as u8);
        let dr = (r as i32) - (cr as i32);
        let dg = (g as i32) - (cg as i32);
        let db = (b as i32) - (cb as i32);
        let dist = (dr * dr + dg * dg + db * db) as u32;
        if dist < best_dist {
            best_dist = dist;
            best_idx = idx as u8;
        }
        idx += 1;
    }
    best_idx
}

// Calm blue-slate dark palette (truecolor sRGB; mapped via `rgb_to_xterm256` for 256-colour terminals).
const DARK_BG_RGB: (u8, u8, u8) = (0x1a, 0x1b, 0x26);
const DARK_SURFACE_RGB: (u8, u8, u8) = (0x24, 0x28, 0x3b);
// Adjusted a few steps darker than #2d3656 so both muted and error colours clear WCAG AA on selected rows.
const DARK_SELECTED_BG_RGB: (u8, u8, u8) = (0x2b, 0x33, 0x52);
const DARK_TEXT_RGB: (u8, u8, u8) = (0xc8, 0xd3, 0xf5);
// Adjusted slightly lighter than #8f98c0 so muted clears WCAG AA (>= 4.5:1) on selected rows in RGB and 256.
const DARK_MUTED_RGB: (u8, u8, u8) = (0x96, 0x9f, 0xc7);
const DARK_TABLE_HEADER_RGB: (u8, u8, u8) = (0xa9, 0xb4, 0xdd);
const DARK_BORDER_RGB: (u8, u8, u8) = (0x3b, 0x42, 0x61);
const DARK_ACCENT_RGB: (u8, u8, u8) = (0x7a, 0xa2, 0xf7);
const DARK_INFO_RGB: (u8, u8, u8) = (0x7d, 0xcf, 0xff);
const DARK_SUCCESS_RGB: (u8, u8, u8) = (0x9e, 0xce, 0x6a);
const DARK_WARNING_RGB: (u8, u8, u8) = (0xe0, 0xaf, 0x68);
const DARK_ERROR_RGB: (u8, u8, u8) = (0xf7, 0x76, 0x8e);
const DARK_EPIC_RGB: (u8, u8, u8) = (0xbb, 0x9a, 0xf7);
const DARK_CODE_RGB: (u8, u8, u8) = (0xff, 0x9e, 0x64);

const fn color_for_depth(rgb: (u8, u8, u8), depth: ColorDepth) -> Color {
    match depth {
        ColorDepth::Rgb => Color::Rgb(rgb.0, rgb.1, rgb.2),
        ColorDepth::Indexed256 => Color::Indexed(rgb_to_xterm256(rgb.0, rgb.1, rgb.2)),
        ColorDepth::Ansi16 => Color::Reset,
    }
}

/// Semantic style tokens used across all `jtui` views and rich-text rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Active theme variant (`Dark` or `Light`).
    pub kind: ThemeKind,
    /// Colour depth used to construct this theme.
    pub color_depth: ColorDepth,
    /// Full-frame canvas background style (`bg` is `None` for ANSI-16 / Light so terminal bg shows through).
    pub bg: Style,
    /// Raised surface style for modals and floating overlays (`bg` is `None` for ANSI-16 / Light).
    pub surface: Style,
    /// Brand pill style (`JIRA`).
    pub brand_badge: Style,
    /// Primary accent colour for active tabs, filter bullets, and focused titles.
    pub accent: Style,
    /// Default box border style.
    pub border: Style,
    /// Focused input box / modal border style.
    pub border_focused: Style,
    /// Primary text style.
    pub text: Style,
    /// Dimmed / secondary metadata style.
    pub muted: Style,
    /// Highlighted table / list row style.
    pub selected_row: Style,
    /// Table column header style.
    pub table_header: Style,
    /// Footer and help keycap style.
    pub keycap: Style,
    /// Error text / toast / validation style.
    pub error: Style,
    /// Informational / in-progress / spinner style.
    pub info: Style,
    /// Success / completed checkmark style.
    pub success: Style,
    /// Inline code and code-block content style.
    pub code: Style,
    /// Blockquote vertical bar accent style.
    pub quote_bar: Style,
    /// Hyperlink text style.
    pub link: Style,
    /// Inline `@mention` badge style.
    pub mention: Style,
    /// Inline date token style.
    pub date: Style,
    /// Selected multi-select pill / chip style.
    pub chip: Style,
    /// Full-width offline banner style shown when network requests fail.
    pub offline_banner: Style,
    /// Highlight style for issues, timestamps, and status transitions changed since last seen.
    pub changed: Style,
    /// Compact `NEW` pill badge style for unread comments since last open.
    pub new_badge: Style,
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

impl Theme {
    /// Returns `true` when this theme paints an explicit full-frame background (Dark RGB / 256).
    #[must_use]
    pub const fn has_explicit_bg(&self) -> bool {
        matches!(self.bg.bg, Some(Color::Rgb(_, _, _) | Color::Indexed(_)))
    }

    /// Returns the [`Theme`] corresponding to `kind` at truecolor depth.
    #[must_use]
    pub const fn for_kind(kind: ThemeKind) -> Self {
        Self::for_kind_and_depth(kind, ColorDepth::Rgb)
    }

    /// Returns the [`Theme`] corresponding to `kind` adapted for `depth`.
    #[must_use]
    pub const fn for_kind_and_depth(kind: ThemeKind, depth: ColorDepth) -> Self {
        match kind {
            ThemeKind::Dark => Self::dark_for_depth(depth),
            ThemeKind::Light => Self::light(),
        }
    }

    /// Resolves a theme from a config string, returning `(Theme, Option<warning>)`.
    #[must_use]
    pub fn from_name(raw: &str) -> (Self, Option<String>) {
        match ThemeKind::parse(raw) {
            Ok(kind) => (Self::for_kind(kind), None),
            Err(warning) => (Self::dark(), Some(warning)),
        }
    }

    /// Default dark terminal palette using truecolor blue-slate tokens.
    #[must_use]
    pub const fn dark() -> Self {
        Self::dark_for_depth(ColorDepth::Rgb)
    }

    /// Dark terminal palette adapted for `depth` (`Rgb`, `Indexed256`, or `Ansi16`).
    #[must_use]
    pub const fn dark_for_depth(depth: ColorDepth) -> Self {
        match depth {
            ColorDepth::Rgb | ColorDepth::Indexed256 => Self::dark_palette(depth),
            ColorDepth::Ansi16 => Self::dark_ansi16(),
        }
    }

    const fn dark_palette(depth: ColorDepth) -> Self {
        let bg = color_for_depth(DARK_BG_RGB, depth);
        let surface = color_for_depth(DARK_SURFACE_RGB, depth);
        let selected_bg = color_for_depth(DARK_SELECTED_BG_RGB, depth);
        let text = color_for_depth(DARK_TEXT_RGB, depth);
        let muted = color_for_depth(DARK_MUTED_RGB, depth);
        let table_header = color_for_depth(DARK_TABLE_HEADER_RGB, depth);
        let border = color_for_depth(DARK_BORDER_RGB, depth);
        let accent = color_for_depth(DARK_ACCENT_RGB, depth);
        let info = color_for_depth(DARK_INFO_RGB, depth);
        let success = color_for_depth(DARK_SUCCESS_RGB, depth);
        let warning = color_for_depth(DARK_WARNING_RGB, depth);
        let error = color_for_depth(DARK_ERROR_RGB, depth);
        let code = color_for_depth(DARK_CODE_RGB, depth);

        Self {
            kind: ThemeKind::Dark,
            color_depth: depth,
            bg: Style::new().fg(text).bg(bg),
            surface: Style::new().fg(text).bg(surface),
            brand_badge: Style::new().fg(bg).bg(accent).add_modifier(Modifier::BOLD),
            accent: Style::new().fg(accent).add_modifier(Modifier::BOLD),
            border: Style::new().fg(border),
            border_focused: Style::new().fg(accent),
            text: Style::new().fg(text),
            muted: Style::new().fg(muted),
            selected_row: Style::new()
                .fg(text)
                .bg(selected_bg)
                .add_modifier(Modifier::BOLD),
            table_header: Style::new().fg(table_header).add_modifier(Modifier::BOLD),
            keycap: Style::new().fg(accent).add_modifier(Modifier::BOLD),
            error: Style::new().fg(error).add_modifier(Modifier::BOLD),
            info: Style::new().fg(info),
            success: Style::new().fg(success).add_modifier(Modifier::BOLD),
            code: Style::new().fg(code),
            quote_bar: Style::new().fg(accent),
            link: Style::new().fg(info).add_modifier(Modifier::UNDERLINED),
            mention: Style::new().fg(accent).add_modifier(Modifier::BOLD),
            date: Style::new().fg(table_header).add_modifier(Modifier::BOLD),
            chip: Style::new().fg(bg).bg(accent).add_modifier(Modifier::BOLD),
            offline_banner: Style::new().fg(bg).bg(warning).add_modifier(Modifier::BOLD),
            changed: Style::new().fg(warning).add_modifier(Modifier::BOLD),
            new_badge: Style::new().fg(bg).bg(success).add_modifier(Modifier::BOLD),
        }
    }

    const fn dark_ansi16() -> Self {
        Self {
            kind: ThemeKind::Dark,
            color_depth: ColorDepth::Ansi16,
            bg: Style::new(),
            surface: Style::new(),
            brand_badge: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            accent: Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            border: Style::new().fg(Color::DarkGray),
            border_focused: Style::new().fg(Color::Cyan),
            text: Style::new().fg(Color::Reset),
            // Gray (not DarkGray) so secondary columns remain legible on the DarkGray selected row.
            muted: Style::new().fg(Color::Gray),
            selected_row: Style::new()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
            table_header: Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
            keycap: Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            error: Style::new()
                .fg(Color::LightRed)
                .add_modifier(Modifier::BOLD),
            info: Style::new().fg(Color::Cyan),
            success: Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
            code: Style::new().fg(Color::Yellow),
            quote_bar: Style::new().fg(Color::Cyan),
            link: Style::new()
                .fg(Color::LightBlue)
                .add_modifier(Modifier::UNDERLINED),
            mention: Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            date: Style::new().fg(Color::Gray).add_modifier(Modifier::BOLD),
            chip: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            offline_banner: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            changed: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            new_badge: Style::new()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
        }
    }

    /// Light terminal palette tuned for readability on light terminal backgrounds.
    #[must_use]
    pub const fn light() -> Self {
        Self {
            kind: ThemeKind::Light,
            color_depth: ColorDepth::Ansi16,
            bg: Style::new(),
            surface: Style::new(),
            brand_badge: Style::new()
                .fg(Color::White)
                .bg(Color::Blue)
                .add_modifier(Modifier::BOLD),
            accent: Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD),
            border: Style::new().fg(Color::Gray),
            border_focused: Style::new().fg(Color::Blue),
            text: Style::new().fg(Color::Reset),
            muted: Style::new().fg(Color::DarkGray),
            selected_row: Style::new()
                .fg(Color::Black)
                .bg(Color::Gray)
                .add_modifier(Modifier::BOLD),
            table_header: Style::new().fg(Color::Black).add_modifier(Modifier::BOLD),
            keycap: Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD),
            error: Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
            info: Style::new().fg(Color::Magenta),
            success: Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
            code: Style::new().fg(Color::Magenta),
            quote_bar: Style::new().fg(Color::Blue),
            link: Style::new()
                .fg(Color::Blue)
                .add_modifier(Modifier::UNDERLINED),
            mention: Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD),
            date: Style::new()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
            chip: Style::new()
                .fg(Color::White)
                .bg(Color::Blue)
                .add_modifier(Modifier::BOLD),
            offline_banner: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            changed: Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD),
            new_badge: Style::new()
                .fg(Color::White)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
        }
    }

    /// Returns the colour badge style for a workflow [`StatusCategory`].
    ///
    /// To Do, In Progress, Review, and Done are mapped to four distinct colours.
    #[must_use]
    pub const fn status_badge(&self, category: StatusCategory) -> Style {
        match (self.kind, self.color_depth, category) {
            (ThemeKind::Dark, depth @ (ColorDepth::Rgb | ColorDepth::Indexed256), cat) => match cat
            {
                StatusCategory::ToDo => Style::new()
                    .fg(color_for_depth(DARK_TABLE_HEADER_RGB, depth))
                    .add_modifier(Modifier::BOLD),
                StatusCategory::InProgress => Style::new()
                    .fg(color_for_depth(DARK_INFO_RGB, depth))
                    .add_modifier(Modifier::BOLD),
                StatusCategory::Review => Style::new()
                    .fg(color_for_depth(DARK_WARNING_RGB, depth))
                    .add_modifier(Modifier::BOLD),
                StatusCategory::Done => Style::new()
                    .fg(color_for_depth(DARK_SUCCESS_RGB, depth))
                    .add_modifier(Modifier::BOLD),
                StatusCategory::Unknown => Style::new().fg(color_for_depth(DARK_MUTED_RGB, depth)),
            },
            (ThemeKind::Dark, ColorDepth::Ansi16, StatusCategory::ToDo) => {
                Style::new().fg(Color::Gray).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Dark, ColorDepth::Ansi16, StatusCategory::InProgress) => Style::new()
                .fg(Color::LightCyan)
                .add_modifier(Modifier::BOLD),
            (ThemeKind::Dark, ColorDepth::Ansi16, StatusCategory::Review) => {
                Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Dark, ColorDepth::Ansi16, StatusCategory::Done) => {
                Style::new().fg(Color::Green).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Dark, ColorDepth::Ansi16, StatusCategory::Unknown) => {
                Style::new().fg(Color::Gray)
            }
            (ThemeKind::Light, _, StatusCategory::ToDo) => Style::new()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
            (ThemeKind::Light, _, StatusCategory::InProgress) => {
                Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Light, _, StatusCategory::Review) => {
                Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Light, _, StatusCategory::Done) => {
                Style::new().fg(Color::Green).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Light, _, StatusCategory::Unknown) => Style::new().fg(Color::DarkGray),
        }
    }

    /// Returns a subtle style for an issue type icon + label.
    #[must_use]
    pub fn issue_type_style(&self, issue_type: &str) -> Style {
        let lower = issue_type.to_ascii_lowercase();
        match (self.kind, self.color_depth) {
            (ThemeKind::Dark, depth @ (ColorDepth::Rgb | ColorDepth::Indexed256)) => {
                let rgb = match lower.as_str() {
                    "bug" | "defect" => DARK_ERROR_RGB,
                    "story" | "feature" => DARK_SUCCESS_RGB,
                    "epic" => DARK_EPIC_RGB,
                    _ => DARK_INFO_RGB,
                };
                Style::new().fg(color_for_depth(rgb, depth))
            }
            (ThemeKind::Dark, ColorDepth::Ansi16) => match lower.as_str() {
                "bug" | "defect" => Style::new().fg(Color::LightRed),
                "story" | "feature" => Style::new().fg(Color::Green),
                "epic" => Style::new().fg(Color::LightMagenta),
                _ => Style::new().fg(Color::Cyan),
            },
            (ThemeKind::Light, _) => match lower.as_str() {
                "bug" | "defect" => Style::new().fg(Color::Red),
                "story" | "feature" => Style::new().fg(Color::Green),
                "epic" => Style::new().fg(Color::Magenta),
                _ => Style::new().fg(Color::Blue),
            },
        }
    }

    /// Returns a style for priority labels.
    #[must_use]
    pub fn priority_style(&self, priority: Option<&str>) -> Style {
        let lower = priority.unwrap_or_default().to_ascii_lowercase();
        match (self.kind, self.color_depth) {
            (ThemeKind::Dark, depth @ (ColorDepth::Rgb | ColorDepth::Indexed256)) => {
                match lower.as_str() {
                    "highest" | "blocker" | "critical" | "high" => {
                        Style::new().fg(color_for_depth(DARK_ERROR_RGB, depth))
                    }
                    "medium" | "normal" => {
                        Style::new().fg(color_for_depth(DARK_WARNING_RGB, depth))
                    }
                    "low" | "lowest" | "minor" => {
                        Style::new().fg(color_for_depth(DARK_INFO_RGB, depth))
                    }
                    _ => self.muted,
                }
            }
            (ThemeKind::Dark, ColorDepth::Ansi16) => match lower.as_str() {
                "highest" | "blocker" | "critical" | "high" => Style::new().fg(Color::LightRed),
                "medium" | "normal" => Style::new().fg(Color::Yellow),
                "low" | "lowest" | "minor" => Style::new().fg(Color::Cyan),
                _ => self.muted,
            },
            (ThemeKind::Light, _) => match lower.as_str() {
                "highest" | "blocker" | "critical" | "high" => Style::new().fg(Color::Red),
                "medium" | "normal" => Style::new().fg(Color::Magenta),
                "low" | "lowest" | "minor" => Style::new().fg(Color::Blue),
                _ => self.muted,
            },
        }
    }

    /// Returns the border style for a rich-text callout panel.
    #[must_use]
    pub const fn panel_border_style(&self, kind: &PanelKind) -> Style {
        let color = match (self.kind, self.color_depth) {
            (ThemeKind::Dark, depth @ (ColorDepth::Rgb | ColorDepth::Indexed256)) => {
                let rgb = match kind {
                    PanelKind::Info => DARK_INFO_RGB,
                    PanelKind::Note => DARK_EPIC_RGB,
                    PanelKind::Warning => DARK_WARNING_RGB,
                    PanelKind::Error => DARK_ERROR_RGB,
                    PanelKind::Success => DARK_SUCCESS_RGB,
                    PanelKind::Custom(_) => DARK_TABLE_HEADER_RGB,
                };
                color_for_depth(rgb, depth)
            }
            (ThemeKind::Dark, ColorDepth::Ansi16) => match kind {
                PanelKind::Info => Color::Cyan,
                PanelKind::Note => Color::LightMagenta,
                PanelKind::Warning => Color::Yellow,
                PanelKind::Error => Color::LightRed,
                PanelKind::Success => Color::Green,
                PanelKind::Custom(_) => Color::Gray,
            },
            (ThemeKind::Light, _) => match kind {
                PanelKind::Info => Color::Blue,
                PanelKind::Note | PanelKind::Warning => Color::Magenta,
                PanelKind::Error => Color::Red,
                PanelKind::Success => Color::Green,
                PanelKind::Custom(_) => Color::DarkGray,
            },
        };
        Style::new().fg(color)
    }

    /// Returns the inline `[STATUS]` pill style for Jira ADF/wiki status macros.
    #[must_use]
    pub fn status_pill_style(&self, color: Option<&str>) -> Style {
        let lower = color.unwrap_or_default().to_ascii_lowercase();
        let fg = match (self.kind, self.color_depth) {
            (ThemeKind::Dark, depth @ (ColorDepth::Rgb | ColorDepth::Indexed256)) => {
                let rgb = match lower.as_str() {
                    "green" => DARK_SUCCESS_RGB,
                    "blue" => DARK_INFO_RGB,
                    "yellow" => DARK_WARNING_RGB,
                    "red" => DARK_ERROR_RGB,
                    "purple" => DARK_EPIC_RGB,
                    _ => DARK_TABLE_HEADER_RGB,
                };
                color_for_depth(rgb, depth)
            }
            (ThemeKind::Dark, ColorDepth::Ansi16) => match lower.as_str() {
                "green" => Color::Green,
                "blue" => Color::LightCyan,
                "yellow" => Color::Yellow,
                "red" => Color::LightRed,
                "purple" => Color::LightMagenta,
                _ => Color::Gray,
            },
            (ThemeKind::Light, _) => match lower.as_str() {
                "green" => Color::Green,
                "blue" => Color::Blue,
                "yellow" | "purple" => Color::Magenta,
                "red" => Color::Red,
                _ => Color::DarkGray,
            },
        };
        Style::new().fg(fg).add_modifier(Modifier::BOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance((r, g, b): (u8, u8, u8)) -> f64 {
        fn channel(c: u8) -> f64 {
            let s = f64::from(c) / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }

    fn contrast_ratio(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
        let (la, lb) = (relative_luminance(a), relative_luminance(b));
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    fn color_to_rgb(color: Color) -> (u8, u8, u8) {
        match color {
            Color::Rgb(r, g, b) => (r, g, b),
            Color::Indexed(idx) => xterm256_to_rgb(idx),
            other => panic!("expected Rgb or Indexed colour, got {other:?}"),
        }
    }

    #[test]
    fn parses_dark_light_and_warns_on_unknown_theme() {
        assert_eq!(ThemeKind::parse("dark"), Ok(ThemeKind::Dark));
        assert_eq!(ThemeKind::parse("LIGHT"), Ok(ThemeKind::Light));
        assert_eq!(ThemeKind::parse(""), Ok(ThemeKind::Dark));

        let (theme, warn) = Theme::from_name("solarized");
        assert_eq!(theme.kind, ThemeKind::Dark);
        assert!(warn.is_some_and(|w| w.contains("solarized")));
    }

    #[test]
    fn light_theme_differs_from_dark_theme_tokens_and_is_depth_independent() {
        let dark = Theme::dark();
        let light = Theme::light();
        assert_ne!(dark.brand_badge, light.brand_badge);
        assert_ne!(dark.accent, light.accent);
        assert_ne!(dark.selected_row, light.selected_row);
        assert_eq!(ThemeKind::Dark.toggle(), ThemeKind::Light);
        assert_eq!(ThemeKind::Light.toggle(), ThemeKind::Dark);

        assert_eq!(
            Theme::for_kind_and_depth(ThemeKind::Light, ColorDepth::Rgb),
            light
        );
        assert_eq!(
            Theme::for_kind_and_depth(ThemeKind::Light, ColorDepth::Indexed256),
            light
        );
        assert_eq!(
            Theme::for_kind_and_depth(ThemeKind::Light, ColorDepth::Ansi16),
            light
        );
    }

    #[test]
    fn color_depth_detection_table() {
        let cases: &[(&str, Option<&str>, Option<&str>, ColorDepth)] = &[
            (
                "truecolor with xterm-256color",
                Some("truecolor"),
                Some("xterm-256color"),
                ColorDepth::Rgb,
            ),
            (
                "24bit with plain xterm",
                Some("24bit"),
                Some("xterm"),
                ColorDepth::Rgb,
            ),
            (
                "uppercase TRUECOLOR without TERM",
                Some("TRUECOLOR"),
                None,
                ColorDepth::Rgb,
            ),
            (
                "older macOS Terminal.app (256color only)",
                None,
                Some("xterm-256color"),
                ColorDepth::Indexed256,
            ),
            (
                "tmux-256color without COLORTERM",
                Some(""),
                Some("tmux-256color"),
                ColorDepth::Indexed256,
            ),
            (
                "non-truecolor COLORTERM falls back to TERM 256color",
                Some("yes"),
                Some("screen-256color"),
                ColorDepth::Indexed256,
            ),
            ("plain xterm", None, Some("xterm"), ColorDepth::Ansi16),
            ("vt100", None, Some("vt100"), ColorDepth::Ansi16),
            ("dumb terminal", None, Some("dumb"), ColorDepth::Ansi16),
            ("unset env vars", None, None, ColorDepth::Ansi16),
        ];

        for &(label, colorterm, term, expected) in cases {
            let detected = detect_color_depth_from_env(|key| match key {
                "COLORTERM" => colorterm.map(ToString::to_string),
                "TERM" => term.map(ToString::to_string),
                _ => None,
            });
            assert_eq!(detected, expected, "case failed: {label}");
        }
    }

    #[test]
    fn rgb_dark_theme_meets_wcag_contrast_requirements() {
        let theme = Theme::dark_for_depth(ColorDepth::Rgb);
        let bg = color_to_rgb(theme.bg.bg.expect("dark RGB theme sets explicit bg"));
        let surface = color_to_rgb(
            theme
                .surface
                .bg
                .expect("dark RGB theme sets explicit surface bg"),
        );
        let sel_bg = color_to_rgb(
            theme
                .selected_row
                .bg
                .expect("dark RGB theme sets selected row bg"),
        );

        let text_fg = color_to_rgb(theme.text.fg.expect("text fg"));
        let muted_fg = color_to_rgb(theme.muted.fg.expect("muted fg"));
        let header_fg = color_to_rgb(theme.table_header.fg.expect("table_header fg"));
        let link_fg = color_to_rgb(theme.link.fg.expect("link fg"));
        let code_fg = color_to_rgb(theme.code.fg.expect("code fg"));

        // Primary text must clear WCAG AAA (7:1) on the background.
        assert!(
            contrast_ratio(text_fg, bg) >= 7.0,
            "text contrast on bg too low: {:.2}",
            contrast_ratio(text_fg, bg)
        );

        // Core foreground tokens >= 4.5:1 on background and raised modal surface.
        for (name, style) in [
            ("text", theme.text),
            ("muted", theme.muted),
            ("table_header", theme.table_header),
            ("accent", theme.accent),
            ("keycap", theme.keycap),
            ("error", theme.error),
            ("info", theme.info),
            ("success", theme.success),
            ("code", theme.code),
            ("link", theme.link),
            ("mention", theme.mention),
            ("date", theme.date),
            ("changed", theme.changed),
        ] {
            let fg = color_to_rgb(style.fg.expect("token has fg"));
            let on_bg = contrast_ratio(fg, bg);
            assert!(on_bg >= 4.5, "{name} on bg contrast {on_bg:.2} < 4.5");
            let on_surface = contrast_ratio(fg, surface);
            assert!(
                on_surface >= 4.5,
                "{name} on surface contrast {on_surface:.2} < 4.5"
            );
        }

        // Explicitly re-check required individual tokens on bg.
        assert!(contrast_ratio(muted_fg, bg) >= 4.5);
        assert!(contrast_ratio(header_fg, bg) >= 4.5);
        assert!(contrast_ratio(link_fg, bg) >= 4.5);
        assert!(contrast_ratio(code_fg, bg) >= 4.5);

        // Text and muted >= 4.5:1 on selected row.
        assert!(
            contrast_ratio(text_fg, sel_bg) >= 4.5,
            "text on selected_row contrast {:.2} < 4.5",
            contrast_ratio(text_fg, sel_bg)
        );
        assert!(
            contrast_ratio(muted_fg, sel_bg) >= 4.5,
            "muted on selected_row contrast {:.2} < 4.5",
            contrast_ratio(muted_fg, sel_bg)
        );

        // Every status, priority, issue type, panel border, and status pill colour >= 4.5:1 on bg.
        let statuses = [
            StatusCategory::ToDo,
            StatusCategory::InProgress,
            StatusCategory::Review,
            StatusCategory::Done,
            StatusCategory::Unknown,
        ];
        for cat in statuses {
            let fg = color_to_rgb(theme.status_badge(cat).fg.expect("status fg"));
            let cr = contrast_ratio(fg, bg);
            assert!(cr >= 4.5, "status {cat:?} contrast {cr:.2} < 4.5");
            let cr_sel = contrast_ratio(fg, sel_bg);
            assert!(
                cr_sel >= 4.5,
                "status {cat:?} on selected row contrast {cr_sel:.2} < 4.5"
            );
        }
        // To Do, In Progress, Review, and Done must be four distinct colours.
        let distinct_statuses = [
            theme.status_badge(StatusCategory::ToDo).fg,
            theme.status_badge(StatusCategory::InProgress).fg,
            theme.status_badge(StatusCategory::Review).fg,
            theme.status_badge(StatusCategory::Done).fg,
        ];
        for i in 0..distinct_statuses.len() {
            for j in (i + 1)..distinct_statuses.len() {
                assert_ne!(
                    distinct_statuses[i], distinct_statuses[j],
                    "status categories {i} and {j} must be clearly distinct"
                );
            }
        }

        for pri in [
            Some("Highest"),
            Some("High"),
            Some("Medium"),
            Some("Low"),
            Some("Lowest"),
            None,
        ] {
            let fg = color_to_rgb(theme.priority_style(pri).fg.expect("priority fg"));
            let cr = contrast_ratio(fg, bg);
            assert!(cr >= 4.5, "priority {pri:?} contrast {cr:.2} < 4.5");
            let cr_sel = contrast_ratio(fg, sel_bg);
            assert!(
                cr_sel >= 4.5,
                "priority {pri:?} on selected row contrast {cr_sel:.2} < 4.5"
            );
        }

        for itype in [
            "Bug", "Defect", "Story", "Feature", "Epic", "Task", "Sub-task",
        ] {
            let fg = color_to_rgb(theme.issue_type_style(itype).fg.expect("issue type fg"));
            let cr = contrast_ratio(fg, bg);
            assert!(cr >= 4.5, "issue type {itype} contrast {cr:.2} < 4.5");
            let cr_sel = contrast_ratio(fg, sel_bg);
            assert!(
                cr_sel >= 4.5,
                "issue type {itype} on selected row contrast {cr_sel:.2} < 4.5"
            );
        }

        for panel in [
            PanelKind::Info,
            PanelKind::Note,
            PanelKind::Warning,
            PanelKind::Error,
            PanelKind::Success,
            PanelKind::Custom("custom".to_string()),
        ] {
            let fg = color_to_rgb(theme.panel_border_style(&panel).fg.expect("panel fg"));
            let cr = contrast_ratio(fg, bg);
            assert!(cr >= 4.5, "panel {panel:?} contrast {cr:.2} < 4.5");
        }

        for pill in [
            Some("green"),
            Some("blue"),
            Some("yellow"),
            Some("red"),
            Some("purple"),
            None,
        ] {
            let fg = color_to_rgb(theme.status_pill_style(pill).fg.expect("pill fg"));
            let cr = contrast_ratio(fg, bg);
            assert!(cr >= 4.5, "status pill {pill:?} contrast {cr:.2} < 4.5");
        }

        // Badge foregrounds >= 4.5:1 on their own background.
        for (name, style) in [
            ("brand_badge", theme.brand_badge),
            ("chip", theme.chip),
            ("offline_banner", theme.offline_banner),
            ("new_badge", theme.new_badge),
        ] {
            let fg = color_to_rgb(style.fg.expect("badge fg"));
            let badge_bg = color_to_rgb(style.bg.expect("badge bg"));
            let cr = contrast_ratio(fg, badge_bg);
            assert!(cr >= 4.5, "badge {name} contrast {cr:.2} < 4.5");
        }
    }

    #[test]
    fn indexed_256_dark_theme_meets_wcag_contrast_for_muted_selected_and_badges() {
        let theme = Theme::dark_for_depth(ColorDepth::Indexed256);

        let bg_color = theme.bg.bg.expect("256 theme sets explicit bg");
        let sel_color = theme
            .selected_row
            .bg
            .expect("256 theme sets selected row bg");
        let text_color = theme.text.fg.expect("256 theme sets text fg");
        let muted_color = theme.muted.fg.expect("256 theme sets muted fg");

        // All colours must be Indexed(16..=255), never RGB or ANSI 0..15.
        for c in [bg_color, sel_color, text_color, muted_color] {
            match c {
                Color::Indexed(idx) => assert!(idx >= 16, "must not map to ANSI 0..15: {idx}"),
                other => panic!("expected Indexed colour, got {other:?}"),
            }
        }

        let bg = color_to_rgb(bg_color);
        let sel = color_to_rgb(sel_color);
        let text = color_to_rgb(text_color);
        let muted = color_to_rgb(muted_color);

        assert!(
            contrast_ratio(text, bg) >= 7.0,
            "256 text on bg contrast {:.2} < 7.0",
            contrast_ratio(text, bg)
        );
        assert!(
            contrast_ratio(text, sel) >= 4.5,
            "256 text on selected contrast {:.2} < 4.5",
            contrast_ratio(text, sel)
        );
        assert!(
            contrast_ratio(muted, bg) >= 4.5,
            "256 muted on bg contrast {:.2} < 4.5",
            contrast_ratio(muted, bg)
        );
        assert!(
            contrast_ratio(muted, sel) >= 4.5,
            "256 muted on selected contrast {:.2} < 4.5",
            contrast_ratio(muted, sel)
        );

        for (name, style) in [
            ("brand_badge", theme.brand_badge),
            ("chip", theme.chip),
            ("offline_banner", theme.offline_banner),
            ("new_badge", theme.new_badge),
        ] {
            let fg = color_to_rgb(style.fg.expect("256 badge fg"));
            let badge_bg = color_to_rgb(style.bg.expect("256 badge bg"));
            let cr = contrast_ratio(fg, badge_bg);
            assert!(cr >= 4.5, "256 badge {name} contrast {cr:.2} < 4.5");
        }

        let distinct_statuses = [
            theme.status_badge(StatusCategory::ToDo).fg,
            theme.status_badge(StatusCategory::InProgress).fg,
            theme.status_badge(StatusCategory::Review).fg,
            theme.status_badge(StatusCategory::Done).fg,
        ];
        for i in 0..distinct_statuses.len() {
            for j in (i + 1)..distinct_statuses.len() {
                assert_ne!(
                    distinct_statuses[i], distinct_statuses[j],
                    "256 status categories {i} and {j} must be distinct"
                );
            }
        }
    }

    #[test]
    fn ansi16_dark_theme_fixes_muted_on_selected_and_keeps_terminal_bg() {
        let theme = Theme::dark_for_depth(ColorDepth::Ansi16);
        assert!(!theme.has_explicit_bg());
        assert_eq!(theme.bg.bg, None);
        assert_eq!(theme.surface.bg, None);
        assert_ne!(
            theme.muted.fg, theme.selected_row.bg,
            "ANSI-16 muted fg must not equal selected_row bg"
        );
        assert_eq!(theme.muted.fg, Some(Color::Gray));
        assert_eq!(theme.selected_row.bg, Some(Color::DarkGray));

        let distinct_statuses = [
            theme.status_badge(StatusCategory::ToDo).fg,
            theme.status_badge(StatusCategory::InProgress).fg,
            theme.status_badge(StatusCategory::Review).fg,
            theme.status_badge(StatusCategory::Done).fg,
        ];
        for i in 0..distinct_statuses.len() {
            for j in (i + 1)..distinct_statuses.len() {
                assert_ne!(distinct_statuses[i], distinct_statuses[j]);
            }
        }
    }
}
