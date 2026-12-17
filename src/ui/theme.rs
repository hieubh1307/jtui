//! Colour palette and theme tokens for ratatui widgets and status badges.

use ratatui::style::{Color, Modifier, Style};

use crate::domain::StatusCategory;

/// Semantic style tokens used across `jtui` views.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    /// Brand pill style (`JIRA`).
    pub brand_badge: Style,
    /// Primary accent colour for active tabs, filter bullets, and focused borders.
    pub accent: Style,
    /// Default box border style.
    pub border: Style,
    /// Focused input box border style.
    pub border_focused: Style,
    /// Primary text style.
    pub text: Style,
    /// Dimmed / secondary metadata style.
    pub muted: Style,
    /// Highlighted table row style.
    pub selected_row: Style,
    /// Table column header style.
    pub table_header: Style,
    /// Footer keycap style.
    pub keycap: Style,
    /// Error text / toast style.
    pub error: Style,
    /// Info toast style.
    pub info: Style,
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

impl Theme {
    /// Default dark terminal palette using portable ANSI colours.
    #[must_use]
    pub const fn dark() -> Self {
        Self {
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
        }
    }

    /// Returns the colour badge style for a workflow [`StatusCategory`].
    ///
    /// To Do = gray, In Progress = blue, Review/Staging = yellow, Done = green.
    #[must_use]
    pub const fn status_badge(&self, category: StatusCategory) -> Style {
        match category {
            StatusCategory::ToDo => Style::new().fg(Color::Gray).add_modifier(Modifier::BOLD),
            StatusCategory::InProgress => Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD),
            StatusCategory::Review => Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            StatusCategory::Done => Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
            StatusCategory::Unknown => Style::new().fg(Color::Gray),
        }
    }

    /// Returns a subtle style for an issue type icon + label.
    #[must_use]
    pub fn issue_type_style(&self, issue_type: &str) -> Style {
        match issue_type.to_ascii_lowercase().as_str() {
            "bug" | "defect" => Style::new().fg(Color::Red),
            "story" | "feature" => Style::new().fg(Color::Green),
            "epic" => Style::new().fg(Color::Magenta),
            _ => Style::new().fg(Color::Cyan),
        }
    }

    /// Returns a style for priority labels.
    #[must_use]
    pub fn priority_style(&self, priority: Option<&str>) -> Style {
        match priority.unwrap_or_default().to_ascii_lowercase().as_str() {
            "highest" | "blocker" | "critical" | "high" => Style::new().fg(Color::Red),
            "medium" | "normal" => Style::new().fg(Color::Yellow),
            "low" | "lowest" | "minor" => Style::new().fg(Color::Cyan),
            _ => self.muted,
        }
    }
}
