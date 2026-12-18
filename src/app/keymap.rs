//! Context-aware keymap table supporting `config.toml` overrides and footer hint generation.

use std::collections::BTreeMap;
use std::fmt;

use crossterm::event::{KeyCode, KeyEvent, KeyEventState, KeyModifiers};

/// UI context used to resolve key bindings and footer hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyContext {
    /// Default navigation mode on the issue list screen.
    List,
    /// Typing inside the `/` quick fuzzy filter input.
    ListFilter,
    /// Editing the `J` custom JQL bar.
    ListJql,
    /// Viewing a stacked detail page.
    Detail,
    /// Full-screen attachment image viewer.
    ImageViewer,
    /// Kanban / Scrum board screen (`B` / `:board`).
    Board,
    /// Typing inside the `/` quick fuzzy filter bar on the Kanban board.
    BoardFilter,
    /// Picking a Jira Agile board from the board picker modal.
    BoardPicker,
    /// Picking a hyperlink from an issue's description or comments (`f` on Detail / `:link`).
    LinkPicker,
    /// Multi-select workflow status filter picker on the issue list (`s` / `:status`).
    StatusPicker,
    /// Switching or managing Jira profiles (`P` / `:profile`).
    ProfilePicker,
    /// Filling the in-app "Add profile" form modal.
    AddProfileForm,
    /// Picking a workflow transition inside the transition modal overlay.
    TransitionPicker,
    /// Editing required/optional fields inside the transition form overlay.
    TransitionForm,
    /// Picking an editable issue field inside the edit-field modal overlay.
    EditFieldPicker,
    /// Editing a chosen issue field inside the edit-field form overlay.
    EditFieldForm,
    /// Entering a target project key in the create-issue modal overlay.
    CreateProject,
    /// Picking an issue type or template in the create-issue modal overlay.
    CreateIssueType,
    /// Filling createmeta fields in the create-issue / sub-task modal overlay.
    CreateForm,
    /// Writing or previewing a comment inside the comment composer overlay.
    Composer,
    /// Choosing an `@` mention candidate inside the comment composer.
    ComposerMention,
    /// Typing a local file path with completion in the attachment upload modal.
    UploadAttachment,
    /// Confirming a destructive action inside a confirmation modal.
    Confirm,
    /// Typing and selecting commands or recent issues in the command palette.
    Palette,
    /// Browsing the generated keyboard shortcuts help overlay.
    Help,
}

/// Validation error produced while parsing `[keys]` overrides from `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapOverrideError {
    /// Raw TOML key string from `[keys]` (e.g. `"ctrl+"` or `"bogus.x"`).
    pub raw_key: String,
    /// Raw TOML action string from `[keys]`.
    pub raw_action: String,
    /// Human-readable validation failure reason.
    pub reason: String,
}

impl fmt::Display for KeymapOverrideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[keys] \"{}\" = \"{}\": {}",
            self.raw_key, self.raw_action, self.reason
        )
    }
}

/// Single shortcut row rendered inside the `?` help overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpRow {
    /// Formatted key chord(s) bound to this action (e.g. `"j / ↓"` or `": / Ctrl+P"`).
    pub keys: String,
    /// Human-readable description of the action.
    pub description: String,
}

/// Logical section of keybindings rendered inside the `?` help overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpSection {
    /// Section heading (e.g. `"Issue List"`, `"Issue Detail"`).
    pub title: &'static str,
    /// True when this section corresponds to the currently active screen/context.
    pub is_active: bool,
    /// Ordered list of shortcut rows generated from the live [`Keymap`].
    pub rows: Vec<HelpRow>,
}

/// Logical application actions triggered by keybindings (and later the command palette).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// Quit the application from the root screen.
    Quit,
    /// Pop the current screen or cancel the active mode.
    Back,
    /// Move selection down by one item.
    MoveDown,
    /// Move selection up by one item.
    MoveUp,
    /// Scroll down by half/full page.
    PageDown,
    /// Scroll up by half/full page.
    PageUp,
    /// Jump to the first item.
    JumpTop,
    /// Jump to the last item.
    JumpBottom,
    /// Open the selected issue onto the screen stack.
    OpenSelected,
    /// Switch to the 0-based saved filter index.
    SelectFilter(usize),
    /// Toggle the built-in "Mine · all statuses" quick filter on the issue list (`m`).
    ToggleMine,
    /// Open the multi-select workflow status filter picker on the issue list (`s`).
    FilterStatus,
    /// Switch to the 0-based tab on the issue detail screen.
    SelectDetailTab(usize),
    /// Cycle to the next tab on the issue detail screen.
    NextTab,
    /// Cycle to the previous tab on the issue detail screen.
    PrevTab,
    /// Focus the `/` quick fuzzy filter input.
    StartFuzzyFilter,
    /// Focus the `J` JQL input bar.
    StartJqlEdit,
    /// Reload the active JQL query or detail issue.
    Refresh,
    /// Open the active issue in the system web browser.
    OpenBrowser,
    /// Open the rich-text link picker for URLs in the issue description and comments (`f` on Detail).
    OpenLink,
    /// Copy the active issue key to the clipboard.
    CopyKey,
    /// Copy the active issue URL to the clipboard.
    CopyUrl,
    /// Open the full-screen attachment Image Viewer.
    OpenImageViewer,
    /// Save the selected or viewed attachment to the Downloads directory.
    SaveAttachment,
    /// Open the selected or viewed attachment with the OS default application.
    OpenAttachment,
    /// Upload a local file attachment to the active issue (`u` on Attachments tab).
    UploadAttachment,
    /// Show the previous image in the Image Viewer gallery.
    PrevImage,
    /// Show the next image in the Image Viewer gallery.
    NextImage,
    /// Zoom in on the active image in the Image Viewer.
    ZoomIn,
    /// Zoom out on the active image in the Image Viewer.
    ZoomOut,
    /// Toggle Fit / 100% zoom in the Image Viewer.
    ZoomFit,
    /// Open the command palette (full overlay in M6).
    OpenPalette,
    /// Open the workflow transition modal for the active issue.
    Transition,
    /// Open the edit-fields picker (`e` on Detail; edits own comment on Comments tab when present).
    EditField,
    /// Open quick assign (`a` then `me` or user search) for the active issue.
    Assign,
    /// Open quick priority editor (`p`) for the active issue.
    EditPriority,
    /// Open quick labels editor (`l`) for the active issue.
    EditLabels,
    /// Open the create-issue modal (`n`).
    NewIssue,
    /// Open the create-subtask modal (`N` on Detail) parented to the current issue.
    NewSubtask,
    /// Open the comment composer overlay for the active issue.
    Comment,
    /// Edit the current user's latest comment on the Comments tab.
    EditComment,
    /// Delete the current user's latest comment on the Comments tab (with confirmation).
    DeleteComment,
    /// Toggle keyboard help overlay (full overlay in M6).
    ToggleHelp,
    /// Open or switch to the Kanban / Scrum board view (`B`).
    OpenBoard,
    /// Return from the Kanban board back to the issue list view (`v`).
    SwitchToList,
    /// Open the Agile board picker modal to choose or switch boards (`b` on Board).
    PickBoard,
    /// Focus the previous Kanban column (`h` / `←`).
    PrevColumn,
    /// Focus the next Kanban column (`l` / `→`).
    NextColumn,
    /// Move the selected card one column to the left via workflow transition (`H`).
    MoveCardLeft,
    /// Move the selected card one column to the right via workflow transition (`L`).
    MoveCardRight,
    /// Cycle the quick `Who:` assignee filter on the Kanban board (`w`).
    CycleAssigneeFilter,
    /// Widen the left panel by 5 percentage points on List or Detail Overview (`>`).
    PanelWider,
    /// Narrow the left panel by 5 percentage points on List or Detail Overview (`<`).
    PanelNarrower,
    /// Reset the split panel ratio to the configured default on List or Detail Overview (`=`).
    PanelReset,
    /// Hide or show the right panel on List (preview) or Detail Overview (sidebar) (`z`).
    PanelToggle,
    /// Open the profile switcher modal (`P` / `:profile`).
    ProfileSwitch,
}

/// Returns `true` when `modifiers` includes a command/shortcut modifier (`Ctrl`, `Alt`, `Super`,
/// `Hyper`, or `Meta`) that must prevent inserting printable characters into text inputs.
#[must_use]
pub const fn has_non_text_modifier(modifiers: KeyModifiers) -> bool {
    modifiers.intersects(
        KeyModifiers::CONTROL
            .union(KeyModifiers::ALT)
            .union(KeyModifiers::SUPER)
            .union(KeyModifiers::HYPER)
            .union(KeyModifiers::META),
    )
}

/// Applies the US-layout shifted character fallback for a printable key reported with
/// `KeyModifiers::SHIFT` and no alternate keycode (e.g. Kitty `CSI 46;2u` → `Char('.') + SHIFT`).
///
/// Letters are uppercased, US ANSI unshifted digits and punctuation map to their shifted symbols,
/// and already-shifted characters (such as `'>'`, `'?'`, `'G'`) pass through unchanged.
#[must_use]
pub fn shift_char_us_fallback(c: char) -> char {
    match c {
        '`' => '~',
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        other if other.is_ascii_lowercase() => other.to_ascii_uppercase(),
        other if other.is_lowercase() => {
            let mut upper = other.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(u), None) => u,
                _ => other,
            }
        }
        other => other,
    }
}

/// Normalizes a terminal [`KeyEvent`] once at the application entry point.
///
/// - Maps `Cmd+P` (`Super+P`, with no `Ctrl`/`Alt`/`Hyper`/`Meta`) to `Ctrl+P` so `Cmd+P`
///   behaves identically to `Ctrl+P` across every screen, picker, and composer without
///   repeating `SUPER` checks at each call site.
/// - Normalizes printable `Char` events carrying `KeyModifiers::SHIFT` (and no command modifier)
///   when the terminal did not report an alternate shifted keycode (e.g. Kitty `CSI 46;2u` →
///   `Char('.') + SHIFT`), applying [`shift_char_us_fallback`] and clearing `SHIFT` so both
///   keybindings and every text input receive the shifted character. When the terminal reports
///   alternate keys (`REPORT_ALTERNATE_KEYS`, e.g. `CSI 46:62;2u`), crossterm 0.29 has already
///   substituted the layout-accurate shifted character and cleared `SHIFT`.
#[must_use]
pub fn normalize_key_event(mut key: KeyEvent) -> KeyEvent {
    if matches!(key.code, KeyCode::Char('p' | 'P'))
        && key.modifiers.contains(KeyModifiers::SUPER)
        && !key.modifiers.intersects(
            KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::HYPER | KeyModifiers::META,
        )
    {
        key.code = KeyCode::Char('p');
        key.modifiers
            .remove(KeyModifiers::SUPER | KeyModifiers::SHIFT);
        key.modifiers.insert(KeyModifiers::CONTROL);
        return key;
    }

    if let KeyCode::Char(c) = key.code
        && key.modifiers.contains(KeyModifiers::SHIFT)
        && !has_non_text_modifier(key.modifiers)
    {
        if !key.state.contains(KeyEventState::KEYPAD) {
            key.code = KeyCode::Char(shift_char_us_fallback(c));
        }
        key.modifiers.remove(KeyModifiers::SHIFT);
    }

    key
}

/// Normalized key chord for binding lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    /// Primary key code.
    pub code: KeyCode,
    /// Modifier flags (SHIFT normalized for printable chars and BackTab).
    pub modifiers: KeyModifiers,
}

