//! Comment composer state model (`ratatui-textarea` editor, `@` mention popup, preview toggle,
//! dirty tracking, and `$EDITOR`/`$VISUAL` command resolution).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui_textarea::{CursorMove, DataCursor, TextArea, WrapMode};

use crate::app::keymap::has_non_text_modifier;
use crate::doc::lossless::RichTextEditSession;
use crate::domain::{DeploymentType, User};

/// Reserved field key used to route debounced `SearchAssignableUsers` responses to the composer.
pub const MENTION_SEARCH_FIELD_KEY: &str = "__composer_mention__";

/// Active view mode inside the comment composer panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ComposerMode {
    /// Editing raw Markdown in the inline `ratatui-textarea` widget.
    #[default]
    Write,
    /// Viewing the live round-tripped ADF (Cloud) or Wiki (DC) preview via `doc::render`.
    Preview,
}

/// Target operation performed when the composer submits (`Ctrl+S`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerTarget {
    /// Post a brand-new comment (`POST .../comment`).
    New,
    /// Edit an existing comment owned by the current user (`PUT .../comment/{id}`).
    Edit {
        /// Jira comment ID being updated.
        comment_id: String,
    },
    /// Edit an existing issue's description losslessly (`PUT .../issue/{key}`).
    EditDescription,
    /// Edit the Markdown description of a new issue or sub-task being created (P1b).
    IssueDescription {
        /// Target Jira project key (e.g. `"PROJ"`).
        project: String,
        /// Target issue type display name (e.g. `"Bug"`, `"Sub-task"`).
        issue_type: String,
    },
}

/// Confirmation state when the user removed one or more preserved placeholder tokens before saving.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteConfirmState {
    /// Human-readable summary naming what will be removed (e.g. `"removes 1 table, 2 images"`).
    pub summary: String,
    /// Count of deleted placeholder tokens.
    pub deleted_count: usize,
    /// Prepared payload to submit once the user confirms deletion.
    pub payload: serde_json::Value,
}

/// Floating `@` mention autocomplete popup state.
#[derive(Debug, Clone)]
pub struct MentionPopupState {
    /// Zero-based line index where `@` was typed.
    pub row: usize,
    /// Zero-based character column of the leading `@`.
    pub at_col: usize,
    /// Current filter text typed immediately after `@`.
    pub query: String,
    /// Assignable user candidates returned by Jira.
    pub users: Vec<User>,
    /// Highlighted candidate index inside `users`.
    pub selected: usize,
    /// True while a debounced assignable-user search is in flight.
    pub loading: bool,
    /// Optional search error message.
    pub error: Option<String>,
    /// Monotonic sequence number to discard stale async responses.
    pub seq: u64,
}

impl MentionPopupState {
    /// Creates a new mention popup anchored at `(row, at_col)`.
    #[must_use]
    pub fn new(row: usize, at_col: usize, query: String, seq: u64) -> Self {
        Self {
            row,
            at_col,
            query,
            users: Vec::new(),
            selected: 0,
            loading: true,
            error: None,
            seq,
        }
    }

    /// Moves the highlighted candidate index by `delta`, clamped to bounds.
    pub fn move_selection(&mut self, delta: isize) {
        let len = self.users.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, (len - 1) as isize) as usize;
    }

    /// Returns the currently highlighted user candidate, if any.
    #[must_use]
    pub fn selected_user(&self) -> Option<&User> {
        self.users.get(self.selected)
    }
}

/// Outcome returned by [`ComposerOverlay::handle_key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerKeyOutcome {
    /// Key was handled internally; no external effect required.
    Consumed,
    /// Close the composer overlay immediately (clean cancel or confirmed discard).
    Close,
    /// Submit the composed body to Jira (`Ctrl+S`).
    Submit,
    /// User confirmed deleting placeholders; proceed with pre-save check and submit `payload`.
    SubmitConfirmed(serde_json::Value),
    /// Retry fetching the current description/comment after a load failure (`r`).
    RetryLoad,
    /// Open the issue in the OS browser (`o` on refusal/error screen or `Ctrl+O`).
    OpenInBrowser,
    /// Suspend the TUI and launch `$VISUAL`/`$EDITOR` on a temp `.md` file (`Ctrl+E` / `Ctrl+G`).
    OpenEditor,
    /// Inspect the OS clipboard (`Ctrl+V`) to upload a pasted PNG image or insert pasted text.
    PasteClipboard,
    /// Trigger a debounced assignable-user lookup for the active `@` mention query.
    SearchMention {
        /// Query text after `@`.
        query: String,
        /// Monotonic search sequence number.
        seq: u64,
    },
}

