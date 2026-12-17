//! Modal overlay state models (workflow transition picker/form, comment composer, and confirmations).

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};

use crate::app::composer::ComposerOverlay;
use crate::app::keymap::KeyContext;
use crate::app::palette::PaletteOverlay;
use crate::domain::{StatusCategory, Transition};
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
