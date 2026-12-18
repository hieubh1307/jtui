//! Modal overlay state models (workflow transition picker/form, comment composer, and confirmations).

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};

use crate::app::composer::ComposerOverlay;
use crate::app::input::TextInput;
use crate::app::keymap::KeyContext;
use crate::app::palette::PaletteOverlay;
use crate::app::profile::ProfileOverlay;
use crate::app::status_filter::StatusPickerOverlay;
use crate::app::upload::UploadAttachmentOverlay;
use crate::config::IssueTemplate;
use crate::doc::links::ExtractedLink;
use crate::domain::{Board, BoardColumn, FieldMeta, IssueTypeMeta, StatusCategory, Transition};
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
    /// Discard an active unsaved draft and proceed with switching profile (or opening the picker).
    DiscardAndSwitchProfile {
        /// Target profile name to switch to, or `None` to open the profile picker.
        target_profile: Option<String>,
    },
    /// Switch to a newly created profile right after saving it to `config.toml`.
    SwitchToNewProfile {
        /// Newly added profile name.
        profile_name: String,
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
    /// Create issue or sub-task modal driven by `/createmeta`, templates, and composer (P1b).
    CreateIssue(Box<CreateIssueOverlay>),
    /// Comment composer overlay with inline `ratatui-textarea`, `$EDITOR`, preview, and `@` mentions (M5).
    Composer(Box<ComposerOverlay>),
    /// Local file attachment upload modal with path completion (`u` on Attachments tab) (P1c).
    UploadAttachment(Box<UploadAttachmentOverlay>),
    /// Generic confirmation dialog (e.g. delete own comment).
    Confirm(ConfirmOverlay),
    /// Fuzzy command palette over actions and recent issues (`:` / `Ctrl+P`) (M6).
    Palette(Box<PaletteOverlay>),
    /// Keymap-driven keyboard shortcuts help modal (`?`) (M6).
    Help(HelpOverlay),
    /// Agile Kanban/Scrum board picker modal when `board_id` is absent or switching boards (P1d).
    BoardPicker(Box<BoardPickerOverlay>),
    /// Rich-text hyperlink picker modal listing URLs from an issue's description and comments (`f` / `:link`).
    LinkPicker(Box<LinkPickerOverlay>),
    /// Multi-select workflow status filter picker modal on the issue list (`s` / `:status`).
    StatusPicker(Box<StatusPickerOverlay>),
    /// Profile switcher picker and in-app "Add profile" form (`P` / `:profile`).
    Profile(Box<ProfileOverlay>),
}