/// Complete state for the comment composer overlay (`c` to add, `e` to edit own comment).
#[derive(Debug, Clone)]
pub struct ComposerOverlay {
    /// Monotonic overlay sequence number for discarding stale async submissions/editor returns.
    pub seq: u64,
    /// Issue key receiving the comment (e.g. `PROJ-1042`).
    pub issue_key: String,
    /// Connected Jira deployment flavour (controls ADF vs Wiki labels and preview).
    pub deployment: DeploymentType,
    /// Whether this composer creates a new comment or edits an existing one.
    pub target: ComposerTarget,
    /// Multi-line inline Markdown editor powered by `ratatui-textarea`.
    pub textarea: TextArea<'static>,
    /// Initial body text when opened (used to determine dirty state).
    pub initial_text: String,
    /// Active Write vs Preview tab.
    pub mode: ComposerMode,
    /// Vertical line scroll offset while viewing Preview mode.
    pub preview_scroll: usize,
    /// Active `@` mention autocomplete popup, if triggered.
    pub mention: Option<MentionPopupState>,
    /// Monotonic counter for mention user-search requests.
    pub mention_seq: u64,
    /// True when the user pressed `Esc` on a dirty draft and confirmation is shown.
    pub confirm_discard: bool,
    /// Active confirmation dialog when the user deleted preserved placeholder tokens.
    pub confirm_delete: Option<DeleteConfirmState>,
    /// True while fetching the latest raw description or comment from Jira before editing.
    pub loading_source: bool,
    /// Failure message when loading the current description/comment from Jira failed.
    pub load_error: Option<String>,
    /// Refusal message when content cannot be preserved losslessly (offers `o` to open in browser).
    pub unpreservable_error: Option<String>,
    /// True when a pre-save check detected that the server version changed since editing began.
    pub server_conflict: bool,
    /// Lossless editing session backing `EditDescription` and `Edit` comment targets.
    pub lossless: Option<RichTextEditSession>,
    /// Prepared payload held while a pre-save server conflict check is in flight.
    pub pending_save_payload: Option<serde_json::Value>,
    /// True while `add_comment` / `update_comment` / `edit` HTTP request (or pre-save check) is in flight.
    pub submitting: bool,
    /// True while a clipboard image pasted via `Ctrl+V` is being uploaded as an attachment.
    pub uploading_image: bool,
    /// Optional validation or submission error banner.
    pub error: Option<String>,
    /// Detected external editor display name (e.g. `"nvim"`, `"vim"`, `"vi"`).
    pub detected_editor: String,
}

impl ComposerOverlay {
    /// Creates a new composer overlay for posting a fresh comment on `issue_key`.
    #[must_use]
    pub fn new_comment(seq: u64, issue_key: String, deployment: DeploymentType) -> Self {
        Self::with_initial_text(
            seq,
            issue_key,
            deployment,
            ComposerTarget::New,
            String::new(),
            detect_editor_display_name(),
        )
    }

    /// Creates a composer overlay in a loading state while fetching the latest comment from Jira.
    #[must_use]
    pub fn loading_edit_comment(
        seq: u64,
        issue_key: String,
        deployment: DeploymentType,
        comment_id: String,
    ) -> Self {
        let mut composer = Self::with_initial_text(
            seq,
            issue_key,
            deployment,
            ComposerTarget::Edit { comment_id },
            String::new(),
            detect_editor_display_name(),
        );
        composer.loading_source = true;
        composer
    }

    /// Creates a composer overlay pre-populated for editing an existing comment.
    #[must_use]
    pub fn edit_comment(
        seq: u64,
        issue_key: String,
        deployment: DeploymentType,
        comment_id: String,
        initial_markdown: String,
    ) -> Self {
        Self::with_initial_text(
            seq,
            issue_key,
            deployment,
            ComposerTarget::Edit { comment_id },
            initial_markdown,
            detect_editor_display_name(),
        )
    }

    /// Creates a lossless composer overlay for editing an existing issue's description from raw Jira JSON.
    #[must_use]
    pub fn edit_description_from_raw(
        seq: u64,
        issue_key: String,
        deployment: DeploymentType,
        raw_description: serde_json::Value,
    ) -> Self {
        let mut composer = Self::with_initial_text(
            seq,
            issue_key,
            deployment,
            ComposerTarget::EditDescription,
            String::new(),
            detect_editor_display_name(),
        );
        composer.apply_loaded_source(raw_description);
        composer
    }

