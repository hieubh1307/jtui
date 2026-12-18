//! Dynamic modal form model, validation, payload serialization, and ratatui widgets.
//!
//! Generates typed interactive controls from Jira [`FieldMeta`] (single select, multi-select,
//! text, textarea, number, debounced user picker, and date) plus an optional transition comment.

use std::collections::{BTreeMap, BTreeSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};
use ratatui_textarea::{CursorMove, DataCursor, TextArea, WrapMode};
use serde_json::{Map, Value, json};

use crate::app::{
    CreateIssueOverlay, CreateIssueStep, CreateIssueTypePickerState, CreatePickerItem,
    EditFieldOverlay, EditFieldStep, FieldPickerState, TextInput, TransitionOverlay,
    TransitionStep, has_non_text_modifier,
};
use crate::config::IssueTemplate;
use crate::doc::compose::{doc_to_markdown, markdown_to_adf, markdown_to_wiki};
use crate::domain::{AllowedValue, DeploymentType, FieldMeta, Issue, IssueTypeMeta, User};
use crate::ui::layout::{
    clear_modal_area, fit_to_width, render_themed_textarea, text_input_spans, truncate_to_width,
};
use crate::ui::theme::Theme;

/// Special field key used for the optional transition note/comment field.
pub const TRANSITION_COMMENT_KEY: &str = "__transition_comment";

/// Structured error returned when submitting a form to Jira fails.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FormSubmitError {
    /// Top-level error messages (Jira `errorMessages` or transport errors).
    pub messages: Vec<String>,
    /// Per-field validation errors keyed by Jira field key (`errors` object).
    pub field_errors: BTreeMap<String, String>,
}

impl FormSubmitError {
    /// Creates a single top-level error without field-level bindings.
    #[must_use]
    pub fn general(message: impl Into<String>) -> Self {
        Self {
            messages: vec![message.into()],
            field_errors: BTreeMap::new(),
        }
    }

    /// Returns `true` when neither general messages nor field errors are present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty() && self.field_errors.is_empty()
    }
}

/// Outcome of routing a key event to a [`FormState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormKeyOutcome {
    /// Key was handled locally inside the form.
    Consumed,
    /// User requested form submission (`Ctrl+S` or `Alt+Enter`).
    Submit,
    /// User pressed `Esc` to step back / cancel the form.
    Cancel,
    /// A user-picker field's query changed and needs a debounced assignable-user lookup.
    SearchUsers {
        /// Jira field key owning the picker.
        field_key: String,
        /// Search query typed by the user.
        query: String,
        /// Monotonic per-field sequence number for stale-response filtering.
        seq: u64,
    },
}

/// Interactive single-select option list state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleSelectState {
    /// Available choices from Jira `allowedValues`.
    pub options: Vec<AllowedValue>,
    /// Current inline filter input.
    pub filter: TextInput,
    /// True while typing into the inline `/` filter box.
    pub filtering: bool,
    /// Highlighted row index into filtered options.
    pub cursor: usize,
    /// Selected option index into `options`, if any.
    pub selected: Option<usize>,
}

impl SingleSelectState {
    /// Creates a new single-select state with optional default selection.
    #[must_use]
    pub fn new(options: Vec<AllowedValue>, default_value: Option<&Value>) -> Self {
        let selected = default_value.and_then(|v| match_option_index(&options, v));
        let cursor = selected.unwrap_or(0);
        Self {
            options,
            filter: TextInput::empty(),
            filtering: false,
            cursor,
            selected,
        }
    }

    /// Returns option indices matching the active inline filter.
    #[must_use]
    pub fn filtered_indices(&self) -> Vec<usize> {
        filter_allowed_indices(&self.options, self.filter.as_str())
    }

    /// Returns the currently selected option, if any.
    #[must_use]
    pub fn selected_option(&self) -> Option<&AllowedValue> {
        self.selected.and_then(|i| self.options.get(i))
    }
}

/// Interactive multi-select checklist (components, versions, labels, multi-options).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiSelectState {
    /// Available choices (populated from `allowedValues` plus any free-entry items).
    pub options: Vec<AllowedValue>,
    /// True when arbitrary string tags can be added (e.g. Jira `labels`).
    pub free_entry: bool,
    /// Inline filter / new-tag input buffer.
    pub filter: TextInput,
    /// True while typing inside the inline filter / tag entry box.
    pub filtering: bool,
    /// Highlighted row index into filtered options.
    pub cursor: usize,
    /// Selected option indices into `options`.
    pub selected: BTreeSet<usize>,
}

impl MultiSelectState {
    /// Creates a new multi-select state from Jira metadata options and defaults.
    #[must_use]
    pub fn new(
        mut options: Vec<AllowedValue>,
        free_entry: bool,
        default_value: Option<&Value>,
    ) -> Self {
        let mut selected = BTreeSet::new();
        if let Some(Value::Array(items)) = default_value {
            for item in items {
                if let Some(idx) = match_option_index(&options, item) {
                    selected.insert(idx);
                } else if free_entry
                    && let Some(s) = item.as_str()
                    && !s.trim().is_empty()
                {
                    let idx = options.len();
                    options.push(AllowedValue {
                        id: String::new(),
                        name: s.trim().to_string(),
                        description: None,
                    });
                    selected.insert(idx);
                }
            }
        }
        Self {
            options,
            free_entry,
            filter: TextInput::empty(),
            filtering: false,
            cursor: 0,
            selected,
        }
    }

    /// Returns option indices matching the active inline filter.
    #[must_use]
    pub fn filtered_indices(&self) -> Vec<usize> {
        filter_allowed_indices(&self.options, self.filter.as_str())
    }

    /// Returns selected options in deterministic order.
    #[must_use]
    pub fn selected_options(&self) -> Vec<&AllowedValue> {
        self.selected
            .iter()
            .filter_map(|&idx| self.options.get(idx))
            .collect()
    }

    fn toggle_highlighted(&mut self) {
        let filtered = self.filtered_indices();
        if let Some(&opt_idx) = filtered.get(self.cursor)
            && !self.selected.remove(&opt_idx)
        {
            self.selected.insert(opt_idx);
        }
    }

    fn add_free_entry_tag(&mut self) {
        let trimmed = self.filter.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        if let Some(existing) = self
            .options
            .iter()
            .position(|o| o.name.eq_ignore_ascii_case(&trimmed))
        {
            self.selected.insert(existing);
        } else {
            let idx = self.options.len();
            self.options.push(AllowedValue {
                id: String::new(),
                name: trimmed,
                description: None,
            });
            self.selected.insert(idx);
        }
        self.filter.clear();
        self.cursor = 0;
    }
}

/// Interactive assignable-user search picker with debounced backend lookups.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UserPickerState {
    /// Current search query typed by the user.
    pub query: TextInput,
    /// Confirmed selected user, if any.
    pub selected: Option<User>,
    /// Authenticated current user used to resolve the `"me"` shortcut.
    pub me_user: Option<User>,
    /// Candidate assignable users returned by Jira.
    pub suggestions: Vec<User>,
    /// Highlighted suggestion index.
    pub cursor: usize,
    /// True while a debounced assignable-user query is pending.
    pub loading: bool,
    /// Monotonic sequence number for discarding stale responses.
    pub search_seq: u64,
    /// Whether an initial suggestion fetch has already been kicked off.
    pub initialized: bool,
}

impl UserPickerState {
    /// Creates a new user picker pre-populated from Jira's optional default user JSON.
    #[must_use]
    pub fn new(default_value: Option<&Value>) -> Self {
        let selected = default_value.and_then(parse_default_user);
        Self {
            query: TextInput::empty(),
            selected,
            me_user: None,
            suggestions: Vec::new(),
            cursor: 0,
            loading: false,
            search_seq: 0,
            initialized: false,
        }
    }
}

/// Multi-line text editor control inside dynamic forms backed by `ratatui_textarea::TextArea`.
///
/// Provides a visible cursor, arrow/Home/End/PageUp/PageDown movement, word/glyph wrapping,
/// and viewport scrolling that follows the cursor automatically.
#[derive(Debug, Clone)]
pub struct FormTextarea {
    inner: Box<TextArea<'static>>,
}

impl PartialEq for FormTextarea {
    fn eq(&self, other: &Self) -> bool {
        self.inner.lines() == other.inner.lines() && self.inner.cursor() == other.inner.cursor()
    }
}

impl Eq for FormTextarea {}

impl FormTextarea {
    /// Creates a new multi-line form textarea initialized with `initial` text and cursor at `(0, 0)`.
    #[must_use]
    pub fn new(initial: &str) -> Self {
        let normalized = initial.replace("\r\n", "\n");
        let lines: Vec<String> = if normalized.is_empty() {
            vec![String::new()]
        } else {
            normalized.split('\n').map(ToString::to_string).collect()
        };
        let mut inner = TextArea::new(lines);
        inner.set_wrap_mode(WrapMode::WordOrGlyph);
        inner.set_cursor_line_style(Style::default());
        Self {
            inner: Box::new(inner),
        }
    }

    /// Returns the full multi-line text buffer joined by `'\n'`.
    #[must_use]
    pub fn text(&self) -> String {
        self.inner.lines().join("\n")
    }

    /// Replaces the entire buffer contents and resets cursor to the top `(0, 0)`.
    pub fn set_text(&mut self, text: &str) {
        *self = Self::new(text);
    }

    /// Returns `true` when the textarea buffer contains no characters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Returns the current `(row, char_col)` cursor position.
    #[must_use]
    pub fn cursor(&self) -> (usize, usize) {
        let DataCursor(row, col) = self.inner.cursor();
        (row, col)
    }

    /// Returns the current `(row_offset, col_offset)` viewport scroll position.
    #[must_use]
    pub fn scroll_offset(&self) -> (u16, u16) {
        self.inner.scroll_offset()
    }

    /// Routes a terminal key event to the textarea, ignoring unbound Super/Hyper/Meta chords.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META)
        {
            return false;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Home {
            self.inner.move_cursor(CursorMove::Top);
            self.inner.move_cursor(CursorMove::Head);
            return false;
        }
        if ctrl && key.code == KeyCode::End {
            self.inner.move_cursor(CursorMove::Bottom);
            self.inner.move_cursor(CursorMove::End);
            return false;
        }
        self.inner.input(key)
    }

    /// Inserts bracketed-pasted text (preserving newlines) at the cursor.
    pub fn paste(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let normalized = text.replace("\r\n", "\n");
        let mut parts = normalized.split('\n');
        if let Some(first) = parts.next() {
            if !first.is_empty() {
                self.inner.insert_str(first);
            }
            for part in parts {
                self.inner.insert_newline();
                if !part.is_empty() {
                    self.inner.insert_str(part);
                }
            }
        }
        true
    }

    /// Returns a reference to the underlying `ratatui_textarea::TextArea` widget.
    #[must_use]
    pub fn widget(&self) -> &TextArea<'static> {
        &self.inner
    }
}

/// Typed field widget backing a single [`FormField`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldControl {
    /// Single choice from a radio list.
    SingleSelect(SingleSelectState),
    /// Multiple choices from a checkbox/tag list (components, labels, versions, multi-options).
    MultiSelect(MultiSelectState),
    /// Single-line text entry.
    Text {
        /// Current text input buffer with cursor.
        value: TextInput,
    },
    /// Multi-line text area (transition notes, custom textarea fields, create-issue description).
    Textarea(FormTextarea),
    /// Numeric input validated as finite float/integer.
    Number {
        /// Raw typed numeric input with cursor.
        raw: TextInput,
    },
    /// Calendar date (`YYYY-MM-DD`) or datetime input.
    Date {
        /// Raw typed date input with cursor.
        raw: TextInput,
        /// True when schema type is `"datetime"`.
        include_time: bool,
    },
    /// Searchable assignable-user picker.
    UserPicker(UserPickerState),
}

/// Single field entry inside a dynamic [`FormState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormField {
    /// Underlying Jira field metadata (or synthetic metadata for the optional transition note).
    pub meta: FieldMeta,
    /// True when this entry represents the optional transition comment rather than a Jira field.
    pub is_comment: bool,
    /// Typed interactive control state.
    pub control: FieldControl,
    /// Client-side validation error message shown beneath the field.
    pub client_error: Option<String>,
    /// Server-side validation error returned by Jira's `errors` map.
    pub server_error: Option<String>,
}

impl FormField {
    /// Generates an appropriate [`FormField`] widget from Jira [`FieldMeta`].
    #[must_use]
    pub fn from_meta(meta: FieldMeta) -> Self {
        let control = control_from_meta(&meta);
        Self {
            meta,
            is_comment: false,
            control,
            client_error: None,
            server_error: None,
        }
    }

    /// Generates a [`FormField`] pre-populated with the current value from `issue` for editing.
    #[must_use]
    pub fn from_meta_for_edit(
        meta: FieldMeta,
        issue: Option<&Issue>,
        current_user: Option<&User>,
    ) -> Self {
        let mut field = Self::from_meta(meta);
        if let FieldControl::UserPicker(picker) = &mut field.control {
            picker.me_user = current_user.cloned();
        }
        if let Some(issue) = issue {
            seed_control_from_issue(&field.meta, &mut field.control, issue);
        }
        field
    }

    /// Resolves typed user-picker shortcuts (`"me"`, `"none"`/`"unassigned"`) before validation/save.
    pub fn resolve_pending_shortcuts(&mut self) {
        if let FieldControl::UserPicker(picker) = &mut self.control {
            let trimmed = picker.query.trim();
            if trimmed.eq_ignore_ascii_case("me")
                && let Some(me) = picker.me_user.clone()
            {
                picker.selected = Some(me);
                picker.query.clear();
                self.clear_errors();
            } else if !self.meta.required && is_unassign_keyword(trimmed) {
                picker.selected = None;
                picker.query.clear();
                self.clear_errors();
            }
        }
    }

    /// Creates the optional multi-line transition comment field for workflow transition forms.
    #[must_use]
    pub fn transition_comment() -> Self {
        Self {
            meta: FieldMeta {
                key: TRANSITION_COMMENT_KEY.to_string(),
                name: "Transition note".to_string(),
                required: false,
                schema_type: "string".to_string(),
                ..FieldMeta::default()
            },
            is_comment: true,
            control: FieldControl::Textarea(FormTextarea::new("")),
            client_error: None,
            server_error: None,
        }
    }

    /// Returns the active error message (client validation or Jira server error), if any.
    #[must_use]
    pub fn active_error(&self) -> Option<&str> {
        self.server_error
            .as_deref()
            .or(self.client_error.as_deref())
    }

    /// Returns `true` when this field currently holds a non-empty user value.
    #[must_use]
    pub fn has_value(&self) -> bool {
        match &self.control {
            FieldControl::SingleSelect(s) => s.selected_option().is_some(),
            FieldControl::MultiSelect(m) => !m.selected.is_empty(),
            FieldControl::Text { value } => !value.trim().is_empty(),
            FieldControl::Textarea(ta) => !ta.text().trim().is_empty(),
            FieldControl::Number { raw } | FieldControl::Date { raw, .. } => !raw.trim().is_empty(),
            FieldControl::UserPicker(u) => u.selected.is_some(),
        }
    }

