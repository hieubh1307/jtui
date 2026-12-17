//! Shared grapheme-aware single-line text input with cursor navigation, word operations,
//! horizontal scroll windowing, and single-line bracketed paste handling.

use std::fmt;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::keymap::has_non_text_modifier;

/// Result of routing a key event to a [`TextInput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKeyOutcome {
    /// Key was not handled by the text input.
    Ignored,
    /// Cursor position moved (or stayed clamped at a boundary) without changing text.
    CursorMoved,
    /// Text buffer was mutated (character insertion or deletion).
    Changed,
}

impl InputKeyOutcome {
    /// Returns `true` when the key mutated the underlying text buffer.
    #[must_use]
    pub const fn changed(self) -> bool {
        matches!(self, Self::Changed)
    }

    /// Returns `true` when the key was handled (either cursor moved or text changed).
    #[must_use]
    pub const fn handled(self) -> bool {
        !matches!(self, Self::Ignored)
    }
}

/// Visible horizontal slice of a [`TextInput`] fitted to a terminal column budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputWindow<'a> {
    /// Leading `"…"` indicator should be drawn when `true`.
    pub clipped_left: bool,
    /// Trailing `"…"` indicator should be drawn when `true`.
    pub clipped_right: bool,
    /// Visible text strictly before the cursor.
    pub before_cursor: &'a str,
    /// Grapheme cluster directly under the cursor, or `None` when the cursor sits at the end.
    pub at_cursor: Option<&'a str>,
    /// `true` when the trailing end-of-line block cursor (`█`) should be rendered.
    pub show_end_cursor: bool,
    /// Visible text strictly after the cursor grapheme.
    pub after_cursor: &'a str,
    /// Display column offset of the cursor inside the rendered window (including leading `…`).
    pub cursor_col: usize,
    /// Total display column width of the rendered window (including ellipses and end cursor block).
    pub total_width: usize,
}

/// Shared single-line text buffer with a grapheme-aligned cursor.
///
/// Used across every single-line input in `jtui` (JQL bar, list/board fuzzy filters, command
/// palette, transition/field/type/board/link pickers, project prompt, upload path, and dynamic
/// form single-line fields).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextInput {
    text: String,
    /// Byte offset into `text`, always aligned to an extended grapheme cluster boundary
    /// (`0 <= cursor <= text.len()`).
    cursor: usize,
}