    /// Populates a lossless edit session from a freshly fetched raw Jira description or comment body.
    pub fn apply_loaded_source(&mut self, raw_value: serde_json::Value) {
        self.loading_source = false;
        self.load_error = None;
        self.server_conflict = false;
        self.pending_save_payload = None;
        self.confirm_delete = None;
        self.error = None;
        match RichTextEditSession::from_raw(raw_value, self.deployment) {
            Ok(session) => {
                let initial = session.initial_text().to_string();
                let placeholder = composer_placeholder(&self.target, session.is_raw_wiki());
                self.textarea = build_textarea(&initial, placeholder);
                self.initial_text = initial;
                self.lossless = Some(session);
                self.unpreservable_error = None;
            }
            Err(err) => {
                self.lossless = None;
                self.unpreservable_error = Some(err.to_string());
            }
        }
    }

    /// Creates a composer overlay for editing the Markdown description of a new issue/sub-task.
    #[must_use]
    pub fn issue_description(
        seq: u64,
        project: String,
        issue_type: String,
        deployment: DeploymentType,
        initial_markdown: String,
    ) -> Self {
        Self::with_initial_text(
            seq,
            project.clone(),
            deployment,
            ComposerTarget::IssueDescription {
                project,
                issue_type,
            },
            initial_markdown,
            detect_editor_display_name(),
        )
    }

    /// Creates a composer overlay with explicit initial text and editor display name (deterministic for tests).
    #[must_use]
    pub fn with_initial_text(
        seq: u64,
        issue_key: String,
        deployment: DeploymentType,
        target: ComposerTarget,
        initial_text: String,
        detected_editor: String,
    ) -> Self {
        let placeholder = composer_placeholder(&target, false);
        let textarea = build_textarea(&initial_text, placeholder);
        Self {
            seq,
            issue_key,
            deployment,
            target,
            textarea,
            initial_text,
            mode: ComposerMode::Write,
            preview_scroll: 0,
            mention: None,
            mention_seq: 0,
            confirm_discard: false,
            confirm_delete: None,
            loading_source: false,
            load_error: None,
            unpreservable_error: None,
            server_conflict: false,
            lossless: None,
            pending_save_payload: None,
            submitting: false,
            uploading_image: false,
            error: None,
            detected_editor,
        }
    }

    /// Returns the full Markdown draft currently in the editor.
    #[must_use]
    pub fn markdown_text(&self) -> String {
        self.textarea.lines().join("\n")
    }

    /// Replaces the entire editor contents (e.g. after returning from `$EDITOR`) and positions cursor at end.
    pub fn replace_text(&mut self, new_text: String) {
        let placeholder = composer_placeholder(&self.target, self.is_raw_wiki());
        self.textarea = build_textarea(&new_text, placeholder);
        self.textarea.move_cursor(CursorMove::Bottom);
        self.textarea.move_cursor(CursorMove::End);
        self.mention = None;
        self.confirm_discard = false;
        self.confirm_delete = None;
        self.error = None;
    }

    /// Inserts `text` (single-line or multi-line) at the current cursor position in the editor.
    pub fn insert_text_at_cursor(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let normalized = text.replace("\r\n", "\n");
        let mut parts = normalized.split('\n');
        if let Some(first) = parts.next() {
            if !first.is_empty() {
                self.textarea.insert_str(first);
            }
            for part in parts {
                self.textarea.insert_newline();
                if !part.is_empty() {
                    self.textarea.insert_str(part);
                }
            }
        }
        self.mention = None;
        self.error = None;
    }

    /// Inserts bracketed-pasted text at the cursor when actively writing (never triggering shortcuts).
    pub fn handle_paste(&mut self, text: &str) {
        if self.submitting
            || self.unpreservable_error.is_some()
            || self.confirm_delete.is_some()
            || self.confirm_discard
            || self.mode != ComposerMode::Write
        {
            return;
        }
        self.insert_text_at_cursor(text);
    }