    /// Returns `true` when this field satisfies both requiredness and format constraints.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.check_validation().is_none()
    }

    /// Validates this field and returns an error description if invalid.
    #[must_use]
    pub fn check_validation(&self) -> Option<String> {
        if self.meta.required && !self.has_value() {
            return Some(format!("{} is required", self.meta.name));
        }
        match &self.control {
            FieldControl::Number { raw } => {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    match trimmed.parse::<f64>() {
                        Ok(n) if n.is_finite() => {}
                        _ => return Some("Must be a valid number".to_string()),
                    }
                }
            }
            FieldControl::Date { raw, include_time } => {
                let trimmed = raw.trim();
                if !trimmed.is_empty() && !is_valid_date_input(trimmed, *include_time) {
                    let hint = if *include_time {
                        "Use YYYY-MM-DD or YYYY-MM-DDTHH:MM"
                    } else {
                        "Use YYYY-MM-DD (e.g. 2026-12-22)"
                    };
                    return Some(hint.to_string());
                }
            }
            _ => {}
        }
        None
    }

    /// Clears transient client/server errors after the user edits this field.
    pub fn clear_errors(&mut self) {
        self.client_error = None;
        self.server_error = None;
    }

    /// Serializes this field's value into Jira's `fields.<key>` JSON shape.
    ///
    /// Returns `None` when the field is unset or is the synthetic transition comment.
    #[must_use]
    pub fn to_jira_value(&self, deployment: DeploymentType) -> Option<Value> {
        if self.is_comment {
            return None;
        }
        match &self.control {
            FieldControl::SingleSelect(s) => {
                let opt = s.selected_option()?;
                if self.meta.schema_type.eq_ignore_ascii_case("string") {
                    Some(Value::String(opt.name.clone()))
                } else {
                    Some(option_to_jira_object(opt))
                }
            }
            FieldControl::MultiSelect(m) => {
                let chosen = m.selected_options();
                if chosen.is_empty() {
                    return None;
                }
                let is_string_array = self
                    .meta
                    .schema_items
                    .as_deref()
                    .is_some_and(|i| i.eq_ignore_ascii_case("string"))
                    || self
                        .meta
                        .schema_system
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case("labels"))
                    || self.meta.key.eq_ignore_ascii_case("labels");
                if is_string_array {
                    Some(Value::Array(
                        chosen
                            .into_iter()
                            .map(|o| Value::String(o.name.clone()))
                            .collect(),
                    ))
                } else {
                    Some(Value::Array(
                        chosen.into_iter().map(option_to_jira_object).collect(),
                    ))
                }
            }
            FieldControl::Text { value } => {
                serialize_text_field(&self.meta, value.as_str(), deployment)
            }
            FieldControl::Textarea(ta) => {
                let value = ta.text();
                serialize_text_field(&self.meta, &value, deployment)
            }
            FieldControl::Number { raw } => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return None;
                }
                if let Ok(i) = trimmed.parse::<i64>() {
                    Some(json!(i))
                } else if let Ok(f) = trimmed.parse::<f64>()
                    && f.is_finite()
                {
                    serde_json::Number::from_f64(f).map(Value::Number)
                } else {
                    None
                }
            }
            FieldControl::Date { raw, .. } => {
                let trimmed = raw.trim();
                (!trimmed.is_empty()).then(|| Value::String(trimmed.to_string()))
            }
            FieldControl::UserPicker(u) => {
                let user = u.selected.as_ref()?;
                if deployment.is_cloud() {
                    Some(json!({ "accountId": user.id }))
                } else {
                    Some(json!({ "name": user.id }))
                }
            }
        }
    }

    /// Serializes this field for an explicit `PUT /issue/{key}` edit, preserving cleared values (`[]` or `null`).
    #[must_use]
    pub fn to_jira_edit_value(&self, deployment: DeploymentType) -> Value {
        if let Some(value) = self.to_jira_value(deployment) {
            return value;
        }
        match &self.control {
            FieldControl::MultiSelect(_) => Value::Array(Vec::new()),
            _ => Value::Null,
        }
    }

    /// Formats a short human-readable summary of this field's edit value (including cleared values).
    #[must_use]
    pub fn edit_preview_summary(&self) -> String {
        if let FieldControl::UserPicker(picker) = &self.control {
            let trimmed = picker.query.trim();
            if trimmed.eq_ignore_ascii_case("me")
                && let Some(me) = &picker.me_user
            {
                return format!("@{}", me.short_handle());
            }
            if !self.meta.required && is_unassign_keyword(trimmed) {
                return "unassigned".to_string();
            }
        }
        if let Some(summary) = self.preview_summary() {
            return summary;
        }
        match &self.control {
            FieldControl::MultiSelect(_) => "[]".to_string(),
            FieldControl::UserPicker(_) => "unassigned".to_string(),
            _ => "null".to_string(),
        }
    }

    /// Formats a short human-readable summary of this field's selected value for payload preview.
    #[must_use]
    pub fn preview_summary(&self) -> Option<String> {
        if self.is_comment {
            return None;
        }
        match &self.control {
            FieldControl::SingleSelect(s) => s.selected_option().map(|o| o.name.clone()),
            FieldControl::MultiSelect(m) => {
                let names: Vec<&str> = m
                    .selected_options()
                    .into_iter()
                    .map(|o| o.name.as_str())
                    .collect();
                (!names.is_empty()).then(|| format!("[{}]", names.join(", ")))
            }
            FieldControl::Text { value } => {
                let trimmed = value.trim();
                (!trimmed.is_empty()).then(|| format!("\"{}\"", truncate_to_width(trimmed, 24)))
            }
            FieldControl::Textarea(ta) => {
                let text = ta.text();
                let trimmed = text.trim();
                (!trimmed.is_empty()).then(|| format!("\"{}\"", truncate_to_width(trimmed, 24)))
            }
            FieldControl::Number { raw } | FieldControl::Date { raw, .. } => {
                let trimmed = raw.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            }
            FieldControl::UserPicker(u) => u
                .selected
                .as_ref()
                .map(|user| format!("@{}", user.short_handle())),
        }
    }

    /// Returns a concise descriptor label suffix for the field title (e.g. `multi-select`, `required`).
    #[must_use]
    pub fn kind_hint(&self) -> &'static str {
        if self.is_comment {
            return "optional";
        }
        match &self.control {
            FieldControl::MultiSelect(m) if m.free_entry => "tags / multi-select",
            FieldControl::MultiSelect(_) => "multi-select",
            FieldControl::SingleSelect(_) if self.meta.required => "required",
            FieldControl::SingleSelect(_) => "select",
            FieldControl::UserPicker(_) => "user picker",
            FieldControl::Date {
                include_time: true, ..
            } => "datetime",
            FieldControl::Date { .. } => "YYYY-MM-DD",
            FieldControl::Number { .. } => "number",
            FieldControl::Textarea(_) if is_description_field(&self.meta) => {
                "Markdown · Ctrl+E composer"
            }
            FieldControl::Textarea(_) => "multiline",
            FieldControl::Text { .. } if self.meta.required => "required",
            FieldControl::Text { .. } => "text",
        }
    }

    /// Returns `true` when this field is currently in an inline filter sub-mode.
    #[must_use]
    pub fn is_sub_filtering(&self) -> bool {
        match &self.control {
            FieldControl::SingleSelect(s) => s.filtering,
            FieldControl::MultiSelect(m) => m.filtering,
            _ => false,
        }
    }

    /// Exits any inline filter sub-mode on this field.
    pub fn exit_sub_filter(&mut self) {
        match &mut self.control {
            FieldControl::SingleSelect(s) => s.filtering = false,
            FieldControl::MultiSelect(m) => m.filtering = false,
            _ => {}
        }
    }
}

/// Complete dynamic form state built from a list of Jira [`FieldMeta`] definitions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FormState {
    /// Ordered form fields (plus optional transition note when enabled).
    pub fields: Vec<FormField>,
    /// Index of the currently focused field.
    pub focused: usize,
    /// Top-level error messages from Jira (`errorMessages` or unmapped field errors).
    pub form_errors: Vec<String>,
    /// True once the user has attempted validation/submission at least once.
    pub validation_attempted: bool,
    /// True once the user has modified any field value in this form.
    pub dirty: bool,
}

impl FormState {
    /// Builds a dynamic [`FormState`] from Jira [`FieldMeta`] entries.
    #[must_use]
    pub fn from_fields(fields_meta: &[FieldMeta], include_transition_comment: bool) -> Self {
        let mut fields: Vec<FormField> = fields_meta
            .iter()
            .cloned()
            .map(FormField::from_meta)
            .collect();
        if include_transition_comment {
            fields.push(FormField::transition_comment());
        }
        Self {
            fields,
            focused: 0,
            form_errors: Vec::new(),
            validation_attempted: false,
            dirty: false,
        }
    }

    /// Builds a dynamic [`FormState`] for editing fields on an existing [`Issue`].
    #[must_use]
    pub fn from_edit_fields(
        fields_meta: &[FieldMeta],
        issue: Option<&Issue>,
        current_user: Option<&User>,
    ) -> Self {
        let fields: Vec<FormField> = fields_meta
            .iter()
            .cloned()
            .map(|meta| FormField::from_meta_for_edit(meta, issue, current_user))
            .collect();
        Self {
            fields,
            focused: 0,
            form_errors: Vec::new(),
            validation_attempted: false,
            dirty: false,
        }
    }

    /// Builds a single-field edit [`FormState`] pre-populated from a freshly fetched raw Jira JSON value.
    ///
    /// Rejects unsupported Jira schema types or non-null raw values that cannot be faithfully
    /// represented by the form control so callers never overwrite an existing value with a blank.
    pub fn from_edit_field_with_raw(
        meta: FieldMeta,
        raw_value: &Value,
        current_user: Option<&User>,
        deployment: DeploymentType,
    ) -> Result<Self, String> {
        check_field_edit_support(&meta)?;
        let mut field = FormField::from_meta(meta);
        if let FieldControl::UserPicker(picker) = &mut field.control {
            picker.me_user = current_user.cloned();
        }
        seed_control_from_raw_value(&field.meta, &mut field.control, raw_value, deployment)?;
        Ok(Self {
            fields: vec![field],
            focused: 0,
            form_errors: Vec::new(),
            validation_attempted: false,
            dirty: false,
        })
    }

    /// Builds a dynamic [`FormState`] for creating a new issue or sub-task from `create_meta`.
    ///
    /// Excludes `project` and `issuetype` (already selected), excludes `parent` when `parent_key`
    /// is fixed (sub-task creation), excludes `attachment` (uploaded separately in P1c), orders
    /// `summary` and `description` first, wires `me_user` on user pickers, and applies any
    /// configured [`IssueTemplate`] prefill.
    #[must_use]
    pub fn from_create_fields(
        fields_meta: &[FieldMeta],
        parent_key: Option<&str>,
        template: Option<&IssueTemplate>,
        current_user: Option<&User>,
    ) -> Self {
        let mut filtered: Vec<FieldMeta> = fields_meta
            .iter()
            .filter(|meta| {
                let sys = meta
                    .schema_system
                    .as_deref()
                    .unwrap_or(&meta.key)
                    .to_ascii_lowercase();
                let key = meta.key.to_ascii_lowercase();
                if matches!(
                    sys.as_str(),
                    "project" | "issuetype" | "attachment" | "issuelinks"
                ) || matches!(
                    key.as_str(),
                    "project" | "issuetype" | "attachment" | "issuelinks"
                ) {
                    return false;
                }
                if parent_key.is_some() && (sys == "parent" || key == "parent") {
                    return false;
                }
                true
            })
            .cloned()
            .collect();

        filtered.sort_by(|a, b| {
            create_field_rank(a)
                .cmp(&create_field_rank(b))
                .then_with(|| b.required.cmp(&a.required))
                .then_with(|| a.key.cmp(&b.key))
        });

        let mut fields: Vec<FormField> = filtered
            .into_iter()
            .map(|meta| {
                let mut field = FormField::from_meta(meta);
                if let FieldControl::UserPicker(picker) = &mut field.control {
                    picker.me_user = current_user.cloned();
                }
                field
            })
            .collect();

        if let Some(tpl) = template {
            if let Some(prefix) = tpl.summary_prefix.as_deref().filter(|s| !s.is_empty())
                && let Some(summary_field) = fields.iter_mut().find(|f| is_summary_field(&f.meta))
                && let FieldControl::Text { value } = &mut summary_field.control
            {
                value.set_text(prefix);
            }
            if let Some(desc) = tpl.description.as_deref().filter(|s| !s.is_empty())
                && let Some(desc_field) = fields.iter_mut().find(|f| is_description_field(&f.meta))
                && let FieldControl::Textarea(ta) = &mut desc_field.control
            {
                ta.set_text(desc);
            }
        }

        Self {
            fields,
            focused: 0,
            form_errors: Vec::new(),
            validation_attempted: false,
            dirty: false,
        }
    }

    /// Returns `true` if any field value in this form has been modified by the user.
    #[must_use]
    pub const fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Returns `true` when this form includes a `description` rich-text field.
    #[must_use]
    pub fn has_description_field(&self) -> bool {
        self.fields.iter().any(|f| is_description_field(&f.meta))
    }

    /// Returns the current Markdown text of the `description` field, if present.
    #[must_use]
    pub fn description_text(&self) -> String {
        self.fields
            .iter()
            .find(|f| is_description_field(&f.meta))
            .map(|f| match &f.control {
                FieldControl::Textarea(ta) => ta.text(),
                FieldControl::Text { value } => value.text().to_string(),
                _ => String::new(),
            })
            .unwrap_or_default()
    }

    /// Updates the `description` field text from the Markdown composer and focuses it.
    pub fn set_description_text(&mut self, text: String) {
        if let Some((idx, field)) = self
            .fields
            .iter_mut()
            .enumerate()
            .find(|(_, f)| is_description_field(&f.meta))
        {
            match &mut field.control {
                FieldControl::Textarea(ta) => ta.set_text(&text),
                FieldControl::Text { value } => value.set_text(text),
                _ => {}
            }
            field.clear_errors();
            self.focused = idx;
        }
    }

    /// Returns the current trimmed summary text if a `summary` field is present.
    #[must_use]
    pub fn summary_text(&self) -> String {
        self.fields
            .iter()
            .find(|f| is_summary_field(&f.meta))
            .map(|f| match &f.control {
                FieldControl::Text { value } => value.trim().to_string(),
                FieldControl::Textarea(ta) => ta.text().trim().to_string(),
                _ => String::new(),
            })
            .unwrap_or_default()
    }

    /// Formats a compact one-line API payload summary for the create-issue modal preview bar.
    #[must_use]
    pub fn create_payload_preview(
        &self,
        project: &str,
        issue_type_name: &str,
        parent_key: Option<&str>,
    ) -> String {
        let mut parts = vec![
            format!("project={project}"),
            format!("issuetype={issue_type_name}"),
        ];
        if let Some(parent) = parent_key {
            parts.push(format!("parent={parent}"));
        }
        for field in &self.fields {
            if let Some(summary) = field.preview_summary() {
                parts.push(format!("{}={summary}", field.meta.key));
            }
        }
        format!("API Payload Preview: POST /issue  {}", parts.join("  "))
    }

    /// Resolves any pending user-picker text shortcuts (`me` / `none`) across all fields.
    pub fn resolve_pending_shortcuts(&mut self) {
        for field in &mut self.fields {
            field.resolve_pending_shortcuts();
        }
    }

    /// Applies an optional preset filter/query string (e.g. from `:priority`, `:label`, or `:assign <q>`) to the first field.
    pub fn apply_preset_filter(&mut self, preset: &str) {
        let trimmed = preset.trim();
        if trimmed.is_empty() {
            return;
        }
        let Some(field) = self.fields.first_mut() else {
            return;
        };
        match &mut field.control {
            FieldControl::SingleSelect(sel) => {
                sel.filter.set_text(trimmed);
                sel.filtering = true;
                sel.cursor = 0;
            }
            FieldControl::MultiSelect(multi) => {
                multi.filter.set_text(trimmed);
                multi.filtering = true;
                multi.cursor = 0;
            }
            FieldControl::UserPicker(picker) => {
                picker.query.set_text(trimmed);
            }
            _ => {}
        }
    }

    /// Returns the currently focused field, if any.
    #[must_use]
    pub fn focused_field(&self) -> Option<&FormField> {
        self.fields.get(self.focused)
    }

    /// Returns a mutable reference to the currently focused field, if any.
    pub fn focused_field_mut(&mut self) -> Option<&mut FormField> {
        self.fields.get_mut(self.focused)
    }

    /// Returns `(valid_required, total_required)` counts across all non-comment fields.
    #[must_use]
    pub fn required_counts(&self) -> (usize, usize) {
        let total = self.fields.iter().filter(|f| f.meta.required).count();
        let valid = self
            .fields
            .iter()
            .filter(|f| f.meta.required && f.is_valid())
            .count();
        (valid, total)
    }

    /// Returns the total count of fields that currently fail validation or carry a server error.
    #[must_use]
    pub fn error_count(&self) -> usize {
        self.fields
            .iter()
            .filter(|f| f.active_error().is_some())
            .count()
            + self.form_errors.len()
    }

    /// Runs full client-side validation across all fields; focuses the first invalid field on failure.
    pub fn validate(&mut self) -> bool {
        self.validation_attempted = true;
        self.form_errors.clear();
        let mut first_invalid: Option<usize> = None;

        for (idx, field) in self.fields.iter_mut().enumerate() {
            field.server_error = None;
            field.client_error = field.check_validation();
            if field.client_error.is_some() && first_invalid.is_none() {
                first_invalid = Some(idx);
            }
        }

        if let Some(idx) = first_invalid {
            self.focused = idx;
            false
        } else {
            true
        }
    }

    /// Applies structured Jira server validation errors (`errors` + `errorMessages`) per field.
    pub fn apply_server_errors(&mut self, err: FormSubmitError) {
        self.form_errors = err.messages;
        for field in &mut self.fields {
            field.server_error = None;
        }

        let mut first_errored: Option<usize> = None;
        for (field_key, message) in err.field_errors {
            if let Some((idx, field)) = self.fields.iter_mut().enumerate().find(|(_, f)| {
                !f.is_comment
                    && (f.meta.key == field_key
                        || f.meta.key.eq_ignore_ascii_case(&field_key)
                        || f.meta
                            .schema_system
                            .as_deref()
                            .is_some_and(|sys| sys.eq_ignore_ascii_case(&field_key)))
            }) {
                field.server_error = Some(message);
                if first_errored.is_none() {
                    first_errored = Some(idx);
                }
            } else {
                self.form_errors.push(format!("{field_key}: {message}"));
            }
        }

        if let Some(idx) = first_errored {
            self.focused = idx;
        }
    }

    /// Applies assignable-user search results to the matching [`FieldControl::UserPicker`] field.
    pub fn apply_user_search_results(
        &mut self,
        field_key: &str,
        seq: u64,
        result: Result<Vec<User>, String>,
    ) {
        for field in &mut self.fields {
            if field.meta.key != field_key {
                continue;
            }
            if let FieldControl::UserPicker(picker) = &mut field.control {
                if picker.search_seq != seq {
                    continue;
                }
                picker.loading = false;
                match result {
                    Ok(users) => {
                        picker.suggestions = users;
                        picker.cursor = 0;
                    }
                    Err(err) => {
                        field.server_error = Some(format!("User search failed: {err}"));
                    }
                }
                break;
            }
        }
    }

    /// Returns `(field_key, query, seq)` tuples for any user-picker fields needing an initial fetch.
    pub fn take_initial_user_picker_queries(&mut self) -> Vec<(String, u64)> {
        let mut out = Vec::new();
        for field in &mut self.fields {
            if let FieldControl::UserPicker(picker) = &mut field.control
                && !picker.initialized
            {
                picker.initialized = true;
                picker.search_seq = picker.search_seq.saturating_add(1);
                picker.loading = true;
                out.push((field.meta.key.clone(), picker.search_seq));
            }
        }
        out
    }

    /// Builds the Jira `fields` JSON object for all non-comment fields with values set.
    #[must_use]
    pub fn build_fields_payload(&self, deployment: DeploymentType) -> Value {
        let mut obj = Map::new();
        for field in &self.fields {
            if let Some(val) = field.to_jira_value(deployment) {
                obj.insert(field.meta.key.clone(), val);
            }
        }
        Value::Object(obj)
    }

    /// Builds the Jira `fields` JSON object for an explicit edit (`PUT /issue/{key}`), preserving cleared fields.
    #[must_use]
    pub fn build_edit_fields_payload(&self, deployment: DeploymentType) -> Value {
        let mut obj = Map::new();
        for field in &self.fields {
            if !field.is_comment {
                obj.insert(field.meta.key.clone(), field.to_jira_edit_value(deployment));
            }
        }
        Value::Object(obj)
    }

    /// Formats a compact one-line API payload summary for the edit-field modal preview bar.
    #[must_use]
    pub fn edit_payload_preview(&self, issue_key: &str) -> String {
        let mut parts = vec![format!("PUT /issue/{issue_key}")];
        for field in &self.fields {
            if !field.is_comment {
                parts.push(format!(
                    "{}={}",
                    field.meta.key,
                    field.edit_preview_summary()
                ));
            }
        }
        format!("API Payload Preview: {}", parts.join("  "))
    }