/// Fuzzy-filterable transition list state.
#[derive(Debug, Clone, Default)]
pub struct TransitionPickerState {
    /// Active fuzzy filter text typed by the user.
    pub query: TextInput,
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
            query: TextInput::new(initial_query),
            filtered_indices: Vec::new(),
            selected: 0,
            error: None,
        };
        state.recompute_fuzzy(transitions);
        state
    }

    /// Recomputes `filtered_indices` against `query` using `nucleo-matcher`.
    pub fn recompute_fuzzy(&mut self, transitions: &[Transition]) {
        self.filtered_indices = match_transitions(transitions, self.query.as_str());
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
    /// Optional target Kanban column when this transition was triggered by `H`/`L` card move.
    pub target_column: Option<BoardColumn>,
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
            target_column: None,
            transitions: Vec::new(),
            step: TransitionStep::Loading,
            submitting: false,
            submitting_transition: None,
        }
    }

    /// Creates a new overlay in [`TransitionStep::Loading`] for a Kanban `H`/`L` card move.
    #[must_use]
    pub fn loading_for_board_move(
        seq: u64,
        issue_key: String,
        issue_summary: String,
        from_status: String,
        from_category: StatusCategory,
        target_column: BoardColumn,
    ) -> Self {
        Self {
            seq,
            issue_key,
            issue_summary,
            from_status,
            from_category,
            target_status: None,
            target_column: Some(target_column),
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
    pub query: TextInput,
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
            query: TextInput::new(initial_query),
            filtered_indices: Vec::new(),
            selected: 0,
            error: None,
        };
        state.recompute_fuzzy(fields);
        state
    }

    /// Recomputes `filtered_indices` against `query` using `nucleo-matcher`.
    pub fn recompute_fuzzy(&mut self, fields: &[FieldMeta]) {
        self.filtered_indices = match_editable_fields(fields, self.query.as_str());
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
    /// Fetching the current raw value of the chosen field from Jira before opening its form or composer.
    LoadingFieldValue {
        /// Selected field metadata.
        field_meta: Box<FieldMeta>,
        /// Optional preset filter/value carried from a palette command.
        preset_value: Option<String>,
    },
    /// Current value failed to load or the field type is unsupported (never saves a blank over existing data).
    FieldLoadError {
        /// Selected field metadata.
        field_meta: Box<FieldMeta>,
        /// Optional preset filter/value carried for retry.
        preset_value: Option<String>,
        /// Clear human-readable failure or unsupported-type message.
        error: String,
        /// `true` when retrying the fetch can succeed (`false` for unsupported field types).
        retryable: bool,
    },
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

    /// Returns the display name of the field currently being loaded or edited, if any.
    #[must_use]
    pub fn active_field_name(&self) -> Option<&str> {
        match &self.step {
            EditFieldStep::Form { field_meta, .. }
            | EditFieldStep::LoadingFieldValue { field_meta, .. }
            | EditFieldStep::FieldLoadError { field_meta, .. } => Some(field_meta.name.as_str()),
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

/// Selectable entry inside the create-issue type/template picker (P1b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreatePickerItem {
    /// Configured template from `[[profiles.<name>.templates]]` matched to a creatable issue type.
    Template {
        /// Configured template definition.
        template: IssueTemplate,
        /// Resolved Jira issue type metadata matching `template.issuetype`.
        issue_type: IssueTypeMeta,
    },
    /// Plain Jira issue type returned by `createmeta/{project}/issuetypes`.
    IssueType(IssueTypeMeta),
}

impl CreatePickerItem {
    /// Returns the underlying [`IssueTypeMeta`] for this choice.
    #[must_use]
    pub const fn issue_type(&self) -> &IssueTypeMeta {
        match self {
            Self::Template { issue_type, .. } | Self::IssueType(issue_type) => issue_type,
        }
    }

    /// Returns the optional [`IssueTemplate`] when this choice is a template.
    #[must_use]
    pub const fn template(&self) -> Option<&IssueTemplate> {
        match self {
            Self::Template { template, .. } => Some(template),
            Self::IssueType(_) => None,
        }
    }
}

/// Fuzzy-filterable picker of templates and creatable issue types for a Jira project.
#[derive(Debug, Clone, Default)]
pub struct CreateIssueTypePickerState {
    /// Active fuzzy filter text typed by the user.
    pub query: TextInput,
    /// Ordered candidate templates and issue types.
    pub items: Vec<CreatePickerItem>,
    /// Indices into `items` matching `query`.
    pub filtered_indices: Vec<usize>,
    /// Highlighted row index inside `filtered_indices`.
    pub selected: usize,
    /// Optional informational or error banner beneath the picker list.
    pub error: Option<String>,
}

impl CreateIssueTypePickerState {
    /// Builds a picker from project issue types and optional profile templates.
    #[must_use]
    pub fn new(
        issue_types: &[IssueTypeMeta],
        templates: &[IssueTemplate],
        subtask_only: bool,
        initial_query: String,
    ) -> Self {
        let mut eligible: Vec<IssueTypeMeta> = if subtask_only {
            issue_types
                .iter()
                .filter(|it| it.subtask)
                .cloned()
                .collect()
        } else {
            let mut non_sub: Vec<IssueTypeMeta> = issue_types
                .iter()
                .filter(|it| !it.subtask)
                .cloned()
                .collect();
            let sub: Vec<IssueTypeMeta> = issue_types
                .iter()
                .filter(|it| it.subtask)
                .cloned()
                .collect();
            non_sub.extend(sub);
            non_sub
        };

        // Fall back to all returned types if Jira did not set `subtask` flags cleanly.
        if eligible.is_empty() && subtask_only {
            eligible = issue_types.to_vec();
        }

        let mut items = Vec::new();
        for tpl in templates {
            if tpl.name.trim().is_empty() || tpl.issuetype.trim().is_empty() {
                continue;
            }
            if let Some(matched) = resolve_issue_type_for_template(&eligible, &tpl.issuetype) {
                items.push(CreatePickerItem::Template {
                    template: tpl.clone(),
                    issue_type: matched.clone(),
                });
            }
        }
        for it in eligible {
            items.push(CreatePickerItem::IssueType(it));
        }

        let mut state = Self {
            query: TextInput::new(initial_query),
            items,
            filtered_indices: Vec::new(),
            selected: 0,
            error: None,
        };
        state.recompute_fuzzy();
        state
    }

    /// Recomputes `filtered_indices` against `query` using `nucleo-matcher`.
    pub fn recompute_fuzzy(&mut self) {
        self.filtered_indices = match_create_picker_items(&self.items, self.query.as_str());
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

    /// Returns the currently highlighted [`CreatePickerItem`], if any.
    #[must_use]
    pub fn selected_item(&self) -> Option<&CreatePickerItem> {
        let idx = *self.filtered_indices.get(self.selected)?;
        self.items.get(idx)
    }
}

/// Active step inside the create-issue / sub-task modal overlay (P1b).
#[derive(Debug, Clone)]
pub enum CreateIssueStep {
    /// Prompting for a Jira project key when no default project is available.
    EnterProject {
        /// Editable project key buffer.
        project_input: TextInput,
        /// Optional validation error message.
        error: Option<String>,
    },
    /// Fetching creatable issue types (`createmeta/{project}/issuetypes`).
    LoadingIssueTypes,
    /// Failed to load creatable issue types (`r` retry, `p` change project, `Esc` cancel).
    LoadIssueTypesError(String),
    /// Picking a template or issue type for `project`.
    PickIssueType(CreateIssueTypePickerState),
    /// Fetching field metadata (`createmeta/{project}/issuetypes/{id}`).
    LoadingFields {
        /// Selected issue type metadata.
        issue_type: IssueTypeMeta,
        /// Optional template to apply once fields load.
        template: Option<IssueTemplate>,
    },
    /// Failed to load createmeta fields (`r` retry, `Esc` back).
    LoadFieldsError {
        /// Selected issue type metadata.
        issue_type: IssueTypeMeta,
        /// Optional template to apply on retry.
        template: Option<IssueTemplate>,
        /// Error message returned by Jira.
        error: String,
    },
    /// Filling createmeta form fields (`Ctrl+E` opens Markdown composer for description, `Ctrl+S` creates).
    Form {
        /// Selected issue type metadata.
        issue_type: IssueTypeMeta,
        /// Optional applied template name shown in header.
        template_name: Option<String>,
        /// Dynamic form state built from `create_meta`.
        form: FormState,
    },
    /// Full Markdown composer for editing the issue's `description` field (`Ctrl+S` returns to form).
    ComposeDescription {
        /// Selected issue type metadata.
        issue_type: IssueTypeMeta,
        /// Optional applied template name.
        template_name: Option<String>,
        /// Underlying create form preserved while composing description.
        form: FormState,
        /// Embedded Markdown composer (`ratatui-textarea`, `@` mentions, `$EDITOR`, preview).
        composer: Box<ComposerOverlay>,
    },
}

/// Complete state for the create-issue / sub-task modal (`n`, `N`, `:new`, `:subtask`).
#[derive(Debug, Clone)]
pub struct CreateIssueOverlay {
    /// Monotonic sequence number for discarding stale async responses.
    pub seq: u64,
    /// Target Jira project key (e.g. `"PROJ"`).
    pub project: String,
    /// Parent issue key when creating a sub-task (`N` on Detail).
    pub parent_key: Option<String>,
    /// Parent issue summary for display context when creating a sub-task.
    pub parent_summary: Option<String>,
    /// Optional issue type or template query hint (e.g. from `:new Bug`).
    pub target_hint: Option<String>,
    /// Loaded issue types for `project`.
    pub issue_types: Vec<IssueTypeMeta>,
    /// Active modal step.
    pub step: CreateIssueStep,
    /// True while `POST /rest/api/{3|2}/issue` is in flight.
    pub submitting: bool,
}

impl CreateIssueOverlay {
    /// Creates a new overlay in [`CreateIssueStep::LoadingIssueTypes`] for `project`.
    #[must_use]
    pub fn loading_types(
        seq: u64,
        project: String,
        parent_key: Option<String>,
        parent_summary: Option<String>,
        target_hint: Option<String>,
    ) -> Self {
        Self {
            seq,
            project,
            parent_key,
            parent_summary,
            target_hint,
            issue_types: Vec::new(),
            step: CreateIssueStep::LoadingIssueTypes,
            submitting: false,
        }
    }

    /// Creates a new overlay prompting the user for a project key first.
    #[must_use]
    pub fn enter_project(
        seq: u64,
        initial_project: String,
        parent_key: Option<String>,
        parent_summary: Option<String>,
        target_hint: Option<String>,
    ) -> Self {
        Self {
            seq,
            project: initial_project.clone(),
            parent_key,
            parent_summary,
            target_hint,
            issue_types: Vec::new(),
            step: CreateIssueStep::EnterProject {
                project_input: TextInput::new(initial_project),
                error: None,
            },
            submitting: false,
        }
    }

    /// Returns `true` when this modal is creating a sub-task under a parent issue.
    #[must_use]
    pub const fn is_subtask(&self) -> bool {
        self.parent_key.is_some()
    }
}

/// Resolves an issue type matching a template's `issuetype` string (ID or case-insensitive name).
#[must_use]
pub fn resolve_issue_type_for_template<'a>(
    issue_types: &'a [IssueTypeMeta],
    target: &str,
) -> Option<&'a IssueTypeMeta> {
    let needle = target.trim();
    if needle.is_empty() {
        return None;
    }
    issue_types
        .iter()
        .find(|it| it.id == needle || it.name.eq_ignore_ascii_case(needle))
        .or_else(|| {
            let norm = normalize_issue_type_token(needle);
            issue_types
                .iter()
                .find(|it| normalize_issue_type_token(&it.name) == norm)
        })
}

/// Resolves an exact or unique match for a `:new <hint>` query against picker items.
#[must_use]
pub fn resolve_create_picker_hint(items: &[CreatePickerItem], hint: &str) -> Option<usize> {
    let needle = hint.trim();
    if needle.is_empty() {
        return None;
    }
    if let Some(exact) = items.iter().position(|item| match item {
        CreatePickerItem::Template { template, .. } => template.name.eq_ignore_ascii_case(needle),
        CreatePickerItem::IssueType(it) => it.id == needle || it.name.eq_ignore_ascii_case(needle),
    }) {
        return Some(exact);
    }
    let matched = match_create_picker_items(items, needle);
    if matched.len() == 1 {
        matched.first().copied()
    } else {
        None
    }
}

fn normalize_issue_type_token(raw: &str) -> String {
    raw.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Returns indices into `items` matching `raw_query` ordered by fuzzy relevance.
#[must_use]
pub fn match_create_picker_items(items: &[CreatePickerItem], raw_query: &str) -> Vec<usize> {
    let query = raw_query.trim();
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let haystack = match item {
                CreatePickerItem::Template {
                    template,
                    issue_type,
                } => format!(
                    "template {} {} {}",
                    template.name,
                    issue_type.name,
                    template.summary_prefix.as_deref().unwrap_or_default()
                ),
                CreatePickerItem::IssueType(it) => format!(
                    "{} {} {}",
                    it.name,
                    it.description.as_deref().unwrap_or_default(),
                    if it.subtask { "subtask sub-task" } else { "" }
                ),
            };
            let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
            Some((score, idx))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, idx)| idx).collect()
}