impl TextInput {
    /// Creates a new [`TextInput`] initialized with `text` and cursor positioned at the end.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.len();
        Self { text, cursor }
    }

    /// Creates an empty [`TextInput`] with cursor at byte offset `0`.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
        }
    }

    /// Returns the full text slice.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the full text slice (`AsRef<str>` convenience).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns the trimmed text slice.
    #[must_use]
    pub fn trim(&self) -> &str {
        self.text.trim()
    }

    /// Returns `true` when the text buffer is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Returns the length of the text buffer in UTF-8 bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// Returns the current cursor byte offset (`0 <= cursor <= self.len()`).
    #[must_use]
    pub const fn cursor_byte(&self) -> usize {
        self.cursor
    }

    /// Returns the current cursor position counted in extended grapheme clusters from start.
    #[must_use]
    pub fn cursor_grapheme(&self) -> usize {
        self.text[..self.cursor].graphemes(true).count()
    }

    /// Returns the display column width of the text strictly before the cursor.
    #[must_use]
    pub fn cursor_display_col(&self) -> usize {
        UnicodeWidthStr::width(&self.text[..self.cursor])
    }

    /// Replaces the buffer text and places the cursor at the end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.text.len();
    }

    /// Clears the buffer and resets the cursor to `0`.
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// Moves the cursor to the start of the input (`Home` / `Ctrl+A` / `Cmd+Left`).
    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    /// Moves the cursor to the end of the input (`End` / `Ctrl+E` / `Cmd+Right`).
    pub fn move_end(&mut self) {
        self.cursor = self.text.len();
    }

    /// Moves the cursor left by one extended grapheme cluster (`Left`).
    pub fn move_left(&mut self) {
        if self.cursor == 0 {
            return;
        }
        if let Some((idx, _)) = self.text[..self.cursor].grapheme_indices(true).next_back() {
            self.cursor = idx;
        } else {
            self.cursor = 0;
        }
    }

    /// Moves the cursor right by one extended grapheme cluster (`Right`).
    pub fn move_right(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        if let Some((_, g)) = self.text[self.cursor..].grapheme_indices(true).next() {
            self.cursor += g.len();
        } else {
            self.cursor = self.text.len();
        }
    }

    /// Moves the cursor left to the start of the previous word (`Alt+Left` / `Alt+B`).
    pub fn move_word_left(&mut self) {
        self.cursor = prev_word_boundary(&self.text, self.cursor);
    }

    /// Moves the cursor right to the end of the next word (`Alt+Right` / `Alt+F`).
    pub fn move_word_right(&mut self) {
        self.cursor = next_word_boundary(&self.text, self.cursor);
    }

    /// Inserts a single character at the cursor and advances the cursor past it.
    pub fn insert_char(&mut self, ch: char) -> bool {
        if ch == '\r' || ch == '\n' {
            return false;
        }
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
        true
    }

    /// Inserts `raw` at the cursor after sanitizing newlines/tabs into single spaces and
    /// stripping other control characters. Returns `true` if any text was inserted.
    pub fn paste(&mut self, raw: &str) -> bool {
        let sanitized = sanitize_single_line_paste(raw);
        if sanitized.is_empty() {
            return false;
        }
        self.text.insert_str(self.cursor, &sanitized);
        self.cursor += sanitized.len();
        true
    }

    /// Inserts `raw` at the cursor, first sanitizing newlines into spaces and then mapping/filtering
    /// each character with `map_char` (used e.g. for uppercase alphanumeric project keys).
    pub fn paste_filtered<F>(&mut self, raw: &str, mut map_char: F) -> bool
    where
        F: FnMut(char) -> Option<char>,
    {
        let sanitized = sanitize_single_line_paste(raw);
        let filtered: String = sanitized.chars().filter_map(&mut map_char).collect();
        if filtered.is_empty() {
            return false;
        }
        self.text.insert_str(self.cursor, &filtered);
        self.cursor += filtered.len();
        true
    }

    /// Deletes the extended grapheme cluster immediately before the cursor (`Backspace`).
    pub fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let start = self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(idx, _)| idx);
        self.text.drain(start..self.cursor);
        self.cursor = start;
        true
    }

    /// Deletes the extended grapheme cluster at/after the cursor (`Delete`).
    pub fn delete(&mut self) -> bool {
        if self.cursor >= self.text.len() {
            return false;
        }
        let next_end = self.text[self.cursor..]
            .grapheme_indices(true)
            .next()
            .map_or(self.text.len(), |(_, g)| self.cursor + g.len());
        self.text.drain(self.cursor..next_end);
        true
    }

    /// Deletes from the start of the previous word up to the cursor (`Ctrl+W` / `Alt+Backspace`).
    pub fn delete_word_back(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let start = prev_word_boundary(&self.text, self.cursor);
        if start == self.cursor {
            return false;
        }
        self.text.drain(start..self.cursor);
        self.cursor = start;
        true
    }

    /// Deletes the path segment immediately before the cursor (back to the previous `/` or `\`),
    /// preserving any text after the cursor. Used by `Ctrl+W` in the Upload Attachment modal.
    pub fn delete_path_segment_back(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let prefix = &self.text[..self.cursor];
        let trimmed_end = prefix.trim_end_matches(['/', '\\']).len();
        let start = match prefix[..trimmed_end].rfind(['/', '\\']) {
            Some(pos) => pos + 1,
            None => 0,
        };
        if start == self.cursor {
            return false;
        }
        self.text.drain(start..self.cursor);
        self.cursor = start;
        true
    }

    /// Deletes everything from the start of the input up to the cursor (`Ctrl+U`).
    pub fn delete_to_start(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.text.drain(..self.cursor);
        self.cursor = 0;
        true
    }

    /// Deletes everything from the cursor to the end of the input (`Ctrl+K`).
    pub fn delete_to_end(&mut self) -> bool {
        if self.cursor >= self.text.len() {
            return false;
        }
        self.text.truncate(self.cursor);
        true
    }

    /// Handles a standard single-line editing [`KeyEvent`].
    ///
    /// Callers should handle context-specific bindings (such as `Enter`, `Esc`, `Tab`, `Up`/`Down`,
    /// `Ctrl+K` for picker previous, `Ctrl+E` for composer, `Home`/`End` in link picker) *before*
    /// delegating here so existing context meanings always win.
    pub fn handle_key(&mut self, key: KeyEvent) -> InputKeyOutcome {
        self.handle_key_filtered(key, Some)
    }

    /// Handles a single-line editing [`KeyEvent`] with an optional printable character transform/filter.
    pub fn handle_key_filtered<F>(&mut self, key: KeyEvent, map_char: F) -> InputKeyOutcome
    where
        F: FnOnce(char) -> Option<char>,
    {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::META);
        let super_mod = key.modifiers.contains(KeyModifiers::SUPER);
        let hyper = key.modifiers.contains(KeyModifiers::HYPER);

        if hyper {
            return InputKeyOutcome::Ignored;
        }

        // Cmd+Left / Cmd+Right -> start / end (on terminals reporting Super/Cmd).
        if super_mod && !ctrl && !alt {
            return match key.code {
                KeyCode::Left => {
                    self.move_home();
                    InputKeyOutcome::CursorMoved
                }
                KeyCode::Right => {
                    self.move_end();
                    InputKeyOutcome::CursorMoved
                }
                _ => InputKeyOutcome::Ignored,
            };
        }
        if super_mod {
            return InputKeyOutcome::Ignored;
        }

        // Ctrl bindings (without Alt).
        if ctrl && !alt {
            return match key.code {
                KeyCode::Char('a' | 'A') => {
                    self.move_home();
                    InputKeyOutcome::CursorMoved
                }
                KeyCode::Char('e' | 'E') => {
                    self.move_end();
                    InputKeyOutcome::CursorMoved
                }
                KeyCode::Char('u' | 'U') => {
                    if self.delete_to_start() {
                        InputKeyOutcome::Changed
                    } else {
                        InputKeyOutcome::CursorMoved
                    }
                }
                KeyCode::Char('k' | 'K') => {
                    if self.delete_to_end() {
                        InputKeyOutcome::Changed
                    } else {
                        InputKeyOutcome::CursorMoved
                    }
                }
                KeyCode::Char('w' | 'W') => {
                    if self.delete_word_back() {
                        InputKeyOutcome::Changed
                    } else {
                        InputKeyOutcome::CursorMoved
                    }
                }
                _ => InputKeyOutcome::Ignored,
            };
        }

        // Alt / Option bindings (without Ctrl).
        if alt && !ctrl {
            return match key.code {
                KeyCode::Left | KeyCode::Char('b' | 'B') => {
                    self.move_word_left();
                    InputKeyOutcome::CursorMoved
                }
                KeyCode::Right | KeyCode::Char('f' | 'F') => {
                    self.move_word_right();
                    InputKeyOutcome::CursorMoved
                }
                KeyCode::Backspace => {
                    if self.delete_word_back() {
                        InputKeyOutcome::Changed
                    } else {
                        InputKeyOutcome::CursorMoved
                    }
                }
                _ => InputKeyOutcome::Ignored,
            };
        }

        if ctrl || alt {
            return InputKeyOutcome::Ignored;
        }

        // Plain / Shift navigation and text editing.
        match key.code {
            KeyCode::Left => {
                self.move_left();
                InputKeyOutcome::CursorMoved
            }
            KeyCode::Right => {
                self.move_right();
                InputKeyOutcome::CursorMoved
            }
            KeyCode::Home => {
                self.move_home();
                InputKeyOutcome::CursorMoved
            }
            KeyCode::End => {
                self.move_end();
                InputKeyOutcome::CursorMoved
            }
            KeyCode::Backspace => {
                if self.backspace() {
                    InputKeyOutcome::Changed
                } else {
                    InputKeyOutcome::CursorMoved
                }
            }
            KeyCode::Delete => {
                if self.delete() {
                    InputKeyOutcome::Changed
                } else {
                    InputKeyOutcome::CursorMoved
                }
            }
            KeyCode::Char(c) if !has_non_text_modifier(key.modifiers) => {
                if let Some(mapped) = map_char(c)
                    && self.insert_char(mapped)
                {
                    InputKeyOutcome::Changed
                } else {
                    InputKeyOutcome::Ignored
                }
            }
            _ => InputKeyOutcome::Ignored,
        }
    }

    /// Computes the visible horizontal slice of this input fitted within `max_cols` terminal cells,
    /// guaranteeing the cursor is always visible and never splitting extended grapheme clusters.
    #[must_use]
    pub fn window(&self, max_cols: usize) -> InputWindow<'_> {
        if max_cols == 0 {
            return InputWindow {
                clipped_left: false,
                clipped_right: false,
                before_cursor: "",
                at_cursor: None,
                show_end_cursor: false,
                after_cursor: "",
                cursor_col: 0,
                total_width: 0,
            };
        }

        let graphemes: Vec<GraphemeSpan> = self
            .text
            .grapheme_indices(true)
            .map(|(start, g)| GraphemeSpan {
                start,
                end: start + g.len(),
                width: UnicodeWidthStr::width(g),
            })
            .collect();
        let n = graphemes.len();

        let cursor_idx = if self.cursor >= self.text.len() {
            n
        } else {
            graphemes
                .iter()
                .position(|g| g.start == self.cursor)
                .unwrap_or(n)
        };

        let total_text_w: usize = graphemes.iter().map(|g| g.width).sum();
        let trailing_cursor_w = usize::from(cursor_idx == n);
        let total_needed = total_text_w + trailing_cursor_w;

        // Fast path: everything fits with zero horizontal scrolling.
        if total_needed <= max_cols {
            let before_cursor = &self.text[..self.cursor];
            let (at_cursor, after_cursor) = if cursor_idx < n {
                let g = &graphemes[cursor_idx];
                (Some(&self.text[g.start..g.end]), &self.text[g.end..])
            } else {
                (None, "")
            };
            let cursor_col = graphemes[..cursor_idx].iter().map(|g| g.width).sum();
            return InputWindow {
                clipped_left: false,
                clipped_right: false,
                before_cursor,
                at_cursor,
                show_end_cursor: cursor_idx == n,
                after_cursor,
                cursor_col,
                total_width: total_needed,
            };
        }

        // Degenerate 1-column viewport: show only the cursor cell if possible.
        if max_cols == 1 {
            if cursor_idx == n {
                return InputWindow {
                    clipped_left: false,
                    clipped_right: false,
                    before_cursor: "",
                    at_cursor: None,
                    show_end_cursor: true,
                    after_cursor: "",
                    cursor_col: 0,
                    total_width: 1,
                };
            }
            let g = &graphemes[cursor_idx];
            if g.width <= 1 {
                return InputWindow {
                    clipped_left: false,
                    clipped_right: false,
                    before_cursor: "",
                    at_cursor: Some(&self.text[g.start..g.end]),
                    show_end_cursor: false,
                    after_cursor: "",
                    cursor_col: 0,
                    total_width: g.width,
                };
            }
            return InputWindow {
                clipped_left: true,
                clipped_right: false,
                before_cursor: "",
                at_cursor: None,
                show_end_cursor: false,
                after_cursor: "",
                cursor_col: 0,
                total_width: 1,
            };
        }

        // Case 1: cursor sits at the very end -> anchor to right edge with leading `…` + trailing `█`.
        if cursor_idx == n {
            let text_budget = max_cols.saturating_sub(2); // 1 for `…`, 1 for `█`
            let mut start_idx = n;
            let mut used = 0_usize;
            while start_idx > 0 {
                let w = graphemes[start_idx - 1].width;
                if used + w > text_budget {
                    break;
                }
                start_idx -= 1;
                used += w;
            }
            let start_byte = graphemes
                .get(start_idx)
                .map_or(self.text.len(), |g| g.start);
            return InputWindow {
                clipped_left: true,
                clipped_right: false,
                before_cursor: &self.text[start_byte..],
                at_cursor: None,
                show_end_cursor: true,
                after_cursor: "",
                cursor_col: 1 + used,
                total_width: 1 + used + 1,
            };
        }

        // Cursor sits on `graphemes[cursor_idx]`.
        let cursor_g = &graphemes[cursor_idx];
        let cursor_w = cursor_g.width;

        // If the cursor grapheme itself fills or exceeds max_cols (e.g. width-2 CJK/emoji in 2 cols):
        if cursor_w >= max_cols {
            if cursor_w == max_cols {
                return InputWindow {
                    clipped_left: false,
                    clipped_right: false,
                    before_cursor: "",
                    at_cursor: Some(&self.text[cursor_g.start..cursor_g.end]),
                    show_end_cursor: false,
                    after_cursor: "",
                    cursor_col: 0,
                    total_width: cursor_w,
                };
            }
            return InputWindow {
                clipped_left: false,
                clipped_right: true,
                before_cursor: "",
                at_cursor: None,
                show_end_cursor: false,
                after_cursor: "",
                cursor_col: 0,
                total_width: 1,
            };
        }

        let prefix_w: usize = graphemes[..cursor_idx].iter().map(|g| g.width).sum();
        let suffix_from_cursor_w: usize = graphemes[cursor_idx..].iter().map(|g| g.width).sum();
        let lookahead = 2_usize.min(max_cols.saturating_sub(1) / 4);

        // Case 2: cursor near start -> anchor at index 0, clip only on the right (`text…`).
        let single_ellipsis_budget = max_cols - 1;
        let right_margin = if cursor_idx + 1 < n { lookahead } else { 0 };
        if prefix_w + cursor_w + right_margin <= single_ellipsis_budget {
            let mut end_idx = cursor_idx + 1;
            let mut used = prefix_w + cursor_w;
            while end_idx < n {
                let w = graphemes[end_idx].width;
                if used + w > single_ellipsis_budget {
                    break;
                }
                used += w;
                end_idx += 1;
            }
            let clipped_right = end_idx < n;
            let end_byte = graphemes.get(end_idx).map_or(self.text.len(), |g| g.start);
            return InputWindow {
                clipped_left: false,
                clipped_right,
                before_cursor: &self.text[..cursor_g.start],
                at_cursor: Some(&self.text[cursor_g.start..cursor_g.end]),
                show_end_cursor: false,
                after_cursor: &self.text[cursor_g.end..end_byte],
                cursor_col: prefix_w,
                total_width: used + usize::from(clipped_right),
            };
        }

        // Case 3: cursor near end -> anchor at index `n`, clip only on the left (`…text`).
        let left_margin = if cursor_idx > 0 { lookahead } else { 0 };
        if suffix_from_cursor_w + left_margin <= single_ellipsis_budget {
            let mut start_idx = cursor_idx;
            let mut used = suffix_from_cursor_w;
            while start_idx > 0 {
                let w = graphemes[start_idx - 1].width;
                if used + w > single_ellipsis_budget {
                    break;
                }
                start_idx -= 1;
                used += w;
            }
            let clipped_left = start_idx > 0;
            let start_byte = graphemes[start_idx].start;
            let before_w: usize = graphemes[start_idx..cursor_idx]
                .iter()
                .map(|g| g.width)
                .sum();
            return InputWindow {
                clipped_left,
                clipped_right: false,
                before_cursor: &self.text[start_byte..cursor_g.start],
                at_cursor: Some(&self.text[cursor_g.start..cursor_g.end]),
                show_end_cursor: false,
                after_cursor: &self.text[cursor_g.end..],
                cursor_col: usize::from(clipped_left) + before_w,
                total_width: usize::from(clipped_left) + used,
            };
        }

        // Case 4: cursor in the middle -> show `…<before><cursor><after>…`.
        let inner_budget = max_cols.saturating_sub(2);
        if cursor_w > inner_budget {
            // Very narrow viewport (e.g. max_cols == 3 with width-2 cursor): keep one ellipsis.
            let show_left = cursor_idx > 0;
            let show_right = !show_left && cursor_idx + 1 < n;
            return InputWindow {
                clipped_left: show_left,
                clipped_right: show_right,
                before_cursor: "",
                at_cursor: Some(&self.text[cursor_g.start..cursor_g.end]),
                show_end_cursor: false,
                after_cursor: "",
                cursor_col: usize::from(show_left),
                total_width: usize::from(show_left) + cursor_w + usize::from(show_right),
            };
        }

        let before_target = (inner_budget - cursor_w) / 2;
        let mut start_idx = cursor_idx;
        let mut before_w = 0_usize;
        while start_idx > 0 {
            let w = graphemes[start_idx - 1].width;
            if before_w + w > before_target {
                break;
            }
            start_idx -= 1;
            before_w += w;
        }

        let mut end_idx = cursor_idx + 1;
        let mut used = before_w + cursor_w;
        while end_idx < n {
            let w = graphemes[end_idx].width;
            if used + w > inner_budget {
                break;
            }
            used += w;
            end_idx += 1;
        }

        // Use any leftover width on the left side.
        while start_idx > 0 {
            let w = graphemes[start_idx - 1].width;
            if used + w > inner_budget {
                break;
            }
            start_idx -= 1;
            before_w += w;
            used += w;
        }

        let clipped_left = start_idx > 0;
        let clipped_right = end_idx < n;
        let start_byte = graphemes[start_idx].start;
        let end_byte = graphemes.get(end_idx).map_or(self.text.len(), |g| g.start);

        InputWindow {
            clipped_left,
            clipped_right,
            before_cursor: &self.text[start_byte..cursor_g.start],
            at_cursor: Some(&self.text[cursor_g.start..cursor_g.end]),
            show_end_cursor: false,
            after_cursor: &self.text[cursor_g.end..end_byte],
            cursor_col: usize::from(clipped_left) + before_w,
            total_width: usize::from(clipped_left) + used + usize::from(clipped_right),
        }
    }
}