    /// Returns the trimmed optional transition note/comment text, if present and non-empty.
    #[must_use]
    pub fn comment_text(&self) -> Option<String> {
        self.fields.iter().find(|f| f.is_comment).and_then(|f| {
            if let FieldControl::Textarea(ta) = &f.control {
                let text = ta.text();
                let trimmed = text.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            } else {
                None
            }
        })
    }

    /// Formats a compact one-line API payload summary for the modal footer preview bar.
    #[must_use]
    pub fn payload_preview(&self, transition_id: &str, to_status: &str) -> String {
        let mut parts = vec![format!("transition={transition_id} ({to_status})")];
        for field in &self.fields {
            if let Some(summary) = field.preview_summary() {
                parts.push(format!("{}={summary}", field.meta.key));
            }
        }
        if self.comment_text().is_some() {
            parts.push("comment=1".to_string());
        }
        format!("API Payload Preview: {}", parts.join("  "))
    }

    /// Handles a terminal key event inside the form.
    pub fn handle_key(&mut self, key: KeyEvent) -> FormKeyOutcome {
        // Ctrl+S or Alt+Enter submits from any field.
        if (matches!(key.code, KeyCode::Char('s' | 'S'))
            && key.modifiers.contains(KeyModifiers::CONTROL))
            || (key.code == KeyCode::Enter && key.modifiers.contains(KeyModifiers::ALT))
        {
            return FormKeyOutcome::Submit;
        }

        // Tab / BackTab cycles field focus.
        if key.code == KeyCode::Tab {
            self.cycle_focus(1);
            return FormKeyOutcome::Consumed;
        }
        if key.code == KeyCode::BackTab {
            self.cycle_focus(-1);
            return FormKeyOutcome::Consumed;
        }

        // Esc exits inline sub-filter first, otherwise cancels/steps back.
        if key.code == KeyCode::Esc {
            if let Some(field) = self.focused_field_mut()
                && field.is_sub_filtering()
            {
                field.exit_sub_filter();
                return FormKeyOutcome::Consumed;
            }
            return FormKeyOutcome::Cancel;
        }

        let Some(field) = self.focused_field_mut() else {
            return FormKeyOutcome::Consumed;
        };

        let before = field_value_snapshot(&field.control);
        let outcome = handle_field_key(field, key);
        if field_value_snapshot(&field.control) != before {
            self.dirty = true;
        }
        outcome
    }

    /// Routes a bracketed paste event into the currently focused form field.
    pub fn handle_paste(&mut self, text: &str) -> FormKeyOutcome {
        let Some(field) = self.focused_field_mut() else {
            return FormKeyOutcome::Consumed;
        };
        let before = field_value_snapshot(&field.control);
        let outcome = handle_field_paste(field, text);
        if field_value_snapshot(&field.control) != before {
            self.dirty = true;
        }
        outcome
    }

    fn cycle_focus(&mut self, delta: isize) {
        if self.fields.is_empty() {
            return;
        }
        if let Some(field) = self.focused_field_mut() {
            field.exit_sub_filter();
        }
        let len = self.fields.len() as isize;
        self.focused = (self.focused as isize + delta).rem_euclid(len) as usize;
    }
}

fn field_value_snapshot(control: &FieldControl) -> String {
    match control {
        FieldControl::Text { value } => format!("t:{}", value.as_str()),
        FieldControl::Textarea(ta) => format!("ta:{}", ta.text()),
        FieldControl::Number { raw } => format!("n:{}", raw.as_str()),
        FieldControl::Date { raw, .. } => format!("d:{}", raw.as_str()),
        FieldControl::SingleSelect(sel) => format!("s:{:?}", sel.selected),
        FieldControl::MultiSelect(multi) => {
            let names: Vec<&str> = multi
                .selected
                .iter()
                .filter_map(|&i| multi.options.get(i).map(|o| o.name.as_str()))
                .collect();
            format!("m:{}", names.join("\x1f"))
        }
        FieldControl::UserPicker(up) => {
            let sel = up.selected.as_ref().map(|u| u.id.as_str()).unwrap_or("");
            format!("u:{sel}:{}", up.query.as_str())
        }
    }
}