/// Fuzzy-filterable list state for picking a Jira Agile board.
#[derive(Debug, Clone, Default)]
pub struct BoardPickerState {
    /// Active fuzzy filter text typed by the user.
    pub query: TextInput,
    /// Indices into `BoardPickerOverlay::boards` matching `query`.
    pub filtered_indices: Vec<usize>,
    /// Currently highlighted row index inside `filtered_indices`.
    pub selected: usize,
}

impl BoardPickerState {
    /// Initializes a board picker from `boards` with an optional pre-filled query.
    #[must_use]
    pub fn new(boards: &[Board], initial_query: String) -> Self {
        let mut state = Self {
            query: TextInput::new(initial_query),
            filtered_indices: Vec::new(),
            selected: 0,
        };
        state.recompute_fuzzy(boards);
        state
    }

    /// Recomputes `filtered_indices` against `query` using `nucleo-matcher`.
    pub fn recompute_fuzzy(&mut self, boards: &[Board]) {
        self.filtered_indices = match_boards(boards, self.query.as_str());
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

    /// Returns the currently highlighted [`Board`], if any.
    #[must_use]
    pub fn selected_board<'a>(&self, boards: &'a [Board]) -> Option<&'a Board> {
        let idx = *self.filtered_indices.get(self.selected)?;
        boards.get(idx)
    }
}