    /// Returns `true` when the current buffer differs from `initial_text` and has unsaved edits.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        let current = self.markdown_text();
        if self.initial_text.is_empty() {
            !current.trim().is_empty()
        } else {
            current != self.initial_text
        }
    }

    /// Returns the character count of the current Markdown draft.
    #[must_use]
    pub fn char_count(&self) -> usize {
        self.markdown_text().chars().count()
    }

    /// Returns `true` when editing an existing comment rather than creating a new one.
    #[must_use]
    pub fn is_edit(&self) -> bool {
        matches!(self.target, ComposerTarget::Edit { .. })
    }

    /// Returns `true` when editing an existing issue's description.
    #[must_use]
    pub fn is_edit_description(&self) -> bool {
        matches!(self.target, ComposerTarget::EditDescription)
    }

    /// Returns `true` when composing an issue description during issue/sub-task creation.
    #[must_use]
    pub fn is_issue_description(&self) -> bool {
        matches!(self.target, ComposerTarget::IssueDescription { .. })
    }

    /// Returns `true` when editing either a new or existing issue description.
    #[must_use]
    pub fn is_description(&self) -> bool {
        matches!(
            self.target,
            ComposerTarget::IssueDescription { .. } | ComposerTarget::EditDescription
        )
    }

    /// Returns `true` when editing raw Jira Data Center / Server wiki markup directly.
    #[must_use]
    pub fn is_raw_wiki(&self) -> bool {
        self.lossless
            .as_ref()
            .is_some_and(RichTextEditSession::is_raw_wiki)
    }

    /// Returns the human-readable target format label (`"ADF"` for Cloud, `"Wiki"` for DC/Server).
    #[must_use]
    pub const fn format_label(&self) -> &'static str {
        if self.deployment.is_cloud() {
            "ADF"
        } else {
            "Wiki"
        }
    }

    /// Applies an async assignable-user lookup response to the active mention popup.
    pub fn apply_mention_results(&mut self, seq: u64, result: Result<Vec<User>, String>) {
        let Some(popup) = self.mention.as_mut() else {
            return;
        };
        if popup.seq != seq {
            return;
        }
        popup.loading = false;
        match result {
            Ok(users) => {
                popup.error = None;
                popup.users = users;
                if popup.users.is_empty() {
                    popup.selected = 0;
                } else {
                    popup.selected = popup.selected.min(popup.users.len() - 1);
                }
            }
            Err(err) => {
                popup.error = Some(err);
            }
        }
    }

    /// Handles a key event while the composer overlay is active.
    pub fn handle_key(&mut self, key: KeyEvent) -> ComposerKeyOutcome {
        if self.submitting || self.loading_source {
            return if key.code == KeyCode::Esc {
                ComposerKeyOutcome::Close
            } else {
                ComposerKeyOutcome::Consumed
            };
        }

        let plain = !has_non_text_modifier(key.modifiers);

        if self.load_error.is_some() {
            return match key.code {
                KeyCode::Esc => ComposerKeyOutcome::Close,
                KeyCode::Char('r' | 'R') if plain => ComposerKeyOutcome::RetryLoad,
                KeyCode::Enter => ComposerKeyOutcome::RetryLoad,
                KeyCode::Char('o' | 'O') if plain => ComposerKeyOutcome::OpenInBrowser,
                _ => ComposerKeyOutcome::Consumed,
            };
        }

        if self.unpreservable_error.is_some() {
            return match key.code {
                KeyCode::Char('o' | 'O') if plain => ComposerKeyOutcome::OpenInBrowser,
                KeyCode::Esc => {
                    if self.lossless.is_some() {
                        // Save-time preservation refusal: dismiss notice and keep draft open.
                        self.unpreservable_error = None;
                        ComposerKeyOutcome::Consumed
                    } else {
                        ComposerKeyOutcome::Close
                    }
                }
                _ => ComposerKeyOutcome::Consumed,
            };
        }

        if let Some(confirm) = self.confirm_delete.as_ref() {
            return match key.code {
                KeyCode::Enter => {
                    let payload = confirm.payload.clone();
                    self.confirm_delete = None;
                    ComposerKeyOutcome::SubmitConfirmed(payload)
                }
                KeyCode::Char('y' | 'Y') if plain => {
                    let payload = confirm.payload.clone();
                    self.confirm_delete = None;
                    ComposerKeyOutcome::SubmitConfirmed(payload)
                }
                KeyCode::Esc => {
                    self.confirm_delete = None;
                    ComposerKeyOutcome::Consumed
                }
                KeyCode::Char('n' | 'N') if plain => {
                    self.confirm_delete = None;
                    ComposerKeyOutcome::Consumed
                }
                _ => ComposerKeyOutcome::Consumed,
            };
        }

        if self.confirm_discard {
            return match key.code {
                KeyCode::Enter => ComposerKeyOutcome::Close,
                KeyCode::Char('y' | 'Y') if plain => ComposerKeyOutcome::Close,
                KeyCode::Esc => {
                    self.confirm_discard = false;
                    ComposerKeyOutcome::Consumed
                }
                KeyCode::Char('n' | 'N') if plain => {
                    self.confirm_discard = false;
                    ComposerKeyOutcome::Consumed
                }
                _ => ComposerKeyOutcome::Consumed,
            };
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        // Global composer shortcuts available across Write/Preview and even while mention popup is open.
        if ctrl && matches!(key.code, KeyCode::Char('s' | 'S')) {
            self.mention = None;
            return ComposerKeyOutcome::Submit;
        }
        if ctrl && matches!(key.code, KeyCode::Char('e' | 'E' | 'g' | 'G')) {
            self.mention = None;
            return ComposerKeyOutcome::OpenEditor;
        }
        if ctrl && matches!(key.code, KeyCode::Char('o' | 'O')) {
            self.mention = None;
            return ComposerKeyOutcome::OpenInBrowser;
        }
        if ctrl && matches!(key.code, KeyCode::Char('p' | 'P')) {
            self.mention = None;
            self.toggle_preview();
            return ComposerKeyOutcome::Consumed;
        }
        if ctrl && matches!(key.code, KeyCode::Char('v' | 'V')) {
            if self.uploading_image {
                return ComposerKeyOutcome::Consumed;
            }
            self.mention = None;
            self.mode = ComposerMode::Write;
            return ComposerKeyOutcome::PasteClipboard;
        }

        // Preview mode navigation.
        if self.mode == ComposerMode::Preview {
            return self.handle_preview_key(key, ctrl);
        }

        // Write mode with active mention popup.
        if self.mention.is_some() {
            match key.code {
                KeyCode::Esc => {
                    self.mention = None;
                    return ComposerKeyOutcome::Consumed;
                }
                KeyCode::Up => {
                    if let Some(popup) = self.mention.as_mut() {
                        popup.move_selection(-1);
                    }
                    return ComposerKeyOutcome::Consumed;
                }
                KeyCode::Down => {
                    if let Some(popup) = self.mention.as_mut() {
                        popup.move_selection(1);
                    }
                    return ComposerKeyOutcome::Consumed;
                }
                KeyCode::Enter | KeyCode::Tab => {
                    let chosen = self
                        .mention
                        .as_ref()
                        .and_then(|p| p.selected_user().cloned());
                    if let Some(user) = chosen {
                        self.insert_selected_mention(&user);
                    } else {
                        self.mention = None;
                    }
                    return ComposerKeyOutcome::Consumed;
                }
                _ => {}
            }
        }

        // Escape outside mention popup: confirm if dirty, otherwise close cleanly.
        if key.code == KeyCode::Esc {
            if self.is_dirty() {
                self.confirm_discard = true;
                return ComposerKeyOutcome::Consumed;
            }
            return ComposerKeyOutcome::Close;
        }

        // Ignore unbound Super/Hyper/Meta chords before forwarding to `ratatui-textarea`
        // (`ratatui-textarea` only inspects Ctrl/Alt/Shift and would otherwise insert the character).
        if key
            .modifiers
            .intersects(KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META)
        {
            return ComposerKeyOutcome::Consumed;
        }

        // Clear any prior submit validation error when user edits text.
        if !ctrl && !alt {
            self.error = None;
        }

        // Support Ctrl+Home / Ctrl+End to jump to top/bottom of the document.
        if ctrl && key.code == KeyCode::Home {
            self.textarea.move_cursor(CursorMove::Top);
            self.textarea.move_cursor(CursorMove::Head);
            return self.sync_mention_popup(false);
        }
        if ctrl && key.code == KeyCode::End {
            self.textarea.move_cursor(CursorMove::Bottom);
            self.textarea.move_cursor(CursorMove::End);
            return self.sync_mention_popup(false);
        }

        // Forward editing keystrokes to `ratatui-textarea`.
        let typed_at = !ctrl && !alt && key.code == KeyCode::Char('@');
        self.textarea.input(key);

        // Sync `@` mention trigger / active query against the updated cursor position.
        self.sync_mention_popup(typed_at)
    }

    fn toggle_preview(&mut self) {
        self.mode = match self.mode {
            ComposerMode::Write => {
                self.preview_scroll = 0;
                ComposerMode::Preview
            }
            ComposerMode::Preview => ComposerMode::Write,
        };
    }

    fn handle_preview_key(&mut self, key: KeyEvent, ctrl: bool) -> ComposerKeyOutcome {
        let plain = !has_non_text_modifier(key.modifiers);
        match key.code {
            KeyCode::Esc => {
                if self.is_dirty() {
                    self.confirm_discard = true;
                    ComposerKeyOutcome::Consumed
                } else {
                    ComposerKeyOutcome::Close
                }
            }
            KeyCode::Char('w' | 'i') if plain => {
                self.mode = ComposerMode::Write;
                ComposerKeyOutcome::Consumed
            }
            KeyCode::Down => {
                self.preview_scroll = self.preview_scroll.saturating_add(1);
                ComposerKeyOutcome::Consumed
            }
            KeyCode::Char('j') if plain => {
                self.preview_scroll = self.preview_scroll.saturating_add(1);
                ComposerKeyOutcome::Consumed
            }
            KeyCode::Up => {
                self.preview_scroll = if self.preview_scroll == usize::MAX {
                    0
                } else {
                    self.preview_scroll.saturating_sub(1)
                };
                ComposerKeyOutcome::Consumed
            }
            KeyCode::Char('k') if plain => {
                self.preview_scroll = if self.preview_scroll == usize::MAX {
                    0
                } else {
                    self.preview_scroll.saturating_sub(1)
                };
                ComposerKeyOutcome::Consumed
            }
            KeyCode::Char('d') if ctrl => {
                self.preview_scroll = self.preview_scroll.saturating_add(10);
                ComposerKeyOutcome::Consumed
            }
            KeyCode::PageDown => {
                self.preview_scroll = self.preview_scroll.saturating_add(10);
                ComposerKeyOutcome::Consumed
            }
            KeyCode::Char('u') if ctrl => {
                self.preview_scroll = if self.preview_scroll == usize::MAX {
                    0
                } else {
                    self.preview_scroll.saturating_sub(10)
                };
                ComposerKeyOutcome::Consumed
            }
            KeyCode::PageUp => {
                self.preview_scroll = if self.preview_scroll == usize::MAX {
                    0
                } else {
                    self.preview_scroll.saturating_sub(10)
                };
                ComposerKeyOutcome::Consumed
            }
            KeyCode::Home => {
                self.preview_scroll = 0;
                ComposerKeyOutcome::Consumed
            }
            KeyCode::Char('g') if plain => {
                self.preview_scroll = 0;
                ComposerKeyOutcome::Consumed
            }
            KeyCode::End => {
                self.preview_scroll = usize::MAX;
                ComposerKeyOutcome::Consumed
            }
            KeyCode::Char('G') if plain => {
                self.preview_scroll = usize::MAX;
                ComposerKeyOutcome::Consumed
            }
            _ => ComposerKeyOutcome::Consumed,
        }
    }

    fn sync_mention_popup(&mut self, just_typed_at: bool) -> ComposerKeyOutcome {
        let active = active_mention_at_cursor(&self.textarea);

        match (self.mention.as_mut(), active) {
            (Some(popup), Some((row, at_col, query))) => {
                if popup.row == row && popup.at_col == at_col {
                    if popup.query != query {
                        self.mention_seq = self.mention_seq.saturating_add(1);
                        let seq = self.mention_seq;
                        popup.query = query.clone();
                        popup.loading = true;
                        popup.error = None;
                        popup.seq = seq;
                        return ComposerKeyOutcome::SearchMention { query, seq };
                    }
                    return ComposerKeyOutcome::Consumed;
                }
                // Cursor moved onto a different `@token` — re-open for the new position.
                self.mention_seq = self.mention_seq.saturating_add(1);
                let seq = self.mention_seq;
                self.mention = Some(MentionPopupState::new(row, at_col, query.clone(), seq));
                ComposerKeyOutcome::SearchMention { query, seq }
            }
            (Some(_), None) => {
                self.mention = None;
                ComposerKeyOutcome::Consumed
            }
            (None, Some((row, at_col, query))) if just_typed_at => {
                self.mention_seq = self.mention_seq.saturating_add(1);
                let seq = self.mention_seq;
                self.mention = Some(MentionPopupState::new(row, at_col, query.clone(), seq));
                ComposerKeyOutcome::SearchMention { query, seq }
            }
            (None, _) => ComposerKeyOutcome::Consumed,
        }
    }

    fn insert_selected_mention(&mut self, user: &User) {
        let Some(popup) = self.mention.take() else {
            return;
        };
        let DataCursor(cur_row, cur_col) = self.textarea.cursor();
        if cur_row != popup.row || cur_col < popup.at_col {
            return;
        }
        let replace_chars = cur_col.saturating_sub(popup.at_col);
        let display = if user.display_name.trim().is_empty() {
            user.short_handle().to_string()
        } else {
            user.display_name.trim().to_string()
        };
        let id = if user.id.trim().is_empty() {
            user.short_handle().to_string()
        } else {
            user.id.trim().to_string()
        };
        let token = if self.is_raw_wiki() {
            format!("[~{id}] ")
        } else {
            format!("@[{display}]({id}) ")
        };

        self.textarea
            .move_cursor(CursorMove::Jump(popup.row as u16, popup.at_col as u16));
        if replace_chars > 0 {
            self.textarea.delete_str(replace_chars);
        }
        self.textarea.insert_str(&token);
    }
}