fn handle_field_paste(field: &mut FormField, text: &str) -> FormKeyOutcome {
    let field_key = field.meta.key.clone();
    match &mut field.control {
        FieldControl::Text { value } => {
            if value.paste(text) {
                field.clear_errors();
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::Number { raw } => {
            if raw.paste(text) {
                field.clear_errors();
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::Date { raw, .. } => {
            if raw.paste(text) {
                field.clear_errors();
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::Textarea(ta) => {
            if ta.paste(text) {
                field.clear_errors();
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::SingleSelect(sel) => {
            if sel.filtering && sel.filter.paste(text) {
                sel.cursor = 0;
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::MultiSelect(multi) => {
            if multi.filtering {
                if multi.filter.paste(text) {
                    multi.cursor = 0;
                }
            } else if multi.free_entry && multi.options.is_empty() && multi.filter.paste(text) {
                multi.filtering = true;
                multi.cursor = 0;
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::UserPicker(picker) => {
            if picker.query.paste(text) {
                picker.search_seq = picker.search_seq.saturating_add(1);
                picker.loading = true;
                let seq = picker.search_seq;
                let query = picker.query.text().to_string();
                field.clear_errors();
                FormKeyOutcome::SearchUsers {
                    field_key,
                    query,
                    seq,
                }
            } else {
                FormKeyOutcome::Consumed
            }
        }
    }
}

fn handle_field_key(field: &mut FormField, key: KeyEvent) -> FormKeyOutcome {
    let required = field.meta.required;
    let field_key = field.meta.key.clone();
    let plain = !has_non_text_modifier(key.modifiers);

    match &mut field.control {
        FieldControl::SingleSelect(sel) => {
            if sel.filtering {
                match key.code {
                    KeyCode::Enter => {
                        let filtered = sel.filtered_indices();
                        let picked = filtered.get(sel.cursor).copied();
                        sel.filtering = false;
                        if let Some(opt_idx) = picked {
                            sel.selected = Some(opt_idx);
                            field.clear_errors();
                        }
                    }
                    KeyCode::Up => {
                        sel.cursor = sel.cursor.saturating_sub(1);
                    }
                    KeyCode::Down => {
                        let len = sel.filtered_indices().len();
                        if len > 0 {
                            sel.cursor = (sel.cursor + 1).min(len - 1);
                        }
                    }
                    _ => {
                        if sel.filter.handle_key(key).changed() {
                            sel.cursor = 0;
                        }
                    }
                }
                return FormKeyOutcome::Consumed;
            }

            match key.code {
                KeyCode::Down => {
                    let len = sel.filtered_indices().len();
                    if len > 0 {
                        sel.cursor = (sel.cursor + 1).min(len - 1);
                    }
                }
                KeyCode::Char('j') if plain => {
                    let len = sel.filtered_indices().len();
                    if len > 0 {
                        sel.cursor = (sel.cursor + 1).min(len - 1);
                    }
                }
                KeyCode::Up => {
                    sel.cursor = sel.cursor.saturating_sub(1);
                }
                KeyCode::Char('k') if plain => {
                    sel.cursor = sel.cursor.saturating_sub(1);
                }
                KeyCode::Enter => {
                    let filtered = sel.filtered_indices();
                    if let Some(&opt_idx) = filtered.get(sel.cursor) {
                        if sel.selected == Some(opt_idx) && !required {
                            sel.selected = None;
                        } else {
                            sel.selected = Some(opt_idx);
                        }
                        field.clear_errors();
                    }
                }
                KeyCode::Char(' ') if plain => {
                    let filtered = sel.filtered_indices();
                    if let Some(&opt_idx) = filtered.get(sel.cursor) {
                        if sel.selected == Some(opt_idx) && !required {
                            sel.selected = None;
                        } else {
                            sel.selected = Some(opt_idx);
                        }
                        field.clear_errors();
                    }
                }
                KeyCode::Backspace | KeyCode::Delete if !required => {
                    sel.selected = None;
                    field.clear_errors();
                }
                KeyCode::Char('/') if plain => {
                    sel.filtering = true;
                }
                _ => {}
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::MultiSelect(multi) => {
            if multi.filtering {
                match key.code {
                    KeyCode::Enter => {
                        if multi.free_entry && !multi.filter.trim().is_empty() {
                            multi.add_free_entry_tag();
                            field.clear_errors();
                        } else {
                            multi.toggle_highlighted();
                            multi.filtering = false;
                            field.clear_errors();
                        }
                    }
                    KeyCode::Up => {
                        multi.cursor = multi.cursor.saturating_sub(1);
                    }
                    KeyCode::Down => {
                        let len = multi.filtered_indices().len();
                        if len > 0 {
                            multi.cursor = (multi.cursor + 1).min(len - 1);
                        }
                    }
                    _ => {
                        if multi.filter.handle_key(key).changed() {
                            multi.cursor = 0;
                        }
                    }
                }
                return FormKeyOutcome::Consumed;
            }

            match key.code {
                KeyCode::Down => {
                    let len = multi.filtered_indices().len();
                    if len > 0 {
                        multi.cursor = (multi.cursor + 1).min(len - 1);
                    }
                }
                KeyCode::Char('j') if plain => {
                    let len = multi.filtered_indices().len();
                    if len > 0 {
                        multi.cursor = (multi.cursor + 1).min(len - 1);
                    }
                }
                KeyCode::Up => {
                    multi.cursor = multi.cursor.saturating_sub(1);
                }
                KeyCode::Char('k') if plain => {
                    multi.cursor = multi.cursor.saturating_sub(1);
                }
                KeyCode::Enter => {
                    multi.toggle_highlighted();
                    field.clear_errors();
                }
                KeyCode::Char(' ') if plain => {
                    multi.toggle_highlighted();
                    field.clear_errors();
                }
                KeyCode::Char('/') if plain => {
                    multi.filtering = true;
                }
                KeyCode::Char(c) if multi.free_entry && multi.options.is_empty() && plain => {
                    multi.filtering = true;
                    multi.filter.insert_char(c);
                    multi.cursor = 0;
                }
                _ => {}
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::Text { value } => {
            if value.handle_key(key).changed() {
                field.clear_errors();
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::Number { raw } => {
            if raw.handle_key(key).changed() {
                field.clear_errors();
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::Date { raw, .. } => {
            if raw.handle_key(key).changed() {
                field.clear_errors();
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::Textarea(ta) => {
            if ta.handle_key(key) {
                field.clear_errors();
            }
            FormKeyOutcome::Consumed
        }
        FieldControl::UserPicker(picker) => {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            let alt = key
                .modifiers
                .intersects(KeyModifiers::ALT | KeyModifiers::META);
            match key.code {
                KeyCode::Down => {
                    if !picker.suggestions.is_empty() {
                        picker.cursor = (picker.cursor + 1).min(picker.suggestions.len() - 1);
                    }
                    FormKeyOutcome::Consumed
                }
                KeyCode::Up => {
                    picker.cursor = picker.cursor.saturating_sub(1);
                    FormKeyOutcome::Consumed
                }
                KeyCode::Char('n' | 'N') if ctrl && !alt => {
                    if !picker.suggestions.is_empty() {
                        picker.cursor = (picker.cursor + 1).min(picker.suggestions.len() - 1);
                    }
                    FormKeyOutcome::Consumed
                }
                KeyCode::Char('p' | 'P') if ctrl && !alt => {
                    picker.cursor = picker.cursor.saturating_sub(1);
                    FormKeyOutcome::Consumed
                }
                KeyCode::Enter => {
                    let trimmed = picker.query.trim();
                    if trimmed.eq_ignore_ascii_case("me")
                        && let Some(me) = picker.me_user.clone()
                    {
                        picker.selected = Some(me);
                        picker.query.clear();
                        field.clear_errors();
                        return FormKeyOutcome::Submit;
                    }
                    if !required && is_unassign_keyword(trimmed) {
                        picker.selected = None;
                        picker.query.clear();
                        field.clear_errors();
                        return FormKeyOutcome::Submit;
                    }
                    if let Some(user) = picker.suggestions.get(picker.cursor).cloned() {
                        picker.selected = Some(user);
                        field.clear_errors();
                    }
                    FormKeyOutcome::Consumed
                }
                KeyCode::Char('u' | 'U') if ctrl && !alt => {
                    let changed = picker.query.delete_to_start();
                    let cleared_sel = picker.query.is_empty() && picker.selected.take().is_some();
                    if changed || cleared_sel {
                        picker.search_seq = picker.search_seq.saturating_add(1);
                        picker.loading = true;
                        let seq = picker.search_seq;
                        let query = picker.query.text().to_string();
                        field.clear_errors();
                        FormKeyOutcome::SearchUsers {
                            field_key,
                            query,
                            seq,
                        }
                    } else {
                        FormKeyOutcome::Consumed
                    }
                }
                _ => {
                    if picker.query.handle_key(key).changed() {
                        picker.search_seq = picker.search_seq.saturating_add(1);
                        picker.loading = true;
                        let seq = picker.search_seq;
                        let query = picker.query.text().to_string();
                        field.clear_errors();
                        FormKeyOutcome::SearchUsers {
                            field_key,
                            query,
                            seq,
                        }
                    } else {
                        FormKeyOutcome::Consumed
                    }
                }
            }
        }
    }
}

fn control_from_meta(meta: &FieldMeta) -> FieldControl {
    let schema = meta.schema_type.to_ascii_lowercase();
    let system = meta
        .schema_system
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let custom = meta
        .schema_custom
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let items = meta
        .schema_items
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if schema == "user" || system == "assignee" || system == "reporter" {
        return FieldControl::UserPicker(UserPickerState::new(meta.default_value.as_ref()));
    }

    if schema == "array" {
        let free_entry = items == "string"
            || system == "labels"
            || meta.key.eq_ignore_ascii_case("labels")
            || meta.allowed_values.is_empty();
        return FieldControl::MultiSelect(MultiSelectState::new(
            meta.allowed_values.clone(),
            free_entry,
            meta.default_value.as_ref(),
        ));
    }

    if schema == "number" {
        let raw = meta
            .default_value
            .as_ref()
            .and_then(|v| match v {
                Value::Number(n) => Some(n.to_string()),
                Value::String(s) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_default();
        return FieldControl::Number {
            raw: TextInput::new(raw),
        };
    }

    if schema == "date" || schema == "datetime" {
        let raw = meta
            .default_value
            .as_ref()
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        return FieldControl::Date {
            raw: TextInput::new(raw),
            include_time: schema == "datetime",
        };
    }

    let is_single_select = matches!(
        schema.as_str(),
        "option"
            | "version"
            | "priority"
            | "resolution"
            | "issuetype"
            | "securitylevel"
            | "component"
    ) || !meta.allowed_values.is_empty();
    if is_single_select {
        return FieldControl::SingleSelect(SingleSelectState::new(
            meta.allowed_values.clone(),
            meta.default_value.as_ref(),
        ));
    }

    let is_textarea = custom.contains("textarea")
        || system == "description"
        || system == "environment"
        || meta.key.eq_ignore_ascii_case("description");
    let default_text = meta
        .default_value
        .as_ref()
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if is_textarea {
        FieldControl::Textarea(FormTextarea::new(&default_text))
    } else {
        FieldControl::Text {
            value: TextInput::new(default_text),
        }
    }
}

fn serialize_text_field(
    meta: &FieldMeta,
    value: &str,
    deployment: DeploymentType,
) -> Option<Value> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let is_parent_field = meta.key.eq_ignore_ascii_case("parent")
        || meta
            .schema_system
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("parent"));
    if is_parent_field {
        return Some(json!({ "key": trimmed.to_ascii_uppercase() }));
    }
    let rich_system = meta.schema_system.as_deref().is_some_and(|s| {
        s.eq_ignore_ascii_case("description") || s.eq_ignore_ascii_case("environment")
    }) || meta.key.eq_ignore_ascii_case("description")
        || meta.key.eq_ignore_ascii_case("environment");
    if rich_system {
        if deployment.is_cloud() {
            Some(markdown_to_adf(trimmed))
        } else {
            Some(Value::String(markdown_to_wiki(trimmed)))
        }
    } else {
        Some(Value::String(trimmed.to_string()))
    }
}

/// Validates whether a Jira field's schema type can be safely edited in the dynamic form editor.
///
/// Description fields are routed to the lossless rich-text composer instead of this form editor.
pub fn check_field_edit_support(meta: &FieldMeta) -> Result<(), String> {
    let schema = meta.schema_type.trim().to_ascii_lowercase();
    let system = meta
        .schema_system
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let custom = meta
        .schema_custom
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let items = meta
        .schema_items
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if custom.contains("cascadingselect")
        || custom.contains("multigrouppicker")
        || custom.contains("multiuserpicker")
        || custom.contains("gh-sprint")
        || custom.contains("gh-lexo-rank")
        || custom.contains("gh-epic-link")
        || custom.contains("sd-approvals")
        || custom.contains("sd-customerorganization")
    {
        return Err(format!(
            "Field \"{}\" ({}) is not supported for editing in jtui.",
            meta.name, meta.key
        ));
    }

    if system == "parent" || meta.key.eq_ignore_ascii_case("parent") {
        return Ok(());
    }

    match schema.as_str() {
        "string" | "number" | "date" | "datetime" | "user" | "option" | "version" | "priority"
        | "resolution" | "issuetype" | "securitylevel" | "component" => Ok(()),
        "array" => {
            let supported_item = items.is_empty()
                || matches!(
                    items.as_str(),
                    "string" | "component" | "version" | "option" | "group"
                )
                || system == "labels"
                || meta.key.eq_ignore_ascii_case("labels")
                || !meta.allowed_values.is_empty();
            if supported_item {
                Ok(())
            } else {
                Err(format!(
                    "Field \"{}\" (array of `{items}`) is not supported for editing in jtui.",
                    meta.name
                ))
            }
        }
        "" if !meta.allowed_values.is_empty() => Ok(()),
        other => {
            if !meta.allowed_values.is_empty() && other != "option-with-child" {
                Ok(())
            } else {
                let kind = if other.is_empty() { "unknown" } else { other };
                Err(format!(
                    "Field \"{}\" (type `{kind}`) is not supported for editing in jtui.",
                    meta.name
                ))
            }
        }
    }
}

fn is_unassign_keyword(trimmed: &str) -> bool {
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "none" | "unassign" | "unassigned" | "clear"
    )
}

fn is_summary_field(meta: &FieldMeta) -> bool {
    meta.key.eq_ignore_ascii_case("summary")
        || meta
            .schema_system
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("summary"))
}

/// Returns `true` when `meta` represents Jira's `description` field.
#[must_use]
pub fn is_description_field(meta: &FieldMeta) -> bool {
    meta.key.eq_ignore_ascii_case("description")
        || meta
            .schema_system
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("description"))
}

fn create_field_rank(meta: &FieldMeta) -> u8 {
    if is_summary_field(meta) {
        0
    } else if is_description_field(meta) {
        1
    } else if meta.required {
        2
    } else {
        3
    }
}

fn seed_control_from_issue(meta: &FieldMeta, control: &mut FieldControl, issue: &Issue) {
    let sys = meta
        .schema_system
        .as_deref()
        .unwrap_or(&meta.key)
        .to_ascii_lowercase();

    match sys.as_str() {
        "summary" => {
            if let FieldControl::Text { value } = control {
                value.set_text(issue.summary.clone());
            }
        }
        "description" => {
            if let FieldControl::Textarea(ta) = control {
                ta.set_text(&doc_to_markdown(&issue.description));
            }
        }
        "priority" => {
            if let FieldControl::SingleSelect(sel) = control
                && let Some(priority) = issue.priority.as_deref()
                && let Some(pos) = sel
                    .options
                    .iter()
                    .position(|o| o.name.eq_ignore_ascii_case(priority))
            {
                sel.selected = Some(pos);
                sel.cursor = pos;
            }
        }
        "assignee" => {
            if let FieldControl::UserPicker(picker) = control
                && let Some(user) = issue.assignee.clone()
            {
                picker.selected = Some(user);
            }
        }
        "reporter" => {
            if let FieldControl::UserPicker(picker) = control
                && let Some(user) = issue.reporter.clone()
            {
                picker.selected = Some(user);
            }
        }
        "labels" => {
            if let FieldControl::MultiSelect(multi) = control {
                for label in &issue.labels {
                    if let Some(existing) = multi
                        .options
                        .iter()
                        .position(|o| o.name.eq_ignore_ascii_case(label))
                    {
                        multi.selected.insert(existing);
                    } else {
                        let idx = multi.options.len();
                        multi.options.push(AllowedValue {
                            id: String::new(),
                            name: label.clone(),
                            description: None,
                        });
                        multi.selected.insert(idx);
                    }
                }
            }
        }
        "components" => {
            if let FieldControl::MultiSelect(multi) = control {
                for comp in &issue.components {
                    if let Some(existing) = multi
                        .options
                        .iter()
                        .position(|o| o.name.eq_ignore_ascii_case(comp))
                    {
                        multi.selected.insert(existing);
                    }
                }
            }
        }
        _ => {}
    }
}

fn seed_control_from_raw_value(
    meta: &FieldMeta,
    control: &mut FieldControl,
    raw_value: &Value,
    deployment: DeploymentType,
) -> Result<(), String> {
    if raw_value.is_null() {
        return Ok(());
    }

    let is_parent = meta.key.eq_ignore_ascii_case("parent")
        || meta
            .schema_system
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("parent"));

    match control {
        FieldControl::Text { value } => {
            if is_parent {
                if let Some(key) = raw_value
                    .as_object()
                    .and_then(|o| o.get("key"))
                    .and_then(Value::as_str)
                {
                    value.set_text(key);
                    return Ok(());
                }
                if let Some(s) = raw_value.as_str() {
                    value.set_text(s);
                    return Ok(());
                }
                return Err(format!(
                    "Field \"{}\" has an unsupported parent value shape.",
                    meta.name
                ));
            }
            if let Some(s) = raw_value.as_str() {
                value.set_text(s);
                Ok(())
            } else {
                Err(format!(
                    "Field \"{}\" holds a structured value that cannot be safely edited as plain text.",
                    meta.name
                ))
            }
        }
        FieldControl::Textarea(ta) => {
            if let Some(s) = raw_value.as_str() {
                ta.set_text(s);
                Ok(())
            } else {
                Err(format!(
                    "Field \"{}\" uses rich/structured formatting not supported by the form editor.",
                    meta.name
                ))
            }
        }
        FieldControl::Number { raw } => match raw_value {
            Value::Number(n) => {
                raw.set_text(n.to_string());
                Ok(())
            }
            Value::String(s) if s.trim().parse::<f64>().is_ok_and(f64::is_finite) => {
                raw.set_text(s.trim());
                Ok(())
            }
            _ => Err(format!(
                "Field \"{}\" holds a non-numeric value that cannot be edited as a number.",
                meta.name
            )),
        },
        FieldControl::Date { raw, .. } => {
            if let Some(s) = raw_value.as_str() {
                raw.set_text(s);
                Ok(())
            } else {
                Err(format!(
                    "Field \"{}\" holds a non-string date value.",
                    meta.name
                ))
            }
        }
        FieldControl::UserPicker(picker) => {
            if let Some(user) = parse_user_value(raw_value, deployment) {
                picker.selected = Some(user);
                Ok(())
            } else {
                Err(format!(
                    "Field \"{}\" holds a user value that could not be parsed.",
                    meta.name
                ))
            }
        }
        FieldControl::SingleSelect(sel) => {
            if let Some(pos) = match_option_index(&sel.options, raw_value) {
                sel.selected = Some(pos);
                sel.cursor = pos;
                return Ok(());
            }
            if let Some(opt) = parse_allowed_value_from_raw(raw_value) {
                let idx = sel.options.len();
                sel.options.push(opt);
                sel.selected = Some(idx);
                sel.cursor = idx;
                Ok(())
            } else {
                Err(format!(
                    "Field \"{}\" holds an option value that cannot be represented in this selector.",
                    meta.name
                ))
            }
        }
        FieldControl::MultiSelect(multi) => {
            let Some(items) = raw_value.as_array() else {
                return Err(format!(
                    "Field \"{}\" expected an array value from Jira.",
                    meta.name
                ));
            };
            multi.selected.clear();
            for item in items {
                if let Some(idx) = match_option_index(&multi.options, item) {
                    multi.selected.insert(idx);
                } else if let Some(opt) = parse_allowed_value_from_raw(item) {
                    let idx = multi.options.len();
                    multi.options.push(opt);
                    multi.selected.insert(idx);
                } else {
                    return Err(format!(
                        "Field \"{}\" contains an array item type not supported by this editor.",
                        meta.name
                    ));
                }
            }
            Ok(())
        }
    }
}

fn parse_allowed_value_from_raw(val: &Value) -> Option<AllowedValue> {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(AllowedValue {
                id: String::new(),
                name: trimmed.to_string(),
                description: None,
            });
        }
        return None;
    }
    let obj = val.as_object()?;
    let id = match obj.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let name = obj
        .get("name")
        .or_else(|| obj.get("value"))
        .or_else(|| obj.get("label"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| id.clone());
    if id.is_empty() && name.is_empty() {
        return None;
    }
    Some(AllowedValue {
        id,
        name,
        description: obj
            .get("description")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string),
    })
}

fn parse_user_value(val: &Value, deployment: DeploymentType) -> Option<User> {
    let obj = val.as_object()?;
    let id = if deployment.is_cloud() {
        obj.get("accountId")
            .or_else(|| obj.get("key"))
            .or_else(|| obj.get("name"))
    } else {
        obj.get("name")
            .or_else(|| obj.get("key"))
            .or_else(|| obj.get("accountId"))
    }
    .and_then(Value::as_str)?
    .to_string();
    if id.is_empty() {
        return None;
    }
    let display_name = obj
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or(&id)
        .to_string();
    let handle = obj
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    Some(User {
        id,
        display_name,
        handle,
        email: obj
            .get("emailAddress")
            .and_then(Value::as_str)
            .map(ToString::to_string),
        active: obj.get("active").and_then(Value::as_bool).unwrap_or(true),
    })
}

/// Formats a compact summary of `issue`'s current value for a given [`FieldMeta`], when known.
#[must_use]
pub fn current_issue_field_summary(meta: &FieldMeta, issue: Option<&Issue>) -> Option<String> {
    let issue = issue?;
    let sys = meta
        .schema_system
        .as_deref()
        .unwrap_or(&meta.key)
        .to_ascii_lowercase();
    match sys.as_str() {
        "summary" => (!issue.summary.is_empty()).then(|| issue.summary.clone()),
        "priority" => issue.priority.clone(),
        "assignee" => Some(match &issue.assignee {
            Some(u) => format!("@{}", u.short_handle()),
            None => "Unassigned".to_string(),
        }),
        "reporter" => issue
            .reporter
            .as_ref()
            .map(|u| format!("@{}", u.short_handle())),
        "labels" => Some(if issue.labels.is_empty() {
            "(none)".to_string()
        } else {
            issue.labels.join(", ")
        }),
        "components" => Some(if issue.components.is_empty() {
            "(none)".to_string()
        } else {
            issue.components.join(", ")
        }),
        "description" => {
            let plain = issue.description.plain_text();
            let first = plain.lines().find(|l| !l.trim().is_empty())?;
            Some(first.trim().to_string())
        }
        _ => None,
    }
}

fn option_to_jira_object(opt: &AllowedValue) -> Value {
    if !opt.id.is_empty() {
        json!({ "id": opt.id })
    } else {
        json!({ "name": opt.name })
    }
}

fn match_option_index(options: &[AllowedValue], val: &Value) -> Option<usize> {
    if let Some(s) = val.as_str() {
        return options
            .iter()
            .position(|o| o.id == s || o.name.eq_ignore_ascii_case(s));
    }
    if let Some(obj) = val.as_object() {
        if let Some(id) = obj.get("id").and_then(Value::as_str)
            && let Some(pos) = options.iter().position(|o| o.id == id)
        {
            return Some(pos);
        }
        if let Some(name) = obj
            .get("name")
            .or_else(|| obj.get("value"))
            .and_then(Value::as_str)
            && let Some(pos) = options
                .iter()
                .position(|o| o.name.eq_ignore_ascii_case(name))
        {
            return Some(pos);
        }
    }
    None
}

fn parse_default_user(val: &Value) -> Option<User> {
    let obj = val.as_object()?;
    let id = obj
        .get("accountId")
        .or_else(|| obj.get("name"))
        .or_else(|| obj.get("key"))
        .and_then(Value::as_str)?
        .to_string();
    if id.is_empty() {
        return None;
    }
    let display_name = obj
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or(&id)
        .to_string();
    let handle = obj
        .get("name")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    Some(User {
        id,
        display_name,
        handle,
        email: obj
            .get("emailAddress")
            .and_then(Value::as_str)
            .map(ToString::to_string),
        active: true,
    })
}

fn filter_allowed_indices(options: &[AllowedValue], raw_query: &str) -> Vec<usize> {
    let query = raw_query.trim();
    if query.is_empty() {
        return (0..options.len()).collect();
    }
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, usize)> = options
        .iter()
        .enumerate()
        .filter_map(|(idx, opt)| {
            let haystack = match &opt.description {
                Some(desc) => format!("{} {}", opt.name, desc),
                None => opt.name.clone(),
            };
            let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
            Some((score, idx))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, idx)| idx).collect()
}

/// Validates calendar dates (`YYYY-MM-DD`, plus optional `THH:MM[:SS][Z|±HH:MM]` for datetime).
#[must_use]
pub fn is_valid_date_input(raw: &str, include_time: bool) -> bool {
    let s = raw.trim();
    if s.len() < 10 {
        return false;
    }
    let date_part = &s[..10];
    let bytes = date_part.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let Ok(year) = date_part[0..4].parse::<u32>() else {
        return false;
    };
    let Ok(month) = date_part[5..7].parse::<u32>() else {
        return false;
    };
    let Ok(day) = date_part[8..10].parse::<u32>() else {
        return false;
    };
    if year < 1900 || !(1..=12).contains(&month) {
        return false;
    }
    let is_leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap => 29,
        2 => 28,
        _ => return false,
    };
    if !(1..=max_day).contains(&day) {
        return false;
    }

    let rest = &s[10..];
    if rest.is_empty() {
        return true;
    }
    if !include_time {
        return false;
    }
    let Some(time_part) = rest
        .strip_prefix('T')
        .or_else(|| rest.strip_prefix(' '))
        .or_else(|| rest.strip_prefix('t'))
    else {
        return false;
    };
    if time_part.len() < 5 || time_part.as_bytes()[2] != b':' {
        return false;
    }
    let Ok(hour) = time_part[0..2].parse::<u32>() else {
        return false;
    };
    let Ok(min) = time_part[3..5].parse::<u32>() else {
        return false;
    };
    hour <= 23 && min <= 59
}

/// Renders all dynamic fields in `form` inside `area`, using two columns when wide enough.
pub fn render_form_fields(frame: &mut Frame<'_>, area: Rect, form: &FormState, theme: &Theme) {
    if area.width < 12 || area.height < 3 || form.fields.is_empty() {
        return;
    }

    if area.width >= 76 && form.fields.len() >= 2 {
        let cols = Layout::horizontal([
            Constraint::Percentage(50),
            Constraint::Length(2),
            Constraint::Percentage(50),
        ])
        .split(area);

        let (left_indices, right_indices) = distribute_columns(&form.fields);
        render_field_column(frame, cols[0], form, &left_indices, theme);
        render_field_column(frame, cols[2], form, &right_indices, theme);
    } else {
        let all: Vec<usize> = (0..form.fields.len()).collect();
        render_field_column(frame, area, form, &all, theme);
    }
}

fn distribute_columns(fields: &[FormField]) -> (Vec<usize>, Vec<usize>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut left_h = 0_u16;
    let mut right_h = 0_u16;

    for (idx, field) in fields.iter().enumerate() {
        let h = preferred_field_height(field);
        if idx == 0 {
            left.push(idx);
            left_h = left_h.saturating_add(h);
        } else if idx == 1 {
            right.push(idx);
            right_h = right_h.saturating_add(h);
        } else if left_h <= right_h {
            left.push(idx);
            left_h = left_h.saturating_add(h);
        } else {
            right.push(idx);
            right_h = right_h.saturating_add(h);
        }
    }
    (left, right)
}

fn preferred_field_height(field: &FormField) -> u16 {
    let err_row = u16::from(field.active_error().is_some());
    let base = match &field.control {
        FieldControl::MultiSelect(m) => {
            // 1 header + 2 border + 2 filter header + option rows + 1 selected summary
            let opt_rows = (m.options.len() as u16).clamp(3, 6);
            1 + 2 + 2 + opt_rows + 1
        }
        FieldControl::SingleSelect(s) => {
            // 1 header + 2 border + option rows + 1 hint line
            let opt_rows = (s.options.len() as u16).clamp(2, 5);
            1 + 2 + opt_rows + 1
        }
        FieldControl::Textarea(_) => 1 + 5,
        FieldControl::UserPicker(_) => 1 + 6,
        FieldControl::Text { .. } | FieldControl::Number { .. } | FieldControl::Date { .. } => {
            1 + 3
        }
    };
    base + err_row
}

fn render_field_column(
    frame: &mut Frame<'_>,
    area: Rect,
    form: &FormState,
    indices: &[usize],
    theme: &Theme,
) {
    if indices.is_empty() || area.height == 0 {
        return;
    }

    // Choose a window of fields in this column that always keeps the focused field visible.
    let focused_pos = indices.iter().position(|&idx| idx == form.focused);
    let mut start = 0_usize;
    if let Some(pos) = focused_pos {
        while start < pos {
            let needed: u16 = indices[start..=pos]
                .iter()
                .map(|&i| preferred_field_height(&form.fields[i]).min(area.height))
                .sum();
            if needed <= area.height {
                break;
            }
            start += 1;
        }
    }

    let mut y = area.y;
    let bottom = area.y.saturating_add(area.height);

    for (offset, &field_idx) in indices[start..].iter().enumerate() {
        if y >= bottom {
            break;
        }
        let remaining = bottom - y;
        let remaining_fields = indices.len() - (start + offset);
        let desired = preferred_field_height(&form.fields[field_idx]);
        let height = if remaining_fields == 1 {
            desired.min(remaining)
        } else {
            let reserve_for_next = 4_u16.min(remaining.saturating_sub(4));
            desired.min(
                remaining
                    .saturating_sub(reserve_for_next)
                    .max(4)
                    .min(remaining),
            )
        };
        let slot = Rect {
            x: area.x,
            y,
            width: area.width,
            height,
        };
        render_single_field(
            frame,
            slot,
            field_idx,
            &form.fields[field_idx],
            field_idx == form.focused,
            theme,
        );
        y = y.saturating_add(height + 1);
    }
}

fn render_single_field(
    frame: &mut Frame<'_>,
    area: Rect,
    index: usize,
    field: &FormField,
    focused: bool,
    theme: &Theme,
) {
    if area.height < 2 || area.width < 6 {
        return;
    }

    let has_error = field.active_error().is_some();
    let has_selected_bar = matches!(field.control, FieldControl::MultiSelect(_));

    let label_area = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: 1,
    };

    // Label line: `1. * Components (multi-select)`
    let mut label_spans = vec![Span::styled(
        format!("{}. ", index + 1),
        if focused { theme.accent } else { theme.muted },
    )];
    if field.meta.required {
        label_spans.push(Span::styled("* ", theme.error));
    }
    label_spans.push(Span::styled(
        field.meta.name.clone(),
        if focused {
            theme.accent
        } else {
            theme.text.add_modifier(Modifier::BOLD)
        },
    ));
    label_spans.push(Span::styled(
        format!(" ({})", field.kind_hint()),
        theme.muted,
    ));
    frame.render_widget(Paragraph::new(Line::from(label_spans)), label_area);

    let extra_bottom = u16::from(has_error) + u16::from(has_selected_bar);
    let box_height = area.height.saturating_sub(1 + extra_bottom).max(1);
    let box_area = Rect {
        x: area.x,
        y: area.y + 1,
        width: area.width,
        height: box_height,
    };

    let border_style = if has_error {
        theme.error
    } else if focused {
        theme.border_focused
    } else {
        theme.border
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(border_style);
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    render_field_control(frame, inner, field, focused, theme);

    let mut next_y = box_area.y.saturating_add(box_area.height);
    if let FieldControl::MultiSelect(multi) = &field.control
        && next_y < area.y + area.height
    {
        let selected_area = Rect {
            x: area.x,
            y: next_y,
            width: area.width,
            height: 1,
        };
        let mut spans = vec![Span::styled("Selected: ", theme.muted)];
        let chosen = multi.selected_options();
        if chosen.is_empty() {
            spans.push(Span::styled("(none)", theme.muted));
        } else {
            for (idx, opt) in chosen.iter().enumerate() {
                if idx > 0 {
                    spans.push(Span::raw("  "));
                }
                spans.push(Span::styled(format!(" {} ", opt.name), theme.chip));
            }
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), selected_area);
        next_y = next_y.saturating_add(1);
    }

    if let Some(err) = field.active_error()
        && next_y < area.y + area.height
    {
        let err_area = Rect {
            x: area.x,
            y: next_y,
            width: area.width,
            height: 1,
        };
        let msg = truncate_to_width(&format!("✗ {err}"), usize::from(area.width));
        frame.render_widget(Paragraph::new(Span::styled(msg, theme.error)), err_area);
    }
}

fn render_field_control(
    frame: &mut Frame<'_>,
    inner: Rect,
    field: &FormField,
    focused: bool,
    theme: &Theme,
) {
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = usize::from(inner.width);

    match &field.control {
        FieldControl::MultiSelect(multi) => {
            let mut lines: Vec<Line<'_>> = Vec::new();
            let filter_prompt = if multi.filtering {
                let mut spans = vec![Span::styled("/ ", theme.accent)];
                let (input_spans, _) = text_input_spans(
                    &multi.filter,
                    width.saturating_sub(2),
                    theme.accent,
                    theme.accent,
                    theme.accent,
                );
                spans.extend(input_spans);
                Line::from(spans)
            } else if !multi.filter.is_empty() {
                let text = format!("/ {}", multi.filter.as_str());
                Line::from(Span::styled(truncate_to_width(&text, width), theme.text))
            } else if multi.free_entry {
                Line::from(Span::styled(
                    truncate_to_width("/ type tag + Enter…", width),
                    theme.muted,
                ))
            } else {
                Line::from(Span::styled(
                    truncate_to_width(
                        &format!("/ filter {}...", field.meta.name.to_ascii_lowercase()),
                        width,
                    ),
                    theme.muted,
                ))
            };
            lines.push(filter_prompt);
            if inner.height >= 3 {
                lines.push(Line::from(Span::styled("─".repeat(width), theme.border)));
            }

            let list_rows = usize::from(inner.height).saturating_sub(lines.len());
            let filtered = multi.filtered_indices();
            if filtered.is_empty() {
                let msg = if multi.free_entry {
                    "Press / to add a label"
                } else {
                    "No matching options"
                };
                lines.push(Line::from(Span::styled(
                    truncate_to_width(msg, width),
                    theme.muted,
                )));
            } else if list_rows > 0 {
                let scroll = window_start(multi.cursor, filtered.len(), list_rows);
                for (row_idx, &opt_idx) in filtered.iter().enumerate().skip(scroll).take(list_rows)
                {
                    let opt = &multi.options[opt_idx];
                    let is_cursor = focused && row_idx == multi.cursor;
                    let is_checked = multi.selected.contains(&opt_idx);
                    let marker = if is_cursor { "▸ " } else { "  " };
                    let check = if is_checked { "[x] " } else { "[ ] " };
                    let label = truncate_to_width(&opt.name, width.saturating_sub(6));
                    let style = if is_cursor {
                        theme.selected_row
                    } else if is_checked {
                        theme.text.add_modifier(Modifier::BOLD)
                    } else {
                        theme.text
                    };
                    lines.push(Line::from(vec![
                        Span::styled(marker, if is_cursor { theme.accent } else { theme.muted }),
                        Span::styled(
                            check,
                            if is_checked {
                                theme.accent
                            } else {
                                theme.muted
                            },
                        ),
                        Span::styled(label, style),
                    ]));
                }
            }
            frame.render_widget(Paragraph::new(lines), inner);
        }
        FieldControl::SingleSelect(sel) => {
            let mut lines: Vec<Line<'_>> = Vec::new();
            if sel.filtering {
                let mut spans = vec![Span::styled("/ ", theme.accent)];
                let (input_spans, _) = text_input_spans(
                    &sel.filter,
                    width.saturating_sub(2),
                    theme.accent,
                    theme.accent,
                    theme.accent,
                );
                spans.extend(input_spans);
                lines.push(Line::from(spans));
            } else if !sel.filter.is_empty() {
                let text = format!("/ {}", sel.filter.as_str());
                lines.push(Line::from(Span::styled(
                    truncate_to_width(&text, width),
                    theme.muted,
                )));
            }

            let filtered = sel.filtered_indices();
            let reserve_hint = usize::from(inner.height >= 4);
            let list_rows = usize::from(inner.height).saturating_sub(lines.len() + reserve_hint);

            if filtered.is_empty() {
                lines.push(Line::from(Span::styled(
                    truncate_to_width("No matching options", width),
                    theme.muted,
                )));
            } else if list_rows > 0 {
                let scroll = window_start(sel.cursor, filtered.len(), list_rows);
                for (row_idx, &opt_idx) in filtered.iter().enumerate().skip(scroll).take(list_rows)
                {
                    let opt = &sel.options[opt_idx];
                    let is_cursor = focused && row_idx == sel.cursor;
                    let is_selected = sel.selected == Some(opt_idx);
                    let marker = if is_cursor { "▸ " } else { "  " };
                    let radio = if is_selected { "● " } else { "○ " };

                    let name_cols = width.saturating_sub(4).min(18);
                    let mut spans = vec![
                        Span::styled(marker, if is_cursor { theme.accent } else { theme.muted }),
                        Span::styled(
                            radio,
                            if is_selected {
                                theme.success
                            } else {
                                theme.muted
                            },
                        ),
                    ];
                    if let Some(desc) = &opt.description
                        && width > 24
                    {
                        let left = fit_to_width(&opt.name, name_cols);
                        let desc_cols = width.saturating_sub(4 + name_cols + 1);
                        let right = truncate_to_width(desc, desc_cols);
                        let name_style = if is_cursor {
                            theme.selected_row
                        } else if is_selected {
                            theme.text.add_modifier(Modifier::BOLD)
                        } else {
                            theme.text
                        };
                        spans.push(Span::styled(left, name_style));
                        spans.push(Span::raw(" "));
                        spans.push(Span::styled(right, theme.muted));
                    } else {
                        let label = truncate_to_width(&opt.name, width.saturating_sub(4));
                        let name_style = if is_cursor {
                            theme.selected_row
                        } else if is_selected {
                            theme.text.add_modifier(Modifier::BOLD)
                        } else {
                            theme.text
                        };
                        spans.push(Span::styled(label, name_style));
                    }
                    lines.push(Line::from(spans));
                }
            }

            if reserve_hint == 1 && lines.len() < usize::from(inner.height) {
                let hint = if focused {
                    "j/k move · Space select · / filter"
                } else {
                    "Tab to focus · j/k select"
                };
                lines.push(Line::from(Span::styled(
                    truncate_to_width(hint, width),
                    theme.muted,
                )));
            }
            frame.render_widget(Paragraph::new(lines), inner);
        }
        FieldControl::Text { value } => {
            render_single_line_input(frame, inner, value, "Enter text…", focused, theme);
        }
        FieldControl::Number { raw } => {
            render_single_line_input(frame, inner, raw, "e.g. 5 or 3.5", focused, theme);
        }
        FieldControl::Date { raw, include_time } => {
            let ph = if *include_time {
                "YYYY-MM-DDTHH:MM"
            } else {
                "YYYY-MM-DD"
            };
            render_single_line_input(frame, inner, raw, ph, focused, theme);
        }
        FieldControl::Textarea(ta) => {
            if ta.is_empty() && !focused {
                let placeholder = if field.is_comment {
                    "Optional note posted with transition…"
                } else if is_description_field(&field.meta) {
                    "Write Markdown or press Ctrl+E for Composer ($EDITOR / @mentions / preview)…"
                } else {
                    "Enter details…"
                };
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        truncate_to_width(placeholder, width),
                        theme.muted,
                    )),
                    inner,
                );
            } else {
                render_themed_textarea(frame, inner, ta.widget(), focused, theme);
            }
        }
        FieldControl::UserPicker(picker) => {
            let mut lines: Vec<Line<'_>> = Vec::new();
            if focused {
                let mut spans = vec![Span::styled("@ ", theme.accent)];
                let (input_spans, _) = text_input_spans(
                    &picker.query,
                    width.saturating_sub(2),
                    theme.accent,
                    theme.accent,
                    theme.accent,
                );
                spans.extend(input_spans);
                lines.push(Line::from(spans));
            } else if let Some(user) = &picker.selected {
                let search_line =
                    format!("Selected: {} (@{})", user.display_name, user.short_handle());
                lines.push(Line::from(Span::styled(
                    truncate_to_width(&search_line, width),
                    theme.text,
                )));
            } else {
                lines.push(Line::from(Span::styled(
                    truncate_to_width("Type to search assignable users…", width),
                    theme.text,
                )));
            }

            if let Some(user) = &picker.selected
                && focused
                && inner.height >= 2
            {
                let sel_text = format!("✓ {} (@{})", user.display_name, user.short_handle());
                lines.push(Line::from(Span::styled(
                    truncate_to_width(&sel_text, width),
                    theme.success,
                )));
            }

            let trimmed_q = picker.query.trim();
            let show_me_shortcut =
                focused && trimmed_q.eq_ignore_ascii_case("me") && picker.me_user.is_some();
            let show_unassign_shortcut =
                focused && !field.meta.required && is_unassign_keyword(trimmed_q);
            let reserve_hint =
                usize::from(focused && picker.me_user.is_some() && inner.height >= 4);

            if show_me_shortcut
                && let Some(me) = &picker.me_user
                && lines.len() < usize::from(inner.height)
            {
                let label = format!(
                    "▸ [me] @{}  {}  (Enter to assign yourself)",
                    me.short_handle(),
                    me.display_name
                );
                lines.push(Line::from(Span::styled(
                    truncate_to_width(&label, width),
                    theme.selected_row,
                )));
            } else if show_unassign_shortcut && lines.len() < usize::from(inner.height) {
                lines.push(Line::from(Span::styled(
                    truncate_to_width("▸ [unassigned] Clear assignee  (Enter to unassign)", width),
                    theme.selected_row,
                )));
            }

            let list_rows = usize::from(inner.height).saturating_sub(lines.len() + reserve_hint);
            if list_rows > 0 && !show_me_shortcut && !show_unassign_shortcut {
                if picker.loading {
                    lines.push(Line::from(Span::styled(
                        truncate_to_width("Searching assignable users…", width),
                        theme.muted,
                    )));
                } else if picker.suggestions.is_empty() {
                    lines.push(Line::from(Span::styled(
                        truncate_to_width("No matching users", width),
                        theme.muted,
                    )));
                } else {
                    let scroll = window_start(picker.cursor, picker.suggestions.len(), list_rows);
                    for (idx, user) in picker
                        .suggestions
                        .iter()
                        .enumerate()
                        .skip(scroll)
                        .take(list_rows)
                    {
                        let is_cursor = focused && idx == picker.cursor;
                        let marker = if is_cursor { "▸ " } else { "  " };
                        let label = format!("@{}  {}", user.short_handle(), user.display_name);
                        let style = if is_cursor {
                            theme.selected_row
                        } else {
                            theme.text
                        };
                        lines.push(Line::from(vec![
                            Span::styled(
                                marker,
                                if is_cursor { theme.accent } else { theme.muted },
                            ),
                            Span::styled(truncate_to_width(&label, width.saturating_sub(2)), style),
                        ]));
                    }
                }
            }

            if reserve_hint == 1
                && lines.len() < usize::from(inner.height)
                && let Some(me) = &picker.me_user
            {
                let hint = format!(
                    "Type `me` for @{} · `none` to unassign · Enter select · Ctrl+S save",
                    me.short_handle()
                );
                lines.push(Line::from(Span::styled(
                    truncate_to_width(&hint, width),
                    theme.muted,
                )));
            }
            frame.render_widget(Paragraph::new(lines), inner);
        }
    }
}

fn render_single_line_input(
    frame: &mut Frame<'_>,
    inner: Rect,
    input: &TextInput,
    placeholder: &str,
    focused: bool,
    theme: &Theme,
) {
    let width = usize::from(inner.width);
    let line = if input.is_empty() && !focused {
        Line::from(Span::styled(
            truncate_to_width(placeholder, width),
            theme.muted,
        ))
    } else if focused {
        let (spans, _) = text_input_spans(input, width, theme.text, theme.text, theme.text);
        Line::from(spans)
    } else {
        Line::from(Span::styled(
            truncate_to_width(input.as_str(), width),
            theme.text,
        ))
    };
    frame.render_widget(Paragraph::new(line), inner);
}

fn window_start(cursor: usize, total: usize, viewport: usize) -> usize {
    if total <= viewport || viewport == 0 {
        return 0;
    }
    if cursor < viewport {
        0
    } else {
        (cursor + 1).saturating_sub(viewport)
    }
}

/// Renders the centered workflow transition modal overlay (picker, loading/error, or B3 field form).
pub fn render_transition_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &TransitionOverlay,
    theme: &Theme,
) {
    if area.width < 24 || area.height < 10 {
        return;
    }

    let modal_area = match &overlay.step {
        TransitionStep::Form { .. } => centered_rect(area, 96, 26, 54, 16),
        TransitionStep::PickTransition(_) => centered_rect(area, 86, 18, 48, 12),
        TransitionStep::Loading | TransitionStep::LoadError(_) => centered_rect(area, 64, 9, 40, 7),
    };

    clear_modal_area(frame, modal_area, theme);

    let title_left = format!(" Transition Workflow · {} ", overlay.issue_key);
    let title_right = match &overlay.step {
        TransitionStep::Loading => " Loading… ".to_string(),
        TransitionStep::LoadError(_) => " Error ".to_string(),
        TransitionStep::PickTransition(picker) => {
            format!(
                " {}/{} transitions ",
                picker.filtered_indices.len(),
                overlay.transitions.len()
            )
        }
        TransitionStep::Form { form, .. } => {
            let (valid, total) = form.required_counts();
            if form.error_count() > 0 {
                format!(" Errors: {} ", form.error_count())
            } else if total == 0 {
                " Optional fields ".to_string()
            } else if valid == total {
                format!(" Required: {valid}/{total} valid ")
            } else {
                format!(" Required: {valid}/{total} ")
            }
        }
    };

    let right_style = match &overlay.step {
        TransitionStep::Form { form, .. } => {
            let (valid, total) = form.required_counts();
            if total > 0 && valid == total && form.error_count() == 0 {
                theme.success
            } else if form.error_count() > 0 {
                theme.error
            } else {
                theme.info
            }
        }
        TransitionStep::LoadError(_) => theme.error,
        _ => theme.muted,
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title(Line::from(Span::styled(title_left, theme.accent)).left_aligned())
        .title(Line::from(Span::styled(title_right, right_style)).right_aligned());
    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    if inner.width < 10 || inner.height < 3 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };

    match &overlay.step {
        TransitionStep::Loading => {
            let msg = format!("Loading available transitions for {}…", overlay.issue_key);
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(&msg, usize::from(padded.width)),
                    theme.info,
                )),
                Line::raw(""),
                Line::from(Span::styled("Press Esc to cancel", theme.muted)),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        TransitionStep::LoadError(err) => {
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(&format!("✗ {err}"), usize::from(padded.width)),
                    theme.error,
                )),
                Line::raw(""),
                Line::from(vec![
                    Span::styled("r", theme.keycap),
                    Span::styled(" retry   ", theme.muted),
                    Span::styled("Esc", theme.keycap),
                    Span::styled(" close", theme.muted),
                ]),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        TransitionStep::PickTransition(picker) => {
            render_transition_picker(frame, padded, overlay, picker, theme);
        }
        TransitionStep::Form { transition, form } => {
            render_transition_form(frame, padded, overlay, transition, form, theme);
        }
    }
}

fn render_transition_picker(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &TransitionOverlay,
    picker: &crate::app::TransitionPickerState,
    theme: &Theme,
) {
    let width = usize::from(area.width);
    let err_rows = u16::from(picker.error.is_some());
    let sections = Layout::vertical([
        Constraint::Length(1),        // summary
        Constraint::Length(1),        // current status
        Constraint::Length(1),        // divider
        Constraint::Length(1),        // fuzzy input
        Constraint::Length(1),        // divider
        Constraint::Min(3),           // transitions list
        Constraint::Length(err_rows), // optional submit error
        Constraint::Length(1),        // divider
        Constraint::Length(1),        // action hints
    ])
    .split(area);

    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_to_width(&overlay.issue_summary, width),
            theme.text.add_modifier(Modifier::BOLD),
        )),
        sections[0],
    );

    let status_line = Line::from(vec![
        Span::styled("Current status:  ", theme.muted),
        Span::styled(
            if overlay.from_status.is_empty() {
                "Unknown".to_string()
            } else {
                overlay.from_status.clone()
            },
            theme.status_badge(overlay.from_category),
        ),
    ]);
    frame.render_widget(Paragraph::new(status_line), sections[1]);

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[2],
    );

    let filter_line = if picker.query.is_empty() {
        Line::from(vec![
            Span::styled("/ ", theme.accent),
            Span::styled("Filter transitions…", theme.muted),
            Span::styled("█", theme.accent),
        ])
    } else {
        let mut spans = vec![Span::styled("/ ", theme.accent)];
        let (input_spans, _) = text_input_spans(
            &picker.query,
            width.saturating_sub(2),
            theme.text,
            theme.text,
            theme.text,
        );
        spans.extend(input_spans);
        Line::from(spans)
    };
    frame.render_widget(Paragraph::new(filter_line), sections[3]);

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[4],
    );

    let list_area = sections[5];
    let list_rows = usize::from(list_area.height);
    let mut rows: Vec<Line<'_>> = Vec::new();
    if picker.filtered_indices.is_empty() {
        rows.push(Line::from(Span::styled(
            "No transitions match filter.",
            theme.muted,
        )));
    } else if list_rows > 0 {
        let scroll = window_start(picker.selected, picker.filtered_indices.len(), list_rows);
        for (pos, &tr_idx) in picker
            .filtered_indices
            .iter()
            .enumerate()
            .skip(scroll)
            .take(list_rows)
        {
            let tr = &overlay.transitions[tr_idx];
            let is_sel = pos == picker.selected;
            let marker = if is_sel { "▸ " } else { "  " };
            let req_count = tr.fields.iter().filter(|f| f.required).count();
            let badge = if tr.fields.is_empty() {
                "[instant]".to_string()
            } else if req_count > 0 {
                format!(
                    "[{req_count} required {}]",
                    if req_count == 1 { "field" } else { "fields" }
                )
            } else {
                format!(
                    "[{} optional {}]",
                    tr.fields.len(),
                    if tr.fields.len() == 1 {
                        "field"
                    } else {
                        "fields"
                    }
                )
            };

            let name_w = (width / 3).clamp(12, 26);
            let badge_w = unicode_width::UnicodeWidthStr::width(badge.as_str());
            let target_w = width.saturating_sub(2 + name_w + 5 + badge_w + 2);
            let name_style = if is_sel {
                theme.selected_row
            } else {
                theme.text.add_modifier(Modifier::BOLD)
            };

            let line = Line::from(vec![
                Span::styled(marker, if is_sel { theme.accent } else { theme.muted }),
                Span::styled(fit_to_width(&tr.name, name_w), name_style),
                Span::styled(" ──▶ ", theme.muted),
                Span::styled(
                    fit_to_width(&tr.to_status, target_w),
                    theme.status_badge(tr.to_category),
                ),
                Span::raw("  "),
                Span::styled(
                    badge,
                    if req_count > 0 {
                        theme.info
                    } else {
                        theme.muted
                    },
                ),
            ]);
            rows.push(if is_sel {
                line.style(theme.selected_row)
            } else {
                line
            });
        }
    }
    frame.render_widget(Paragraph::new(rows), list_area);

    if let Some(err) = &picker.error
        && sections[6].height > 0
    {
        frame.render_widget(
            Paragraph::new(Span::styled(
                truncate_to_width(&format!("✗ {err}"), width),
                theme.error,
            )),
            sections[6],
        );
    }

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[7],
    );

    let footer_line = if overlay.submitting {
        Line::from(Span::styled("⟳ Applying transition…", theme.info))
    } else {
        Line::from(vec![
            Span::styled("Enter", theme.keycap),
            Span::styled(" Select transition  ·  ", theme.muted),
            Span::styled("↑/↓", theme.keycap),
            Span::styled(" Move  ·  ", theme.muted),
            Span::styled("Esc", theme.keycap),
            Span::styled(" Cancel", theme.muted),
        ])
    };
    frame.render_widget(Paragraph::new(footer_line), sections[8]);
}

fn render_transition_form(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &TransitionOverlay,
    transition: &crate::domain::Transition,
    form: &FormState,
    theme: &Theme,
) {
    let width = usize::from(area.width);
    let banner_rows = (form.form_errors.len().min(2)) as u16;
    let sections = Layout::vertical([
        Constraint::Length(1),           // summary
        Constraint::Length(1),           // workflow arrow
        Constraint::Length(1),           // divider
        Constraint::Length(banner_rows), // optional server errorMessages banner
        Constraint::Min(8),              // dynamic form fields
        Constraint::Length(1),           // divider
        Constraint::Length(1),           // API payload preview
        Constraint::Length(1),           // divider
        Constraint::Length(1),           // validation + action bar
    ])
    .split(area);

    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_to_width(&overlay.issue_summary, width),
            theme.text.add_modifier(Modifier::BOLD),
        )),
        sections[0],
    );

    let mut wf_spans = vec![
        Span::styled("Workflow:   ", theme.muted),
        Span::styled(
            if overlay.from_status.is_empty() {
                "Current".to_string()
            } else {
                overlay.from_status.clone()
            },
            theme.status_badge(overlay.from_category),
        ),
        Span::styled("   ─────────▶   ", theme.muted),
        Span::styled(
            transition.to_status.clone(),
            theme.status_badge(transition.to_category),
        ),
    ];
    if !transition.name.is_empty() && !transition.name.eq_ignore_ascii_case(&transition.to_status) {
        wf_spans.push(Span::styled(
            format!("   ({})", transition.name),
            theme.muted,
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(wf_spans)), sections[1]);

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[2],
    );

    if banner_rows > 0 {
        let lines: Vec<Line<'_>> = form
            .form_errors
            .iter()
            .take(2)
            .map(|msg| {
                Line::from(Span::styled(
                    truncate_to_width(&format!("✗ {msg}"), width),
                    theme.error,
                ))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), sections[3]);
    }

    render_form_fields(frame, sections[4], form, theme);

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[5],
    );

    let preview = form.payload_preview(&transition.id, &transition.to_status);
    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_to_width(&preview, width),
            theme.muted,
        )),
        sections[6],
    );

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[7],
    );

    render_form_action_bar(frame, sections[8], overlay, form, theme);
}

