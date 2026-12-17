//! Colour palette and theme tokens for ratatui widgets, rich text, and status badges.

use ratatui::style::{Color, Modifier, Style};

use crate::domain::{PanelKind, StatusCategory};

/// Supported UI colour themes selectable via `config.toml` `[ui].theme` or `:theme`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeKind {
    /// Default dark terminal theme using portable ANSI colours.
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

/// Semantic style tokens used across all `jtui` views and rich-text rendering.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    /// Active theme variant (`Dark` or `Light`).
    pub kind: ThemeKind,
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
    /// Informational / warning / spinner style.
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
    /// Returns the [`Theme`] corresponding to `kind`.
    #[must_use]
    pub const fn for_kind(kind: ThemeKind) -> Self {
        match kind {
            ThemeKind::Dark => Self::dark(),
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

    /// Default dark terminal palette using portable ANSI colours.
    #[must_use]
    pub const fn dark() -> Self {
        Self {
            kind: ThemeKind::Dark,
            brand_badge: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            accent: Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            border: Style::new().fg(Color::DarkGray),
            border_focused: Style::new().fg(Color::Cyan),
            text: Style::new().fg(Color::Reset),
            muted: Style::new().fg(Color::DarkGray),
            selected_row: Style::new()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
            table_header: Style::new().fg(Color::Gray).add_modifier(Modifier::BOLD),
            keycap: Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            error: Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
            info: Style::new().fg(Color::Yellow),
            success: Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
            code: Style::new().fg(Color::Yellow),
            quote_bar: Style::new().fg(Color::Cyan),
            link: Style::new()
                .fg(Color::Blue)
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
    /// To Do = gray, In Progress = blue, Review/Staging = yellow/magenta, Done = green.
    #[must_use]
    pub const fn status_badge(&self, category: StatusCategory) -> Style {
        match (self.kind, category) {
            (ThemeKind::Dark, StatusCategory::ToDo) => {
                Style::new().fg(Color::Gray).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Light, StatusCategory::ToDo) => Style::new()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
            (_, StatusCategory::InProgress) => {
                Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Dark, StatusCategory::Review) => {
                Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD)
            }
            (ThemeKind::Light, StatusCategory::Review) => {
                Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD)
            }
            (_, StatusCategory::Done) => Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
            (ThemeKind::Dark, StatusCategory::Unknown) => Style::new().fg(Color::Gray),
            (ThemeKind::Light, StatusCategory::Unknown) => Style::new().fg(Color::DarkGray),
        }
    }

    /// Returns a subtle style for an issue type icon + label.
    #[must_use]
    pub fn issue_type_style(&self, issue_type: &str) -> Style {
        match issue_type.to_ascii_lowercase().as_str() {
            "bug" | "defect" => Style::new().fg(Color::Red),
            "story" | "feature" => Style::new().fg(Color::Green),
            "epic" => Style::new().fg(Color::Magenta),
            _ => match self.kind {
                ThemeKind::Dark => Style::new().fg(Color::Cyan),
                ThemeKind::Light => Style::new().fg(Color::Blue),
            },
        }
    }

    /// Returns a style for priority labels.
    #[must_use]
    pub fn priority_style(&self, priority: Option<&str>) -> Style {
        match priority.unwrap_or_default().to_ascii_lowercase().as_str() {
            "highest" | "blocker" | "critical" | "high" => Style::new().fg(Color::Red),
            "medium" | "normal" => match self.kind {
                ThemeKind::Dark => Style::new().fg(Color::Yellow),
                ThemeKind::Light => Style::new().fg(Color::Magenta),
            },
            "low" | "lowest" | "minor" => match self.kind {
                ThemeKind::Dark => Style::new().fg(Color::Cyan),
                ThemeKind::Light => Style::new().fg(Color::Blue),
            },
            _ => self.muted,
        }
    }

    /// Returns the border style for a rich-text callout panel.
    #[must_use]
    pub const fn panel_border_style(&self, kind: &PanelKind) -> Style {
        let color = match (self.kind, kind) {
            (ThemeKind::Dark, PanelKind::Info) => Color::Cyan,
            (ThemeKind::Light, PanelKind::Info) => Color::Blue,
            (_, PanelKind::Note) => Color::Magenta,
            (ThemeKind::Dark, PanelKind::Warning) => Color::Yellow,
            (ThemeKind::Light, PanelKind::Warning) => Color::Magenta,
            (_, PanelKind::Error) => Color::Red,
            (_, PanelKind::Success) => Color::Green,
            (ThemeKind::Dark, PanelKind::Custom(_)) => Color::Gray,
            (ThemeKind::Light, PanelKind::Custom(_)) => Color::DarkGray,
        };
        Style::new().fg(color)
    }

    /// Returns the inline `[STATUS]` pill style for Jira ADF/wiki status macros.
    #[must_use]
    pub fn status_pill_style(&self, color: Option<&str>) -> Style {
        let fg = match color.unwrap_or_default().to_ascii_lowercase().as_str() {
            "green" => Color::Green,
            "blue" => Color::Blue,
            "yellow" => match self.kind {
                ThemeKind::Dark => Color::Yellow,
                ThemeKind::Light => Color::Magenta,
            },
            "red" => Color::Red,
            "purple" => Color::Magenta,
            _ => match self.kind {
                ThemeKind::Dark => Color::Gray,
                ThemeKind::Light => Color::DarkGray,
            },
        };
        Style::new().fg(fg).add_modifier(Modifier::BOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn light_theme_differs_from_dark_theme_tokens() {
        let dark = Theme::dark();
        let light = Theme::light();
        assert_ne!(dark.brand_badge, light.brand_badge);
        assert_ne!(dark.accent, light.accent);
        assert_ne!(dark.selected_row, light.selected_row);
        assert_eq!(ThemeKind::Dark.toggle(), ThemeKind::Light);
        assert_eq!(ThemeKind::Light.toggle(), ThemeKind::Dark);
    }
}