fn composer_placeholder(target: &ComposerTarget, raw_wiki: bool) -> &'static str {
    match (target, raw_wiki) {
        (ComposerTarget::IssueDescription { .. } | ComposerTarget::EditDescription, true) => {
            "Edit description in Jira wiki markup… (@ to mention, Ctrl+E for $EDITOR)"
        }
        (ComposerTarget::IssueDescription { .. } | ComposerTarget::EditDescription, false) => {
            "Write description in Markdown… (@ to mention, Ctrl+E for $EDITOR)"
        }
        (ComposerTarget::New | ComposerTarget::Edit { .. }, true) => {
            "Edit comment in Jira wiki markup… (@ to mention, Ctrl+E for $EDITOR)"
        }
        (ComposerTarget::New | ComposerTarget::Edit { .. }, false) => {
            "Write comment in Markdown… (@ to mention, Ctrl+E for $EDITOR)"
        }
    }
}

fn build_textarea(initial: &str, placeholder: &str) -> TextArea<'static> {
    let normalized = initial.replace("\r\n", "\n");
    let lines: Vec<String> = if normalized.is_empty() {
        vec![String::new()]
    } else {
        normalized.split('\n').map(ToString::to_string).collect()
    };
    let mut textarea = TextArea::new(lines);
    textarea.set_wrap_mode(WrapMode::WordOrGlyph);
    textarea.set_cursor_line_style(ratatui::style::Style::default());
    textarea.set_placeholder_text(placeholder);
    textarea
}