fn render_form_action_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &TransitionOverlay,
    form: &FormState,
    theme: &Theme,
) {
    let width = usize::from(area.width);
    let (valid_req, total_req) = form.required_counts();
    let err_count = form.error_count();

    let (status_text, status_style) = if overlay.submitting {
        ("⟳ Applying transition…".to_string(), theme.info)
    } else if err_count > 0 {
        (
            format!(
                "✗ {err_count} validation {} to fix",
                if err_count == 1 { "error" } else { "errors" }
            ),
            theme.error,
        )
    } else if total_req == 0 {
        (
            "✓ Ready to apply (no required fields)".to_string(),
            theme.success,
        )
    } else if valid_req == total_req {
        (
            format!("✓ Validation passed ({valid_req}/{total_req} required fields)"),
            theme.success,
        )
    } else {
        let missing = total_req.saturating_sub(valid_req);
        (
            format!(
                "• {missing} required {} remaining ({valid_req}/{total_req})",
                if missing == 1 { "field" } else { "fields" }
            ),
            theme.info,
        )
    };

    let back_label = if overlay.transitions.len() > 1 {
        "Back"
    } else {
        "Cancel"
    };
    let right_plain = format!("Ctrl+S Apply Transition   Esc {back_label}");
    let right_w = unicode_width::UnicodeWidthStr::width(right_plain.as_str());
    let left_max = width.saturating_sub(right_w + 2);
    let left_text = truncate_to_width(&status_text, left_max);
    let left_w = unicode_width::UnicodeWidthStr::width(left_text.as_str());

    let mut spans = vec![Span::styled(left_text, status_style)];
    if left_w + right_w < width {
        let gap = width - left_w - right_w;
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled("Ctrl+S", theme.keycap));
        spans.push(Span::styled(" Apply Transition   ", theme.text));
        spans.push(Span::styled("Esc", theme.keycap));
        spans.push(Span::styled(format!(" {back_label}"), theme.muted));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// Renders the centered edit-fields modal overlay (loading/error, fuzzy field picker, or field form).
pub fn render_edit_field_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &EditFieldOverlay,
    issue: Option<&Issue>,
    spinner: &str,
    theme: &Theme,
) {
    if area.width < 24 || area.height < 10 {
        return;
    }

    let modal_area = match &overlay.step {
        EditFieldStep::Form { .. } => centered_rect(area, 88, 22, 50, 14),
        EditFieldStep::PickField(_) => centered_rect(area, 90, 20, 48, 12),
        EditFieldStep::Loading
        | EditFieldStep::LoadError(_)
        | EditFieldStep::LoadingFieldValue { .. } => centered_rect(area, 64, 9, 40, 7),
        EditFieldStep::FieldLoadError { .. } => centered_rect(area, 72, 11, 44, 8),
    };

    clear_modal_area(frame, modal_area, theme);

    let title_left = match overlay.active_field_name() {
        Some(field_name) => format!(" Edit {field_name} · {} ", overlay.issue_key),
        None => format!(" Edit Field · {} ", overlay.issue_key),
    };
    let title_right = match &overlay.step {
        EditFieldStep::Loading | EditFieldStep::LoadingFieldValue { .. } => {
            format!(" {spinner} Loading… ")
        }
        EditFieldStep::LoadError(_) => " Error ".to_string(),
        EditFieldStep::FieldLoadError { retryable, .. } => {
            if *retryable {
                " Load Error ".to_string()
            } else {
                " Unsupported ".to_string()
            }
        }
        EditFieldStep::PickField(picker) => format!(
            " {}/{} editable fields ",
            picker.filtered_indices.len(),
            overlay.fields.len()
        ),
        EditFieldStep::Form { form, .. } => {
            if form.error_count() > 0 {
                format!(" Errors: {} ", form.error_count())
            } else if overlay.submitting {
                " Saving… ".to_string()
            } else {
                " Ctrl+S save ".to_string()
            }
        }
    };

    let right_style = match &overlay.step {
        EditFieldStep::LoadError(_) | EditFieldStep::FieldLoadError { .. } => theme.error,
        EditFieldStep::Form { form, .. } if form.error_count() > 0 => theme.error,
        EditFieldStep::Form { .. } | EditFieldStep::LoadingFieldValue { .. } => theme.info,
        _ => theme.muted,
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title(Line::from(Span::styled(title_left, theme.accent)).left_aligned())
        .title(Line::from(Span::styled(title_right, right_style)).right_aligned());
    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    if inner.width < 10 || inner.height < 3 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };

    match &overlay.step {
        EditFieldStep::Loading => {
            let msg = format!(
                "{spinner} Loading editable fields for {}…",
                overlay.issue_key
            );
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(&msg, usize::from(padded.width)),
                    theme.info,
                )),
                Line::raw(""),
                Line::from(Span::styled("Press Esc to cancel", theme.muted)),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        EditFieldStep::LoadingFieldValue { field_meta, .. } => {
            let msg = format!(
                "{spinner} Loading current value of {} for {}…",
                field_meta.name, overlay.issue_key
            );
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(&msg, usize::from(padded.width)),
                    theme.info,
                )),
                Line::raw(""),
                Line::from(Span::styled("Press Esc to cancel", theme.muted)),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        EditFieldStep::LoadError(err) => {
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(&format!("✗ {err}"), usize::from(padded.width)),
                    theme.error,
                )),
                Line::raw(""),
                Line::from(vec![
                    Span::styled("r", theme.keycap),
                    Span::styled(" retry   ", theme.muted),
                    Span::styled("Esc", theme.keycap),
                    Span::styled(" close", theme.muted),
                ]),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        EditFieldStep::FieldLoadError {
            error, retryable, ..
        } => {
            let note = if *retryable {
                "Could not load the current value — saving is disabled to avoid overwriting existing data."
            } else {
                "This field cannot be edited safely in jtui — open the issue in your browser instead."
            };
            let mut hint_spans = Vec::new();
            if *retryable {
                hint_spans.push(Span::styled("r", theme.keycap));
                hint_spans.push(Span::styled(" retry   ", theme.muted));
            }
            hint_spans.push(Span::styled("o", theme.keycap));
            hint_spans.push(Span::styled(" open in browser   ", theme.muted));
            hint_spans.push(Span::styled("Esc", theme.keycap));
            hint_spans.push(Span::styled(
                if overlay.allow_back_to_picker {
                    " back"
                } else {
                    " close"
                },
                theme.muted,
            ));

            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(format!("✗ {error}"), theme.error)),
                Line::raw(""),
                Line::from(Span::styled(note, theme.muted)),
                Line::raw(""),
                Line::from(hint_spans),
            ];
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), padded);
        }
        EditFieldStep::PickField(picker) => {
            render_field_picker(frame, padded, overlay, picker, issue, theme);
        }
        EditFieldStep::Form { field_meta, form } => {
            render_edit_single_field_form(frame, padded, overlay, field_meta.as_ref(), form, theme);
        }
    }
}

