//! Modal overlay state models (workflow transition picker/form, comment composer, and confirmations).

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};

use crate::app::composer::ComposerOverlay;
use crate::app::keymap::KeyContext;
use crate::app::palette::PaletteOverlay;
use crate::domain::{FieldMeta, StatusCategory, Transition};
use crate::ui::form::FormState;

/// Action executed when the user confirms a [`ConfirmOverlay`] dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmAction {
    /// Delete a comment authored by the current user on an issue.
    DeleteComment {
        /// Issue key owning the comment.
        issue_key: String,
        /// Jira comment ID to delete.
        comment_id: String,
    },
}

/// Reusable modal confirmation prompt (`y`/`Enter` confirms, `n`/`Esc` cancels).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmOverlay {
    /// Short modal title (e.g. `"Delete Comment?"`).
    pub title: String,
    /// Explanatory message body.
    pub message: String,
    /// Label for the confirm action button.
    pub confirm_label: String,
    /// Pending action to run when confirmed.
    pub action: ConfirmAction,
}

/// Scrollable keyboard shortcuts help overlay generated from the live [`crate::app::keymap::Keymap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpOverlay {
    /// Context that was active when `?` was pressed (highlighted first in the help list).
    pub origin_context: KeyContext,
    /// Vertical line scroll offset inside the help modal body.
    pub scroll: usize,
}

impl HelpOverlay {
    /// Creates a new [`HelpOverlay`] anchored to `origin_context` at scroll offset 0.
    #[must_use]
    pub const fn new(origin_context: KeyContext) -> Self {
        Self {
            origin_context,
            scroll: 0,
        }
    }
}

/// Active modal overlay rendered above the topmost screen.
#[derive(Debug, Clone)]
pub enum Overlay {
    /// Workflow transition picker and required-field form modal (M4).
    Transition(Box<TransitionOverlay>),
    /// Edit issue fields modal driven by `/editmeta` and reusable `FormState` (P1a).
    EditField(Box<EditFieldOverlay>),
    /// Comment composer overlay with inline `ratatui-textarea`, `$EDITOR`, preview, and `@` mentions (M5).
    Composer(Box<ComposerOverlay>),
    /// Generic confirmation dialog (e.g. delete own comment).
    Confirm(ConfirmOverlay),
    /// Fuzzy command palette over actions and recent issues (`:` / `Ctrl+P`) (M6).
    Palette(Box<PaletteOverlay>),
    /// Keymap-driven keyboard shortcuts help modal (`?`) (M6).
    Help(HelpOverlay),
}

/// Fuzzy-filterable transition list state.
#[derive(Debug, Clone, Default)]
pub struct TransitionPickerState {
    /// Active fuzzy filter text typed by the user.
    pub query: String,
    /// Indices into `TransitionOverlay::transitions` matching `query`.
    pub filtered_indices: Vec<usize>,
    /// Currently highlighted row index inside `filtered_indices`.
    pub selected: usize,
    /// Optional error banner when a field-less transition fails on submit.
    pub error: Option<String>,
}

impl TransitionPickerState {
    /// Initializes a picker from `transitions` with an optional pre-filled query.
    #[must_use]
    pub fn new(transitions: &[Transition], initial_query: String) -> Self {
        let mut state = Self {
            query: initial_query,
            filtered_indices: Vec::new(),
            selected: 0,
            error: None,
        };
        state.recompute_fuzzy(transitions);
        state
    }

    /// Recomputes `filtered_indices` against `query` using `nucleo-matcher`.
    pub fn recompute_fuzzy(&mut self, transitions: &[Transition]) {
        self.filtered_indices = match_transitions(transitions, &self.query);
        if self.filtered_indices.is_empty() {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(self.filtered_indices.len() - 1);
        }
    }