impl KeyChord {
    /// Creates a chord without modifiers.
    #[must_use]
    pub const fn plain(code: KeyCode) -> Self {
        Self {
            code,
            modifiers: KeyModifiers::NONE,
        }
    }

    /// Creates a chord with `Ctrl` held.
    #[must_use]
    pub const fn ctrl(c: char) -> Self {
        Self {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::CONTROL,
        }
    }

    /// Creates a chord with `Super` (`Cmd` on macOS) held.
    #[must_use]
    pub const fn super_key(c: char) -> Self {
        Self {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::SUPER,
        }
    }

    /// Normalizes a crossterm [`KeyEvent`] into a lookup [`KeyChord`].
    #[must_use]
    pub fn from_event(event: KeyEvent) -> Self {
        let mut modifiers = event.modifiers;
        let code = match event.code {
            KeyCode::Char(c) => {
                if has_non_text_modifier(modifiers) {
                    modifiers.remove(KeyModifiers::SHIFT);
                    KeyCode::Char(c.to_ascii_lowercase())
                } else if modifiers.contains(KeyModifiers::SHIFT) {
                    modifiers.remove(KeyModifiers::SHIFT);
                    if event.state.contains(KeyEventState::KEYPAD) {
                        KeyCode::Char(c)
                    } else {
                        KeyCode::Char(shift_char_us_fallback(c))
                    }
                } else {
                    // For printable chars without command modifiers, case/symbol already encodes Shift.
                    KeyCode::Char(c)
                }
            }
            KeyCode::BackTab => {
                // Both legacy `ESC [ Z` and Kitty `CSI 9 ; 2 u` include SHIFT on BackTab.
                modifiers.remove(KeyModifiers::SHIFT);
                KeyCode::BackTab
            }
            other => other,
        };
        Self { code, modifiers }
    }

    /// Parses a key string from `config.toml` (e.g. `"ctrl+p"`, `"cmd+k"`, `"j"`, `"enter"`, `"/"`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed == "+" {
            return Some(Self::plain(KeyCode::Char('+')));
        }
        let mut modifiers = KeyModifiers::NONE;
        let parts: Vec<&str> = trimmed.split('+').collect();
        let key_part = *parts.last()?;
        for &m in &parts[..parts.len() - 1] {
            match m.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" => modifiers |= KeyModifiers::CONTROL,
                "alt" | "meta" => modifiers |= KeyModifiers::ALT,
                "cmd" | "command" | "super" => modifiers |= KeyModifiers::SUPER,
                "shift" => modifiers |= KeyModifiers::SHIFT,
                _ => return None,
            }
        }

        let lower = key_part.trim().to_ascii_lowercase();
        let code = match lower.as_str() {
            "enter" | "return" => KeyCode::Enter,
            "esc" | "escape" => KeyCode::Esc,
            "tab" => {
                if modifiers.contains(KeyModifiers::SHIFT) {
                    modifiers.remove(KeyModifiers::SHIFT);
                    KeyCode::BackTab
                } else {
                    KeyCode::Tab
                }
            }
            "backtab" => {
                modifiers.remove(KeyModifiers::SHIFT);
                KeyCode::BackTab
            }
            "backspace" => KeyCode::Backspace,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "pageup" | "pgup" => KeyCode::PageUp,
            "pagedown" | "pgdn" => KeyCode::PageDown,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "space" => KeyCode::Char(' '),
            "plus" => KeyCode::Char('+'),
            "minus" => KeyCode::Char('-'),
            "colon" => KeyCode::Char(':'),
            "slash" => KeyCode::Char('/'),
            "dot" | "period" => KeyCode::Char('.'),
            _ => {
                let mut chars = key_part.chars();
                let ch = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                if has_non_text_modifier(modifiers) {
                    modifiers.remove(KeyModifiers::SHIFT);
                    KeyCode::Char(ch.to_ascii_lowercase())
                } else if modifiers.contains(KeyModifiers::SHIFT) {
                    modifiers.remove(KeyModifiers::SHIFT);
                    KeyCode::Char(shift_char_us_fallback(ch))
                } else {
                    KeyCode::Char(ch)
                }
            }
        };

        Some(Self { code, modifiers })
    }

    /// Formats a chord into a human-friendly keycap label for the footer/help, rendering
    /// `KeyModifiers::SUPER` as `Cmd+` when `prefer_cmd_label` is `true` and `Super+` otherwise.
    #[must_use]
    pub fn display_label_with_cmd(self, prefer_cmd_label: bool) -> String {
        let mut prefix = String::new();
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            prefix.push_str("Ctrl+");
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            prefix.push_str("Alt+");
        }
        if self.modifiers.contains(KeyModifiers::SUPER) {
            prefix.push_str(if prefer_cmd_label { "Cmd+" } else { "Super+" });
        }
        let key = match self.code {
            KeyCode::Enter => "Enter".to_string(),
            KeyCode::Esc => "Esc".to_string(),
            KeyCode::Tab => "Tab".to_string(),
            KeyCode::BackTab => "Shift+Tab".to_string(),
            KeyCode::Backspace => "Bksp".to_string(),
            KeyCode::Up => "↑".to_string(),
            KeyCode::Down => "↓".to_string(),
            KeyCode::Left => "←".to_string(),
            KeyCode::Right => "→".to_string(),
            KeyCode::PageUp => "PgUp".to_string(),
            KeyCode::PageDown => "PgDn".to_string(),
            KeyCode::Home => "Home".to_string(),
            KeyCode::End => "End".to_string(),
            KeyCode::Char(' ') => "Space".to_string(),
            KeyCode::Char(c)
                if self.modifiers.contains(KeyModifiers::CONTROL)
                    || self.modifiers.contains(KeyModifiers::SUPER) =>
            {
                c.to_ascii_uppercase().to_string()
            }
            KeyCode::Char(c) => c.to_string(),
            other => format!("{other:?}"),
        };
        format!("{prefix}{key}")
    }

    /// Formats a chord into a human-friendly keycap label for the footer.
    ///
    /// Renders `KeyModifiers::SUPER` as `Cmd+` on macOS and `Super+` on other platforms.
    #[must_use]
    pub fn display_label(self) -> String {
        self.display_label_with_cmd(cfg!(target_os = "macos"))
    }
}

/// Single footer key hint generated from the keymap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyHint {
    /// Keycap string shown in bold (e.g. `"j/k"`, `"Enter"`, `"/"`).
    pub keys: String,
    /// Short action description (e.g. `"navigate"`, `"fuzzy"`).
    pub label: &'static str,
}

/// Single entry in the `(KeyContext, KeyChord) -> Action` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBinding {
    /// Context where this binding is active (or `None` for global bindings).
    pub context: Option<KeyContext>,
    /// Key chord triggering the action.
    pub chord: KeyChord,
    /// Target logical action.
    pub action: Action,
}

/// Central keymap table with defaults and `config.toml` overrides.
#[derive(Debug, Clone)]
pub struct Keymap {
    bindings: Vec<KeyBinding>,
}

impl Default for Keymap {
    fn default() -> Self {
        let mut bindings = vec![
            // Global shortcuts
            KeyBinding {
                context: None,
                chord: KeyChord::ctrl('c'),
                action: Action::Quit,
            },
            // List normal mode
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('q')),
                action: Action::Quit,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Esc),
                action: Action::Back,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('j')),
                action: Action::MoveDown,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Down),
                action: Action::MoveDown,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('k')),
                action: Action::MoveUp,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Up),
                action: Action::MoveUp,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::ctrl('d'),
                action: Action::PageDown,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::PageDown),
                action: Action::PageDown,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::ctrl('u'),
                action: Action::PageUp,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::PageUp),
                action: Action::PageUp,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('g')),
                action: Action::JumpTop,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Home),
                action: Action::JumpTop,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('G')),
                action: Action::JumpBottom,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::End),
                action: Action::JumpBottom,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Enter),
                action: Action::OpenSelected,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('/')),
                action: Action::StartFuzzyFilter,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('J')),
                action: Action::StartJqlEdit,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('m')),
                action: Action::ToggleMine,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('s')),
                action: Action::FilterStatus,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('r')),
                action: Action::Refresh,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('t')),
                action: Action::Transition,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('e')),
                action: Action::EditField,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('a')),
                action: Action::Assign,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('p')),
                action: Action::EditPriority,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('l')),
                action: Action::EditLabels,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('n')),
                action: Action::NewIssue,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('c')),
                action: Action::Comment,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('o')),
                action: Action::OpenBrowser,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('y')),
                action: Action::CopyKey,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('Y')),
                action: Action::CopyUrl,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('B')),
                action: Action::OpenBoard,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('>')),
                action: Action::PanelWider,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('<')),
                action: Action::PanelNarrower,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('=')),
                action: Action::PanelReset,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('z')),
                action: Action::PanelToggle,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('P')),
                action: Action::ProfileSwitch,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char(':')),
                action: Action::OpenPalette,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::ctrl('p'),
                action: Action::OpenPalette,
            },
            KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char('?')),
                action: Action::ToggleHelp,
            },
            // Detail screen mode
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Esc),
                action: Action::Back,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('q')),
                action: Action::Back,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('j')),
                action: Action::MoveDown,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Down),
                action: Action::MoveDown,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('k')),
                action: Action::MoveUp,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Up),
                action: Action::MoveUp,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::ctrl('d'),
                action: Action::PageDown,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::PageDown),
                action: Action::PageDown,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::ctrl('u'),
                action: Action::PageUp,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::PageUp),
                action: Action::PageUp,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('g')),
                action: Action::JumpTop,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Home),
                action: Action::JumpTop,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('G')),
                action: Action::JumpBottom,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::End),
                action: Action::JumpBottom,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Tab),
                action: Action::NextTab,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char(']')),
                action: Action::NextTab,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::BackTab),
                action: Action::PrevTab,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('[')),
                action: Action::PrevTab,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Enter),
                action: Action::OpenSelected,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('o')),
                action: Action::OpenBrowser,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('f')),
                action: Action::OpenLink,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('y')),
                action: Action::CopyKey,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('Y')),
                action: Action::CopyUrl,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('i')),
                action: Action::OpenImageViewer,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('s')),
                action: Action::SaveAttachment,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('u')),
                action: Action::UploadAttachment,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('r')),
                action: Action::Refresh,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('t')),
                action: Action::Transition,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('c')),
                action: Action::Comment,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('e')),
                action: Action::EditField,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('a')),
                action: Action::Assign,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('p')),
                action: Action::EditPriority,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('l')),
                action: Action::EditLabels,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('n')),
                action: Action::NewIssue,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('N')),
                action: Action::NewSubtask,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('d')),
                action: Action::DeleteComment,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('B')),
                action: Action::OpenBoard,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('>')),
                action: Action::PanelWider,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('<')),
                action: Action::PanelNarrower,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('=')),
                action: Action::PanelReset,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('z')),
                action: Action::PanelToggle,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('P')),
                action: Action::ProfileSwitch,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char(':')),
                action: Action::OpenPalette,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::ctrl('p'),
                action: Action::OpenPalette,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('?')),
                action: Action::ToggleHelp,
            },
            // Image viewer mode
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Esc),
                action: Action::Back,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('q')),
                action: Action::Back,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('h')),
                action: Action::PrevImage,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Left),
                action: Action::PrevImage,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('l')),
                action: Action::NextImage,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Right),
                action: Action::NextImage,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('+')),
                action: Action::ZoomIn,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('=')),
                action: Action::ZoomIn,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('-')),
                action: Action::ZoomOut,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('_')),
                action: Action::ZoomOut,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('z')),
                action: Action::ZoomFit,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('f')),
                action: Action::ZoomFit,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('0')),
                action: Action::ZoomFit,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('o')),
                action: Action::OpenAttachment,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('s')),
                action: Action::SaveAttachment,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('P')),
                action: Action::ProfileSwitch,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char(':')),
                action: Action::OpenPalette,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::ctrl('p'),
                action: Action::OpenPalette,
            },
            KeyBinding {
                context: Some(KeyContext::ImageViewer),
                chord: KeyChord::plain(KeyCode::Char('?')),
                action: Action::ToggleHelp,
            },
            // Kanban / Scrum board mode
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('h')),
                action: Action::PrevColumn,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Left),
                action: Action::PrevColumn,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('l')),
                action: Action::NextColumn,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Right),
                action: Action::NextColumn,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('j')),
                action: Action::MoveDown,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Down),
                action: Action::MoveDown,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('k')),
                action: Action::MoveUp,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Up),
                action: Action::MoveUp,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('g')),
                action: Action::JumpTop,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Home),
                action: Action::JumpTop,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('G')),
                action: Action::JumpBottom,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::End),
                action: Action::JumpBottom,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('H')),
                action: Action::MoveCardLeft,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('L')),
                action: Action::MoveCardRight,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Enter),
                action: Action::OpenSelected,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('v')),
                action: Action::SwitchToList,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Esc),
                action: Action::Back,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('q')),
                action: Action::Back,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('/')),
                action: Action::StartFuzzyFilter,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('w')),
                action: Action::CycleAssigneeFilter,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('b')),
                action: Action::PickBoard,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('t')),
                action: Action::Transition,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('c')),
                action: Action::Comment,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('e')),
                action: Action::EditField,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('a')),
                action: Action::Assign,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('p')),
                action: Action::EditPriority,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('n')),
                action: Action::NewIssue,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('o')),
                action: Action::OpenBrowser,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('y')),
                action: Action::CopyKey,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('Y')),
                action: Action::CopyUrl,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('r')),
                action: Action::Refresh,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('P')),
                action: Action::ProfileSwitch,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char(':')),
                action: Action::OpenPalette,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::ctrl('p'),
                action: Action::OpenPalette,
            },
            KeyBinding {
                context: Some(KeyContext::Board),
                chord: KeyChord::plain(KeyCode::Char('?')),
                action: Action::ToggleHelp,
            },
        ];

        for idx in 0..9_usize {
            let digit = char::from(b'1' + idx as u8);
            bindings.push(KeyBinding {
                context: Some(KeyContext::List),
                chord: KeyChord::plain(KeyCode::Char(digit)),
                action: Action::SelectFilter(idx),
            });
        }

        for idx in 0..4_usize {
            let digit = char::from(b'1' + idx as u8);
            bindings.push(KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char(digit)),
                action: Action::SelectDetailTab(idx),
            });
        }

        Self { bindings }
    }
}