impl From<String> for TextInput {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&str> for TextInput {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl AsRef<str> for TextInput {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for TextInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl PartialEq<str> for TextInput {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for TextInput {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl PartialEq<String> for TextInput {
    fn eq(&self, other: &String) -> bool {
        &self.text == other
    }
}

#[derive(Debug, Clone, Copy)]
struct GraphemeSpan {
    start: usize,
    end: usize,
    width: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GraphemeClass {
    Whitespace,
    Word,
    Punct,
}

fn classify_grapheme(g: &str) -> GraphemeClass {
    if g.chars().all(char::is_whitespace) {
        GraphemeClass::Whitespace
    } else if g.chars().any(|c| c.is_alphanumeric() || c == '_') {
        GraphemeClass::Word
    } else {
        GraphemeClass::Punct
    }
}

fn prev_word_boundary(text: &str, cursor: usize) -> usize {
    if cursor == 0 {
        return 0;
    }
    let graphemes: Vec<(usize, &str)> = text[..cursor].grapheme_indices(true).collect();
    let mut i = graphemes.len();

    // Skip trailing whitespace before the cursor.
    while i > 0 && classify_grapheme(graphemes[i - 1].1) == GraphemeClass::Whitespace {
        i -= 1;
    }
    if i == 0 {
        return 0;
    }

    // Consume contiguous graphemes of the same non-whitespace class.
    let target_class = classify_grapheme(graphemes[i - 1].1);
    while i > 0 && classify_grapheme(graphemes[i - 1].1) == target_class {
        i -= 1;
    }
    graphemes.get(i).map_or(cursor, |(idx, _)| *idx)
}

fn next_word_boundary(text: &str, cursor: usize) -> usize {
    if cursor >= text.len() {
        return text.len();
    }
    let graphemes: Vec<(usize, &str)> = text[cursor..].grapheme_indices(true).collect();
    let mut i = 0_usize;

    // Skip leading whitespace at/after the cursor.
    while i < graphemes.len() && classify_grapheme(graphemes[i].1) == GraphemeClass::Whitespace {
        i += 1;
    }
    if i >= graphemes.len() {
        return text.len();
    }

    // Consume contiguous graphemes of the same non-whitespace class.
    let target_class = classify_grapheme(graphemes[i].1);
    while i < graphemes.len() && classify_grapheme(graphemes[i].1) == target_class {
        i += 1;
    }

    if i >= graphemes.len() {
        text.len()
    } else {
        cursor + graphemes[i].0
    }
}

/// Sanitizes pasted text for single-line inputs: converts `\r\n`, `\n`, `\r`, and `\t` into
/// single spaces and strips other control characters so pasted strings never corrupt TUI layout.
#[must_use]
pub fn sanitize_single_line_paste(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(' ');
            }
            '\n' | '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    fn alt(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::ALT)
    }