/// Inspects the current line before the cursor and returns `(row, at_col, query)` if inside an `@mention` trigger.
#[must_use]
pub fn active_mention_at_cursor(textarea: &TextArea<'_>) -> Option<(usize, usize, String)> {
    let DataCursor(row, col) = textarea.cursor();
    let line = textarea.lines().get(row)?;
    let chars: Vec<char> = line.chars().collect();
    if col == 0 || col > chars.len() {
        return None;
    }

    let mut pos = col;
    while pos > 0 {
        let ch = chars[pos - 1];
        if ch == '@' {
            let at_col = pos - 1;
            // Require start-of-line or non-alphanumeric preceding char so emails (`a@b`) don't trigger.
            if at_col > 0 && chars[at_col - 1].is_alphanumeric() {
                return None;
            }
            let query: String = chars[pos..col].iter().collect();
            return Some((row, at_col, query));
        }
        if is_mention_query_char(ch) {
            pos -= 1;
        } else {
            return None;
        }
    }
    None
}

fn is_mention_query_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-')
}

/// Platform fallback editor when neither `$VISUAL` nor `$EDITOR` is set (`notepad` on Windows, `vi` elsewhere).
const FALLBACK_EDITOR: &str = if cfg!(windows) { "notepad" } else { "vi" };