fn render_field_picker(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &EditFieldOverlay,
    picker: &FieldPickerState,
    issue: Option<&Issue>,
    theme: &Theme,
) {
    let width = usize::from(area.width);
    let err_rows = u16::from(picker.error.is_some());
    let sections = Layout::vertical([
        Constraint::Length(1),        // summary
        Constraint::Length(1),        // subtitle
        Constraint::Length(1),        // divider
        Constraint::Length(1),        // fuzzy input
        Constraint::Length(1),        // divider
        Constraint::Min(3),           // editable fields list
        Constraint::Length(err_rows), // optional error
        Constraint::Length(1),        // divider
        Constraint::Length(1),        // action hints
    ])
    .split(area);

    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_to_width(&overlay.issue_summary, width),
            theme.text.add_modifier(Modifier::BOLD),
        )),
        sections[0],
    );

    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_to_width(
                "Pick an editable field (fuzzy search by name, key, or type)",
                width,
            ),
            theme.muted,
        )),
        sections[1],
    );

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[2],
    );

    let filter_line = if picker.query.is_empty() {
        Line::from(vec![
            Span::styled("/ ", theme.accent),
            Span::styled("Filter editable fields…", theme.muted),
            Span::styled("█", theme.accent),
        ])
    } else {
        let mut spans = vec![Span::styled("/ ", theme.accent)];
        let (input_spans, _) = text_input_spans(
            &picker.query,
            width.saturating_sub(2),
            theme.text,
            theme.text,
            theme.text,
        );
        spans.extend(input_spans);
        Line::from(spans)
    };
    frame.render_widget(Paragraph::new(filter_line), sections[3]);

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[4],
    );

    let list_area = sections[5];
    let list_rows = usize::from(list_area.height);
    let mut rows: Vec<Line<'_>> = Vec::new();
    if picker.filtered_indices.is_empty() {
        rows.push(Line::from(Span::styled(
            "No editable fields match filter.",
            theme.muted,
        )));
    } else if list_rows > 0 {
        let scroll = window_start(picker.selected, picker.filtered_indices.len(), list_rows);
        for (pos, &f_idx) in picker
            .filtered_indices
            .iter()
            .enumerate()
            .skip(scroll)
            .take(list_rows)
        {
            let field = &overlay.fields[f_idx];
            let is_sel = pos == picker.selected;
            let marker = if is_sel { "▸ " } else { "  " };
            let kind_badge = format!("[{}]", short_schema_badge(field));
            let badge_w = unicode_width::UnicodeWidthStr::width(kind_badge.as_str());
            let name_w = (width / 3).clamp(14, 24);
            let key_w = (width / 5).clamp(10, 18);
            let current_val = current_issue_field_summary(field, issue).unwrap_or_default();
            let val_w = width.saturating_sub(2 + name_w + 1 + key_w + 2 + badge_w + 1);

            let name_style = if is_sel {
                theme.selected_row
            } else {
                theme.text.add_modifier(Modifier::BOLD)
            };

            let mut spans = vec![
                Span::styled(marker, if is_sel { theme.accent } else { theme.muted }),
                Span::styled(fit_to_width(&field.name, name_w), name_style),
                Span::raw(" "),
                Span::styled(fit_to_width(&field.key, key_w), theme.muted),
            ];
            if val_w > 4 {
                spans.push(Span::raw(" "));
                spans.push(Span::styled(fit_to_width(&current_val, val_w), theme.text));
            }
            spans.push(Span::raw(" "));
            spans.push(Span::styled(kind_badge, theme.info));
            let line = Line::from(spans);
            rows.push(if is_sel {
                line.style(theme.selected_row)
            } else {
                line
            });
        }
    }
    frame.render_widget(Paragraph::new(rows), list_area);

    if let Some(err) = &picker.error
        && sections[6].height > 0
    {
        frame.render_widget(
            Paragraph::new(Span::styled(
                truncate_to_width(&format!("✗ {err}"), width),
                theme.error,
            )),
            sections[6],
        );
    }

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[7],
    );

    let footer_line = Line::from(vec![
        Span::styled("Enter", theme.keycap),
        Span::styled(" Edit field  ·  ", theme.muted),
        Span::styled("↑/↓", theme.keycap),
        Span::styled(" Move  ·  ", theme.muted),
        Span::styled("Esc", theme.keycap),
        Span::styled(" Cancel", theme.muted),
    ]);
    frame.render_widget(Paragraph::new(footer_line), sections[8]);
}

fn short_schema_badge(meta: &FieldMeta) -> &'static str {
    let schema = meta.schema_type.to_ascii_lowercase();
    let sys = meta
        .schema_system
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if schema == "user" || sys == "assignee" || sys == "reporter" {
        "user"
    } else if schema == "array" {
        if sys == "labels" || meta.key.eq_ignore_ascii_case("labels") {
            "tags"
        } else {
            "multi"
        }
    } else if schema == "number" {
        "number"
    } else if schema == "date" || schema == "datetime" {
        "date"
    } else if !meta.allowed_values.is_empty()
        || matches!(
            schema.as_str(),
            "option" | "version" | "priority" | "resolution" | "issuetype" | "securitylevel"
        )
    {
        "select"
    } else {
        "text"
    }
}