/// Active step inside the Agile board picker modal overlay.
#[derive(Debug, Clone)]
pub enum BoardPickerStep {
    /// Fetching available Agile boards (`GET /rest/agile/1.0/board`).
    Loading,
    /// Failed to fetch Agile boards (`r` retry, `Esc` cancel).
    LoadError(String),
    /// Choosing a board via fuzzy search.
    Pick(BoardPickerState),
}

/// Complete state for the Agile board picker modal (`B` / `:board` when `board_id` is absent, or `b` on Board).
#[derive(Debug, Clone)]
pub struct BoardPickerOverlay {
    /// Monotonic sequence number for discarding stale async responses.
    pub seq: u64,
    /// Optional initial fuzzy filter query (e.g. from `:board Sprint`).
    pub initial_query: String,
    /// Loaded Agile boards returned by Jira.
    pub boards: Vec<Board>,
    /// Active picker step.
    pub step: BoardPickerStep,
}

impl BoardPickerOverlay {
    /// Creates a new board picker overlay in [`BoardPickerStep::Loading`].
    #[must_use]
    pub fn loading(seq: u64, initial_query: String) -> Self {
        Self {
            seq,
            initial_query,
            boards: Vec::new(),
            step: BoardPickerStep::Loading,
        }
    }
}

/// Returns indices into `boards` matching `raw_query` ordered by fuzzy relevance.
#[must_use]
pub fn match_boards(boards: &[Board], raw_query: &str) -> Vec<usize> {
    let query = raw_query.trim();
    if query.is_empty() {
        return (0..boards.len()).collect();
    }
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, usize)> = boards
        .iter()
        .enumerate()
        .filter_map(|(idx, board)| {
            let haystack = format!(
                "{} {} {} {} {}",
                board.id,
                board.name,
                board.board_type,
                board.project_key.as_deref().unwrap_or_default(),
                board.project_name.as_deref().unwrap_or_default()
            );
            let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
            Some((score, idx))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, idx)| idx).collect()
}