impl Keymap {
    /// Builds a keymap by applying `[keys]` overrides from `config.toml` on top of defaults.
    #[must_use]
    pub fn from_config_overrides(overrides: &BTreeMap<String, String>) -> Self {
        Self::from_config_overrides_checked(overrides).0
    }

    /// Builds a keymap from `[keys]` overrides, returning both the resulting [`Keymap`] and any validation errors.
    ///
    /// Keys may be unscoped (`"ctrl+k" = "palette"`) or context-prefixed
    /// (`"list.n" = "refresh"`, `"detail.b" = "browser"`, `"image_viewer.space" = "next_image"`, `"global.ctrl+q" = "quit"`).
    #[must_use]
    pub fn from_config_overrides_checked(
        overrides: &BTreeMap<String, String>,
    ) -> (Self, Vec<KeymapOverrideError>) {
        let mut keymap = Self::default();
        let mut errors = Vec::new();

        for (raw_key, raw_action) in overrides {
            let (explicit_context, chord_str) = match parse_scoped_key(raw_key) {
                Ok(parsed) => parsed,
                Err(reason) => {
                    tracing::warn!(key = %raw_key, action = %raw_action, %reason, "invalid keybinding override");
                    errors.push(KeymapOverrideError {
                        raw_key: raw_key.clone(),
                        raw_action: raw_action.clone(),
                        reason,
                    });
                    continue;
                }
            };

            let Some(chord) = KeyChord::parse(chord_str) else {
                let reason = format!("unrecognized key chord \"{chord_str}\"");
                tracing::warn!(key = %raw_key, action = %raw_action, %reason, "invalid keybinding override");
                errors.push(KeymapOverrideError {
                    raw_key: raw_key.clone(),
                    raw_action: raw_action.clone(),
                    reason,
                });
                continue;
            };

            let Some(action) = parse_action_name(raw_action) else {
                let reason = format!("unknown action \"{raw_action}\"");
                tracing::warn!(key = %raw_key, action = %raw_action, %reason, "invalid keybinding override");
                errors.push(KeymapOverrideError {
                    raw_key: raw_key.clone(),
                    raw_action: raw_action.clone(),
                    reason,
                });
                continue;
            };

            match explicit_context {
                Some(scope) => {
                    keymap.bind_override(scope, chord, action);
                }
                None => {
                    for scope in default_scopes_for_action(action) {
                        keymap.bind_override(scope, chord, action);
                    }
                }
            }
        }

        (keymap, errors)
    }

    /// Adds or replaces a keybinding for the given context and chord.
    pub fn bind(&mut self, context: Option<KeyContext>, chord: KeyChord, action: Action) {
        if let Some(existing) = self
            .bindings
            .iter_mut()
            .find(|b| b.context == context && b.chord == chord)
        {
            existing.action = action;
        } else {
            self.bindings.push(KeyBinding {
                context,
                chord,
                action,
            });
        }
    }

    /// Applies a user config override, placing it ahead of defaults so hints & help reflect it first.
    fn bind_override(&mut self, context: Option<KeyContext>, chord: KeyChord, action: Action) {
        self.bindings
            .retain(|b| !(b.context == context && b.chord == chord));
        self.bindings.insert(
            0,
            KeyBinding {
                context,
                chord,
                action,
            },
        );
    }

    /// Returns all formatted key labels bound to `action` in `context` (deduplicated, preserving priority).
    #[must_use]
    pub fn keys_for(&self, context: Option<KeyContext>, action: Action) -> Vec<String> {
        self.keys_for_with_cmd(context, action, false)
    }

    /// Returns all formatted key labels bound to `action` in `context`, showing `Cmd+P` instead of
    /// `Ctrl+P` when `show_cmd_p` is `true`.
    #[must_use]
    pub fn keys_for_with_cmd(
        &self,
        context: Option<KeyContext>,
        action: Action,
        show_cmd_p: bool,
    ) -> Vec<String> {
        let mut labels = Vec::new();
        for binding in &self.bindings {
            if binding.context == context && binding.action == action {
                let label = format_binding_label(binding.chord, show_cmd_p);
                if !labels.contains(&label) {
                    labels.push(label);
                }
            }
        }
        labels
    }

    /// Generates structured sections for the `?` help overlay directly from the live keymap table.
    #[must_use]
    pub fn help_sections(
        &self,
        active_context: KeyContext,
        filter_count: usize,
    ) -> Vec<HelpSection> {
        self.help_sections_with_cmd(active_context, filter_count, false)
    }

    /// Generates structured sections for the `?` help overlay, displaying `Cmd+P` instead of
    /// `Ctrl+P` when `show_cmd_p` is `true` (active Kitty keyboard protocol on macOS).
    #[must_use]
    pub fn help_sections_with_cmd(
        &self,
        active_context: KeyContext,
        filter_count: usize,
        show_cmd_p: bool,
    ) -> Vec<HelpSection> {
        let p_key = if show_cmd_p { "Cmd+P" } else { "Ctrl+P" };
        let palette_section_title = if show_cmd_p {
            "Command Palette (: / Cmd+P)"
        } else {
            "Command Palette (: / Ctrl+P)"
        };

        let mut sections = vec![
            self.build_context_section(
                "Issue List",
                Some(KeyContext::List),
                matches!(
                    active_context,
                    KeyContext::List | KeyContext::ListFilter | KeyContext::ListJql
                ),
                filter_count,
                show_cmd_p,
            ),
            self.build_context_section(
                "Issue Detail",
                Some(KeyContext::Detail),
                active_context == KeyContext::Detail,
                filter_count,
                show_cmd_p,
            ),
            self.build_context_section(
                "Kanban Board",
                Some(KeyContext::Board),
                matches!(
                    active_context,
                    KeyContext::Board | KeyContext::BoardFilter | KeyContext::BoardPicker
                ),
                filter_count,
                show_cmd_p,
            ),
            self.build_context_section(
                "Image Viewer",
                Some(KeyContext::ImageViewer),
                active_context == KeyContext::ImageViewer,
                filter_count,
                show_cmd_p,
            ),
            self.build_global_section(show_cmd_p),
            HelpSection {
                title: "Modals & Editing",
                is_active: matches!(
                    active_context,
                    KeyContext::TransitionPicker
                        | KeyContext::TransitionForm
                        | KeyContext::EditFieldPicker
                        | KeyContext::EditFieldForm
                        | KeyContext::CreateProject
                        | KeyContext::CreateIssueType
                        | KeyContext::CreateForm
                        | KeyContext::Composer
                        | KeyContext::ComposerMention
                        | KeyContext::UploadAttachment
                        | KeyContext::BoardPicker
                        | KeyContext::LinkPicker
                        | KeyContext::StatusPicker
                        | KeyContext::ProfilePicker
                        | KeyContext::AddProfileForm
                        | KeyContext::Confirm
                        | KeyContext::Palette
                ),
                rows: vec![
                    HelpRow {
                        keys: "↑ / ↓  Ctrl+J / Ctrl+K".to_string(),
                        description: "Navigate command palette or picker items".to_string(),
                    },
                    HelpRow {
                        keys: "Tab".to_string(),
                        description: "Autocomplete in palette / upload path / next form field"
                            .to_string(),
                    },
                    HelpRow {
                        keys: "Space".to_string(),
                        description: "Toggle option in transition form or status filter"
                            .to_string(),
                    },
                    HelpRow {
                        keys: "@".to_string(),
                        description: "Trigger mention autocomplete in comment composer".to_string(),
                    },
                    HelpRow {
                        keys: "Ctrl+V".to_string(),
                        description:
                            "Paste clipboard image (uploads attachment) or text in composer"
                                .to_string(),
                    },
                    HelpRow {
                        keys: "Ctrl+E".to_string(),
                        description: "Edit comment draft in $VISUAL / $EDITOR".to_string(),
                    },
                    HelpRow {
                        keys: p_key.to_string(),
                        description: "Toggle rendered ADF/Wiki preview in composer".to_string(),
                    },
                    HelpRow {
                        keys: "Ctrl+S".to_string(),
                        description: "Submit transition form or post comment".to_string(),
                    },
                    HelpRow {
                        keys: "Esc".to_string(),
                        description: "Close active modal, picker, or overlay".to_string(),
                    },
                ],
            },
            HelpSection {
                title: palette_section_title,
                is_active: active_context == KeyContext::Palette,
                rows: vec![
                    HelpRow {
                        keys: "open <KEY>".to_string(),
                        description: "Jump to any issue by key from anywhere (e.g. open PROJ-1042)"
                            .to_string(),
                    },
                    HelpRow {
                        keys: "move <status>".to_string(),
                        description: "Transition active issue to target status".to_string(),
                    },
                    HelpRow {
                        keys: "edit <field>".to_string(),
                        description: "Edit any editable field via editmeta form".to_string(),
                    },
                    HelpRow {
                        keys: "assign me|none|<user>".to_string(),
                        description: "Assign active issue to yourself, unassign, or search users"
                            .to_string(),
                    },
                    HelpRow {
                        keys: "priority [value]".to_string(),
                        description: "Change issue priority (or open priority picker)".to_string(),
                    },
                    HelpRow {
                        keys: "label [tag]".to_string(),
                        description: "Edit issue labels (add or remove tags)".to_string(),
                    },
                    HelpRow {
                        keys: "new [type|template]".to_string(),
                        description: "Create a new Jira issue from createmeta or template"
                            .to_string(),
                    },
                    HelpRow {
                        keys: "subtask [template]".to_string(),
                        description: "Create a new sub-task under the active issue".to_string(),
                    },
                    HelpRow {
                        keys: "comment".to_string(),
                        description: "Open Markdown comment composer for active issue".to_string(),
                    },
                    HelpRow {
                        keys: "upload [path]".to_string(),
                        description: "Upload a local file attachment to active issue".to_string(),
                    },
                    HelpRow {
                        keys: "jql <query>".to_string(),
                        description: "Run an arbitrary JQL query from any screen".to_string(),
                    },
                    HelpRow {
                        keys: "filter <name>".to_string(),
                        description: "Switch to a saved JQL filter by name or number".to_string(),
                    },
                    HelpRow {
                        keys: "mine".to_string(),
                        description: "Toggle \"Mine · all statuses\" quick filter (every status)"
                            .to_string(),
                    },
                    HelpRow {
                        keys: "status [<name>|clear]".to_string(),
                        description: "Filter issue list by status (picker, fuzzy match, or clear)"
                            .to_string(),
                    },
                    HelpRow {
                        keys: "browser".to_string(),
                        description: "Open active issue in the system web browser".to_string(),
                    },
                    HelpRow {
                        keys: "link".to_string(),
                        description: "Open link picker for URLs in description & comments"
                            .to_string(),
                    },
                    HelpRow {
                        keys: "copy key | copy url".to_string(),
                        description: "Copy active issue key or URL to clipboard".to_string(),
                    },
                    HelpRow {
                        keys: "theme dark|light|toggle".to_string(),
                        description: "Switch UI colour theme live".to_string(),
                    },
                    HelpRow {
                        keys: "panels <left %>|reset|toggle".to_string(),
                        description:
                            "Resize split panels, reset default ratio, or hide/show right panel"
                                .to_string(),
                    },
                    HelpRow {
                        keys: "board [pick|<id>]".to_string(),
                        description: "Open Kanban board view (or pick/switch board)".to_string(),
                    },
                    HelpRow {
                        keys: "profile [name]".to_string(),
                        description: "Switch Jira profile (or open profile switcher)".to_string(),
                    },
                    HelpRow {
                        keys: "refresh / quit".to_string(),
                        description: "Reload active screen or quit jtui".to_string(),
                    },
                ],
            },
        ];

        // Keep active section visible first for immediate context.
        if let Some(pos) = sections.iter().position(|s| s.is_active)
            && pos > 0
        {
            let active = sections.remove(pos);
            sections.insert(0, active);
        }

        sections
    }

