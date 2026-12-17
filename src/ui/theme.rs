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
    /// Light terminal theme (truecolor, xterm-256 map, or ANSI-16 fallback).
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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

/// Standard 16 ANSI colours paired with their canonical sRGB coordinates.
const ANSI16_PALETTE: [(Color, (u8, u8, u8)); 16] = [
    (Color::Black, (0x00, 0x00, 0x00)),
    (Color::Red, (0x80, 0x00, 0x00)),
    (Color::Green, (0x00, 0x80, 0x00)),
    (Color::Yellow, (0x80, 0x80, 0x00)),
    (Color::Blue, (0x00, 0x00, 0x80)),
    (Color::Magenta, (0x80, 0x00, 0x80)),
    (Color::Cyan, (0x00, 0x80, 0x80)),
    (Color::Gray, (0xc0, 0xc0, 0xc0)),
    (Color::DarkGray, (0x80, 0x80, 0x80)),
    (Color::LightRed, (0xff, 0x00, 0x00)),
    (Color::LightGreen, (0x00, 0xff, 0x00)),
    (Color::LightYellow, (0xff, 0xff, 0x00)),
    (Color::LightBlue, (0x00, 0x00, 0xff)),
    (Color::LightMagenta, (0xff, 0x00, 0xff)),
    (Color::LightCyan, (0x00, 0xff, 0xff)),
    (Color::White, (0xff, 0xff, 0xff)),
];

const fn sq_rgb_dist(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
    let dr = (a.0 as i32) - (b.0 as i32);
    let dg = (a.1 as i32) - (b.1 as i32);
    let db = (a.2 as i32) - (b.2 as i32);
    (dr * dr + dg * dg + db * db) as u32
}

const fn nearest_cube_index(v: u8) -> u8 {
    if v < 48 {
        0
    } else if v <= 115 {
        1
    } else if v <= 155 {
        2
    } else if v <= 195 {
        3
    } else if v <= 235 {
        4
    } else {
        5
    }
}