/// Resolves the preferred external editor command from `$VISUAL`, then `$EDITOR`, defaulting to
/// [`FALLBACK_EDITOR`].
#[must_use]
pub fn resolve_editor_command() -> String {
    for var in ["VISUAL", "EDITOR"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    FALLBACK_EDITOR.to_string()
}

/// Returns a short display name for the detected editor (e.g. `"nvim"` from `"/opt/homebrew/bin/nvim -u NONE"`).
#[must_use]
pub fn detect_editor_display_name() -> String {
    editor_display_name(&resolve_editor_command())
}

/// Extracts the executable basename from a shell editor command string.
#[must_use]
pub fn editor_display_name(command: &str) -> String {
    let parts = split_editor_command(command);
    let bin = parts.first().map(String::as_str).unwrap_or(FALLBACK_EDITOR);
    bin.rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(FALLBACK_EDITOR)
        .to_string()
}

/// Splits an editor command line (e.g. `"code --wait"` or `"'/usr/local/bin/nvim' -u NONE"`) into program + args.
#[must_use]
pub fn split_editor_command(command: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else if ch == '\\' && q == '"' {
                    if let Some(escaped) = chars.next() {
                        current.push(escaped);
                    }
                } else {
                    current.push(ch);
                }
            }
            None => match ch {
                '\'' | '"' => quote = Some(ch),
                '\\' => {
                    if let Some(escaped) = chars.next() {
                        current.push(escaped);
                    }
                }
                c if c.is_whitespace() => {
                    if !current.is_empty() {
                        parts.push(std::mem::take(&mut current));
                    }
                }
                other => current.push(other),
            },
        }
    }

    if !current.is_empty() {
        parts.push(current);
    }
    if parts.is_empty() {
        parts.push(FALLBACK_EDITOR.to_string());
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_users() -> Vec<User> {
        vec![
            User {
                id: "5b10ac8d82e05b22cc7d4ef7".to_string(),
                display_name: "Lan Tran".to_string(),
                handle: Some("lan".to_string()),
                email: Some("lan@example.com".to_string()),
                active: true,
            },
            User {
                id: "5b10ac8d82e05b22cc7d4ef6".to_string(),
                display_name: "Alice Nguyen".to_string(),
                handle: Some("alice".to_string()),
                email: Some("alice@example.com".to_string()),
                active: true,
            },
        ]
    }

    #[test]
    fn typing_at_opens_mention_popup_and_inserts_token() {
        let mut composer = ComposerOverlay::with_initial_text(
            1,
            "PROJ-1042".to_string(),
            DeploymentType::Cloud,
            ComposerTarget::New,
            String::new(),
            "nvim".to_string(),
        );

        for ch in "Pinging ".chars() {
            assert_eq!(
                composer.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
                ComposerKeyOutcome::Consumed
            );
        }
        assert!(composer.mention.is_none());

        let at_outcome = composer.handle_key(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE));
        assert!(matches!(
            at_outcome,
            ComposerKeyOutcome::SearchMention { ref query, .. } if query.is_empty()
        ));
        assert!(composer.mention.is_some());

        let l_outcome = composer.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        let seq = match l_outcome {
            ComposerKeyOutcome::SearchMention { query, seq } => {
                assert_eq!(query, "l");
                seq
            }
            other => panic!("expected SearchMention, got {other:?}"),
        };

        composer.apply_mention_results(seq, Ok(sample_users()));
        assert_eq!(composer.mention.as_ref().expect("popup").users.len(), 2);

        // Press Enter to insert `@[Lan Tran](5b10ac8d82e05b22cc7d4ef7) `.
        assert_eq!(
            composer.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            ComposerKeyOutcome::Consumed
        );
        assert!(composer.mention.is_none());
        assert_eq!(
            composer.markdown_text(),
            "Pinging @[Lan Tran](5b10ac8d82e05b22cc7d4ef7) "
        );
    }

    #[test]
    fn email_address_does_not_trigger_mention_popup() {
        let mut composer = ComposerOverlay::with_initial_text(
            1,
            "PROJ-1042".to_string(),
            DeploymentType::Cloud,
            ComposerTarget::New,
            String::new(),
            "nvim".to_string(),
        );

        for ch in "alice@example.com".chars() {
            let outcome = composer.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
            assert_eq!(outcome, ComposerKeyOutcome::Consumed);
        }
        assert!(composer.mention.is_none());
    }

    #[test]
    fn esc_prompts_confirm_when_dirty_and_closes_when_clean() {
        let mut clean = ComposerOverlay::with_initial_text(
            1,
            "PROJ-1042".to_string(),
            DeploymentType::Cloud,
            ComposerTarget::New,
            String::new(),
            "nvim".to_string(),
        );
        assert_eq!(
            clean.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            ComposerKeyOutcome::Close
        );

        let mut dirty = ComposerOverlay::with_initial_text(
            2,
            "PROJ-1042".to_string(),
            DeploymentType::Cloud,
            ComposerTarget::New,
            String::new(),
            "nvim".to_string(),
        );
        dirty.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        assert!(dirty.is_dirty());
        assert_eq!(
            dirty.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            ComposerKeyOutcome::Consumed
        );
        assert!(dirty.confirm_discard);

        // Press `n` to stay in composer.
        assert_eq!(
            dirty.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)),
            ComposerKeyOutcome::Consumed
        );
        assert!(!dirty.confirm_discard);

        // Press `Esc` then `y` to discard.
        dirty.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(
            dirty.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)),
            ComposerKeyOutcome::Close
        );
    }

    #[test]
    fn editor_command_splitting_handles_args_and_quotes() {
        assert_eq!(
            split_editor_command("code --wait --new-window"),
            vec!["code", "--wait", "--new-window"]
        );
        assert_eq!(
            split_editor_command("'/opt/homebrew/bin/nvim' -u NONE"),
            vec!["/opt/homebrew/bin/nvim", "-u", "NONE"]
        );
        assert_eq!(editor_display_name("/usr/bin/nvim -u NONE"), "nvim");
    }

    #[test]
    fn ctrl_v_triggers_clipboard_paste_and_inserts_text_at_cursor() {
        let mut composer = ComposerOverlay::with_initial_text(
            1,
            "PROJ-1042".to_string(),
            DeploymentType::Cloud,
            ComposerTarget::New,
            "See screenshot:\n".to_string(),
            "nvim".to_string(),
        );
        composer.textarea.move_cursor(CursorMove::Bottom);
        composer.textarea.move_cursor(CursorMove::End);

        assert_eq!(
            composer.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL)),
            ComposerKeyOutcome::PasteClipboard
        );

        composer.insert_text_at_cursor(
            "![pasted-20261217-120758.png](pasted-20261217-120758.png)\nSecond line",
        );
        assert_eq!(
            composer.markdown_text(),
            "See screenshot:\n![pasted-20261217-120758.png](pasted-20261217-120758.png)\nSecond line"
        );
    }
}