    fn build_global_section(&self, show_cmd_p: bool) -> HelpSection {
        let mut rows = Vec::new();
        let mut seen = Vec::new();
        for binding in &self.bindings {
            if binding.context.is_none() && !seen.contains(&binding.action) {
                seen.push(binding.action);
                let keys = self
                    .keys_for_with_cmd(None, binding.action, show_cmd_p)
                    .join(" / ");
                rows.push(HelpRow {
                    keys,
                    description: action_description(binding.action, None).to_string(),
                });
            }
        }
        HelpSection {
            title: "Global",
            is_active: false,
            rows,
        }
    }

    fn build_context_section(
        &self,
        title: &'static str,
        context: Option<KeyContext>,
        is_active: bool,
        filter_count: usize,
        show_cmd_p: bool,
    ) -> HelpSection {
        let mut rows = Vec::new();
        let mut seen_actions: Vec<Action> = Vec::new();
        let mut added_filter_range = false;
        let mut added_tab_range = false;

        for binding in &self.bindings {
            if binding.context != context {
                continue;
            }
            match binding.action {
                Action::SelectFilter(_) => {
                    if !added_filter_range && filter_count > 0 {
                        added_filter_range = true;
                        let max_n = filter_count.min(9);
                        let keys = if max_n == 1 {
                            "1".to_string()
                        } else {
                            format!("1-{max_n}")
                        };
                        rows.push(HelpRow {
                            keys,
                            description: "Switch to saved JQL filter".to_string(),
                        });
                    }
                }
                Action::SelectDetailTab(_) => {
                    if !added_tab_range {
                        added_tab_range = true;
                        rows.push(HelpRow {
                            keys: "1-4".to_string(),
                            description: "Jump to Overview / Comments / Attachments / Links tab"
                                .to_string(),
                        });
                    }
                }
                action => {
                    if !seen_actions.contains(&action) {
                        seen_actions.push(action);
                        let keys = self
                            .keys_for_with_cmd(context, action, show_cmd_p)
                            .join(" / ");
                        rows.push(HelpRow {
                            keys,
                            description: action_description(action, context).to_string(),
                        });
                    }
                }
            }
        }

        HelpSection {
            title,
            is_active,
            rows,
        }
    }

    /// Resolves a terminal [`KeyEvent`] against global (`context == None`) bindings only.
    #[must_use]
    pub fn resolve_global(&self, event: KeyEvent) -> Option<Action> {
        let chord = KeyChord::from_event(event);
        self.bindings
            .iter()
            .find(|b| b.context.is_none() && b.chord == chord)
            .map(|b| b.action)
    }

    /// Resolves a terminal [`KeyEvent`] in `context` to a logical [`Action`].
    #[must_use]
    pub fn resolve(&self, context: KeyContext, event: KeyEvent) -> Option<Action> {
        let chord = KeyChord::from_event(event);
        if let Some(binding) = self
            .bindings
            .iter()
            .find(|b| b.context == Some(context) && b.chord == chord)
        {
            return Some(binding.action);
        }
        self.bindings
            .iter()
            .find(|b| b.context.is_none() && b.chord == chord)
            .map(|b| b.action)
    }

    /// Finds the primary display key label bound to `action` in `context`.
    #[must_use]
    pub fn key_for(&self, context: KeyContext, action: Action) -> Option<String> {
        self.key_for_with_cmd(context, action, false)
    }

    /// Finds the primary display key label bound to `action` in `context`, formatting `Ctrl+P`
    /// as `Cmd+P` when `show_cmd_p` is `true`.
    #[must_use]
    pub fn key_for_with_cmd(
        &self,
        context: KeyContext,
        action: Action,
        show_cmd_p: bool,
    ) -> Option<String> {
        self.bindings
            .iter()
            .find(|b| b.context == Some(context) && b.action == action)
            .or_else(|| {
                self.bindings
                    .iter()
                    .find(|b| b.context.is_none() && b.action == action)
            })
            .map(|b| format_binding_label(b.chord, show_cmd_p))
    }

    /// Generates ordered footer hints directly from the active context's bindings.
    #[must_use]
    pub fn hints_for(&self, context: KeyContext, filter_count: usize) -> Vec<KeyHint> {
        self.hints_for_with_cmd(context, filter_count, false)
    }