/// Fuzzy-filterable modal state for opening or copying links extracted from an issue's description and comments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkPickerOverlay {
    /// Issue key whose description and comments are being inspected (e.g. `PROJ-1042`).
    pub issue_key: String,
    /// Issue summary shown in the modal header.
    pub issue_summary: String,
    /// Extracted links in reading order, deduplicated by resolved URL.
    pub links: Vec<ExtractedLink>,
    /// Active fuzzy filter text typed by the user.
    pub query: TextInput,
    /// Indices into `links` matching `query` ordered by fuzzy relevance (or reading order when empty).
    pub filtered_indices: Vec<usize>,
    /// Currently highlighted row index inside `filtered_indices`.
    pub selected: usize,
}

impl LinkPickerOverlay {
    /// Creates a new link picker initialized with `links` and an empty fuzzy query.
    #[must_use]
    pub fn new(issue_key: String, issue_summary: String, links: Vec<ExtractedLink>) -> Self {
        let filtered_indices = (0..links.len()).collect();
        Self {
            issue_key,
            issue_summary,
            links,
            query: TextInput::empty(),
            filtered_indices,
            selected: 0,
        }
    }

    /// Recomputes `filtered_indices` against `query`, resetting selection to the top match.
    pub fn recompute_fuzzy(&mut self) {
        self.filtered_indices = match_links(&self.links, self.query.as_str());
        self.selected = 0;
    }

    /// Replaces the underlying `links` (e.g. when comments finish loading) while keeping
    /// selection anchored on the previously highlighted URL so the cursor never jumps.
    pub fn refresh_links(&mut self, new_links: Vec<ExtractedLink>) {
        let prev_url = self.selected_link().map(|link| link.url.clone());
        self.links = new_links;
        self.filtered_indices = match_links(&self.links, self.query.as_str());

        if self.filtered_indices.is_empty() {
            self.selected = 0;
        } else if let Some(url) = prev_url
            && let Some(pos) = self
                .filtered_indices
                .iter()
                .position(|&idx| self.links.get(idx).is_some_and(|l| l.url == url))
        {
            self.selected = pos;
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

    /// Returns the currently highlighted [`ExtractedLink`], if any.
    #[must_use]
    pub fn selected_link(&self) -> Option<&ExtractedLink> {
        let idx = *self.filtered_indices.get(self.selected)?;
        self.links.get(idx)
    }
}

/// Returns indices into `links` matching `raw_query` ordered by fuzzy relevance.
#[must_use]
pub fn match_links(links: &[ExtractedLink], raw_query: &str) -> Vec<usize> {
    let query = raw_query.trim();
    if query.is_empty() {
        return (0..links.len()).collect();
    }
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, usize)> = links
        .iter()
        .enumerate()
        .filter_map(|(idx, link)| {
            let haystack = format!("{} {} {}", link.text, link.url, link.source.label());
            let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
            Some((score, idx))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, idx)| idx).collect()
}