    /// Moves the highlighted selection by `delta` rows, clamped to valid bounds.
    pub fn move_selection(&mut self, delta: isize) {
        let len = self.filtered_indices.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, (len - 1) as isize) as usize;
    }

    /// Returns the currently highlighted [`Transition`], if any.
    #[must_use]
    pub fn selected_transition<'a>(&self, transitions: &'a [Transition]) -> Option<&'a Transition> {
        let idx = *self.filtered_indices.get(self.selected)?;
        transitions.get(idx)
    }
}

/// Active step inside the workflow transition modal overlay.
#[derive(Debug, Clone)]
pub enum TransitionStep {
    /// Fetching available transitions (`expand=transitions.fields`).
    Loading,
    /// Failed to fetch transitions (press `r` to retry or `Esc` to cancel).
    LoadError(String),
    /// Choosing a transition from a fuzzy-filterable list.
    PickTransition(TransitionPickerState),
    /// Filling required/optional transition screen fields plus optional transition note.
    Form {
        /// Selected transition metadata.
        transition: Transition,
        /// Dynamic form state built from `transition.fields`.
        form: FormState,
    },
}

/// Complete state for the workflow transition modal (`t` / `move <status>`).
#[derive(Debug, Clone)]
pub struct TransitionOverlay {
    /// Monotonic sequence number for discarding stale async responses.
    pub seq: u64,
    /// Issue key being transitioned (e.g. `PROJ-1048`).
    pub issue_key: String,
    /// Issue summary displayed in the modal header.
    pub issue_summary: String,
    /// Current status name of the issue before transitioning.
    pub from_status: String,
    /// Current status semantic category before transitioning.
    pub from_category: StatusCategory,
    /// Optional target status hint (e.g. from `move <status>`).
    pub target_status: Option<String>,
    /// Loaded transitions for this issue.
    pub transitions: Vec<Transition>,
    /// Active modal step.
    pub step: TransitionStep,
    /// True while a transition POST request is in flight.
    pub submitting: bool,
    /// Transition currently being submitted, if any.
    pub submitting_transition: Option<Transition>,
}

impl TransitionOverlay {
    /// Creates a new overlay in [`TransitionStep::Loading`].
    #[must_use]
    pub fn loading(
        seq: u64,
        issue_key: String,
        issue_summary: String,
        from_status: String,
        from_category: StatusCategory,
        target_status: Option<String>,
    ) -> Self {
        Self {
            seq,
            issue_key,
            issue_summary,
            from_status,
            from_category,
            target_status,
            transitions: Vec::new(),
            step: TransitionStep::Loading,
            submitting: false,
            submitting_transition: None,
        }
    }
}

/// Resolves an exact, unique substring, or unique fuzzy match for `move <status>` against `transitions`.
#[must_use]
pub fn resolve_target_transition(transitions: &[Transition], query: &str) -> Option<usize> {
    let needle = query.trim();
    if needle.is_empty() {
        return None;
    }
    if let Some(exact) = transitions.iter().position(|t| {
        t.to_status.eq_ignore_ascii_case(needle) || t.name.eq_ignore_ascii_case(needle)
    }) {
        return Some(exact);
    }
    let lower = needle.to_ascii_lowercase();
    let substr_matches: Vec<usize> = transitions
        .iter()
        .enumerate()
        .filter_map(|(idx, t)| {
            let matches = t.to_status.to_ascii_lowercase().contains(&lower)
                || t.name.to_ascii_lowercase().contains(&lower);
            matches.then_some(idx)
        })
        .collect();
    if substr_matches.len() == 1 {
        return substr_matches.first().copied();
    }
    let fuzzy = match_transitions(transitions, needle);
    if fuzzy.len() == 1 {
        fuzzy.first().copied()
    } else {
        None
    }
}