    /// Generates ordered footer hints directly from the active context's bindings, displaying
    /// `Cmd+P` instead of `Ctrl+P` when `show_cmd_p` is `true`.
    #[must_use]
    pub fn hints_for_with_cmd(
        &self,
        context: KeyContext,
        filter_count: usize,
        show_cmd_p: bool,
    ) -> Vec<KeyHint> {
        let p_key = if show_cmd_p { "Cmd+P" } else { "Ctrl+P" };
        match context {
            KeyContext::List => {
                let nav = match (
                    self.key_for_with_cmd(context, Action::MoveDown, show_cmd_p),
                    self.key_for_with_cmd(context, Action::MoveUp, show_cmd_p),
                ) {
                    (Some(d), Some(u)) => format!("{d}/{u}"),
                    _ => "j/k".to_string(),
                };
                let open = self
                    .key_for_with_cmd(context, Action::OpenSelected, show_cmd_p)
                    .unwrap_or_else(|| "Enter".to_string());
                let mine = self
                    .key_for_with_cmd(context, Action::ToggleMine, show_cmd_p)
                    .unwrap_or_else(|| "m".to_string());
                let status = self
                    .key_for_with_cmd(context, Action::FilterStatus, show_cmd_p)
                    .unwrap_or_else(|| "s".to_string());
                let fuzzy = self
                    .key_for_with_cmd(context, Action::StartFuzzyFilter, show_cmd_p)
                    .unwrap_or_else(|| "/".to_string());
                let jql = self
                    .key_for_with_cmd(context, Action::StartJqlEdit, show_cmd_p)
                    .unwrap_or_else(|| "J".to_string());
                let refresh = self
                    .key_for_with_cmd(context, Action::Refresh, show_cmd_p)
                    .unwrap_or_else(|| "r".to_string());
                let transition = self
                    .key_for_with_cmd(context, Action::Transition, show_cmd_p)
                    .unwrap_or_else(|| "t".to_string());
                let comment = self
                    .key_for_with_cmd(context, Action::Comment, show_cmd_p)
                    .unwrap_or_else(|| "c".to_string());
                let palette = self
                    .key_for_with_cmd(context, Action::OpenPalette, show_cmd_p)
                    .unwrap_or_else(|| ":".to_string());
                let quit = self
                    .key_for_with_cmd(context, Action::Quit, show_cmd_p)
                    .unwrap_or_else(|| "q".to_string());
                let panels = match (
                    self.key_for_with_cmd(context, Action::PanelNarrower, show_cmd_p),
                    self.key_for_with_cmd(context, Action::PanelWider, show_cmd_p),
                    self.key_for_with_cmd(context, Action::PanelToggle, show_cmd_p),
                ) {
                    (Some(n), Some(w), Some(t)) => format!("{n}/{w}/{t}"),
                    _ => "</>/z".to_string(),
                };

                let mut hints = vec![
                    KeyHint {
                        keys: nav,
                        label: "navigate",
                    },
                    KeyHint {
                        keys: open,
                        label: "open detail",
                    },
                ];
                if filter_count > 1 {
                    let max_n = filter_count.min(9);
                    hints.push(KeyHint {
                        keys: format!("1-{max_n}"),
                        label: "filters",
                    });
                }
                hints.extend([
                    KeyHint {
                        keys: mine,
                        label: "mine",
                    },
                    KeyHint {
                        keys: fuzzy,
                        label: "fuzzy",
                    },
                    KeyHint {
                        keys: transition,
                        label: "transition",
                    },
                    KeyHint {
                        keys: comment,
                        label: "comment",
                    },
                    KeyHint {
                        keys: jql,
                        label: "JQL",
                    },
                    KeyHint {
                        keys: refresh,
                        label: "refresh",
                    },
                    KeyHint {
                        keys: palette,
                        label: "palette",
                    },
                    KeyHint {
                        keys: quit,
                        label: "quit",
                    },
                    KeyHint {
                        keys: status,
                        label: "status",
                    },
                    KeyHint {
                        keys: panels,
                        label: "panels",
                    },
                    KeyHint {
                        keys: self
                            .key_for_with_cmd(context, Action::ProfileSwitch, show_cmd_p)
                            .unwrap_or_else(|| "P".to_string()),
                        label: "profile",
                    },
                ]);
                hints
            }
            KeyContext::ListFilter => vec![
                KeyHint {
                    keys: "Type".to_string(),
                    label: "fuzzy filter",
                },
                KeyHint {
                    keys: "↑/↓".to_string(),
                    label: "select",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "apply",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "clear",
                },
                KeyHint {
                    keys: "←/→".to_string(),
                    label: "cursor",
                },
                KeyHint {
                    keys: "Alt+←/→".to_string(),
                    label: "word",
                },
                KeyHint {
                    keys: "Ctrl+U/K".to_string(),
                    label: "cut",
                },
            ],
            KeyContext::ListJql => vec![
                KeyHint {
                    keys: "Type".to_string(),
                    label: "edit JQL",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "run query",
                },
                KeyHint {
                    keys: "←/→".to_string(),
                    label: "cursor",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
                KeyHint {
                    keys: "Ctrl+U/K".to_string(),
                    label: "cut",
                },
                KeyHint {
                    keys: "Alt+←/→".to_string(),
                    label: "word",
                },
                KeyHint {
                    keys: "Home/End".to_string(),
                    label: "ends",
                },
            ],
            KeyContext::Detail => {
                let nav = match (
                    self.key_for_with_cmd(context, Action::MoveDown, show_cmd_p),
                    self.key_for_with_cmd(context, Action::MoveUp, show_cmd_p),
                ) {
                    (Some(d), Some(u)) => format!("{d}/{u}"),
                    _ => "j/k".to_string(),
                };
                let images = self
                    .key_for_with_cmd(context, Action::OpenImageViewer, show_cmd_p)
                    .unwrap_or_else(|| "i".to_string());
                let transition = self
                    .key_for_with_cmd(context, Action::Transition, show_cmd_p)
                    .unwrap_or_else(|| "t".to_string());
                let comment = self
                    .key_for_with_cmd(context, Action::Comment, show_cmd_p)
                    .unwrap_or_else(|| "c".to_string());
                let edit = self
                    .key_for_with_cmd(context, Action::EditField, show_cmd_p)
                    .unwrap_or_else(|| "e".to_string());
                let open = self
                    .key_for_with_cmd(context, Action::OpenBrowser, show_cmd_p)
                    .unwrap_or_else(|| "o".to_string());
                let copy = match (
                    self.key_for_with_cmd(context, Action::CopyKey, show_cmd_p),
                    self.key_for_with_cmd(context, Action::CopyUrl, show_cmd_p),
                ) {
                    (Some(k), Some(u)) => format!("{k}/{u}"),
                    _ => "y/Y".to_string(),
                };
                let refresh = self
                    .key_for_with_cmd(context, Action::Refresh, show_cmd_p)
                    .unwrap_or_else(|| "r".to_string());
                let back = self
                    .key_for_with_cmd(context, Action::Back, show_cmd_p)
                    .unwrap_or_else(|| "Esc".to_string());
                let links = self
                    .key_for_with_cmd(context, Action::OpenLink, show_cmd_p)
                    .unwrap_or_else(|| "f".to_string());
                let panels = match (
                    self.key_for_with_cmd(context, Action::PanelNarrower, show_cmd_p),
                    self.key_for_with_cmd(context, Action::PanelWider, show_cmd_p),
                    self.key_for_with_cmd(context, Action::PanelToggle, show_cmd_p),
                ) {
                    (Some(n), Some(w), Some(t)) => format!("{n}/{w}/{t}"),
                    _ => "</>/z".to_string(),
                };

                vec![
                    KeyHint {
                        keys: "1-4/Tab".to_string(),
                        label: "tabs",
                    },
                    KeyHint {
                        keys: nav,
                        label: "scroll",
                    },
                    KeyHint {
                        keys: images,
                        label: "images",
                    },
                    KeyHint {
                        keys: transition,
                        label: "transition",
                    },
                    KeyHint {
                        keys: comment,
                        label: "comment",
                    },
                    KeyHint {
                        keys: edit,
                        label: "edit",
                    },
                    KeyHint {
                        keys: open,
                        label: "open",
                    },
                    KeyHint {
                        keys: copy,
                        label: "copy",
                    },
                    KeyHint {
                        keys: refresh,
                        label: "refresh",
                    },
                    KeyHint {
                        keys: back,
                        label: "back",
                    },
                    KeyHint {
                        keys: links,
                        label: "links",
                    },
                    KeyHint {
                        keys: panels,
                        label: "panels",
                    },
                    KeyHint {
                        keys: self
                            .key_for_with_cmd(context, Action::ProfileSwitch, show_cmd_p)
                            .unwrap_or_else(|| "P".to_string()),
                        label: "profile",
                    },
                ]
            }
            KeyContext::ImageViewer => {
                let nav = match (
                    self.key_for_with_cmd(context, Action::PrevImage, show_cmd_p),
                    self.key_for_with_cmd(context, Action::NextImage, show_cmd_p),
                ) {
                    (Some(p), Some(n)) => format!("{p}/{n}"),
                    _ => "h/l".to_string(),
                };
                let zoom = match (
                    self.key_for_with_cmd(context, Action::ZoomIn, show_cmd_p),
                    self.key_for_with_cmd(context, Action::ZoomOut, show_cmd_p),
                ) {
                    (Some(zi), Some(zo)) => format!("{zi}/{zo}"),
                    _ => "+/-".to_string(),
                };
                let fit = self
                    .key_for_with_cmd(context, Action::ZoomFit, show_cmd_p)
                    .unwrap_or_else(|| "z".to_string());
                let open = self
                    .key_for_with_cmd(context, Action::OpenAttachment, show_cmd_p)
                    .unwrap_or_else(|| "o".to_string());
                let save = self
                    .key_for_with_cmd(context, Action::SaveAttachment, show_cmd_p)
                    .unwrap_or_else(|| "s".to_string());
                let back = self
                    .key_for_with_cmd(context, Action::Back, show_cmd_p)
                    .unwrap_or_else(|| "Esc".to_string());

                vec![
                    KeyHint {
                        keys: nav,
                        label: "prev/next",
                    },
                    KeyHint {
                        keys: zoom,
                        label: "zoom",
                    },
                    KeyHint {
                        keys: fit,
                        label: "fit",
                    },
                    KeyHint {
                        keys: open,
                        label: "open app",
                    },
                    KeyHint {
                        keys: save,
                        label: "save",
                    },
                    KeyHint {
                        keys: back,
                        label: "back",
                    },
                    KeyHint {
                        keys: self
                            .key_for_with_cmd(context, Action::ProfileSwitch, show_cmd_p)
                            .unwrap_or_else(|| "P".to_string()),
                        label: "profile",
                    },
                ]
            }
            KeyContext::Board => {
                let col_nav = match (
                    self.key_for_with_cmd(context, Action::PrevColumn, show_cmd_p),
                    self.key_for_with_cmd(context, Action::NextColumn, show_cmd_p),
                ) {
                    (Some(l), Some(r)) => format!("{l}/{r}"),
                    _ => "h/l".to_string(),
                };
                let card_nav = match (
                    self.key_for_with_cmd(context, Action::MoveDown, show_cmd_p),
                    self.key_for_with_cmd(context, Action::MoveUp, show_cmd_p),
                ) {
                    (Some(d), Some(u)) => format!("{d}/{u}"),
                    _ => "j/k".to_string(),
                };
                let move_card = match (
                    self.key_for_with_cmd(context, Action::MoveCardLeft, show_cmd_p),
                    self.key_for_with_cmd(context, Action::MoveCardRight, show_cmd_p),
                ) {
                    (Some(l), Some(r)) => format!("{l}/{r}"),
                    _ => "H/L".to_string(),
                };
                let open = self
                    .key_for_with_cmd(context, Action::OpenSelected, show_cmd_p)
                    .unwrap_or_else(|| "Enter".to_string());
                let list = self
                    .key_for_with_cmd(context, Action::SwitchToList, show_cmd_p)
                    .unwrap_or_else(|| "v".to_string());
                let fuzzy = self
                    .key_for_with_cmd(context, Action::StartFuzzyFilter, show_cmd_p)
                    .unwrap_or_else(|| "/".to_string());
                let who = self
                    .key_for_with_cmd(context, Action::CycleAssigneeFilter, show_cmd_p)
                    .unwrap_or_else(|| "w".to_string());
                let pick = self
                    .key_for_with_cmd(context, Action::PickBoard, show_cmd_p)
                    .unwrap_or_else(|| "b".to_string());
                let refresh = self
                    .key_for_with_cmd(context, Action::Refresh, show_cmd_p)
                    .unwrap_or_else(|| "r".to_string());

                vec![
                    KeyHint {
                        keys: col_nav,
                        label: "column",
                    },
                    KeyHint {
                        keys: card_nav,
                        label: "card",
                    },
                    KeyHint {
                        keys: move_card,
                        label: "move card",
                    },
                    KeyHint {
                        keys: open,
                        label: "open",
                    },
                    KeyHint {
                        keys: list,
                        label: "list view",
                    },
                    KeyHint {
                        keys: fuzzy,
                        label: "fuzzy",
                    },
                    KeyHint {
                        keys: who,
                        label: "assignee",
                    },
                    KeyHint {
                        keys: pick,
                        label: "board",
                    },
                    KeyHint {
                        keys: refresh,
                        label: "refresh",
                    },
                    KeyHint {
                        keys: self
                            .key_for_with_cmd(context, Action::ProfileSwitch, show_cmd_p)
                            .unwrap_or_else(|| "P".to_string()),
                        label: "profile",
                    },
                ]
            }
            KeyContext::BoardFilter => vec![
                KeyHint {
                    keys: "Type".to_string(),
                    label: "fuzzy filter",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "apply",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "clear",
                },
                KeyHint {
                    keys: "←/→".to_string(),
                    label: "cursor",
                },
                KeyHint {
                    keys: "Alt+←/→".to_string(),
                    label: "word",
                },
                KeyHint {
                    keys: "Ctrl+U/K".to_string(),
                    label: "cut",
                },
            ],
            KeyContext::BoardPicker => vec![
                KeyHint {
                    keys: "Type".to_string(),
                    label: "fuzzy board",
                },
                KeyHint {
                    keys: "↑/↓".to_string(),
                    label: "select",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "open",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::LinkPicker => vec![
                KeyHint {
                    keys: "Type".to_string(),
                    label: "fuzzy filter",
                },
                KeyHint {
                    keys: "↑/↓".to_string(),
                    label: "select",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "open",
                },
                KeyHint {
                    keys: "Ctrl+Y".to_string(),
                    label: "copy URL",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "close",
                },
            ],
            KeyContext::StatusPicker => vec![
                KeyHint {
                    keys: "Type".to_string(),
                    label: "fuzzy",
                },
                KeyHint {
                    keys: "↑/↓".to_string(),
                    label: "move",
                },
                KeyHint {
                    keys: "Space".to_string(),
                    label: "toggle",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "apply",
                },
                KeyHint {
                    keys: "Ctrl+X".to_string(),
                    label: "clear all",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::ProfilePicker => vec![
                KeyHint {
                    keys: "j/k".to_string(),
                    label: "move",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "switch",
                },
                KeyHint {
                    keys: "d".to_string(),
                    label: "default",
                },
                KeyHint {
                    keys: "a".to_string(),
                    label: "add profile",
                },
                KeyHint {
                    keys: "/".to_string(),
                    label: "filter",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "close",
                },
            ],
            KeyContext::AddProfileForm => vec![
                KeyHint {
                    keys: "Tab".to_string(),
                    label: "next",
                },
                KeyHint {
                    keys: "Space".to_string(),
                    label: "toggle",
                },
                KeyHint {
                    keys: "Ctrl+T".to_string(),
                    label: "test",
                },
                KeyHint {
                    keys: "Ctrl+S".to_string(),
                    label: "save",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "back",
                },
            ],
            KeyContext::TransitionPicker => vec![
                KeyHint {
                    keys: "Type".to_string(),
                    label: "fuzzy filter",
                },
                KeyHint {
                    keys: "↑/↓".to_string(),
                    label: "move",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "select",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::TransitionForm => vec![
                KeyHint {
                    keys: "j/k".to_string(),
                    label: "move",
                },
                KeyHint {
                    keys: "Space".to_string(),
                    label: "toggle",
                },
                KeyHint {
                    keys: "Tab".to_string(),
                    label: "next field",
                },
                KeyHint {
                    keys: "Ctrl+S".to_string(),
                    label: "apply",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::EditFieldPicker => vec![
                KeyHint {
                    keys: "Type".to_string(),
                    label: "fuzzy field",
                },
                KeyHint {
                    keys: "↑/↓".to_string(),
                    label: "move",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "edit",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::EditFieldForm => vec![
                KeyHint {
                    keys: "j/k".to_string(),
                    label: "move",
                },
                KeyHint {
                    keys: "Space".to_string(),
                    label: "select",
                },
                KeyHint {
                    keys: "/".to_string(),
                    label: "filter/tag",
                },
                KeyHint {
                    keys: "Ctrl+S".to_string(),
                    label: "save",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::CreateProject => vec![
                KeyHint {
                    keys: "Type".to_string(),
                    label: "project key",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "load types",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::CreateIssueType => vec![
                KeyHint {
                    keys: "Type".to_string(),
                    label: "fuzzy filter",
                },
                KeyHint {
                    keys: "↑/↓".to_string(),
                    label: "move",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "select",
                },
                KeyHint {
                    keys: "Tab".to_string(),
                    label: "project",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::CreateForm => vec![
                KeyHint {
                    keys: "Tab".to_string(),
                    label: "next field",
                },
                KeyHint {
                    keys: "Ctrl+E".to_string(),
                    label: "composer",
                },
                KeyHint {
                    keys: "Ctrl+S".to_string(),
                    label: "create",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "back",
                },
            ],
            KeyContext::Composer => vec![
                KeyHint {
                    keys: "@".to_string(),
                    label: "mention",
                },
                KeyHint {
                    keys: "Ctrl+V".to_string(),
                    label: "paste img",
                },
                KeyHint {
                    keys: "Ctrl+E".to_string(),
                    label: "$EDITOR",
                },
                KeyHint {
                    keys: p_key.to_string(),
                    label: "preview",
                },
                KeyHint {
                    keys: "Ctrl+S".to_string(),
                    label: "post",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::UploadAttachment => vec![
                KeyHint {
                    keys: "Type".to_string(),
                    label: "file path",
                },
                KeyHint {
                    keys: "Tab".to_string(),
                    label: "complete",
                },
                KeyHint {
                    keys: "↑/↓".to_string(),
                    label: "select",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "upload",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::ComposerMention => vec![
                KeyHint {
                    keys: "↑/↓".to_string(),
                    label: "mention",
                },
                KeyHint {
                    keys: "Enter/Tab".to_string(),
                    label: "insert",
                },
                KeyHint {
                    keys: "Ctrl+E".to_string(),
                    label: "$EDITOR",
                },
                KeyHint {
                    keys: p_key.to_string(),
                    label: "preview",
                },
                KeyHint {
                    keys: "Ctrl+S".to_string(),
                    label: "post",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "dismiss",
                },
            ],
            KeyContext::Confirm => vec![
                KeyHint {
                    keys: "y/Enter".to_string(),
                    label: "confirm",
                },
                KeyHint {
                    keys: "n/Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::Palette => vec![
                KeyHint {
                    keys: "↑/↓".to_string(),
                    label: "select",
                },
                KeyHint {
                    keys: "Enter".to_string(),
                    label: "execute",
                },
                KeyHint {
                    keys: "Tab".to_string(),
                    label: "autocomplete",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "close palette",
                },
            ],
            KeyContext::Help => vec![
                KeyHint {
                    keys: "j/k".to_string(),
                    label: "scroll",
                },
                KeyHint {
                    keys: "Ctrl+D/U".to_string(),
                    label: "page",
                },
                KeyHint {
                    keys: "g/G".to_string(),
                    label: "top/bottom",
                },
                KeyHint {
                    keys: "Esc/?".to_string(),
                    label: "close help",
                },
            ],
        }
    }
}

fn format_binding_label(chord: KeyChord, show_cmd_p: bool) -> String {
    if show_cmd_p && chord == KeyChord::ctrl('p') {
        "Cmd+P".to_string()
    } else {
        chord.display_label()
    }
}

fn parse_scoped_key(raw: &str) -> Result<(Option<Option<KeyContext>>, &str), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty key binding".to_string());
    }
    if let Some((prefix, rest)) = trimmed.split_once('.')
        && !prefix.is_empty()
        && !rest.is_empty()
    {
        let scope = match prefix.trim().to_ascii_lowercase().as_str() {
            "global" | "all" => None,
            "list" => Some(KeyContext::List),
            "detail" => Some(KeyContext::Detail),
            "board" | "kanban" => Some(KeyContext::Board),
            "image" | "image_viewer" | "viewer" => Some(KeyContext::ImageViewer),
            other => {
                return Err(format!(
                    "unknown keymap scope \"{other}\" (expected global, list, detail, board, or image_viewer)"
                ));
            }
        };
        return Ok((Some(scope), rest));
    }
    Ok((None, trimmed))
}

fn default_scopes_for_action(action: Action) -> Vec<Option<KeyContext>> {
    match action {
        Action::Quit => vec![Some(KeyContext::List)],
        Action::Back | Action::OpenPalette | Action::ToggleHelp | Action::ProfileSwitch => vec![
            Some(KeyContext::List),
            Some(KeyContext::Detail),
            Some(KeyContext::Board),
            Some(KeyContext::ImageViewer),
        ],
        Action::MoveDown
        | Action::MoveUp
        | Action::JumpTop
        | Action::JumpBottom
        | Action::OpenSelected
        | Action::Refresh
        | Action::OpenBrowser
        | Action::CopyKey
        | Action::CopyUrl
        | Action::Transition
        | Action::EditField
        | Action::Assign
        | Action::EditPriority
        | Action::NewIssue
        | Action::Comment => vec![
            Some(KeyContext::List),
            Some(KeyContext::Detail),
            Some(KeyContext::Board),
        ],
        Action::PageDown
        | Action::PageUp
        | Action::EditLabels
        | Action::OpenBoard
        | Action::PanelWider
        | Action::PanelNarrower
        | Action::PanelReset
        | Action::PanelToggle => {
            vec![Some(KeyContext::List), Some(KeyContext::Detail)]
        }
        Action::SelectFilter(_)
        | Action::ToggleMine
        | Action::FilterStatus
        | Action::StartJqlEdit => {
            vec![Some(KeyContext::List)]
        }
        Action::StartFuzzyFilter => vec![Some(KeyContext::List), Some(KeyContext::Board)],
        Action::SwitchToList
        | Action::PickBoard
        | Action::PrevColumn
        | Action::NextColumn
        | Action::MoveCardLeft
        | Action::MoveCardRight
        | Action::CycleAssigneeFilter => vec![Some(KeyContext::Board)],
        Action::SelectDetailTab(_)
        | Action::NextTab
        | Action::PrevTab
        | Action::OpenLink
        | Action::OpenImageViewer
        | Action::UploadAttachment
        | Action::NewSubtask
        | Action::EditComment
        | Action::DeleteComment => vec![Some(KeyContext::Detail)],
        Action::SaveAttachment => vec![Some(KeyContext::Detail), Some(KeyContext::ImageViewer)],
        Action::OpenAttachment
        | Action::PrevImage
        | Action::NextImage
        | Action::ZoomIn
        | Action::ZoomOut
        | Action::ZoomFit => vec![Some(KeyContext::ImageViewer)],
    }
}

fn action_description(action: Action, context: Option<KeyContext>) -> &'static str {
    match (action, context) {
        (Action::Quit, None) => "Force quit application",
        (Action::Quit, _) => "Quit application (from root list)",
        (Action::Back, Some(KeyContext::List)) => "Clear quick fuzzy filter",
        (Action::Back, _) => "Pop screen / go back",
        (Action::MoveDown, Some(KeyContext::Detail)) => "Scroll down / next item",
        (Action::MoveDown, _) => "Move selection down",
        (Action::MoveUp, Some(KeyContext::Detail)) => "Scroll up / previous item",
        (Action::MoveUp, _) => "Move selection up",
        (Action::PageDown, _) => "Scroll half-page down",
        (Action::PageUp, _) => "Scroll half-page up",
        (Action::JumpTop, _) => "Jump to top",
        (Action::JumpBottom, _) => "Jump to bottom",
        (Action::OpenSelected, Some(KeyContext::Detail)) => {
            "Open selected link, attachment, or inline image"
        }
        (Action::OpenSelected, _) => "Open selected issue detail",
        (Action::SelectFilter(_), _) => "Switch saved JQL filter",
        (Action::ToggleMine, _) => "Toggle \"Mine · all statuses\" quick filter",
        (Action::FilterStatus, _) => "Filter issue list by workflow status",
        (Action::SelectDetailTab(_), _) => "Switch detail tab",
        (Action::NextTab, _) => "Next detail tab",
        (Action::PrevTab, _) => "Previous detail tab",
        (Action::StartFuzzyFilter, _) => "Start local `/` quick fuzzy filter",
        (Action::StartJqlEdit, _) => "Edit JQL query bar",
        (Action::Refresh, _) => "Reload active view from Jira",
        (Action::OpenBrowser, Some(KeyContext::Detail)) => {
            "Open issue in browser (or attachment in OS app)"
        }
        (Action::OpenBrowser, _) => "Open issue in system web browser",
        (Action::OpenLink, _) => "Open link from description or comments",
        (Action::CopyKey, _) => "Copy issue key to clipboard",
        (Action::CopyUrl, _) => "Copy issue URL to clipboard",
        (Action::OpenImageViewer, _) => "Open full-screen image viewer",
        (Action::SaveAttachment, _) => "Save attachment to Downloads",
        (Action::OpenAttachment, _) => "Open attachment in OS default app",
        (Action::UploadAttachment, _) => "Upload local file attachment (Attachments tab)",
        (Action::PrevImage, _) => "Previous image in gallery",
        (Action::NextImage, _) => "Next image in gallery",
        (Action::ZoomIn, _) => "Zoom in",
        (Action::ZoomOut, _) => "Zoom out",
        (Action::ZoomFit, _) => "Toggle Fit / 100% zoom",
        (Action::OpenPalette, _) => "Open command palette",
        (Action::Transition, _) => "Transition issue workflow status",
        (Action::EditField, Some(KeyContext::Detail)) => {
            "Edit issue field (or own comment on Comments tab)"
        }
        (Action::EditField, _) => "Edit issue field (fuzzy field picker)",
        (Action::Assign, _) => "Assign issue (`me` or user search)",
        (Action::EditPriority, _) => "Edit issue priority",
        (Action::EditLabels, _) => "Edit issue labels",
        (Action::NewIssue, _) => "Create a new Jira issue",
        (Action::NewSubtask, _) => "Create a new sub-task of current issue",
        (Action::Comment, _) => "Write new comment (inline or $EDITOR)",
        (Action::EditComment, _) => "Edit your latest comment (Comments tab)",
        (Action::DeleteComment, _) => "Delete your latest comment (Comments tab)",
        (Action::ToggleHelp, _) => "Toggle this keyboard help overlay",
        (Action::OpenBoard, _) => "Open Kanban board view",
        (Action::SwitchToList, _) => "Return to issue list view",
        (Action::PickBoard, _) => "Switch Jira Agile board",
        (Action::PrevColumn, _) => "Focus previous column",
        (Action::NextColumn, _) => "Focus next column",
        (Action::MoveCardLeft, _) => "Move card left (transition to previous column)",
        (Action::MoveCardRight, _) => "Move card right (transition to next column)",
        (Action::CycleAssigneeFilter, _) => "Cycle quick assignee filter (Who:)",
        (Action::PanelWider, _) => "Widen left panel (+5%)",
        (Action::PanelNarrower, _) => "Narrow left panel (-5%)",
        (Action::PanelReset, _) => "Reset panel split ratio to default",
        (Action::PanelToggle, Some(KeyContext::List)) => "Hide/show preview panel",
        (Action::PanelToggle, Some(KeyContext::Detail)) => "Hide/show right sidebar (Overview)",
        (Action::PanelToggle, _) => "Hide/show right panel",
        (Action::ProfileSwitch, _) => "Switch Jira profile",
    }
}

fn parse_action_name(raw: &str) -> Option<Action> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "quit" => Some(Action::Quit),
        "back" => Some(Action::Back),
        "move_down" | "down" => Some(Action::MoveDown),
        "move_up" | "up" => Some(Action::MoveUp),
        "page_down" => Some(Action::PageDown),
        "page_up" => Some(Action::PageUp),
        "jump_top" | "top" => Some(Action::JumpTop),
        "jump_bottom" | "bottom" => Some(Action::JumpBottom),
        "open" | "open_selected" => Some(Action::OpenSelected),
        "next_tab" => Some(Action::NextTab),
        "prev_tab" => Some(Action::PrevTab),
        "fuzzy" | "filter" => Some(Action::StartFuzzyFilter),
        "toggle_mine" | "toggle-mine" | "mine" => Some(Action::ToggleMine),
        "filter_status" | "filter-status" | "status_filter" | "status-filter" | "status" => {
            Some(Action::FilterStatus)
        }
        "jql" => Some(Action::StartJqlEdit),
        "refresh" => Some(Action::Refresh),
        "browser" | "open_browser" => Some(Action::OpenBrowser),
        "open_link" | "open-link" | "link" | "links" => Some(Action::OpenLink),
        "copy_key" => Some(Action::CopyKey),
        "copy_url" => Some(Action::CopyUrl),
        "images" | "image_viewer" => Some(Action::OpenImageViewer),
        "save_attachment" | "save" => Some(Action::SaveAttachment),
        "open_attachment" => Some(Action::OpenAttachment),
        "upload" | "upload_attachment" | "upload-attachment" | "attach" => {
            Some(Action::UploadAttachment)
        }
        "prev_image" => Some(Action::PrevImage),
        "next_image" => Some(Action::NextImage),
        "zoom_in" => Some(Action::ZoomIn),
        "zoom_out" => Some(Action::ZoomOut),
        "zoom_fit" => Some(Action::ZoomFit),
        "palette" => Some(Action::OpenPalette),
        "transition" | "move" => Some(Action::Transition),
        "edit" | "edit_field" | "edit-field" => Some(Action::EditField),
        "assign" | "assignee" => Some(Action::Assign),
        "priority" | "edit_priority" | "edit-priority" => Some(Action::EditPriority),
        "label" | "labels" | "edit_labels" | "edit-labels" => Some(Action::EditLabels),
        "new" | "new_issue" | "new-issue" | "create" | "create_issue" | "create-issue" => {
            Some(Action::NewIssue)
        }
        "subtask" | "new_subtask" | "new-subtask" | "create_subtask" | "create-subtask" => {
            Some(Action::NewSubtask)
        }
        "comment" => Some(Action::Comment),
        "edit_comment" => Some(Action::EditComment),
        "delete_comment" => Some(Action::DeleteComment),
        "help" => Some(Action::ToggleHelp),
        "board" | "open_board" | "open-board" | "kanban" => Some(Action::OpenBoard),
        "list" | "switch_to_list" | "switch-to-list" => Some(Action::SwitchToList),
        "pick_board" | "pick-board" | "switch_board" => Some(Action::PickBoard),
        "prev_column" | "prev-column" => Some(Action::PrevColumn),
        "next_column" | "next-column" => Some(Action::NextColumn),
        "move_card_left" | "move-card-left" => Some(Action::MoveCardLeft),
        "move_card_right" | "move-card-right" => Some(Action::MoveCardRight),
        "cycle_assignee" | "who" => Some(Action::CycleAssigneeFilter),
        "panel_wider" | "panel-wider" | "panels_wider" | "panels-wider" | "widen_panel"
        | "widen-panel" => Some(Action::PanelWider),
        "panel_narrower" | "panel-narrower" | "panels_narrower" | "panels-narrower"
        | "narrow_panel" | "narrow-panel" => Some(Action::PanelNarrower),
        "panel_reset" | "panel-reset" | "panels_reset" | "panels-reset" | "reset_panels"
        | "reset-panels" => Some(Action::PanelReset),
        "panel_toggle" | "panel-toggle" | "panels_toggle" | "panels-toggle" | "toggle_panel"
        | "toggle-panel" | "toggle_panels" | "toggle-panels" => Some(Action::PanelToggle),
        "profile_switch" | "profile-switch" | "switch_profile" | "switch-profile" | "profile" => {
            Some(Action::ProfileSwitch)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_default_list_bindings() {
        let km = Keymap::default();
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)
            ),
            Some(Action::MoveDown)
        );
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT)
            ),
            Some(Action::StartJqlEdit)
        );
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE)
            ),
            Some(Action::SelectFilter(2))
        );
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)
            ),
            Some(Action::OpenPalette)
        );
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)
            ),
            Some(Action::ToggleMine)
        );
    }

    #[test]
    fn applies_config_overrides_and_generates_footer_hints() {
        let mut overrides = BTreeMap::new();
        overrides.insert("ctrl+k".to_string(), "palette".to_string());
        overrides.insert("n".to_string(), "refresh".to_string());

        let km = Keymap::from_config_overrides(&overrides);
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL)
            ),
            Some(Action::OpenPalette)
        );
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)
            ),
            Some(Action::Refresh)
        );

        let hints = km.hints_for(KeyContext::List, 5);
        assert!(
            hints
                .iter()
                .any(|h| h.keys == "1-5" && h.label == "filters")
        );
        assert!(hints.iter().any(|h| h.keys == "/" && h.label == "fuzzy"));
    }

    #[test]
    fn validates_scoped_and_invalid_keymap_overrides_and_generates_help_sections() {
        let mut overrides = BTreeMap::new();
        overrides.insert("ctrl+k".to_string(), "palette".to_string());
        overrides.insert("detail.x".to_string(), "open_browser".to_string());
        overrides.insert("global.ctrl+q".to_string(), "quit".to_string());
        overrides.insert("ctrl+".to_string(), "refresh".to_string());
        overrides.insert("list.z".to_string(), "unknown_action".to_string());
        overrides.insert("bogus.a".to_string(), "refresh".to_string());

        let (km, errors) = Keymap::from_config_overrides_checked(&overrides);
        assert_eq!(errors.len(), 3);
        assert!(errors.iter().any(|e| e.raw_key == "ctrl+"));
        assert!(errors.iter().any(|e| e.raw_action == "unknown_action"));
        assert!(errors.iter().any(|e| e.raw_key == "bogus.a"));

        // Unscoped override applies to all relevant contexts and leads `key_for` / hints / help.
        assert_eq!(
            km.resolve(
                KeyContext::Detail,
                KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL)
            ),
            Some(Action::OpenPalette)
        );
        assert_eq!(
            km.key_for(KeyContext::List, Action::OpenPalette).as_deref(),
            Some("Ctrl+K")
        );
        assert_eq!(
            km.resolve(
                KeyContext::Detail,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)
            ),
            Some(Action::OpenBrowser)
        );
        assert_eq!(
            km.resolve(
                KeyContext::ImageViewer,
                KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL)
            ),
            Some(Action::Quit)
        );

        let sections = km.help_sections(KeyContext::Detail, 4);
        assert_eq!(sections[0].title, "Issue Detail");
        assert!(sections[0].is_active);
        assert!(
            sections[0]
                .rows
                .iter()
                .any(|r| r.keys.contains("Ctrl+K") && r.description.contains("palette"))
        );
    }

    #[test]
    fn toggle_mine_override_updates_resolve_hints_and_help() {
        let mut overrides = BTreeMap::new();
        overrides.insert("list.M".to_string(), "toggle_mine".to_string());
        let (km, errors) = Keymap::from_config_overrides_checked(&overrides);
        assert!(errors.is_empty());

        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('M'), KeyModifiers::SHIFT)
            ),
            Some(Action::ToggleMine)
        );
        assert_eq!(
            km.key_for(KeyContext::List, Action::ToggleMine).as_deref(),
            Some("M")
        );

        let hints = km.hints_for(KeyContext::List, 3);
        assert!(hints.iter().any(|h| h.keys == "M" && h.label == "mine"));

        let sections = km.help_sections(KeyContext::List, 3);
        assert!(
            sections[0].rows.iter().any(|r| {
                r.keys.contains('M') && r.description.contains("Mine · all statuses")
            })
        );
    }

    #[test]
    fn parses_cmd_command_super_and_keeps_meta_as_alt() {
        assert_eq!(KeyChord::parse("cmd+p"), Some(KeyChord::super_key('p')));
        assert_eq!(KeyChord::parse("command+p"), Some(KeyChord::super_key('p')));
        assert_eq!(KeyChord::parse("super+p"), Some(KeyChord::super_key('p')));
        assert_eq!(KeyChord::parse("CMD+K"), Some(KeyChord::super_key('k')));
        assert_eq!(
            KeyChord::parse("cmd+shift+p"),
            Some(KeyChord::super_key('p'))
        );
        assert_eq!(
            KeyChord::parse("cmd+enter"),
            Some(KeyChord {
                code: KeyCode::Enter,
                modifiers: KeyModifiers::SUPER,
            })
        );
        assert_eq!(
            KeyChord::parse("meta+p"),
            Some(KeyChord {
                code: KeyCode::Char('p'),
                modifiers: KeyModifiers::ALT,
            })
        );
        assert_eq!(
            KeyChord::parse("alt+enter"),
            Some(KeyChord {
                code: KeyCode::Enter,
                modifiers: KeyModifiers::ALT,
            })
        );

        let super_p = KeyChord::super_key('p');
        assert_eq!(super_p.display_label_with_cmd(true), "Cmd+P");
        assert_eq!(super_p.display_label_with_cmd(false), "Super+P");
        assert_eq!(
            KeyChord {
                code: KeyCode::Enter,
                modifiers: KeyModifiers::SUPER,
            }
            .display_label_with_cmd(true),
            "Cmd+Enter"
        );
        assert_eq!(
            KeyChord {
                code: KeyCode::Enter,
                modifiers: KeyModifiers::SUPER,
            }
            .display_label_with_cmd(false),
            "Super+Enter"
        );
        if cfg!(target_os = "macos") {
            assert_eq!(super_p.display_label(), "Cmd+P");
        } else {
            assert_eq!(super_p.display_label(), "Super+P");
        }
    }

    #[test]
    fn disambiguated_keys_resolve_identically() {
        let km = Keymap::default();

        // Shift+Tab arrives with KeyModifiers::SHIFT in both legacy ESC [ Z and Kitty CSI 9 ; 2 u.
        assert_eq!(
            km.resolve(
                KeyContext::Detail,
                KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)
            ),
            Some(Action::PrevTab)
        );
        assert_eq!(
            km.resolve(
                KeyContext::Detail,
                KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
            ),
            Some(Action::NextTab)
        );
        assert_eq!(
            km.resolve(
                KeyContext::Detail,
                KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
            ),
            Some(Action::Back)
        );
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
            ),
            Some(Action::OpenSelected)
        );

        // Shifted symbols work whether SHIFT is present or stripped by the terminal.
        for (ctx, ch, expected) in [
            (KeyContext::List, '?', Action::ToggleHelp),
            (KeyContext::List, ':', Action::OpenPalette),
            (KeyContext::List, 'G', Action::JumpBottom),
            (KeyContext::List, 'J', Action::StartJqlEdit),
            (KeyContext::ImageViewer, '+', Action::ZoomIn),
        ] {
            assert_eq!(
                km.resolve(ctx, KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
                Some(expected)
            );
            assert_eq!(
                km.resolve(ctx, KeyEvent::new(KeyCode::Char(ch), KeyModifiers::SHIFT)),
                Some(expected)
            );
        }

        // Config overrides with cmd+/command+/super+ bind cleanly and resolve SUPER events.
        let mut overrides = BTreeMap::new();
        overrides.insert("cmd+k".to_string(), "palette".to_string());
        overrides.insert("command+r".to_string(), "refresh".to_string());
        overrides.insert("super+b".to_string(), "board".to_string());
        let (custom, errors) = Keymap::from_config_overrides_checked(&overrides);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            custom.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('k'), KeyModifiers::SUPER)
            ),
            Some(Action::OpenPalette)
        );
        assert_eq!(
            custom.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('r'), KeyModifiers::SUPER)
            ),
            Some(Action::Refresh)
        );
        assert_eq!(
            custom.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('b'), KeyModifiers::SUPER)
            ),
            Some(Action::OpenBoard)
        );
    }

    #[test]
    fn normalize_key_event_maps_cmd_p_to_ctrl_p_only() {
        let cmd_p = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::SUPER);
        let norm = normalize_key_event(cmd_p);
        assert_eq!(norm.code, KeyCode::Char('p'));
        assert_eq!(norm.modifiers, KeyModifiers::CONTROL);

        let cmd_shift_p = KeyEvent::new(
            KeyCode::Char('P'),
            KeyModifiers::SUPER | KeyModifiers::SHIFT,
        );
        let norm_shift = normalize_key_event(cmd_shift_p);
        assert_eq!(norm_shift.code, KeyCode::Char('p'));
        assert_eq!(norm_shift.modifiers, KeyModifiers::CONTROL);

        // Other Cmd chords stay untouched so unbound Cmd+<letter> is ignored.
        let cmd_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::SUPER);
        assert_eq!(normalize_key_event(cmd_a), cmd_a);

        // Cmd+Alt+P is not mapped to plain Ctrl+P.
        let cmd_alt_p = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::SUPER | KeyModifiers::ALT);
        assert_eq!(normalize_key_event(cmd_alt_p), cmd_alt_p);
    }

    #[test]
    fn cmd_p_hints_and_help_toggle_deterministically() {
        let km = Keymap::default();

        let composer_ctrl = km.hints_for_with_cmd(KeyContext::Composer, 3, false);
        assert!(
            composer_ctrl
                .iter()
                .any(|h| h.keys == "Ctrl+P" && h.label == "preview")
        );
        assert!(!composer_ctrl.iter().any(|h| h.keys == "Cmd+P"));

        let composer_cmd = km.hints_for_with_cmd(KeyContext::Composer, 3, true);
        assert!(
            composer_cmd
                .iter()
                .any(|h| h.keys == "Cmd+P" && h.label == "preview")
        );
        assert!(!composer_cmd.iter().any(|h| h.keys == "Ctrl+P"));

        let mention_cmd = km.hints_for_with_cmd(KeyContext::ComposerMention, 3, true);
        assert!(
            mention_cmd
                .iter()
                .any(|h| h.keys == "Cmd+P" && h.label == "preview")
        );

        let help_ctrl = km.help_sections_with_cmd(KeyContext::List, 3, false);
        assert!(
            help_ctrl[0]
                .rows
                .iter()
                .any(|r| r.keys == ": / Ctrl+P" && r.description.contains("palette"))
        );
        assert!(
            help_ctrl
                .iter()
                .any(|s| s.title == "Command Palette (: / Ctrl+P)")
        );
        assert!(
            help_ctrl
                .iter()
                .find(|s| s.title == "Modals & Editing")
                .is_some_and(|s| s.rows.iter().any(|r| r.keys == "Ctrl+P"))
        );

        let help_cmd = km.help_sections_with_cmd(KeyContext::List, 3, true);
        assert!(
            help_cmd[0]
                .rows
                .iter()
                .any(|r| r.keys == ": / Cmd+P" && r.description.contains("palette"))
        );
        assert!(
            help_cmd
                .iter()
                .any(|s| s.title == "Command Palette (: / Cmd+P)")
        );
        assert!(
            help_cmd
                .iter()
                .find(|s| s.title == "Modals & Editing")
                .is_some_and(|s| s.rows.iter().any(|r| r.keys == "Cmd+P"))
        );
    }

    #[test]
    fn panel_resize_bindings_resolve_override_and_preserve_image_viewer_keys() {
        let km = Keymap::default();
        for ctx in [KeyContext::List, KeyContext::Detail] {
            assert_eq!(
                km.resolve(ctx, KeyEvent::new(KeyCode::Char('>'), KeyModifiers::SHIFT)),
                Some(Action::PanelWider)
            );
            assert_eq!(
                km.resolve(ctx, KeyEvent::new(KeyCode::Char('<'), KeyModifiers::SHIFT)),
                Some(Action::PanelNarrower)
            );
            assert_eq!(
                km.resolve(ctx, KeyEvent::new(KeyCode::Char('='), KeyModifiers::NONE)),
                Some(Action::PanelReset)
            );
            assert_eq!(
                km.resolve(ctx, KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)),
                Some(Action::PanelToggle)
            );
        }

        // ImageViewer retains `=` -> ZoomIn and `z` -> ZoomFit.
        assert_eq!(
            km.resolve(
                KeyContext::ImageViewer,
                KeyEvent::new(KeyCode::Char('='), KeyModifiers::NONE)
            ),
            Some(Action::ZoomIn)
        );
        assert_eq!(
            km.resolve(
                KeyContext::ImageViewer,
                KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)
            ),
            Some(Action::ZoomFit)
        );

        let mut overrides = BTreeMap::new();
        overrides.insert("list.]".to_string(), "panel_wider".to_string());
        overrides.insert("list.[".to_string(), "panel_narrower".to_string());
        overrides.insert("detail.0".to_string(), "panel_reset".to_string());
        overrides.insert("Z".to_string(), "panel_toggle".to_string());

        let (custom, errors) = Keymap::from_config_overrides_checked(&overrides);
        assert!(errors.is_empty());
        assert_eq!(
            custom.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE)
            ),
            Some(Action::PanelWider)
        );
        assert_eq!(
            custom.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('['), KeyModifiers::NONE)
            ),
            Some(Action::PanelNarrower)
        );
        assert_eq!(
            custom.resolve(
                KeyContext::Detail,
                KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE)
            ),
            Some(Action::PanelReset)
        );
        assert_eq!(
            custom.resolve(
                KeyContext::Detail,
                KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::SHIFT)
            ),
            Some(Action::PanelToggle)
        );

        let list_hints = custom.hints_for(KeyContext::List, 3);
        assert!(
            list_hints
                .iter()
                .any(|h| h.keys == "[/]/Z" && h.label == "panels")
        );
    }

    #[test]
    fn normalize_key_event_maps_us_shifted_symbols_and_letters_without_alternate_keys() {
        let pairs = [
            ('`', '~'),
            ('1', '!'),
            ('2', '@'),
            ('3', '#'),
            ('4', '$'),
            ('5', '%'),
            ('6', '^'),
            ('7', '&'),
            ('8', '*'),
            ('9', '('),
            ('0', ')'),
            ('-', '_'),
            ('=', '+'),
            ('[', '{'),
            (']', '}'),
            ('\\', '|'),
            (';', ':'),
            ('\'', '"'),
            (',', '<'),
            ('.', '>'),
            ('/', '?'),
            ('g', 'G'),
            ('j', 'J'),
            ('h', 'H'),
            ('l', 'L'),
        ];

        for (base, shifted) in pairs {
            // Shift + base key without alternate keycode -> shifted char with SHIFT cleared.
            let norm = normalize_key_event(KeyEvent::new(KeyCode::Char(base), KeyModifiers::SHIFT));
            assert_eq!(norm.code, KeyCode::Char(shifted));
            assert_eq!(norm.modifiers, KeyModifiers::NONE);

            // Already-shifted char with or without SHIFT stays idempotent.
            let already_shift =
                normalize_key_event(KeyEvent::new(KeyCode::Char(shifted), KeyModifiers::SHIFT));
            assert_eq!(already_shift.code, KeyCode::Char(shifted));
            assert_eq!(already_shift.modifiers, KeyModifiers::NONE);

            let already_plain =
                normalize_key_event(KeyEvent::new(KeyCode::Char(shifted), KeyModifiers::NONE));
            assert_eq!(already_plain.code, KeyCode::Char(shifted));
            assert_eq!(already_plain.modifiers, KeyModifiers::NONE);
        }

        // Command modifiers keep SHIFT handling separate (do not rewrite base symbols).
        let ctrl_shift_dot = KeyEvent::new(
            KeyCode::Char('.'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        assert_eq!(normalize_key_event(ctrl_shift_dot), ctrl_shift_dot);

        // Non-Char keys (Shift+Left, BackTab+SHIFT) preserve SHIFT.
        let shift_left = KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT);
        assert_eq!(normalize_key_event(shift_left), shift_left);
        let backtab = KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT);
        assert_eq!(normalize_key_event(backtab), backtab);

        // KeyChord::from_event also resolves unshifted base + SHIFT directly.
        let km = Keymap::default();
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('.'), KeyModifiers::SHIFT)
            ),
            Some(Action::PanelWider)
        );
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char(','), KeyModifiers::SHIFT)
            ),
            Some(Action::PanelNarrower)
        );
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char('/'), KeyModifiers::SHIFT)
            ),
            Some(Action::ToggleHelp)
        );
        assert_eq!(
            km.resolve(
                KeyContext::List,
                KeyEvent::new(KeyCode::Char(';'), KeyModifiers::SHIFT)
            ),
            Some(Action::OpenPalette)
        );
        assert_eq!(
            km.resolve(
                KeyContext::ImageViewer,
                KeyEvent::new(KeyCode::Char('='), KeyModifiers::SHIFT)
            ),
            Some(Action::ZoomIn)
        );
        assert_eq!(
            km.resolve(
                KeyContext::ImageViewer,
                KeyEvent::new(KeyCode::Char('-'), KeyModifiers::SHIFT)
            ),
            Some(Action::ZoomOut)
        );
    }
}
