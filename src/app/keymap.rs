//! Context-aware keymap table supporting `config.toml` overrides and footer hint generation.

use std::collections::BTreeMap;
use std::fmt;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
}

/// Normalized key chord for binding lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    /// Primary key code.
    pub code: KeyCode,
    /// Modifier flags (SHIFT normalized for printable chars).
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

    /// Normalizes a crossterm [`KeyEvent`] into a lookup [`KeyChord`].
    #[must_use]
    pub fn from_event(event: KeyEvent) -> Self {
        let mut modifiers = event.modifiers;
        let code = match event.code {
            KeyCode::Char(c) => {
                if modifiers.contains(KeyModifiers::CONTROL)
                    || modifiers.contains(KeyModifiers::ALT)
                {
                    modifiers.remove(KeyModifiers::SHIFT);
                    KeyCode::Char(c.to_ascii_lowercase())
                } else {
                    // For printable chars without Ctrl/Alt, case already encodes Shift (e.g. 'J', 'G', '?').
                    modifiers.remove(KeyModifiers::SHIFT);
                    KeyCode::Char(c)
                }
            }
            other => other,
        };
        Self { code, modifiers }
    }

    /// Parses a key string from `config.toml` (e.g. `"ctrl+p"`, `"j"`, `"enter"`, `"/"`).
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
                "shift" => modifiers |= KeyModifiers::SHIFT,
                _ => return None,
            }
        }

        let lower = key_part.trim().to_ascii_lowercase();
        let code = match lower.as_str() {
            "enter" | "return" => KeyCode::Enter,
            "esc" | "escape" => KeyCode::Esc,
            "tab" => KeyCode::Tab,
            "backtab" => KeyCode::BackTab,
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
                if modifiers.contains(KeyModifiers::CONTROL)
                    || modifiers.contains(KeyModifiers::ALT)
                {
                    modifiers.remove(KeyModifiers::SHIFT);
                    KeyCode::Char(ch.to_ascii_lowercase())
                } else if modifiers.contains(KeyModifiers::SHIFT) {
                    modifiers.remove(KeyModifiers::SHIFT);
                    KeyCode::Char(ch.to_ascii_uppercase())
                } else {
                    KeyCode::Char(ch)
                }
            }
        };

        Some(Self { code, modifiers })
    }

    /// Formats a chord into a human-friendly keycap label for the footer.
    #[must_use]
    pub fn display_label(self) -> String {
        let mut prefix = String::new();
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            prefix.push_str("Ctrl+");
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            prefix.push_str("Alt+");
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
            KeyCode::Char(c) if self.modifiers.contains(KeyModifiers::CONTROL) => {
                c.to_ascii_uppercase().to_string()
            }
            KeyCode::Char(c) => c.to_string(),
            other => format!("{other:?}"),
        };
        format!("{prefix}{key}")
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
        let mut labels = Vec::new();
        for binding in &self.bindings {
            if binding.context == context && binding.action == action {
                let label = binding.chord.display_label();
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
        let mut sections = vec![
            self.build_context_section(
                "Issue List",
                Some(KeyContext::List),
                matches!(
                    active_context,
                    KeyContext::List | KeyContext::ListFilter | KeyContext::ListJql
                ),
                filter_count,
            ),
            self.build_context_section(
                "Issue Detail",
                Some(KeyContext::Detail),
                active_context == KeyContext::Detail,
                filter_count,
            ),
            self.build_context_section(
                "Kanban Board",
                Some(KeyContext::Board),
                matches!(
                    active_context,
                    KeyContext::Board | KeyContext::BoardFilter | KeyContext::BoardPicker
                ),
                filter_count,
            ),
            self.build_context_section(
                "Image Viewer",
                Some(KeyContext::ImageViewer),
                active_context == KeyContext::ImageViewer,
                filter_count,
            ),
            self.build_global_section(),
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
                        description: "Toggle option in transition form".to_string(),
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
                        keys: "Ctrl+P".to_string(),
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
                title: "Command Palette (: / Ctrl+P)",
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
                        keys: "browser".to_string(),
                        description: "Open active issue in the system web browser".to_string(),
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
                        keys: "board [pick|<id>]".to_string(),
                        description: "Open Kanban board view (or pick/switch board)".to_string(),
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

    fn build_global_section(&self) -> HelpSection {
        let mut rows = Vec::new();
        let mut seen = Vec::new();
        for binding in &self.bindings {
            if binding.context.is_none() && !seen.contains(&binding.action) {
                seen.push(binding.action);
                let keys = self.keys_for(None, binding.action).join(" / ");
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
                        let keys = self.keys_for(context, action).join(" / ");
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
        self.bindings
            .iter()
            .find(|b| b.context == Some(context) && b.action == action)
            .or_else(|| {
                self.bindings
                    .iter()
                    .find(|b| b.context.is_none() && b.action == action)
            })
            .map(|b| b.chord.display_label())
    }

    /// Generates ordered footer hints directly from the active context's bindings.
    #[must_use]
    pub fn hints_for(&self, context: KeyContext, filter_count: usize) -> Vec<KeyHint> {
        match context {
            KeyContext::List => {
                let nav = match (
                    self.key_for(context, Action::MoveDown),
                    self.key_for(context, Action::MoveUp),
                ) {
                    (Some(d), Some(u)) => format!("{d}/{u}"),
                    _ => "j/k".to_string(),
                };
                let open = self
                    .key_for(context, Action::OpenSelected)
                    .unwrap_or_else(|| "Enter".to_string());
                let mine = self
                    .key_for(context, Action::ToggleMine)
                    .unwrap_or_else(|| "m".to_string());
                let fuzzy = self
                    .key_for(context, Action::StartFuzzyFilter)
                    .unwrap_or_else(|| "/".to_string());
                let jql = self
                    .key_for(context, Action::StartJqlEdit)
                    .unwrap_or_else(|| "J".to_string());
                let refresh = self
                    .key_for(context, Action::Refresh)
                    .unwrap_or_else(|| "r".to_string());
                let transition = self
                    .key_for(context, Action::Transition)
                    .unwrap_or_else(|| "t".to_string());
                let comment = self
                    .key_for(context, Action::Comment)
                    .unwrap_or_else(|| "c".to_string());
                let palette = self
                    .key_for(context, Action::OpenPalette)
                    .unwrap_or_else(|| ":".to_string());
                let quit = self
                    .key_for(context, Action::Quit)
                    .unwrap_or_else(|| "q".to_string());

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
                    keys: "Ctrl+U".to_string(),
                    label: "clear",
                },
                KeyHint {
                    keys: "Esc".to_string(),
                    label: "cancel",
                },
            ],
            KeyContext::Detail => {
                let nav = match (
                    self.key_for(context, Action::MoveDown),
                    self.key_for(context, Action::MoveUp),
                ) {
                    (Some(d), Some(u)) => format!("{d}/{u}"),
                    _ => "j/k".to_string(),
                };
                let images = self
                    .key_for(context, Action::OpenImageViewer)
                    .unwrap_or_else(|| "i".to_string());
                let transition = self
                    .key_for(context, Action::Transition)
                    .unwrap_or_else(|| "t".to_string());
                let comment = self
                    .key_for(context, Action::Comment)
                    .unwrap_or_else(|| "c".to_string());
                let edit = self
                    .key_for(context, Action::EditField)
                    .unwrap_or_else(|| "e".to_string());
                let open = self
                    .key_for(context, Action::OpenBrowser)
                    .unwrap_or_else(|| "o".to_string());
                let copy = match (
                    self.key_for(context, Action::CopyKey),
                    self.key_for(context, Action::CopyUrl),
                ) {
                    (Some(k), Some(u)) => format!("{k}/{u}"),
                    _ => "y/Y".to_string(),
                };
                let refresh = self
                    .key_for(context, Action::Refresh)
                    .unwrap_or_else(|| "r".to_string());
                let back = self
                    .key_for(context, Action::Back)
                    .unwrap_or_else(|| "Esc".to_string());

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
                ]
            }
            KeyContext::ImageViewer => {
                let nav = match (
                    self.key_for(context, Action::PrevImage),
                    self.key_for(context, Action::NextImage),
                ) {
                    (Some(p), Some(n)) => format!("{p}/{n}"),
                    _ => "h/l".to_string(),
                };
                let zoom = match (
                    self.key_for(context, Action::ZoomIn),
                    self.key_for(context, Action::ZoomOut),
                ) {
                    (Some(zi), Some(zo)) => format!("{zi}/{zo}"),
                    _ => "+/-".to_string(),
                };
                let fit = self
                    .key_for(context, Action::ZoomFit)
                    .unwrap_or_else(|| "z".to_string());
                let open = self
                    .key_for(context, Action::OpenAttachment)
                    .unwrap_or_else(|| "o".to_string());
                let save = self
                    .key_for(context, Action::SaveAttachment)
                    .unwrap_or_else(|| "s".to_string());
                let back = self
                    .key_for(context, Action::Back)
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
                ]
            }
            KeyContext::Board => {
                let col_nav = match (
                    self.key_for(context, Action::PrevColumn),
                    self.key_for(context, Action::NextColumn),
                ) {
                    (Some(l), Some(r)) => format!("{l}/{r}"),
                    _ => "h/l".to_string(),
                };
                let card_nav = match (
                    self.key_for(context, Action::MoveDown),
                    self.key_for(context, Action::MoveUp),
                ) {
                    (Some(d), Some(u)) => format!("{d}/{u}"),
                    _ => "j/k".to_string(),
                };
                let move_card = match (
                    self.key_for(context, Action::MoveCardLeft),
                    self.key_for(context, Action::MoveCardRight),
                ) {
                    (Some(l), Some(r)) => format!("{l}/{r}"),
                    _ => "H/L".to_string(),
                };
                let open = self
                    .key_for(context, Action::OpenSelected)
                    .unwrap_or_else(|| "Enter".to_string());
                let list = self
                    .key_for(context, Action::SwitchToList)
                    .unwrap_or_else(|| "v".to_string());
                let fuzzy = self
                    .key_for(context, Action::StartFuzzyFilter)
                    .unwrap_or_else(|| "/".to_string());
                let who = self
                    .key_for(context, Action::CycleAssigneeFilter)
                    .unwrap_or_else(|| "w".to_string());
                let pick = self
                    .key_for(context, Action::PickBoard)
                    .unwrap_or_else(|| "b".to_string());
                let refresh = self
                    .key_for(context, Action::Refresh)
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
                    keys: "Ctrl+P".to_string(),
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
                    keys: "Ctrl+P".to_string(),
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
        Action::Back | Action::OpenPalette | Action::ToggleHelp => vec![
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
        Action::PageDown | Action::PageUp | Action::EditLabels | Action::OpenBoard => {
            vec![Some(KeyContext::List), Some(KeyContext::Detail)]
        }
        Action::SelectFilter(_) | Action::ToggleMine | Action::StartJqlEdit => {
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
        "jql" => Some(Action::StartJqlEdit),
        "refresh" => Some(Action::Refresh),
        "browser" | "open_browser" => Some(Action::OpenBrowser),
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
}