/// Returns the standard xterm sRGB triple `(r, g, b)` for a 256-colour palette index.
#[must_use]
pub const fn xterm256_to_rgb(index: u8) -> (u8, u8, u8) {
    if index < 16 {
        ANSI16_PALETTE[index as usize].1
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
    let cr = nearest_cube_index(r);
    let cg = nearest_cube_index(g);
    let cb = nearest_cube_index(b);
    let cube_idx = 16 + 36 * cr + 6 * cg + cb;
    let cube_rgb = (
        XTERM_CUBE_LEVELS[cr as usize],
        XTERM_CUBE_LEVELS[cg as usize],
        XTERM_CUBE_LEVELS[cb as usize],
    );
    let cube_dist = sq_rgb_dist((r, g, b), cube_rgb);

    let sum = (r as u32) + (g as u32) + (b as u32);
    let gray_k = if sum < 40 {
        0
    } else {
        let raw = (sum - 10) / 30;
        if raw > 23 { 23 } else { raw as u8 }
    };
    let gray_val = 8 + gray_k * 10;
    let gray_dist = sq_rgb_dist((r, g, b), (gray_val, gray_val, gray_val));

    if gray_dist < cube_dist {
        232 + gray_k
    } else {
        cube_idx
    }
}

/// Maps an sRGB triple to the nearest standard 16-colour ANSI [`Color`] variant.
#[must_use]
pub const fn rgb_to_ansi16(r: u8, g: u8, b: u8) -> Color {
    let mut best_color = ANSI16_PALETTE[0].0;
    let mut best_dist = u32::MAX;
    let mut i = 0;
    while i < ANSI16_PALETTE.len() {
        let (color, rgb) = ANSI16_PALETTE[i];
        let dist = sq_rgb_dist((r, g, b), rgb);
        if dist < best_dist {
            best_dist = dist;
            best_color = color;
        }
        i += 1;
    }
    best_color
}

/// Maps an sRGB triple to the nearest [`Color`] representable at `depth`.
///
/// Shared by both the UI theme palettes (dark and light) and half-block image quantization.
#[must_use]
pub const fn rgb_to_color_for_depth(rgb: (u8, u8, u8), depth: ColorDepth) -> Color {
    match depth {
        ColorDepth::Rgb => Color::Rgb(rgb.0, rgb.1, rgb.2),
        ColorDepth::Indexed256 => Color::Indexed(rgb_to_xterm256(rgb.0, rgb.1, rgb.2)),
        ColorDepth::Ansi16 => rgb_to_ansi16(rgb.0, rgb.1, rgb.2),
    }
}

/// Converts any [`Color`] (especially `Color::Rgb`) to a colour valid for `depth`.
#[must_use]
pub const fn quantize_color_for_depth(color: Color, depth: ColorDepth) -> Color {
    match (color, depth) {
        (Color::Rgb(r, g, b), d) => rgb_to_color_for_depth((r, g, b), d),
        (Color::Indexed(idx), ColorDepth::Ansi16) => {
            rgb_to_color_for_depth(xterm256_to_rgb(idx), ColorDepth::Ansi16)
        }
        (other, _) => other,
    }
}

// Calm blue-slate dark palette (truecolor sRGB; mapped via `rgb_to_color_for_depth` for 256-colour terminals).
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

// Crisp cool-paper light palette (truecolor sRGB; mapped via `rgb_to_color_for_depth` for 256-colour terminals).
const LIGHT_BG_RGB: (u8, u8, u8) = (0xf5, 0xf7, 0xfc);
const LIGHT_SURFACE_RGB: (u8, u8, u8) = (0xff, 0xff, 0xff);
// Adjusted green from #d9e3fd to #d9ecfd so xterm-256 maps to index 195 (215, 255, 255) and every
// text-bearing foreground clears WCAG AA (>= 4.5:1) on selected rows in both RGB and 256 modes.
const LIGHT_SELECTED_BG_RGB: (u8, u8, u8) = (0xd9, 0xec, 0xfd);
const LIGHT_TEXT_RGB: (u8, u8, u8) = (0x1f, 0x25, 0x40);
const LIGHT_MUTED_RGB: (u8, u8, u8) = (0x56, 0x5e, 0x7d);
const LIGHT_TABLE_HEADER_RGB: (u8, u8, u8) = (0x3b, 0x43, 0x66);
const LIGHT_BORDER_RGB: (u8, u8, u8) = (0xc3, 0xc9, 0xdd);
const LIGHT_ACCENT_RGB: (u8, u8, u8) = (0x2a, 0x56, 0xc6);
const LIGHT_INFO_RGB: (u8, u8, u8) = (0x0a, 0x6a, 0x8f);
const LIGHT_SUCCESS_RGB: (u8, u8, u8) = (0x35, 0x69, 0x1c);
const LIGHT_WARNING_RGB: (u8, u8, u8) = (0x85, 0x50, 0x00);
const LIGHT_ERROR_RGB: (u8, u8, u8) = (0xb8, 0x21, 0x3f);
const LIGHT_EPIC_RGB: (u8, u8, u8) = (0x73, 0x38, 0xbd);
// Adjusted slightly darker than #9c410a so xterm-256 maps to index 94 (135, 95, 0) and clears
// WCAG AA (>= 4.5:1) on background, modal surface, and selected rows in both RGB and 256 modes.
const LIGHT_CODE_RGB: (u8, u8, u8) = (0x94, 0x3c, 0x08);
const LIGHT_OFFLINE_BG_RGB: (u8, u8, u8) = (0xff, 0xd4, 0x79);

/// Semantic style tokens used across all `jtui` views and rich-text rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Active theme variant (`Dark` or `Light`).
    pub kind: ThemeKind,
    /// Colour depth used to construct this theme.
    pub color_depth: ColorDepth,
    /// Full-frame canvas background style (`bg` is `None` for ANSI-16 so terminal bg shows through).
    pub bg: Style,
    /// Raised surface style for modals and floating overlays (`bg` is `None` for ANSI-16).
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
    /// Returns `true` when this theme paints an explicit full-frame background (RGB / 256).
    #[must_use]
    pub const fn has_explicit_bg(&self) -> bool {
        matches!(self.bg.bg, Some(Color::Rgb(_, _, _) | Color::Indexed(_)))
    }

    /// Returns the cursor style for multi-line text editors (visible on both dark and light surfaces).
    #[must_use]
    pub const fn text_cursor(&self) -> Style {
        Style::new().add_modifier(Modifier::REVERSED)
    }

    /// Returns the text-selection highlight style for multi-line text editors.
    ///
    /// Matches [`Self::selected_row`] without bold so selected text stays legible across dark/light
    /// RGB, xterm-256, and ANSI-16 terminals without leaking raw ANSI defaults.
    #[must_use]
    pub const fn text_selection(&self) -> Style {
        let mut style = Style::new();
        if let Some(fg) = self.selected_row.fg {
            style = style.fg(fg);
        }
        if let Some(bg) = self.selected_row.bg {
            style = style.bg(bg);
        }
        style
    }

    /// Returns the opaque canvas background sRGB triple used for compositing transparent images.
    #[must_use]
    pub const fn canvas_bg_rgb(&self) -> (u8, u8, u8) {
        match self.bg.bg {
            Some(Color::Rgb(r, g, b)) => (r, g, b),
            Some(Color::Indexed(idx)) => xterm256_to_rgb(idx),
            _ => match self.kind {
                ThemeKind::Dark => (0x00, 0x00, 0x00),
                ThemeKind::Light => (0xff, 0xff, 0xff),
            },
        }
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
            ThemeKind::Light => Self::light_for_depth(depth),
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
        let bg = rgb_to_color_for_depth(DARK_BG_RGB, depth);
        let surface = rgb_to_color_for_depth(DARK_SURFACE_RGB, depth);
        let selected_bg = rgb_to_color_for_depth(DARK_SELECTED_BG_RGB, depth);
        let text = rgb_to_color_for_depth(DARK_TEXT_RGB, depth);
        let muted = rgb_to_color_for_depth(DARK_MUTED_RGB, depth);
        let table_header = rgb_to_color_for_depth(DARK_TABLE_HEADER_RGB, depth);
        let border = rgb_to_color_for_depth(DARK_BORDER_RGB, depth);
        let accent = rgb_to_color_for_depth(DARK_ACCENT_RGB, depth);
        let info = rgb_to_color_for_depth(DARK_INFO_RGB, depth);
        let success = rgb_to_color_for_depth(DARK_SUCCESS_RGB, depth);
        let warning = rgb_to_color_for_depth(DARK_WARNING_RGB, depth);
        let error = rgb_to_color_for_depth(DARK_ERROR_RGB, depth);
        let code = rgb_to_color_for_depth(DARK_CODE_RGB, depth);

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

    /// Default light terminal palette using truecolor tokens.
    #[must_use]
    pub const fn light() -> Self {
        Self::light_for_depth(ColorDepth::Rgb)
    }

    /// Light terminal palette adapted for `depth` (`Rgb`, `Indexed256`, or `Ansi16`).
    #[must_use]
    pub const fn light_for_depth(depth: ColorDepth) -> Self {
        match depth {
            ColorDepth::Rgb | ColorDepth::Indexed256 => Self::light_palette(depth),
            ColorDepth::Ansi16 => Self::light_ansi16(),
        }
    }

    const fn light_palette(depth: ColorDepth) -> Self {
        let bg = rgb_to_color_for_depth(LIGHT_BG_RGB, depth);
        let surface = rgb_to_color_for_depth(LIGHT_SURFACE_RGB, depth);
        let selected_bg = rgb_to_color_for_depth(LIGHT_SELECTED_BG_RGB, depth);
        let text = rgb_to_color_for_depth(LIGHT_TEXT_RGB, depth);
        let muted = rgb_to_color_for_depth(LIGHT_MUTED_RGB, depth);
        let table_header = rgb_to_color_for_depth(LIGHT_TABLE_HEADER_RGB, depth);
        let border = rgb_to_color_for_depth(LIGHT_BORDER_RGB, depth);
        let accent = rgb_to_color_for_depth(LIGHT_ACCENT_RGB, depth);
        let info = rgb_to_color_for_depth(LIGHT_INFO_RGB, depth);
        let success = rgb_to_color_for_depth(LIGHT_SUCCESS_RGB, depth);
        let warning = rgb_to_color_for_depth(LIGHT_WARNING_RGB, depth);
        let error = rgb_to_color_for_depth(LIGHT_ERROR_RGB, depth);
        let code = rgb_to_color_for_depth(LIGHT_CODE_RGB, depth);
        let offline_bg = rgb_to_color_for_depth(LIGHT_OFFLINE_BG_RGB, depth);

        Self {
            kind: ThemeKind::Light,
            color_depth: depth,
            bg: Style::new().fg(text).bg(bg),
            surface: Style::new().fg(text).bg(surface),
            brand_badge: Style::new()
                .fg(surface)
                .bg(accent)
                .add_modifier(Modifier::BOLD),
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
            chip: Style::new()
                .fg(surface)
                .bg(accent)
                .add_modifier(Modifier::BOLD),
            offline_banner: Style::new()
                .fg(text)
                .bg(offline_bg)
                .add_modifier(Modifier::BOLD),
            changed: Style::new().fg(warning).add_modifier(Modifier::BOLD),
            new_badge: Style::new()
                .fg(surface)
                .bg(success)
                .add_modifier(Modifier::BOLD),
        }
    }

    const fn light_ansi16() -> Self {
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
            border: Style::new().fg(Color::DarkGray),
            border_focused: Style::new().fg(Color::Blue),
            text: Style::new().fg(Color::Reset),
            // DarkGray (not Gray) so secondary columns remain distinct on the Gray selected row.
            muted: Style::new().fg(Color::DarkGray),
            selected_row: Style::new()
                .fg(Color::Black)
                .bg(Color::Gray)
                .add_modifier(Modifier::BOLD),
            // Uses Reset (never fixed Black/White without bg) so headers stay legible on any terminal bg.
            table_header: Style::new().fg(Color::Reset).add_modifier(Modifier::BOLD),
            keycap: Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD),
            error: Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
            info: Style::new().fg(Color::Cyan),
            success: Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
            code: Style::new().fg(Color::Yellow),
            quote_bar: Style::new().fg(Color::Blue),
            link: Style::new()
                .fg(Color::Cyan)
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
            changed: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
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
                    .fg(rgb_to_color_for_depth(DARK_TABLE_HEADER_RGB, depth))
                    .add_modifier(Modifier::BOLD),
                StatusCategory::InProgress => Style::new()
                    .fg(rgb_to_color_for_depth(DARK_INFO_RGB, depth))
                    .add_modifier(Modifier::BOLD),
                StatusCategory::Review => Style::new()
                    .fg(rgb_to_color_for_depth(DARK_WARNING_RGB, depth))
                    .add_modifier(Modifier::BOLD),
                StatusCategory::Done => Style::new()
                    .fg(rgb_to_color_for_depth(DARK_SUCCESS_RGB, depth))
                    .add_modifier(Modifier::BOLD),
                StatusCategory::Unknown => {
                    Style::new().fg(rgb_to_color_for_depth(DARK_MUTED_RGB, depth))
                }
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
            (ThemeKind::Light, depth @ (ColorDepth::Rgb | ColorDepth::Indexed256), cat) => {
                match cat {
                    StatusCategory::ToDo => Style::new()
                        .fg(rgb_to_color_for_depth(LIGHT_TABLE_HEADER_RGB, depth))
                        .add_modifier(Modifier::BOLD),
                    StatusCategory::InProgress => Style::new()
                        .fg(rgb_to_color_for_depth(LIGHT_INFO_RGB, depth))
                        .add_modifier(Modifier::BOLD),
                    StatusCategory::Review => Style::new()
                        .fg(rgb_to_color_for_depth(LIGHT_WARNING_RGB, depth))
                        .add_modifier(Modifier::BOLD),
                    StatusCategory::Done => Style::new()
                        .fg(rgb_to_color_for_depth(LIGHT_SUCCESS_RGB, depth))
                        .add_modifier(Modifier::BOLD),
                    StatusCategory::Unknown => {
                        Style::new().fg(rgb_to_color_for_depth(LIGHT_MUTED_RGB, depth))
                    }
                }
            }
            (ThemeKind::Light, ColorDepth::Ansi16, StatusCategory::ToDo) => Style::new()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
            (ThemeKind::Light, ColorDepth::Ansi16, StatusCategory::InProgress) => {
                Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Light, ColorDepth::Ansi16, StatusCategory::Review) => {
                Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Light, ColorDepth::Ansi16, StatusCategory::Done) => {
                Style::new().fg(Color::Green).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Light, ColorDepth::Ansi16, StatusCategory::Unknown) => {
                Style::new().fg(Color::DarkGray)
            }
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
                Style::new().fg(rgb_to_color_for_depth(rgb, depth))
            }
            (ThemeKind::Dark, ColorDepth::Ansi16) => match lower.as_str() {
                "bug" | "defect" => Style::new().fg(Color::LightRed),
                "story" | "feature" => Style::new().fg(Color::Green),
                "epic" => Style::new().fg(Color::LightMagenta),
                _ => Style::new().fg(Color::Cyan),
            },
            (ThemeKind::Light, depth @ (ColorDepth::Rgb | ColorDepth::Indexed256)) => {
                let rgb = match lower.as_str() {
                    "bug" | "defect" => LIGHT_ERROR_RGB,
                    "story" | "feature" => LIGHT_SUCCESS_RGB,
                    "epic" => LIGHT_EPIC_RGB,
                    _ => LIGHT_INFO_RGB,
                };
                Style::new().fg(rgb_to_color_for_depth(rgb, depth))
            }
            (ThemeKind::Light, ColorDepth::Ansi16) => match lower.as_str() {
                "bug" | "defect" => Style::new().fg(Color::Red),
                "story" | "feature" => Style::new().fg(Color::Green),
                "epic" => Style::new().fg(Color::Magenta),
                _ => Style::new().fg(Color::Cyan),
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
                        Style::new().fg(rgb_to_color_for_depth(DARK_ERROR_RGB, depth))
                    }
                    "medium" | "normal" => {
                        Style::new().fg(rgb_to_color_for_depth(DARK_WARNING_RGB, depth))
                    }
                    "low" | "lowest" | "minor" => {
                        Style::new().fg(rgb_to_color_for_depth(DARK_INFO_RGB, depth))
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
            (ThemeKind::Light, depth @ (ColorDepth::Rgb | ColorDepth::Indexed256)) => {
                match lower.as_str() {
                    "highest" | "blocker" | "critical" | "high" => {
                        Style::new().fg(rgb_to_color_for_depth(LIGHT_ERROR_RGB, depth))
                    }
                    "medium" | "normal" => {
                        Style::new().fg(rgb_to_color_for_depth(LIGHT_WARNING_RGB, depth))
                    }
                    "low" | "lowest" | "minor" => {
                        Style::new().fg(rgb_to_color_for_depth(LIGHT_INFO_RGB, depth))
                    }
                    _ => self.muted,
                }
            }
            (ThemeKind::Light, ColorDepth::Ansi16) => match lower.as_str() {
                "highest" | "blocker" | "critical" | "high" => Style::new().fg(Color::Red),
                "medium" | "normal" => Style::new().fg(Color::Yellow),
                "low" | "lowest" | "minor" => Style::new().fg(Color::Cyan),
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
                rgb_to_color_for_depth(rgb, depth)
            }
            (ThemeKind::Dark, ColorDepth::Ansi16) => match kind {
                PanelKind::Info => Color::Cyan,
                PanelKind::Note => Color::LightMagenta,
                PanelKind::Warning => Color::Yellow,
                PanelKind::Error => Color::LightRed,
                PanelKind::Success => Color::Green,
                PanelKind::Custom(_) => Color::Gray,
            },
            (ThemeKind::Light, depth @ (ColorDepth::Rgb | ColorDepth::Indexed256)) => {
                let rgb = match kind {
                    PanelKind::Info => LIGHT_INFO_RGB,
                    PanelKind::Note => LIGHT_EPIC_RGB,
                    PanelKind::Warning => LIGHT_WARNING_RGB,
                    PanelKind::Error => LIGHT_ERROR_RGB,
                    PanelKind::Success => LIGHT_SUCCESS_RGB,
                    PanelKind::Custom(_) => LIGHT_TABLE_HEADER_RGB,
                };
                rgb_to_color_for_depth(rgb, depth)
            }
            (ThemeKind::Light, ColorDepth::Ansi16) => match kind {
                PanelKind::Info => Color::Cyan,
                PanelKind::Note => Color::Magenta,
                PanelKind::Warning => Color::Yellow,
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
                rgb_to_color_for_depth(rgb, depth)
            }
            (ThemeKind::Dark, ColorDepth::Ansi16) => match lower.as_str() {
                "green" => Color::Green,
                "blue" => Color::LightCyan,
                "yellow" => Color::Yellow,
                "red" => Color::LightRed,
                "purple" => Color::LightMagenta,
                _ => Color::Gray,
            },
            (ThemeKind::Light, depth @ (ColorDepth::Rgb | ColorDepth::Indexed256)) => {
                let rgb = match lower.as_str() {
                    "green" => LIGHT_SUCCESS_RGB,
                    "blue" => LIGHT_INFO_RGB,
                    "yellow" => LIGHT_WARNING_RGB,
                    "red" => LIGHT_ERROR_RGB,
                    "purple" => LIGHT_EPIC_RGB,
                    _ => LIGHT_TABLE_HEADER_RGB,
                };
                rgb_to_color_for_depth(rgb, depth)
            }
            (ThemeKind::Light, ColorDepth::Ansi16) => match lower.as_str() {
                "green" => Color::Green,
                "blue" => Color::Cyan,
                "yellow" => Color::Yellow,
                "red" => Color::Red,
                "purple" => Color::Magenta,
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
    fn light_theme_adapts_by_color_depth_and_differs_from_dark() {
        let dark_rgb = Theme::dark();
        let light_rgb = Theme::light();
        let light_256 = Theme::light_for_depth(ColorDepth::Indexed256);
        let light_ansi = Theme::light_for_depth(ColorDepth::Ansi16);

        assert_eq!(Theme::default(), dark_rgb);
        assert_eq!(ThemeKind::default(), ThemeKind::Dark);
        assert_ne!(dark_rgb.brand_badge, light_rgb.brand_badge);
        assert_ne!(dark_rgb.accent, light_rgb.accent);
        assert_ne!(dark_rgb.selected_row, light_rgb.selected_row);
        assert_ne!(dark_rgb.bg, light_rgb.bg);
        assert_eq!(ThemeKind::Dark.toggle(), ThemeKind::Light);
        assert_eq!(ThemeKind::Light.toggle(), ThemeKind::Dark);

        assert_eq!(
            Theme::for_kind_and_depth(ThemeKind::Light, ColorDepth::Rgb),
            light_rgb
        );
        assert_eq!(
            Theme::for_kind_and_depth(ThemeKind::Light, ColorDepth::Indexed256),
            light_256
        );
        assert_eq!(
            Theme::for_kind_and_depth(ThemeKind::Light, ColorDepth::Ansi16),
            light_ansi
        );
        assert_ne!(light_rgb, light_256);
        assert_ne!(light_rgb, light_ansi);
        assert_ne!(light_256, light_ansi);
        assert!(light_rgb.has_explicit_bg());
        assert!(light_256.has_explicit_bg());
        assert!(!light_ansi.has_explicit_bg());
    }

    #[test]
    fn dark_theme_values_are_unchanged() {
        let rgb = Theme::dark_for_depth(ColorDepth::Rgb);
        assert_eq!(rgb.bg.bg, Some(Color::Rgb(0x1a, 0x1b, 0x26)));
        assert_eq!(rgb.surface.bg, Some(Color::Rgb(0x24, 0x28, 0x3b)));
        assert_eq!(rgb.selected_row.bg, Some(Color::Rgb(0x2b, 0x33, 0x52)));
        assert_eq!(rgb.text.fg, Some(Color::Rgb(0xc8, 0xd3, 0xf5)));
        assert_eq!(rgb.muted.fg, Some(Color::Rgb(0x96, 0x9f, 0xc7)));
        assert_eq!(rgb.table_header.fg, Some(Color::Rgb(0xa9, 0xb4, 0xdd)));
        assert_eq!(rgb.border.fg, Some(Color::Rgb(0x3b, 0x42, 0x61)));
        assert_eq!(rgb.accent.fg, Some(Color::Rgb(0x7a, 0xa2, 0xf7)));
        assert_eq!(rgb.info.fg, Some(Color::Rgb(0x7d, 0xcf, 0xff)));
        assert_eq!(rgb.success.fg, Some(Color::Rgb(0x9e, 0xce, 0x6a)));
        assert_eq!(rgb.changed.fg, Some(Color::Rgb(0xe0, 0xaf, 0x68)));
        assert_eq!(rgb.error.fg, Some(Color::Rgb(0xf7, 0x76, 0x8e)));
        assert_eq!(rgb.code.fg, Some(Color::Rgb(0xff, 0x9e, 0x64)));
        assert_eq!(
            rgb.issue_type_style("Epic").fg,
            Some(Color::Rgb(0xbb, 0x9a, 0xf7))
        );

        let ansi = Theme::dark_for_depth(ColorDepth::Ansi16);
        assert_eq!(ansi.bg.bg, None);
        assert_eq!(ansi.surface.bg, None);
        assert_eq!(ansi.text.fg, Some(Color::Reset));
        assert_eq!(ansi.muted.fg, Some(Color::Gray));
        assert_eq!(ansi.selected_row.bg, Some(Color::DarkGray));
        assert_eq!(ansi.table_header.fg, Some(Color::White));
        assert_eq!(ansi.accent.fg, Some(Color::Cyan));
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

    fn brute_force_rgb_to_xterm256(r: u8, g: u8, b: u8) -> u8 {
        let mut best_idx = 16_u8;
        let mut best_dist = u32::MAX;
        for idx in 16_u8..=255 {
            let dist = sq_rgb_dist((r, g, b), xterm256_to_rgb(idx));
            if dist < best_dist {
                best_dist = dist;
                best_idx = idx;
            }
        }
        best_idx
    }

    #[test]
    fn nearest_xterm256_table_and_fast_path_match_exhaustive_search() {
        let table: &[((u8, u8, u8), u8)] = &[
            ((0, 0, 0), 16),
            ((255, 255, 255), 231),
            ((255, 0, 0), 196),
            ((0, 255, 0), 46),
            ((0, 0, 255), 21),
            ((255, 255, 0), 226),
            ((0, 255, 255), 51),
            ((255, 0, 255), 201),
            ((8, 8, 8), 232),
            ((128, 128, 128), 244),
            ((238, 238, 238), 255),
            ((0x1a, 0x1b, 0x26), 234),
        ];
        for &((r, g, b), expected) in table {
            assert_eq!(
                rgb_to_xterm256(r, g, b),
                expected,
                "rgb_to_xterm256({r}, {g}, {b})"
            );
        }

        // Every exact palette colour in 16..=255 round-trips to itself.
        for idx in 16_u8..=255 {
            let (r, g, b) = xterm256_to_rgb(idx);
            assert_eq!(rgb_to_xterm256(r, g, b), idx);
        }

        // Verify exact equivalence with brute-force across a dense grid plus midpoint boundaries.
        let samples = [
            0_u8, 8, 23, 24, 39, 40, 47, 48, 69, 70, 95, 115, 116, 128, 135, 155, 156, 175, 195,
            196, 215, 235, 236, 238, 248, 255,
        ];
        for &r in &samples {
            for &g in &samples {
                for &b in &samples {
                    assert_eq!(
                        rgb_to_xterm256(r, g, b),
                        brute_force_rgb_to_xterm256(r, g, b),
                        "fast vs brute mismatch for ({r}, {g}, {b})"
                    );
                }
            }
        }
    }

    #[test]
    fn nearest_ansi16_and_shared_depth_conversion_table() {
        let table: &[((u8, u8, u8), Color)] = &[
            ((0, 0, 0), Color::Black),
            ((20, 20, 25), Color::Black),
            ((128, 0, 0), Color::Red),
            ((255, 0, 0), Color::LightRed),
            ((230, 30, 30), Color::LightRed),
            ((0, 128, 0), Color::Green),
            ((0, 255, 0), Color::LightGreen),
            ((128, 128, 0), Color::Yellow),
            ((255, 255, 0), Color::LightYellow),
            ((0, 0, 128), Color::Blue),
            ((0, 0, 255), Color::LightBlue),
            ((128, 0, 128), Color::Magenta),
            ((255, 0, 255), Color::LightMagenta),
            ((0, 128, 128), Color::Cyan),
            ((0, 255, 255), Color::LightCyan),
            ((128, 128, 128), Color::DarkGray),
            ((192, 192, 192), Color::Gray),
            ((255, 255, 255), Color::White),
            ((245, 245, 250), Color::White),
        ];
        for &(rgb, expected) in table {
            assert_eq!(rgb_to_ansi16(rgb.0, rgb.1, rgb.2), expected, "{rgb:?}");
            assert_eq!(
                rgb_to_color_for_depth(rgb, ColorDepth::Ansi16),
                expected,
                "depth Ansi16 {rgb:?}"
            );
            assert_eq!(
                rgb_to_color_for_depth(rgb, ColorDepth::Rgb),
                Color::Rgb(rgb.0, rgb.1, rgb.2)
            );
            assert_eq!(
                rgb_to_color_for_depth(rgb, ColorDepth::Indexed256),
                Color::Indexed(rgb_to_xterm256(rgb.0, rgb.1, rgb.2))
            );
        }

        // Quantizing arbitrary Color variants never leaves RGB in 256/ANSI-16 or Indexed in ANSI-16.
        assert_eq!(
            quantize_color_for_depth(Color::Rgb(255, 0, 0), ColorDepth::Indexed256),
            Color::Indexed(196)
        );
        assert_eq!(
            quantize_color_for_depth(Color::Rgb(255, 0, 0), ColorDepth::Ansi16),
            Color::LightRed
        );
        assert_eq!(
            quantize_color_for_depth(Color::Indexed(196), ColorDepth::Ansi16),
            Color::LightRed
        );
        assert_eq!(
            quantize_color_for_depth(Color::Rgb(10, 20, 30), ColorDepth::Rgb),
            Color::Rgb(10, 20, 30)
        );
    }

    fn assert_light_palette_wcag(depth: ColorDepth) {
        let theme = Theme::light_for_depth(depth);
        let bg_color = theme.bg.bg.expect("light RGB/256 theme sets explicit bg");
        let surface_color = theme
            .surface
            .bg
            .expect("light RGB/256 theme sets explicit surface bg");
        let sel_color = theme
            .selected_row
            .bg
            .expect("light RGB/256 theme sets selected row bg");

        if depth == ColorDepth::Indexed256 {
            for (name, c) in [
                ("bg", bg_color),
                ("surface", surface_color),
                ("selected_row", sel_color),
                ("border", theme.border.fg.expect("border fg")),
                (
                    "border_focused",
                    theme.border_focused.fg.expect("border_focused fg"),
                ),
            ] {
                match c {
                    Color::Indexed(idx) => {
                        assert!(idx >= 16, "{name} must not map to ANSI 0..15: {idx}");
                    }
                    other => panic!("{name}: expected Indexed colour, got {other:?}"),
                }
            }
        } else {
            assert_ne!(
                bg_color, surface_color,
                "RGB light surface must differ from bg"
            );
            assert_ne!(bg_color, sel_color);
            assert_ne!(surface_color, sel_color);
        }

        let bg = color_to_rgb(bg_color);
        let surface = color_to_rgb(surface_color);
        let sel_bg = color_to_rgb(sel_color);

        let text_fg = color_to_rgb(theme.text.fg.expect("text fg"));
        assert!(
            contrast_ratio(text_fg, bg) >= 7.0,
            "{depth:?} light text on bg contrast {:.2} < 7.0",
            contrast_ratio(text_fg, bg)
        );
        assert!(
            contrast_ratio(text_fg, surface) >= 7.0,
            "{depth:?} light text on surface contrast {:.2} < 7.0",
            contrast_ratio(text_fg, surface)
        );
        assert!(
            contrast_ratio(text_fg, sel_bg) >= 7.0,
            "{depth:?} light text on selected_row contrast {:.2} < 7.0",
            contrast_ratio(text_fg, sel_bg)
        );

        // Every text-bearing token >= 4.5:1 on background, raised surface, and selected row.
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
            ("quote_bar", theme.quote_bar),
            ("link", theme.link),
            ("mention", theme.mention),
            ("date", theme.date),
            ("changed", theme.changed),
        ] {
            let color = style.fg.expect("token has fg");
            if depth == ColorDepth::Indexed256 {
                match color {
                    Color::Indexed(idx) => {
                        assert!(idx >= 16, "{name} must not map to ANSI 0..15: {idx}");
                    }
                    other => panic!("{name}: expected Indexed colour, got {other:?}"),
                }
            }
            let fg = color_to_rgb(color);
            for (bg_name, bg_rgb) in [("bg", bg), ("surface", surface), ("selected_row", sel_bg)] {
                let cr = contrast_ratio(fg, bg_rgb);
                assert!(
                    cr >= 4.5,
                    "{depth:?} light {name} on {bg_name} contrast {cr:.2} < 4.5"
                );
            }
        }

        // Status badges >= 4.5:1 on bg, surface, and selected row, and 4 main categories distinct.
        for cat in [
            StatusCategory::ToDo,
            StatusCategory::InProgress,
            StatusCategory::Review,
            StatusCategory::Done,
            StatusCategory::Unknown,
        ] {
            let color = theme.status_badge(cat).fg.expect("status fg");
            if depth == ColorDepth::Indexed256 {
                assert!(matches!(color, Color::Indexed(16..=255)));
            }
            let fg = color_to_rgb(color);
            for (bg_name, bg_rgb) in [("bg", bg), ("surface", surface), ("selected_row", sel_bg)] {
                let cr = contrast_ratio(fg, bg_rgb);
                assert!(
                    cr >= 4.5,
                    "{depth:?} light status {cat:?} on {bg_name} contrast {cr:.2} < 4.5"
                );
            }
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
                    "{depth:?} light status categories {i} and {j} must be clearly distinct"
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
            let color = theme.priority_style(pri).fg.expect("priority fg");
            if depth == ColorDepth::Indexed256 {
                assert!(matches!(color, Color::Indexed(16..=255)));
            }
            let fg = color_to_rgb(color);
            for (bg_name, bg_rgb) in [("bg", bg), ("surface", surface), ("selected_row", sel_bg)] {
                let cr = contrast_ratio(fg, bg_rgb);
                assert!(
                    cr >= 4.5,
                    "{depth:?} light priority {pri:?} on {bg_name} contrast {cr:.2} < 4.5"
                );
            }
        }

        for itype in [
            "Bug", "Defect", "Story", "Feature", "Epic", "Task", "Sub-task",
        ] {
            let color = theme.issue_type_style(itype).fg.expect("issue type fg");
            if depth == ColorDepth::Indexed256 {
                assert!(matches!(color, Color::Indexed(16..=255)));
            }
            let fg = color_to_rgb(color);
            for (bg_name, bg_rgb) in [("bg", bg), ("surface", surface), ("selected_row", sel_bg)] {
                let cr = contrast_ratio(fg, bg_rgb);
                assert!(
                    cr >= 4.5,
                    "{depth:?} light issue type {itype} on {bg_name} contrast {cr:.2} < 4.5"
                );
            }
        }

        for panel in [
            PanelKind::Info,
            PanelKind::Note,
            PanelKind::Warning,
            PanelKind::Error,
            PanelKind::Success,
            PanelKind::Custom("custom".to_string()),
        ] {
            let color = theme.panel_border_style(&panel).fg.expect("panel fg");
            if depth == ColorDepth::Indexed256 {
                assert!(matches!(color, Color::Indexed(16..=255)));
            }
            let fg = color_to_rgb(color);
            for (bg_name, bg_rgb) in [("bg", bg), ("surface", surface), ("selected_row", sel_bg)] {
                let cr = contrast_ratio(fg, bg_rgb);
                assert!(
                    cr >= 4.5,
                    "{depth:?} light panel {panel:?} on {bg_name} contrast {cr:.2} < 4.5"
                );
            }
        }

        for pill in [
            Some("green"),
            Some("blue"),
            Some("yellow"),
            Some("red"),
            Some("purple"),
            None,
        ] {
            let color = theme.status_pill_style(pill).fg.expect("pill fg");
            if depth == ColorDepth::Indexed256 {
                assert!(matches!(color, Color::Indexed(16..=255)));
            }
            let fg = color_to_rgb(color);
            for (bg_name, bg_rgb) in [("bg", bg), ("surface", surface), ("selected_row", sel_bg)] {
                let cr = contrast_ratio(fg, bg_rgb);
                assert!(
                    cr >= 4.5,
                    "{depth:?} light status pill {pill:?} on {bg_name} contrast {cr:.2} < 4.5"
                );
            }
        }

        // Badges and text selection >= 4.5:1 on their own background.
        for (name, style) in [
            ("brand_badge", theme.brand_badge),
            ("chip", theme.chip),
            ("offline_banner", theme.offline_banner),
            ("new_badge", theme.new_badge),
            ("selected_row", theme.selected_row),
            ("text_selection", theme.text_selection()),
        ] {
            let fg_c = style.fg.expect("badge fg");
            let bg_c = style.bg.expect("badge bg");
            if depth == ColorDepth::Indexed256 {
                assert!(matches!(fg_c, Color::Indexed(16..=255)));
                assert!(matches!(bg_c, Color::Indexed(16..=255)));
            }
            let cr = contrast_ratio(color_to_rgb(fg_c), color_to_rgb(bg_c));
            assert!(cr >= 4.5, "{depth:?} light {name} contrast {cr:.2} < 4.5");
        }
    }

    #[test]
    fn rgb_light_theme_meets_wcag_contrast_requirements() {
        assert_light_palette_wcag(ColorDepth::Rgb);
    }

    #[test]
    fn indexed_256_light_theme_meets_wcag_contrast_requirements() {
        assert_light_palette_wcag(ColorDepth::Indexed256);
    }

    #[test]
    fn ansi16_light_theme_keeps_terminal_bg_and_avoids_bare_black_or_white_text() {
        let theme = Theme::light_for_depth(ColorDepth::Ansi16);
        assert!(!theme.has_explicit_bg());
        assert_eq!(theme.bg.bg, None);
        assert_eq!(theme.surface.bg, None);
        assert_ne!(
            theme.muted.fg, theme.selected_row.bg,
            "ANSI-16 light muted fg must not equal selected_row bg"
        );

        let check_style = |label: &str, style: Style| {
            if style.bg.is_none() {
                assert_ne!(
                    style.fg,
                    Some(Color::Black),
                    "ANSI-16 light {label} must not set Color::Black fg without an explicit bg"
                );
                assert_ne!(
                    style.fg,
                    Some(Color::White),
                    "ANSI-16 light {label} must not set Color::White fg without an explicit bg"
                );
            }
            assert!(!matches!(
                style.fg,
                Some(Color::Rgb(_, _, _) | Color::Indexed(_))
            ));
            assert!(!matches!(
                style.bg,
                Some(Color::Rgb(_, _, _) | Color::Indexed(_))
            ));
        };

        for (name, style) in [
            ("bg", theme.bg),
            ("surface", theme.surface),
            ("brand_badge", theme.brand_badge),
            ("accent", theme.accent),
            ("border", theme.border),
            ("border_focused", theme.border_focused),
            ("text", theme.text),
            ("muted", theme.muted),
            ("selected_row", theme.selected_row),
            ("table_header", theme.table_header),
            ("keycap", theme.keycap),
            ("error", theme.error),
            ("info", theme.info),
            ("success", theme.success),
            ("code", theme.code),
            ("quote_bar", theme.quote_bar),
            ("link", theme.link),
            ("mention", theme.mention),
            ("date", theme.date),
            ("chip", theme.chip),
            ("offline_banner", theme.offline_banner),
            ("changed", theme.changed),
            ("new_badge", theme.new_badge),
            ("text_selection", theme.text_selection()),
        ] {
            check_style(name, style);
        }

        for cat in [
            StatusCategory::ToDo,
            StatusCategory::InProgress,
            StatusCategory::Review,
            StatusCategory::Done,
            StatusCategory::Unknown,
        ] {
            check_style(&format!("status_badge({cat:?})"), theme.status_badge(cat));
        }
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

        for itype in ["Bug", "Story", "Epic", "Task"] {
            check_style(itype, theme.issue_type_style(itype));
        }
        for pri in [Some("High"), Some("Medium"), Some("Low"), None] {
            check_style(&format!("priority({pri:?})"), theme.priority_style(pri));
        }
        for panel in [
            PanelKind::Info,
            PanelKind::Note,
            PanelKind::Warning,
            PanelKind::Error,
            PanelKind::Success,
            PanelKind::Custom("x".to_string()),
        ] {
            check_style(
                &format!("panel({panel:?})"),
                theme.panel_border_style(&panel),
            );
        }
        for pill in [
            Some("green"),
            Some("blue"),
            Some("yellow"),
            Some("red"),
            Some("purple"),
            None,
        ] {
            check_style(&format!("pill({pill:?})"), theme.status_pill_style(pill));
        }
    }

    #[test]
    fn theme_canvas_bg_rgb_matches_theme_background() {
        assert_eq!(
            Theme::dark_for_depth(ColorDepth::Rgb).canvas_bg_rgb(),
            DARK_BG_RGB
        );
        let dark_256 = Theme::dark_for_depth(ColorDepth::Indexed256);
        let Color::Indexed(bg_idx) = dark_256.bg.bg.expect("256 bg") else {
            panic!("expected indexed bg");
        };
        assert_eq!(dark_256.canvas_bg_rgb(), xterm256_to_rgb(bg_idx));
        assert_eq!(
            Theme::dark_for_depth(ColorDepth::Ansi16).canvas_bg_rgb(),
            (0, 0, 0)
        );
        assert_eq!(
            Theme::light_for_depth(ColorDepth::Rgb).canvas_bg_rgb(),
            LIGHT_BG_RGB
        );
        let light_256 = Theme::light_for_depth(ColorDepth::Indexed256);
        let Color::Indexed(light_bg_idx) = light_256.bg.bg.expect("light 256 bg") else {
            panic!("expected indexed light bg");
        };
        assert_eq!(light_256.canvas_bg_rgb(), xterm256_to_rgb(light_bg_idx));
        assert_eq!(
            Theme::light_for_depth(ColorDepth::Ansi16).canvas_bg_rgb(),
            (255, 255, 255)
        );
    }
}