/// Returns indices into `transitions` matching `raw_query` ordered by fuzzy relevance.
#[must_use]
pub fn match_transitions(transitions: &[Transition], raw_query: &str) -> Vec<usize> {
    let query = raw_query.trim();
    if query.is_empty() {
        return (0..transitions.len()).collect();
    }
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, usize)> = transitions
        .iter()
        .enumerate()
        .filter_map(|(idx, tr)| {
            let haystack = format!("{} {}", tr.name, tr.to_status);
            let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
            Some((score, idx))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, idx)| idx).collect()
}

/// Fuzzy-filterable list of editable issue fields returned by `edit_meta(key)`.
#[derive(Debug, Clone, Default)]
pub struct FieldPickerState {
    /// Active fuzzy filter text typed by the user.
    pub query: String,
    /// Indices into `EditFieldOverlay::fields` matching `query`.
    pub filtered_indices: Vec<usize>,
    /// Currently highlighted row index inside `filtered_indices`.
    pub selected: usize,
    /// Optional error banner displayed beneath the picker list.
    pub error: Option<String>,
}

impl FieldPickerState {
    /// Initializes a field picker from `fields` with an optional pre-filled query.
    #[must_use]
    pub fn new(fields: &[FieldMeta], initial_query: String) -> Self {
        let mut state = Self {
            query: initial_query,
            filtered_indices: Vec::new(),
            selected: 0,
            error: None,
        };
        state.recompute_fuzzy(fields);
        state
    }

    /// Recomputes `filtered_indices` against `query` using `nucleo-matcher`.
    pub fn recompute_fuzzy(&mut self, fields: &[FieldMeta]) {
        self.filtered_indices = match_editable_fields(fields, &self.query);
        if self.filtered_indices.is_empty() {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(self.filtered_indices.len() - 1);
        }
    }

    /// Moves the highlighted selection by `delta` rows, clamped to valid bounds.
    pub fn move_selection(&mut self, delta: isize) {
        let len = self.filtered_indices.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, (len - 1) as isize) as usize;
    }

    /// Returns the currently highlighted [`FieldMeta`], if any.
    #[must_use]
    pub fn selected_field<'a>(&self, fields: &'a [FieldMeta]) -> Option<&'a FieldMeta> {
        let idx = *self.filtered_indices.get(self.selected)?;
        fields.get(idx)
    }
}

/// Active step inside the edit-field modal overlay.
#[derive(Debug, Clone)]
pub enum EditFieldStep {
    /// Fetching `/editmeta` metadata from Jira.
    Loading,
    /// Failed to load `/editmeta` (press `r` to retry or `Esc` to cancel).
    LoadError(String),
    /// Choosing an editable field via fuzzy search (`e` on Detail / `:edit`).
    PickField(FieldPickerState),
    /// Editing a single chosen field using the reusable [`FormState`].
    Form {
        /// Selected field metadata.
        field_meta: Box<FieldMeta>,
        /// Dynamic form state built from `field_meta`.
        form: FormState,
    },
}

/// Complete state for the edit-fields modal (`e`, `a`, `p`, `l`, `:edit <field>`).
#[derive(Debug, Clone)]
pub struct EditFieldOverlay {
    /// Monotonic sequence number for discarding stale async responses.
    pub seq: u64,
    /// Issue key being edited (e.g. `PROJ-1042`).
    pub issue_key: String,
    /// Issue summary shown in the modal header.
    pub issue_summary: String,
    /// Optional target field name/key hint (e.g. `"priority"`, `"labels"`, or `:edit <field>`).
    pub target_field: Option<String>,
    /// Optional preset value or filter text (e.g. `:priority High` or `:label hotfix`).
    pub preset_value: Option<String>,
    /// Whether pressing `Esc` from the form should step back to the field picker instead of closing.
    pub allow_back_to_picker: bool,
    /// Loaded editable field metadata for this issue.
    pub fields: Vec<FieldMeta>,
    /// Active modal step.
    pub step: EditFieldStep,
    /// True while a `PUT /issue/{key}` edit request is in flight.
    pub submitting: bool,
}