    fn cmd(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::SUPER)
    }

    #[test]
    fn unit_table_editing_operations_across_ascii_vietnamese_nfc_nfd_cjk_emoji() {
        struct Case {
            name: &'static str,
            initial: &'static str,
            insert_mid: &'static str,
            expected_graphemes: usize,
            word_count: usize,
        }

        // Vietnamese NFC: "Sửa lỗi" (7 graphemes, 2 words)
        // Vietnamese NFD: "Su\u{031b}\u{0309}a lo\u{0302}\u{0303}i" (7 graphemes, 2 words)
        // CJK: "日本語 テスト" (7 graphemes, 2 words)
        // Emoji: "🚀 fix 👨‍👩‍👧‍👦 🇻🇳" (9 graphemes: 🚀, ' ', f, i, x, ' ', family, ' ', flag)
        let cases = [
            Case {
                name: "ascii",
                initial: "alpha beta",
                insert_mid: "X",
                expected_graphemes: 10,
                word_count: 2,
            },
            Case {
                name: "vietnamese_nfc",
                initial: "Sửa lỗi",
                insert_mid: "ấ",
                expected_graphemes: 7,
                word_count: 2,
            },
            Case {
                name: "vietnamese_nfd",
                initial: "Su\u{031b}\u{0309}a lo\u{0302}\u{0303}i",
                insert_mid: "a\u{0302}\u{0301}",
                expected_graphemes: 7,
                word_count: 2,
            },
            Case {
                name: "cjk",
                initial: "日本語 テスト",
                insert_mid: "漢",
                expected_graphemes: 7,
                word_count: 2,
            },
            Case {
                name: "emoji_zwj_and_flag",
                initial: "🚀 fix 👨‍👩‍👧‍👦 🇻🇳",
                insert_mid: "👍🏽",
                expected_graphemes: 9,
                word_count: 4,
            },
        ];

        for case in cases {
            // 1. Construction starts cursor at end; Home / End / Ctrl+A / Ctrl+E / Cmd+Left / Cmd+Right.
            let mut input = TextInput::new(case.initial);
            assert_eq!(input.cursor_byte(), case.initial.len(), "{}", case.name);
            assert_eq!(
                input.cursor_grapheme(),
                case.expected_graphemes,
                "{}",
                case.name
            );

            assert_eq!(
                input.handle_key(key(KeyCode::Home)),
                InputKeyOutcome::CursorMoved
            );
            assert_eq!(input.cursor_byte(), 0, "Home {}", case.name);
            assert_eq!(
                input.handle_key(key(KeyCode::End)),
                InputKeyOutcome::CursorMoved
            );
            assert_eq!(input.cursor_byte(), case.initial.len(), "End {}", case.name);
            assert_eq!(input.handle_key(ctrl('a')), InputKeyOutcome::CursorMoved);
            assert_eq!(input.cursor_byte(), 0, "Ctrl+A {}", case.name);
            assert_eq!(input.handle_key(ctrl('e')), InputKeyOutcome::CursorMoved);
            assert_eq!(
                input.cursor_byte(),
                case.initial.len(),
                "Ctrl+E {}",
                case.name
            );
            assert_eq!(
                input.handle_key(cmd(KeyCode::Left)),
                InputKeyOutcome::CursorMoved
            );
            assert_eq!(input.cursor_byte(), 0, "Cmd+Left {}", case.name);
            assert_eq!(
                input.handle_key(cmd(KeyCode::Right)),
                InputKeyOutcome::CursorMoved
            );
            assert_eq!(
                input.cursor_byte(),
                case.initial.len(),
                "Cmd+Right {}",
                case.name
            );

            // 2. Left / Right walk exact grapheme boundaries (never mid-NFD or mid-ZWJ).
            input.move_home();
            let mut visited_right = vec![input.cursor_byte()];
            for _ in 0..case.expected_graphemes {
                input.handle_key(key(KeyCode::Right));
                visited_right.push(input.cursor_byte());
            }
            assert_eq!(
                input.cursor_byte(),
                case.initial.len(),
                "Right walk {}",
                case.name
            );
            // Extra Right at end is a safe no-op.
            input.handle_key(key(KeyCode::Right));
            assert_eq!(input.cursor_byte(), case.initial.len());

            let mut visited_left = vec![input.cursor_byte()];
            for _ in 0..case.expected_graphemes {
                input.handle_key(key(KeyCode::Left));
                visited_left.push(input.cursor_byte());
            }
            assert_eq!(input.cursor_byte(), 0, "Left walk {}", case.name);
            visited_left.reverse();
            assert_eq!(
                visited_left, visited_right,
                "Left/Right symmetry {}",
                case.name
            );

            // 3. Alt+Left / Alt+Right and Alt+B / Alt+F move by words across full string.
            input.move_end();
            for _ in 0..case.word_count {
                assert_eq!(
                    input.handle_key(alt(KeyCode::Left)),
                    InputKeyOutcome::CursorMoved
                );
            }
            assert_eq!(input.cursor_byte(), 0, "Alt+Left to start {}", case.name);

            for _ in 0..case.word_count {
                assert_eq!(
                    input.handle_key(alt(KeyCode::Right)),
                    InputKeyOutcome::CursorMoved
                );
            }
            assert_eq!(
                input.cursor_byte(),
                case.initial.len(),
                "Alt+Right to end {}",
                case.name
            );

            for _ in 0..case.word_count {
                assert_eq!(
                    input.handle_key(alt(KeyCode::Char('b'))),
                    InputKeyOutcome::CursorMoved
                );
            }
            assert_eq!(input.cursor_byte(), 0, "Alt+B to start {}", case.name);

            for _ in 0..case.word_count {
                assert_eq!(
                    input.handle_key(alt(KeyCode::Char('f'))),
                    InputKeyOutcome::CursorMoved
                );
            }
            assert_eq!(
                input.cursor_byte(),
                case.initial.len(),
                "Alt+F to end {}",
                case.name
            );

            // 4. Insert in the middle + Backspace + Delete remove entire grapheme clusters.
            let mut mid = TextInput::new(case.initial);
            mid.move_home();
            mid.move_right();
            mid.move_right();
            let pos_before_insert = mid.cursor_byte();
            assert!(mid.paste(case.insert_mid));
            assert_eq!(
                mid.cursor_byte(),
                pos_before_insert + case.insert_mid.len(),
                "insert mid {}",
                case.name
            );
            assert_eq!(
                mid.handle_key(key(KeyCode::Backspace)),
                InputKeyOutcome::Changed
            );
            assert_eq!(
                mid.text(),
                case.initial,
                "Backspace removes whole cluster {}",
                case.name
            );
            assert_eq!(mid.cursor_byte(), pos_before_insert);

            // Delete removes the grapheme at cursor cleanly.
            let expected_after_del: String = case
                .initial
                .graphemes(true)
                .enumerate()
                .filter_map(|(idx, g)| (idx != 2).then_some(g))
                .collect();
            assert_eq!(
                mid.handle_key(key(KeyCode::Delete)),
                InputKeyOutcome::Changed
            );
            assert_eq!(
                mid.text(),
                expected_after_del,
                "Delete removes whole cluster {}",
                case.name
            );

            // 5. Ctrl+W and Alt+Backspace delete previous word.
            let mut w1 = TextInput::new(case.initial);
            assert_eq!(w1.handle_key(ctrl('w')), InputKeyOutcome::Changed);
            let mut w2 = TextInput::new(case.initial);
            assert_eq!(
                w2.handle_key(alt(KeyCode::Backspace)),
                InputKeyOutcome::Changed
            );
            assert_eq!(
                w1.text(),
                w2.text(),
                "Ctrl+W == Alt+Backspace {}",
                case.name
            );
            assert!(w1.len() < case.initial.len(), "word deleted {}", case.name);

            // 6. Ctrl+U clears to start, keeping suffix intact.
            let mut u = TextInput::new(case.initial);
            u.move_home();
            u.move_right();
            u.move_right();
            let expected_suffix = case.initial[u.cursor_byte()..].to_string();
            assert_eq!(u.handle_key(ctrl('u')), InputKeyOutcome::Changed);
            assert_eq!(
                u.text(),
                expected_suffix,
                "Ctrl+U keeps suffix {}",
                case.name
            );
            assert_eq!(u.cursor_byte(), 0);

            // 7. Ctrl+K deletes to end, keeping prefix intact.
            let mut k = TextInput::new(case.initial);
            k.move_home();
            k.move_right();
            k.move_right();
            let expected_prefix = case.initial[..k.cursor_byte()].to_string();
            assert_eq!(k.handle_key(ctrl('k')), InputKeyOutcome::Changed);
            assert_eq!(
                k.text(),
                expected_prefix,
                "Ctrl+K keeps prefix {}",
                case.name
            );
            assert_eq!(k.cursor_byte(), expected_prefix.len());
        }
    }