fn render_edit_single_field_form(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &EditFieldOverlay,
    field_meta: &FieldMeta,
    form: &FormState,
    theme: &Theme,
) {
    let width = usize::from(area.width);
    let banner_rows = (form.form_errors.len().min(2)) as u16;
    let sections = Layout::vertical([
        Constraint::Length(1),           // summary
        Constraint::Length(1),           // field metadata subtitle
        Constraint::Length(1),           // divider
        Constraint::Length(banner_rows), // optional server errorMessages banner
        Constraint::Min(6),              // dynamic form field(s)
        Constraint::Length(1),           // divider
        Constraint::Length(1),           // API payload preview
        Constraint::Length(1),           // divider
        Constraint::Length(1),           // validation + action bar
    ])
    .split(area);

    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_to_width(&overlay.issue_summary, width),
            theme.text.add_modifier(Modifier::BOLD),
        )),
        sections[0],
    );

    let subtitle = Line::from(vec![
        Span::styled("Field:  ", theme.muted),
        Span::styled(field_meta.name.clone(), theme.accent),
        Span::styled(
            format!(" ({} · {})", field_meta.key, short_schema_badge(field_meta)),
            theme.muted,
        ),
    ]);
    frame.render_widget(Paragraph::new(subtitle), sections[1]);

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[2],
    );

    if banner_rows > 0 {
        let lines: Vec<Line<'_>> = form
            .form_errors
            .iter()
            .take(2)
            .map(|msg| {
                Line::from(Span::styled(
                    truncate_to_width(&format!("✗ {msg}"), width),
                    theme.error,
                ))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), sections[3]);
    }

    render_form_fields(frame, sections[4], form, theme);

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[5],
    );

    let preview = form.edit_payload_preview(&overlay.issue_key);
    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_to_width(&preview, width),
            theme.muted,
        )),
        sections[6],
    );

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[7],
    );

    let err_count = form.error_count();
    let (status_text, status_style) = if overlay.submitting {
        ("⟳ Saving field update…".to_string(), theme.info)
    } else if err_count > 0 {
        (
            format!(
                "✗ {err_count} validation {} to fix",
                if err_count == 1 { "error" } else { "errors" }
            ),
            theme.error,
        )
    } else {
        ("✓ Ready to save".to_string(), theme.success)
    };

    let back_label = if overlay.allow_back_to_picker && overlay.fields.len() > 1 {
        "Back"
    } else {
        "Cancel"
    };
    let right_plain = format!("Ctrl+S Save   Esc {back_label}");
    let right_w = unicode_width::UnicodeWidthStr::width(right_plain.as_str());
    let left_max = width.saturating_sub(right_w + 2);
    let left_text = truncate_to_width(&status_text, left_max);
    let left_w = unicode_width::UnicodeWidthStr::width(left_text.as_str());

    let mut spans = vec![Span::styled(left_text, status_style)];
    if left_w + right_w < width {
        let gap = width - left_w - right_w;
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled("Ctrl+S", theme.keycap));
        spans.push(Span::styled(" Save   ", theme.text));
        spans.push(Span::styled("Esc", theme.keycap));
        spans.push(Span::styled(format!(" {back_label}"), theme.muted));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), sections[8]);
}

/// Renders the centered create-issue / sub-task modal overlay (project input, type/template picker,
/// createmeta dynamic form, or embedded Markdown description composer).
pub fn render_create_issue_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &CreateIssueOverlay,
    show_cmd_p_hint: bool,
    theme: &Theme,
) {
    if let CreateIssueStep::ComposeDescription { composer, .. } = &overlay.step {
        crate::ui::detail::composer::render_composer_overlay(
            frame,
            area,
            composer,
            false,
            show_cmd_p_hint,
            theme,
        );
        return;
    }

    if area.width < 24 || area.height < 10 {
        return;
    }

    let modal_area = match &overlay.step {
        CreateIssueStep::Form { .. } => centered_rect(area, 100, 28, 56, 16),
        CreateIssueStep::PickIssueType(_) => centered_rect(area, 90, 20, 48, 12),
        CreateIssueStep::EnterProject { .. } => centered_rect(area, 64, 11, 42, 8),
        CreateIssueStep::LoadingIssueTypes
        | CreateIssueStep::LoadIssueTypesError(_)
        | CreateIssueStep::LoadingFields { .. }
        | CreateIssueStep::LoadFieldsError { .. } => centered_rect(area, 68, 9, 42, 7),
        CreateIssueStep::ComposeDescription { .. } => unreachable!(),
    };

    clear_modal_area(frame, modal_area, theme);

    let title_left = match (&overlay.parent_key, &overlay.step) {
        (Some(parent), CreateIssueStep::Form { issue_type, .. }) => {
            format!(" New Sub-task ({}) · Parent {} ", issue_type.name, parent)
        }
        (Some(parent), _) => format!(" New Sub-task · Parent {} ", parent),
        (None, CreateIssueStep::Form { issue_type, .. }) => {
            format!(" New {} · {} ", issue_type.name, overlay.project)
        }
        (None, _) if !overlay.project.is_empty() => format!(" New Issue · {} ", overlay.project),
        (None, _) => " New Issue ".to_string(),
    };

    let title_right = match &overlay.step {
        CreateIssueStep::EnterProject { .. } => " Step 1 · Project ".to_string(),
        CreateIssueStep::LoadingIssueTypes => " Loading issue types… ".to_string(),
        CreateIssueStep::LoadIssueTypesError(_) | CreateIssueStep::LoadFieldsError { .. } => {
            " Error ".to_string()
        }
        CreateIssueStep::PickIssueType(picker) => format!(
            " {}/{} choices ",
            picker.filtered_indices.len(),
            picker.items.len()
        ),
        CreateIssueStep::LoadingFields { issue_type, .. } => {
            format!(" Loading {} fields… ", issue_type.name)
        }
        CreateIssueStep::Form { form, .. } => {
            let (valid, total) = form.required_counts();
            if overlay.submitting {
                " Creating… ".to_string()
            } else if form.error_count() > 0 {
                format!(" Errors: {} ", form.error_count())
            } else if total == 0 {
                " Ctrl+S create ".to_string()
            } else if valid == total {
                format!(" Required: {valid}/{total} valid ")
            } else {
                format!(" Required: {valid}/{total} ")
            }
        }
        CreateIssueStep::ComposeDescription { .. } => String::new(),
    };

    let right_style = match &overlay.step {
        CreateIssueStep::LoadIssueTypesError(_) | CreateIssueStep::LoadFieldsError { .. } => {
            theme.error
        }
        CreateIssueStep::Form { form, .. } => {
            let (valid, total) = form.required_counts();
            if form.error_count() > 0 {
                theme.error
            } else if total > 0 && valid == total {
                theme.success
            } else {
                theme.info
            }
        }
        _ => theme.muted,
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title(Line::from(Span::styled(title_left, theme.accent)).left_aligned())
        .title(Line::from(Span::styled(title_right, right_style)).right_aligned());
    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    if inner.width < 10 || inner.height < 3 {
        return;
    }

    let padded = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };

    match &overlay.step {
        CreateIssueStep::EnterProject {
            project_input,
            error,
        } => render_create_project_step(frame, padded, project_input, error.as_deref(), theme),
        CreateIssueStep::LoadingIssueTypes => {
            let msg = format!(
                "Loading creatable issue types for project {}…",
                overlay.project
            );
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(&msg, usize::from(padded.width)),
                    theme.info,
                )),
                Line::raw(""),
                Line::from(Span::styled("Press Esc to cancel", theme.muted)),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        CreateIssueStep::LoadIssueTypesError(err) => {
            let mut action_spans = vec![
                Span::styled("r", theme.keycap),
                Span::styled(" retry   ", theme.muted),
            ];
            if !overlay.is_subtask() {
                action_spans.push(Span::styled("p", theme.keycap));
                action_spans.push(Span::styled(" change project   ", theme.muted));
            }
            action_spans.push(Span::styled("Esc", theme.keycap));
            action_spans.push(Span::styled(" close", theme.muted));
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(&format!("✗ {err}"), usize::from(padded.width)),
                    theme.error,
                )),
                Line::raw(""),
                Line::from(action_spans),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        CreateIssueStep::PickIssueType(picker) => {
            render_create_issue_type_picker(frame, padded, overlay, picker, theme);
        }
        CreateIssueStep::LoadingFields { issue_type, .. } => {
            let msg = format!(
                "Loading createmeta fields for {} / {}…",
                overlay.project, issue_type.name
            );
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(&msg, usize::from(padded.width)),
                    theme.info,
                )),
                Line::raw(""),
                Line::from(Span::styled("Press Esc to go back", theme.muted)),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        CreateIssueStep::LoadFieldsError {
            issue_type, error, ..
        } => {
            let lines = vec![
                Line::raw(""),
                Line::from(Span::styled(
                    truncate_to_width(
                        &format!("✗ Failed loading {} fields: {error}", issue_type.name),
                        usize::from(padded.width),
                    ),
                    theme.error,
                )),
                Line::raw(""),
                Line::from(vec![
                    Span::styled("r", theme.keycap),
                    Span::styled(" retry   ", theme.muted),
                    Span::styled("Esc", theme.keycap),
                    Span::styled(" back", theme.muted),
                ]),
            ];
            frame.render_widget(Paragraph::new(lines), padded);
        }
        CreateIssueStep::Form {
            issue_type,
            template_name,
            form,
        } => render_create_issue_form(
            frame,
            padded,
            overlay,
            issue_type,
            template_name.as_deref(),
            form,
            theme,
        ),
        CreateIssueStep::ComposeDescription { .. } => {}
    }
}

fn render_create_project_step(
    frame: &mut Frame<'_>,
    area: Rect,
    project_input: &TextInput,
    error: Option<&str>,
    theme: &Theme,
) {
    let width = usize::from(area.width);
    let mut project_spans = vec![Span::styled("Project:  ", theme.muted)];
    let (input_spans, _) = text_input_spans(
        project_input,
        width.saturating_sub(10),
        theme.accent,
        theme.accent,
        theme.accent,
    );
    project_spans.extend(input_spans);
    let mut lines = vec![
        Line::from(Span::styled(
            "Enter target Jira project key (e.g. PROJ):",
            theme.text.add_modifier(Modifier::BOLD),
        )),
        Line::raw(""),
        Line::from(project_spans),
    ];
    if let Some(err) = error {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            truncate_to_width(&format!("✗ {err}"), width),
            theme.error,
        )));
    }
    lines.push(Line::raw(""));
    lines.push(Line::from(vec![
        Span::styled("Enter", theme.keycap),
        Span::styled(" Load issue types  ·  ", theme.muted),
        Span::styled("Esc", theme.keycap),
        Span::styled(" Cancel", theme.muted),
    ]));
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_create_issue_type_picker(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &CreateIssueOverlay,
    picker: &CreateIssueTypePickerState,
    theme: &Theme,
) {
    let width = usize::from(area.width);
    let err_rows = u16::from(picker.error.is_some());
    let sections = Layout::vertical([
        Constraint::Length(1),        // context header (project / parent)
        Constraint::Length(1),        // subtitle
        Constraint::Length(1),        // divider
        Constraint::Length(1),        // fuzzy input
        Constraint::Length(1),        // divider
        Constraint::Min(3),           // templates + issue types list
        Constraint::Length(err_rows), // optional error
        Constraint::Length(1),        // divider
        Constraint::Length(1),        // action hints
    ])
    .split(area);

    let header = if let Some(parent) = &overlay.parent_key {
        let mut spans = vec![
            Span::styled("Parent: ", theme.muted),
            Span::styled(parent.clone(), theme.accent),
        ];
        if let Some(sum) = &overlay.parent_summary {
            spans.push(Span::styled(
                truncate_to_width(
                    &format!(" — {sum}"),
                    width.saturating_sub(parent.len() + 10),
                ),
                theme.text,
            ));
        }
        Line::from(spans)
    } else {
        Line::from(vec![
            Span::styled("Project: ", theme.muted),
            Span::styled(overlay.project.clone(), theme.accent),
            Span::styled(
                format!("   ({} issue types)", overlay.issue_types.len()),
                theme.muted,
            ),
        ])
    };
    frame.render_widget(Paragraph::new(header), sections[0]);

    let subtitle = if overlay.is_subtask() {
        "Pick a sub-task type or configured template"
    } else {
        "Pick an issue type or configured template (fuzzy filter)"
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_to_width(subtitle, width),
            theme.muted,
        )),
        sections[1],
    );

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[2],
    );

    let filter_line = if picker.query.is_empty() {
        Line::from(vec![
            Span::styled("/ ", theme.accent),
            Span::styled("Filter issue types & templates…", theme.muted),
            Span::styled("█", theme.accent),
        ])
    } else {
        let mut spans = vec![Span::styled("/ ", theme.accent)];
        let (input_spans, _) = text_input_spans(
            &picker.query,
            width.saturating_sub(2),
            theme.text,
            theme.text,
            theme.text,
        );
        spans.extend(input_spans);
        Line::from(spans)
    };
    frame.render_widget(Paragraph::new(filter_line), sections[3]);

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[4],
    );

    let list_area = sections[5];
    let list_rows = usize::from(list_area.height);
    let mut rows: Vec<Line<'_>> = Vec::new();
    if picker.filtered_indices.is_empty() {
        rows.push(Line::from(Span::styled(
            "No matching templates or issue types.",
            theme.muted,
        )));
    } else if list_rows > 0 {
        let scroll = window_start(picker.selected, picker.filtered_indices.len(), list_rows);
        for (pos, &item_idx) in picker
            .filtered_indices
            .iter()
            .enumerate()
            .skip(scroll)
            .take(list_rows)
        {
            let item = &picker.items[item_idx];
            let is_sel = pos == picker.selected;
            let marker = if is_sel { "▸ " } else { "  " };
            let name_style = if is_sel {
                theme.selected_row
            } else {
                theme.text.add_modifier(Modifier::BOLD)
            };

            match item {
                CreatePickerItem::Template {
                    template,
                    issue_type,
                } => {
                    let badge = format!("[template · {}]", issue_type.name);
                    let badge_w = unicode_width::UnicodeWidthStr::width(badge.as_str());
                    let name_w = (width / 3).clamp(14, 28);
                    let detail_w = width.saturating_sub(2 + name_w + 2 + badge_w + 1);
                    let prefix_hint = template
                        .summary_prefix
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .map(|p| format!("prefix: \"{p}\""))
                        .or_else(|| {
                            template
                                .description
                                .as_deref()
                                .and_then(|d| d.lines().find(|l| !l.trim().is_empty()))
                                .map(|l| l.trim().to_string())
                        })
                        .unwrap_or_default();
                    let mut spans = vec![
                        Span::styled(marker, if is_sel { theme.accent } else { theme.muted }),
                        Span::styled(fit_to_width(&template.name, name_w), name_style),
                        Span::raw(" "),
                    ];
                    if detail_w > 4 {
                        spans.push(Span::styled(
                            fit_to_width(&prefix_hint, detail_w),
                            theme.muted,
                        ));
                        spans.push(Span::raw(" "));
                    }
                    spans.push(Span::styled(badge, theme.success));
                    let line = Line::from(spans);
                    rows.push(if is_sel {
                        line.style(theme.selected_row)
                    } else {
                        line
                    });
                }
                CreatePickerItem::IssueType(it) => {
                    let badge = if it.subtask { "[sub-task]" } else { "[type]" };
                    let badge_w = unicode_width::UnicodeWidthStr::width(badge);
                    let name_w = (width / 3).clamp(14, 24);
                    let desc_w = width.saturating_sub(2 + name_w + 2 + badge_w + 1);
                    let desc = it.description.as_deref().unwrap_or_default();
                    let mut spans = vec![
                        Span::styled(marker, if is_sel { theme.accent } else { theme.muted }),
                        Span::styled(fit_to_width(&it.name, name_w), name_style),
                        Span::raw(" "),
                    ];
                    if desc_w > 4 {
                        spans.push(Span::styled(fit_to_width(desc, desc_w), theme.muted));
                        spans.push(Span::raw(" "));
                    }
                    spans.push(Span::styled(
                        badge,
                        if it.subtask { theme.info } else { theme.muted },
                    ));
                    let line = Line::from(spans);
                    rows.push(if is_sel {
                        line.style(theme.selected_row)
                    } else {
                        line
                    });
                }
            }
        }
    }
    frame.render_widget(Paragraph::new(rows), list_area);

    if let Some(err) = &picker.error
        && sections[6].height > 0
    {
        frame.render_widget(
            Paragraph::new(Span::styled(
                truncate_to_width(&format!("✗ {err}"), width),
                theme.error,
            )),
            sections[6],
        );
    }

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[7],
    );

    let mut footer_spans = vec![
        Span::styled("Enter", theme.keycap),
        Span::styled(" Continue  ·  ", theme.muted),
        Span::styled("↑/↓", theme.keycap),
        Span::styled(" Move  ·  ", theme.muted),
    ];
    if !overlay.is_subtask() {
        footer_spans.push(Span::styled("Tab", theme.keycap));
        footer_spans.push(Span::styled(" Change project  ·  ", theme.muted));
    }
    footer_spans.push(Span::styled("Esc", theme.keycap));
    footer_spans.push(Span::styled(" Cancel", theme.muted));
    frame.render_widget(Paragraph::new(Line::from(footer_spans)), sections[8]);
}