impl EditFieldOverlay {
    /// Creates a new edit-field overlay in [`EditFieldStep::Loading`].
    #[must_use]
    pub fn loading(
        seq: u64,
        issue_key: String,
        issue_summary: String,
        target_field: Option<String>,
        preset_value: Option<String>,
    ) -> Self {
        let allow_back_to_picker = target_field.is_none();
        Self {
            seq,
            issue_key,
            issue_summary,
            target_field,
            preset_value,
            allow_back_to_picker,
            fields: Vec::new(),
            step: EditFieldStep::Loading,
            submitting: false,
        }
    }

    /// Creates an edit-field overlay opened directly on a known field form (e.g. `a` assign).
    #[must_use]
    pub fn direct_form(
        seq: u64,
        issue_key: String,
        issue_summary: String,
        field_meta: FieldMeta,
        form: FormState,
    ) -> Self {
        Self {
            seq,
            issue_key,
            issue_summary,
            target_field: Some(field_meta.key.clone()),
            preset_value: None,
            allow_back_to_picker: false,
            fields: vec![field_meta.clone()],
            step: EditFieldStep::Form {
                field_meta: Box::new(field_meta),
                form,
            },
            submitting: false,
        }
    }

    /// Returns the display name of the field currently being edited, if in the `Form` step.
    #[must_use]
    pub fn active_field_name(&self) -> Option<&str> {
        match &self.step {
            EditFieldStep::Form { field_meta, .. } => Some(field_meta.name.as_str()),
            _ => None,
        }
    }
}

/// Resolves an exact, alias, unique substring, or unique fuzzy match against editable fields.
#[must_use]
pub fn resolve_target_field(fields: &[FieldMeta], query: &str) -> Option<usize> {
    let needle = query.trim();
    if needle.is_empty() {
        return None;
    }
    let normalized = match needle.to_ascii_lowercase().as_str() {
        "label" => "labels",
        "component" => "components",
        "pri" => "priority",
        "due" | "due_date" | "due-date" => "duedate",
        "desc" => "description",
        "title" => "summary",
        "owner" | "assign" => "assignee",
        "version" | "fixversion" | "fix_version" | "fix-version" => "fixversions",
        _ => needle,
    };

    if let Some(exact) = fields.iter().position(|f| {
        f.key.eq_ignore_ascii_case(normalized)
            || f.name.eq_ignore_ascii_case(normalized)
            || f.schema_system
                .as_deref()
                .is_some_and(|sys| sys.eq_ignore_ascii_case(normalized))
    }) {
        return Some(exact);
    }

    let lower = normalized.to_ascii_lowercase();
    let substr_matches: Vec<usize> = fields
        .iter()
        .enumerate()
        .filter_map(|(idx, f)| {
            let matched = f.name.to_ascii_lowercase().contains(&lower)
                || f.key.to_ascii_lowercase().contains(&lower)
                || f.schema_system
                    .as_deref()
                    .is_some_and(|sys| sys.to_ascii_lowercase().contains(&lower));
            matched.then_some(idx)
        })
        .collect();
    if substr_matches.len() == 1 {
        return substr_matches.first().copied();
    }

    let fuzzy = match_editable_fields(fields, normalized);
    if fuzzy.len() == 1 {
        fuzzy.first().copied()
    } else {
        None
    }
}

/// Returns indices into `fields` matching `raw_query` ordered by fuzzy relevance.
#[must_use]
pub fn match_editable_fields(fields: &[FieldMeta], raw_query: &str) -> Vec<usize> {
    let query = raw_query.trim();
    if query.is_empty() {
        return (0..fields.len()).collect();
    }
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, usize)> = fields
        .iter()
        .enumerate()
        .filter_map(|(idx, field)| {
            let sys = field.schema_system.as_deref().unwrap_or_default();
            let haystack = format!("{} {} {} {}", field.name, field.key, sys, field.schema_type);
            let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
            Some((score, idx))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, idx)| idx).collect()
}