    #[test]
    fn paste_turns_newlines_into_spaces_and_inserts_at_cursor() {
        let mut input = TextInput::new("project = PROJ ORDER BY updated");
        // Place cursor right after "PROJ"
        input.move_home();
        for _ in 0..14 {
            input.move_right();
        }
        assert!(input.paste(" AND\r\nstatus = \"In Progress\"\nAND\rpriority = High"));
        assert_eq!(
            input.text(),
            "project = PROJ AND status = \"In Progress\" AND priority = High ORDER BY updated"
        );
        // Cursor sits right before " ORDER BY updated"
        assert_eq!(&input.text()[input.cursor_byte()..], " ORDER BY updated");
    }

    #[test]
    fn window_keeps_cursor_visible_and_respects_max_cols_for_unicode() {
        let samples = [
            "project = PROJ AND sprint in openSprints() AND status != Done ORDER BY updated DESC",
            "Sửa lỗi hiển thị danh sách khi tên dài có dấu tiếng Việt rất dài",
            "Su\u{031b}\u{0309}a lo\u{0302}\u{0303}i hie\u{0302}\u{0309}n thi\u{0323} danh sa\u{0301}ch tie\u{0302}\u{0301}ng Vie\u{0323}\u{0302}t",
            "日本語の長いクエリ文字列を途中で編集するテスト文字列です",
            "🚀 launch 👨‍👩‍👧‍👦 sprint 🇻🇳 update 🔥 status ✅ done 🎉 release",
        ];

        for sample in samples {
            let mut input = TextInput::new(sample);
            let total_g = sample.graphemes(true).count();
            for width in [1, 2, 3, 8, 20, 40] {
                input.move_home();
                for step in 0..=total_g {
                    let win = input.window(width);
                    assert!(
                        win.total_width <= width,
                        "overflowed width={width} step={step} sample={sample:?}: got {win:?}"
                    );
                    if step < total_g && width >= 2 {
                        assert!(
                            win.at_cursor.is_some(),
                            "cursor grapheme missing width={width} step={step} sample={sample:?}"
                        );
                    }
                    let recomputed_w = usize::from(win.clipped_left)
                        + UnicodeWidthStr::width(win.before_cursor)
                        + win.at_cursor.map_or(0, UnicodeWidthStr::width)
                        + usize::from(win.show_end_cursor)
                        + UnicodeWidthStr::width(win.after_cursor)
                        + usize::from(win.clipped_right);
                    assert_eq!(recomputed_w, win.total_width);
                    assert!(recomputed_w <= width);
                    input.move_right();
                }
            }
        }
    }