fn render_create_issue_form(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &CreateIssueOverlay,
    issue_type: &IssueTypeMeta,
    template_name: Option<&str>,
    form: &FormState,
    theme: &Theme,
) {
    let width = usize::from(area.width);
    let banner_rows = (form.form_errors.len().min(2)) as u16;
    let sections = Layout::vertical([
        Constraint::Length(1),           // project + type + template / parent header
        Constraint::Length(1),           // composer/hint line
        Constraint::Length(1),           // divider
        Constraint::Length(banner_rows), // optional server errorMessages banner
        Constraint::Min(8),              // dynamic createmeta form fields
        Constraint::Length(1),           // divider
        Constraint::Length(1),           // API payload preview
        Constraint::Length(1),           // divider
        Constraint::Length(1),           // validation + action bar
    ])
    .split(area);

    let mut header_spans = vec![
        Span::styled("Project: ", theme.muted),
        Span::styled(overlay.project.clone(), theme.accent),
        Span::styled("   Type: ", theme.muted),
        Span::styled(
            issue_type.name.clone(),
            theme.text.add_modifier(Modifier::BOLD),
        ),
    ];
    if let Some(parent) = &overlay.parent_key {
        header_spans.push(Span::styled("   Parent: ", theme.muted));
        header_spans.push(Span::styled(parent.clone(), theme.info));
    }
    if let Some(tpl) = template_name {
        header_spans.push(Span::styled(format!("   [template: {tpl}]"), theme.success));
    }
    frame.render_widget(Paragraph::new(Line::from(header_spans)), sections[0]);

    let hint_line = if form.has_description_field() {
        Line::from(vec![
            Span::styled("Tab", theme.keycap),
            Span::styled(" next field  ·  ", theme.muted),
            Span::styled("Ctrl+E", theme.keycap),
            Span::styled(
                " open Description Composer ($EDITOR / @mentions / preview)",
                theme.muted,
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled("Tab", theme.keycap),
            Span::styled(" next field  ·  ", theme.muted),
            Span::styled("Ctrl+S", theme.keycap),
            Span::styled(" submit to Jira", theme.muted),
        ])
    };
    frame.render_widget(Paragraph::new(hint_line), sections[1]);

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[2],
    );

    if banner_rows > 0 {
        let lines: Vec<Line<'_>> = form
            .form_errors
            .iter()
            .take(2)
            .map(|msg| {
                Line::from(Span::styled(
                    truncate_to_width(&format!("✗ {msg}"), width),
                    theme.error,
                ))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), sections[3]);
    }

    render_form_fields(frame, sections[4], form, theme);

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[5],
    );

    let preview = form.create_payload_preview(
        &overlay.project,
        &issue_type.name,
        overlay.parent_key.as_deref(),
    );
    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_to_width(&preview, width),
            theme.muted,
        )),
        sections[6],
    );

    frame.render_widget(
        Paragraph::new(Span::styled("─".repeat(width), theme.border)),
        sections[7],
    );

    let (valid_req, total_req) = form.required_counts();
    let err_count = form.error_count();
    let (status_text, status_style) = if overlay.submitting {
        ("⟳ Creating issue in Jira…".to_string(), theme.info)
    } else if err_count > 0 {
        (
            format!(
                "✗ {err_count} validation {} to fix",
                if err_count == 1 { "error" } else { "errors" }
            ),
            theme.error,
        )
    } else if total_req == 0 || valid_req == total_req {
        (
            format!("✓ Ready to create ({valid_req}/{total_req} required)"),
            theme.success,
        )
    } else {
        let missing = total_req.saturating_sub(valid_req);
        (
            format!(
                "• {missing} required {} remaining ({valid_req}/{total_req})",
                if missing == 1 { "field" } else { "fields" }
            ),
            theme.info,
        )
    };

    let submit_label = if overlay.is_subtask() {
        "Create Sub-task"
    } else {
        "Create Issue"
    };
    let back_label = if overlay.issue_types.len() > 1 {
        "Back"
    } else {
        "Cancel"
    };
    let right_plain = format!("Ctrl+S {submit_label}   Esc {back_label}");
    let right_w = unicode_width::UnicodeWidthStr::width(right_plain.as_str());
    let left_max = width.saturating_sub(right_w + 2);
    let left_text = truncate_to_width(&status_text, left_max);
    let left_w = unicode_width::UnicodeWidthStr::width(left_text.as_str());

    let mut spans = vec![Span::styled(left_text, status_style)];
    if left_w + right_w < width {
        let gap = width - left_w - right_w;
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled("Ctrl+S", theme.keycap));
        spans.push(Span::styled(format!(" {submit_label}   "), theme.text));
        spans.push(Span::styled("Esc", theme.keycap));
        spans.push(Span::styled(format!(" {back_label}"), theme.muted));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), sections[8]);
}

fn centered_rect(area: Rect, max_w: u16, max_h: u16, min_w: u16, min_h: u16) -> Rect {
    let target_w = area
        .width
        .saturating_sub(4)
        .min(max_w)
        .max(min_w.min(area.width));
    let target_h = area
        .height
        .saturating_sub(2)
        .min(max_h)
        .max(min_h.min(area.height));
    let x = area.x + area.width.saturating_sub(target_w) / 2;
    let y = area.y + area.height.saturating_sub(target_h) / 2;
    Rect {
        x,
        y,
        width: target_w,
        height: target_h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_components_meta() -> FieldMeta {
        FieldMeta {
            key: "components".to_string(),
            name: "Components".to_string(),
            required: true,
            schema_type: "array".to_string(),
            schema_items: Some("component".to_string()),
            schema_system: Some("components".to_string()),
            allowed_values: vec![
                AllowedValue {
                    id: "10100".to_string(),
                    name: "frontend".to_string(),
                    description: None,
                },
                AllowedValue {
                    id: "10101".to_string(),
                    name: "billing-api".to_string(),
                    description: None,
                },
                AllowedValue {
                    id: "10102".to_string(),
                    name: "mobile-sdk".to_string(),
                    description: None,
                },
            ],
            ..FieldMeta::default()
        }
    }

    fn sample_fix_version_single_meta() -> FieldMeta {
        FieldMeta {
            key: "fixVersions".to_string(),
            name: "Fix version".to_string(),
            required: true,
            schema_type: "version".to_string(),
            schema_system: Some("fixVersions".to_string()),
            allowed_values: vec![
                AllowedValue {
                    id: "10200".to_string(),
                    name: "v2.14.0-rc1".to_string(),
                    description: Some("Staging RC (Active)".to_string()),
                },
                AllowedValue {
                    id: "10201".to_string(),
                    name: "v2.14.0".to_string(),
                    description: Some("Prod release Dec 22".to_string()),
                },
            ],
            ..FieldMeta::default()
        }
    }

    #[test]
    fn generates_all_field_types_and_validates_required_number_and_date() {
        let metas = vec![
            sample_components_meta(),
            sample_fix_version_single_meta(),
            FieldMeta {
                key: "customfield_10010".to_string(),
                name: "Story Points".to_string(),
                required: true,
                schema_type: "number".to_string(),
                ..FieldMeta::default()
            },
            FieldMeta {
                key: "duedate".to_string(),
                name: "Due Date".to_string(),
                required: true,
                schema_type: "date".to_string(),
                schema_system: Some("duedate".to_string()),
                ..FieldMeta::default()
            },
            FieldMeta {
                key: "assignee".to_string(),
                name: "Assignee".to_string(),
                required: true,
                schema_type: "user".to_string(),
                schema_system: Some("assignee".to_string()),
                ..FieldMeta::default()
            },
            FieldMeta {
                key: "labels".to_string(),
                name: "Labels".to_string(),
                required: false,
                schema_type: "array".to_string(),
                schema_items: Some("string".to_string()),
                schema_system: Some("labels".to_string()),
                ..FieldMeta::default()
            },
            FieldMeta {
                key: "customfield_10020".to_string(),
                name: "Release Notes".to_string(),
                required: false,
                schema_type: "string".to_string(),
                schema_custom: Some(
                    "com.atlassian.jira.plugin.system.customfieldtypes:textarea".to_string(),
                ),
                ..FieldMeta::default()
            },
        ];

        let mut form = FormState::from_fields(&metas, true);
        assert!(matches!(
            form.fields[0].control,
            FieldControl::MultiSelect(_)
        ));
        assert!(matches!(
            form.fields[1].control,
            FieldControl::SingleSelect(_)
        ));
        assert!(matches!(
            form.fields[2].control,
            FieldControl::Number { .. }
        ));
        assert!(matches!(
            form.fields[3].control,
            FieldControl::Date {
                include_time: false,
                ..
            }
        ));
        assert!(matches!(
            form.fields[4].control,
            FieldControl::UserPicker(_)
        ));
        assert!(matches!(
            form.fields[5].control,
            FieldControl::MultiSelect(ref m) if m.free_entry
        ));
        assert!(matches!(form.fields[6].control, FieldControl::Textarea(_)));
        assert!(form.fields[7].is_comment);

        // Initial validation fails on all 5 required fields and focuses the first one.
        assert!(!form.validate());
        assert_eq!(form.focused, 0);
        assert_eq!(form.required_counts(), (0, 5));

        // Fill invalid number and invalid date to verify format errors.
        if let FieldControl::Number { raw } = &mut form.fields[2].control {
            raw.set_text("not-a-number");
        }
        if let FieldControl::Date { raw, .. } = &mut form.fields[3].control {
            raw.set_text("2026-02-30");
        }
        assert!(!form.validate());
        assert_eq!(
            form.fields[2].client_error.as_deref(),
            Some("Must be a valid number")
        );
        assert!(
            form.fields[3]
                .client_error
                .as_deref()
                .is_some_and(|e| e.contains("YYYY-MM-DD"))
        );

        // Fill valid values for all required fields.
        if let FieldControl::MultiSelect(m) = &mut form.fields[0].control {
            m.selected.insert(0);
            m.selected.insert(1);
        }
        if let FieldControl::SingleSelect(s) = &mut form.fields[1].control {
            s.selected = Some(0);
        }
        if let FieldControl::Number { raw } = &mut form.fields[2].control {
            raw.set_text("5");
        }
        if let FieldControl::Date { raw, .. } = &mut form.fields[3].control {
            raw.set_text("2026-12-22");
        }
        if let FieldControl::UserPicker(u) = &mut form.fields[4].control {
            u.selected = Some(User {
                id: "acc-lan".to_string(),
                display_name: "Lan Tran".to_string(),
                handle: Some("lan".to_string()),
                ..User::default()
            });
        }
        if let FieldControl::MultiSelect(m) = &mut form.fields[5].control {
            m.filter.set_text("staging-ready");
            m.add_free_entry_tag();
        }

        assert!(form.validate());
        assert_eq!(form.required_counts(), (5, 5));

        // Verify Cloud vs DC serialization differences for user picker.
        let cloud_payload = form.build_fields_payload(DeploymentType::Cloud);
        assert_eq!(
            cloud_payload["components"],
            json!([{ "id": "10100" }, { "id": "10101" }])
        );
        assert_eq!(cloud_payload["fixVersions"], json!({ "id": "10200" }));
        assert_eq!(cloud_payload["customfield_10010"], json!(5));
        assert_eq!(cloud_payload["duedate"], json!("2026-12-22"));
        assert_eq!(cloud_payload["assignee"], json!({ "accountId": "acc-lan" }));
        assert_eq!(cloud_payload["labels"], json!(["staging-ready"]));

        let dc_payload = form.build_fields_payload(DeploymentType::DataCenter);
        assert_eq!(dc_payload["assignee"], json!({ "name": "acc-lan" }));
    }

    #[test]
    fn maps_server_errors_per_field_and_focuses_first_errored_field() {
        let mut form = FormState::from_fields(
            &[sample_components_meta(), sample_fix_version_single_meta()],
            true,
        );
        form.focused = 2;

        let mut field_errors = BTreeMap::new();
        field_errors.insert("fixVersions".to_string(), "Fix version is archived.".into());
        field_errors.insert("unknown_cf".to_string(), "Unexpected field error".into());

        form.apply_server_errors(FormSubmitError {
            messages: vec!["Workflow validator rejected transition.".into()],
            field_errors,
        });

        assert_eq!(form.focused, 1);
        assert_eq!(
            form.fields[1].server_error.as_deref(),
            Some("Fix version is archived.")
        );
        assert_eq!(form.form_errors.len(), 2);
        assert!(form.form_errors[0].contains("Workflow validator"));
        assert!(form.form_errors[1].contains("unknown_cf"));

        // Editing the field clears its server error.
        let _ = form.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert_eq!(form.fields[1].server_error, None);
    }

    #[test]
    fn user_picker_emits_debounced_search_outcome_and_selects_user() {
        let meta = FieldMeta {
            key: "assignee".to_string(),
            name: "Assignee".to_string(),
            required: true,
            schema_type: "user".to_string(),
            schema_system: Some("assignee".to_string()),
            ..FieldMeta::default()
        };
        let mut form = FormState::from_fields(&[meta], false);

        let outcome = form.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        assert_eq!(
            outcome,
            FormKeyOutcome::SearchUsers {
                field_key: "assignee".to_string(),
                query: "l".to_string(),
                seq: 1,
            }
        );

        let lan = User {
            id: "acc-lan".to_string(),
            display_name: "Lan Tran".to_string(),
            handle: Some("lan".to_string()),
            ..User::default()
        };
        form.apply_user_search_results("assignee", 1, Ok(vec![lan.clone()]));
        assert_eq!(
            form.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            FormKeyOutcome::Consumed
        );
        assert!(form.validate());
        assert_eq!(
            form.build_fields_payload(DeploymentType::Cloud)["assignee"],
            json!({ "accountId": "acc-lan" })
        );
    }

    #[test]
    fn validates_leap_years_and_datetimes() {
        assert!(is_valid_date_input("2024-02-29", false));
        assert!(!is_valid_date_input("2026-02-29", false));
        assert!(is_valid_date_input("2026-12-22", false));
        assert!(!is_valid_date_input("2026-12-22T14:30", false));
        assert!(is_valid_date_input("2026-12-22T14:30", true));
        assert!(!is_valid_date_input("2026-12-22T25:00", true));
    }

    #[test]
    fn edit_form_prefills_from_issue_and_preserves_explicit_clears() {
        let me = User {
            id: "acc-minh".to_string(),
            display_name: "Minh Pham".to_string(),
            handle: Some("minh".to_string()),
            ..User::default()
        };
        let issue = Issue {
            key: "PROJ-1042".to_string(),
            summary: "Original title".to_string(),
            priority: Some("High".to_string()),
            assignee: Some(me.clone()),
            labels: vec!["vi-i18n".to_string(), "regression".to_string()],
            ..Issue::default()
        };

        let priority_meta = FieldMeta {
            key: "priority".to_string(),
            name: "Priority".to_string(),
            required: false,
            schema_type: "priority".to_string(),
            schema_system: Some("priority".to_string()),
            allowed_values: vec![
                AllowedValue {
                    id: "1".to_string(),
                    name: "Highest".to_string(),
                    description: None,
                },
                AllowedValue {
                    id: "2".to_string(),
                    name: "High".to_string(),
                    description: None,
                },
            ],
            ..FieldMeta::default()
        };
        let labels_meta = FieldMeta {
            key: "labels".to_string(),
            name: "Labels".to_string(),
            required: false,
            schema_type: "array".to_string(),
            schema_items: Some("string".to_string()),
            schema_system: Some("labels".to_string()),
            ..FieldMeta::default()
        };
        let assignee_meta = FieldMeta {
            key: "assignee".to_string(),
            name: "Assignee".to_string(),
            required: false,
            schema_type: "user".to_string(),
            schema_system: Some("assignee".to_string()),
            ..FieldMeta::default()
        };

        let mut form = FormState::from_edit_fields(
            &[priority_meta, labels_meta, assignee_meta],
            Some(&issue),
            Some(&me),
        );

        let initial = form.build_edit_fields_payload(DeploymentType::Cloud);
        assert_eq!(initial["priority"], json!({ "id": "2" }));
        assert_eq!(initial["labels"], json!(["vi-i18n", "regression"]));
        assert_eq!(initial["assignee"], json!({ "accountId": "acc-minh" }));

        // Clearing labels and assignee produces explicit `[]` and `null` in edit mode.
        if let FieldControl::MultiSelect(m) = &mut form.fields[1].control {
            m.selected.clear();
        }
        if let FieldControl::UserPicker(u) = &mut form.fields[2].control {
            u.selected = None;
        }
        let cleared = form.build_edit_fields_payload(DeploymentType::DataCenter);
        assert_eq!(cleared["labels"], json!([]));
        assert_eq!(cleared["assignee"], Value::Null);
    }

    #[test]
    fn user_picker_resolves_me_and_none_shortcuts_on_enter() {
        let me = User {
            id: "acc-minh".to_string(),
            display_name: "Minh Pham".to_string(),
            handle: Some("minh".to_string()),
            ..User::default()
        };
        let meta = FieldMeta {
            key: "assignee".to_string(),
            name: "Assignee".to_string(),
            required: false,
            schema_type: "user".to_string(),
            schema_system: Some("assignee".to_string()),
            ..FieldMeta::default()
        };
        let mut form = FormState::from_edit_fields(&[meta], None, Some(&me));
        let _ = form.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        let _ = form.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        let outcome = form.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(outcome, FormKeyOutcome::Submit);
        assert_eq!(
            form.build_edit_fields_payload(DeploymentType::Cloud)["assignee"],
            json!({ "accountId": "acc-minh" })
        );

        for ch in "none".chars() {
            let _ = form.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        let unassign = form.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(unassign, FormKeyOutcome::Submit);
        assert_eq!(
            form.build_edit_fields_payload(DeploymentType::Cloud)["assignee"],
            Value::Null
        );
    }

    #[test]
    fn create_form_orders_fields_applies_template_and_serializes_parent_key() {
        let fields = vec![
            FieldMeta {
                key: "project".to_string(),
                name: "Project".to_string(),
                required: true,
                schema_type: "project".to_string(),
                schema_system: Some("project".to_string()),
                ..FieldMeta::default()
            },
            FieldMeta {
                key: "issuetype".to_string(),
                name: "Issue Type".to_string(),
                required: true,
                schema_type: "issuetype".to_string(),
                schema_system: Some("issuetype".to_string()),
                ..FieldMeta::default()
            },
            FieldMeta {
                key: "attachment".to_string(),
                name: "Attachment".to_string(),
                required: false,
                schema_type: "array".to_string(),
                schema_items: Some("attachment".to_string()),
                schema_system: Some("attachment".to_string()),
                ..FieldMeta::default()
            },
            FieldMeta {
                key: "parent".to_string(),
                name: "Parent".to_string(),
                required: false,
                schema_type: "issuelink".to_string(),
                schema_system: Some("parent".to_string()),
                ..FieldMeta::default()
            },
            FieldMeta {
                key: "description".to_string(),
                name: "Description".to_string(),
                required: false,
                schema_type: "string".to_string(),
                schema_system: Some("description".to_string()),
                ..FieldMeta::default()
            },
            FieldMeta {
                key: "summary".to_string(),
                name: "Summary".to_string(),
                required: true,
                schema_type: "string".to_string(),
                schema_system: Some("summary".to_string()),
                ..FieldMeta::default()
            },
        ];
        let tpl = IssueTemplate {
            name: "Bug report".to_string(),
            issuetype: "Bug".to_string(),
            summary_prefix: Some("[Bug] ".to_string()),
            description: Some("## Steps\n1. Open list".to_string()),
        };

        let mut form = FormState::from_create_fields(&fields, None, Some(&tpl), None);
        let keys: Vec<&str> = form.fields.iter().map(|f| f.meta.key.as_str()).collect();
        assert_eq!(keys, vec!["summary", "description", "parent"]);
        assert_eq!(form.summary_text(), "[Bug]");
        assert_eq!(form.description_text(), "## Steps\n1. Open list");

        // Typing a parent key in the manual parent field serializes as `{ "key": "PROJ-1042" }`.
        if let FieldControl::Text { value } = &mut form.fields[2].control {
            value.set_text("proj-1042");
        }
        let payload = form.build_fields_payload(DeploymentType::Cloud);
        assert_eq!(payload["parent"], json!({ "key": "PROJ-1042" }));

        // When parent_key is fixed (sub-task flow), `parent` is omitted from interactive fields.
        let sub_form = FormState::from_create_fields(&fields, Some("PROJ-1042"), None, None);
        assert!(sub_form.fields.iter().all(|f| f.meta.key != "parent"));
    }
}
