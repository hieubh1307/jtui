//! Context-aware keymap table supporting `config.toml` overrides and footer hint generation.

use std::collections::BTreeMap;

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
    /// Picking a workflow transition inside the transition modal overlay.
    TransitionPicker,
    /// Editing required/optional fields inside the transition form overlay.
    TransitionForm,
    /// Writing or previewing a comment inside the comment composer overlay.
    Composer,
    /// Choosing an `@` mention candidate inside the comment composer.
    ComposerMention,
    /// Confirming a destructive action inside a confirmation modal.
    Confirm,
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
    /// Open the comment composer overlay for the active issue.
    Comment,
    /// Edit the current user's latest comment on the Comments tab.
    EditComment,
    /// Delete the current user's latest comment on the Comments tab (with confirmation).
    DeleteComment,
    /// Toggle keyboard help overlay (full overlay in M6).
    ToggleHelp,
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
                action: Action::EditComment,
            },
            KeyBinding {
                context: Some(KeyContext::Detail),
                chord: KeyChord::plain(KeyCode::Char('d')),
                action: Action::DeleteComment,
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
        let mut keymap = Self::default();
        for (raw_key, raw_action) in overrides {
            let Some(chord) = KeyChord::parse(raw_key) else {
                tracing::warn!(key = %raw_key, "ignoring unrecognized keybinding override");
                continue;
            };
            let Some(action) = parse_action_name(raw_action) else {
                tracing::warn!(action = %raw_action, "ignoring unrecognized action name in [keys]");
                continue;
            };
            keymap.bind(Some(KeyContext::List), chord, action);
        }
        keymap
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
                        keys: open,
                        label: "open",
                    },
                    KeyHint {
                        keys: copy,
                        label: "copy key/url",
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
            KeyContext::Composer => vec![
                KeyHint {
                    keys: "@".to_string(),
                    label: "mention",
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
        }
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
        "jql" => Some(Action::StartJqlEdit),
        "refresh" => Some(Action::Refresh),
        "browser" | "open_browser" => Some(Action::OpenBrowser),
        "copy_key" => Some(Action::CopyKey),
        "copy_url" => Some(Action::CopyUrl),
        "images" | "image_viewer" => Some(Action::OpenImageViewer),
        "save_attachment" | "save" => Some(Action::SaveAttachment),
        "open_attachment" => Some(Action::OpenAttachment),
        "prev_image" => Some(Action::PrevImage),
        "next_image" => Some(Action::NextImage),
        "zoom_in" => Some(Action::ZoomIn),
        "zoom_out" => Some(Action::ZoomOut),
        "zoom_fit" => Some(Action::ZoomFit),
        "palette" => Some(Action::OpenPalette),
        "transition" | "move" => Some(Action::Transition),
        "comment" => Some(Action::Comment),
        "edit_comment" => Some(Action::EditComment),
        "delete_comment" => Some(Action::DeleteComment),
        "help" => Some(Action::ToggleHelp),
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
}