    #[test]
    fn delete_path_segment_back_respects_cursor_in_middle() {
        let mut input = TextInput::new("assets/screenshots/login-error.png");
        // Place cursor right after "screenshots/"
        input.move_home();
        for _ in 0.."assets/screenshots/".len() {
            input.move_right();
        }
        assert!(input.delete_path_segment_back());
        assert_eq!(input.text(), "assets/login-error.png");
        assert_eq!(input.cursor_byte(), "assets/".len());
    }

    #[test]
    fn unbound_cmd_chords_are_ignored_and_never_insert_chars() {
        let mut input = TextInput::new("abc");
        assert_eq!(
            input.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::SUPER)),
            InputKeyOutcome::Ignored
        );
        assert_eq!(
            input.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::SUPER)),
            InputKeyOutcome::Ignored
        );
        assert_eq!(input.text(), "abc");
    }

    #[test]
    fn char_insert_in_middle_and_boundary_deletes_return_expected_outcomes() {
        // Direct Char insertion in the middle works for ASCII, Vietnamese NFC, CJK, and emoji.
        for (initial, ch, expected) in [
            ("ab", 'X', "aXb"),
            ("Sửa", 'ơ', "Sơửa"),
            ("日本", '語', "日語本"),
            ("🚀✅", '🔥', "🚀🔥✅"),
        ] {
            let mut input = TextInput::new(initial);
            input.move_home();
            input.move_right();
            assert_eq!(
                input.handle_key(key(KeyCode::Char(ch))),
                InputKeyOutcome::Changed
            );
            assert_eq!(input.text(), expected);
        }

        // Deleting at boundaries is a non-mutating no-op (`CursorMoved`, not `Changed`).
        let mut input = TextInput::new("hi");
        assert_eq!(
            input.handle_key(key(KeyCode::Delete)),
            InputKeyOutcome::CursorMoved
        );
        assert_eq!(input.handle_key(ctrl('k')), InputKeyOutcome::CursorMoved);
        input.move_home();
        assert_eq!(
            input.handle_key(key(KeyCode::Backspace)),
            InputKeyOutcome::CursorMoved
        );
        assert_eq!(input.handle_key(ctrl('u')), InputKeyOutcome::CursorMoved);
        assert_eq!(input.handle_key(ctrl('w')), InputKeyOutcome::CursorMoved);
        assert_eq!(
            input.handle_key(alt(KeyCode::Backspace)),
            InputKeyOutcome::CursorMoved
        );
        assert_eq!(input.text(), "hi");
    }
}
