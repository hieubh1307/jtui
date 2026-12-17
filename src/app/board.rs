//! Kanban / Scrum board TEA state, column mapping, filtering, and `H`/`L` card-move resolution.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};

use crate::app::input::TextInput;
use crate::domain::{
    Board, BoardColumn, BoardConfig, Issue, PageCursor, Sprint, StatusCategory, Transition,
    column_name_matches_status,
};

/// Minimum rendered width of a single Kanban column before scrolling horizontally.
pub const MIN_BOARD_COLUMN_WIDTH: u16 = 28;

/// Maximum number of issue pages auto-fetched when loading a board so all columns populate cleanly.
pub const MAX_BOARD_AUTO_PAGES: u32 = 4;

/// Resolution result when moving a card (`H`/`L`) into a target [`BoardColumn`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardMoveResolution {
    /// Exactly one workflow transition targets a status inside the destination column.
    Single(Transition),
    /// Multiple workflow transitions target statuses inside the destination column (user picks).
    Multiple(Vec<Transition>),
    /// No available workflow transition moves the issue into the destination column.
    None,
}

/// Resolves which available workflow [`Transition`]s move an issue into `target_column`.
///
/// Matching priority:
/// 1. Exact status ID match (`transition.to_status_id == column.statuses[i].id`), preserving
///    the target column's configured status order.
/// 2. Case-insensitive status name match (`transition.to_status == column.statuses[i].name`).
/// 3. Fallback case-insensitive match against `target_column.name` (supporting slash-separated
///    headings such as `"New / To Do"`) when neither IDs nor explicit status names matched.
#[must_use]
pub fn resolve_board_column_transitions(
    transitions: &[Transition],
    target_column: &BoardColumn,
) -> BoardMoveResolution {
    fn push_unique(matched: &mut Vec<Transition>, tr: &Transition) {
        if !matched.iter().any(|existing| existing.id == tr.id) {
            matched.push(tr.clone());
        }
    }

    let mut matched: Vec<Transition> = Vec::new();

    // 1. Status ID match in column-configured status order.
    for col_status in &target_column.statuses {
        let col_id = col_status.id.trim();
        if col_id.is_empty() {
            continue;
        }
        for tr in transitions {
            if tr
                .to_status_id
                .as_deref()
                .map(str::trim)
                .is_some_and(|id| id == col_id)
            {
                push_unique(&mut matched, tr);
            }
        }
    }

    // 2. Explicit status name match from column status entries (if not already matched by ID).
    if matched.is_empty() {
        for col_status in &target_column.statuses {
            let Some(col_name) = col_status
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            for tr in transitions {
                if tr.to_status.trim().eq_ignore_ascii_case(col_name) {
                    push_unique(&mut matched, tr);
                }
            }
        }
    }

    // 3. Fallback: match against column name (or slash-delimited parts like "New / To Do").
    if matched.is_empty() {
        for tr in transitions {
            if column_name_matches_status(&target_column.name, &tr.to_status)
                || column_name_matches_status(&target_column.name, &tr.name)
            {
                push_unique(&mut matched, tr);
            }
        }
    }

    match matched.len() {
        0 => BoardMoveResolution::None,
        1 => BoardMoveResolution::Single(matched.remove(0)),
        _ => BoardMoveResolution::Multiple(matched),
    }
}

/// Complete TEA state for the Kanban / Scrum board screen (`B` / `:board`).
#[derive(Debug, Clone, Default)]
pub struct BoardState {
    /// Active Agile board ID once selected or configured.
    pub board_id: Option<u64>,
    /// Active board display name.
    pub board_name: String,
    /// Board type reported by Jira (`"kanban"`, `"scrum"`, `"simple"`).
    pub board_type: String,
    /// Optional project key associated with the active board.
    pub project_key: Option<String>,
    /// Ordered columns from `/rest/agile/1.0/board/{id}/configuration`.
    pub columns: Vec<BoardColumn>,
    /// Active sprint when the board is a Scrum board with an open sprint.
    pub active_sprint: Option<Sprint>,
    /// Loaded issues for the active sprint or board.
    pub issues: Vec<Issue>,
    /// Pagination cursor for loading more board/sprint issues.
    pub next_cursor: Option<PageCursor>,
    /// Optional total issue count reported by Jira.
    pub total: Option<u32>,
    /// Whether the final page of board issues has been loaded.
    pub is_last: bool,
    /// Number of issue pages loaded for the current board load sequence.
    pub pages_loaded: u32,
    /// True while fetching board configuration or active sprint.
    pub loading_config: bool,
    /// True while fetching the first page of sprint/board issues.
    pub loading_issues: bool,
    /// True while fetching an additional page of sprint/board issues.
    pub loading_more: bool,
    /// Monotonic sequence number for discarding stale board API responses.
    pub seq: u64,
    /// Last board load error message, if any.
    pub error: Option<String>,
    /// Currently focused column index (`0..columns.len()`).
    pub focused_col: usize,
    /// Selected card index inside each column (parallel to `columns`).
    pub col_selected: Vec<usize>,
    /// Vertical scroll offset inside each column (parallel to `columns`).
    pub col_scroll: Vec<usize>,
    /// Leftmost visible column index when columns exceed viewport width.
    pub horizontal_offset: usize,
    /// Active local `/` fuzzy filter text applied across board cards.
    pub fuzzy_query: TextInput,
    /// True while typing inside the board's `/` quick fuzzy filter bar.
    pub filter_input_active: bool,
    /// Optional assignee handle filter (`None` = All, `Some("alice")` = `@alice`).
    pub assignee_filter: Option<String>,
}

impl BoardState {
    /// Returns `true` when any board configuration or issue request is currently in flight.
    #[must_use]
    pub const fn is_loading(&self) -> bool {
        self.loading_config || self.loading_issues || self.loading_more
    }

    /// Returns `true` when board columns have been loaded for the active `board_id`.
    #[must_use]
    pub fn has_loaded_config(&self) -> bool {
        self.board_id.is_some() && !self.columns.is_empty() && !self.loading_config
    }

    /// Resets loading flags and bumps `seq` when starting a load for `board_id`.
    pub fn begin_load(&mut self, board_id: u64, hint: Option<&Board>) -> u64 {
        let switched_board = self.board_id != Some(board_id);
        self.seq = self.seq.saturating_add(1);
        self.board_id = Some(board_id);
        if let Some(meta) = hint {
            self.board_name = meta.name.clone();
            self.board_type = meta.board_type.clone();
            self.project_key = meta.project_key.clone();
        } else if switched_board {
            self.board_name.clear();
            self.board_type.clear();
            self.project_key = None;
        }
        if switched_board {
            self.columns.clear();
            self.issues.clear();
            self.col_selected.clear();
            self.col_scroll.clear();
            self.focused_col = 0;
            self.horizontal_offset = 0;
            self.fuzzy_query.clear();
            self.assignee_filter = None;
        }
        self.active_sprint = None;
        self.next_cursor = None;
        self.total = None;
        self.is_last = true;
        self.pages_loaded = 0;
        self.loading_config = true;
        self.loading_issues = false;
        self.loading_more = false;
        self.error = None;
        self.seq
    }

    /// Applies loaded [`BoardConfig`] columns while preserving cursor bounds when refreshing.
    pub fn apply_config(&mut self, config: BoardConfig) {
        self.loading_config = false;
        self.error = None;
        if !config.name.trim().is_empty() {
            self.board_name = config.name;
        }
        if !config.board_type.trim().is_empty() {
            self.board_type = config.board_type;
        }
        self.columns = config.columns;
        let col_count = self.columns.len();
        self.col_selected.resize(col_count, 0);
        self.col_scroll.resize(col_count, 0);
        if col_count == 0 {
            self.focused_col = 0;
            self.horizontal_offset = 0;
        } else {
            self.focused_col = self.focused_col.min(col_count - 1);
            self.horizontal_offset = self.horizontal_offset.min(col_count - 1);
        }
    }

    /// Returns all unique assignee short handles present across loaded board issues (sorted).
    #[must_use]
    pub fn available_assignees(&self) -> Vec<String> {
        let mut handles: Vec<String> = self
            .issues
            .iter()
            .filter_map(|issue| {
                issue
                    .assignee
                    .as_ref()
                    .map(|u| u.short_handle().to_string())
            })
            .filter(|h| !h.is_empty())
            .collect();
        handles.sort_by_key(|h| h.to_ascii_lowercase());
        handles.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        handles
    }

    /// Cycles the quick `Who:` assignee filter (`All` -> `@alice` -> `@bob` -> ... -> `All`).
    pub fn cycle_assignee_filter(&mut self) {
        let assignees = self.available_assignees();
        if assignees.is_empty() {
            self.assignee_filter = None;
            return;
        }
        self.assignee_filter = match &self.assignee_filter {
            None => assignees.into_iter().next(),
            Some(current) => {
                let pos = assignees
                    .iter()
                    .position(|h| h.eq_ignore_ascii_case(current));
                match pos {
                    Some(idx) if idx + 1 < assignees.len() => Some(assignees[idx + 1].clone()),
                    _ => None,
                }
            }
        };
        self.clamp_selections();
    }

    /// Computes filtered issue indices bucketed into each configured column.
    ///
    /// Each issue is placed into the first matching column based on `status_id` / `status`.
    #[must_use]
    pub fn column_issue_indices(&self) -> Vec<Vec<usize>> {
        let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); self.columns.len()];
        if self.columns.is_empty() {
            return buckets;
        }

        let fuzzy = self.fuzzy_query.trim();
        let mut matcher = (!fuzzy.is_empty()).then(|| Matcher::new(MatcherConfig::DEFAULT));
        let pattern = (!fuzzy.is_empty())
            .then(|| Pattern::parse(fuzzy, CaseMatching::Smart, Normalization::Smart));
        let mut buf = Vec::new();

        for (idx, issue) in self.issues.iter().enumerate() {
            if let Some(assignee_needle) = self.assignee_filter.as_deref() {
                let matches_who = issue
                    .assignee
                    .as_ref()
                    .is_some_and(|u| u.short_handle().eq_ignore_ascii_case(assignee_needle));
                if !matches_who {
                    continue;
                }
            }
            if let (Some(pat), Some(m)) = (&pattern, &mut matcher) {
                let haystack = board_card_haystack(issue);
                if pat.score(Utf32Str::new(&haystack, &mut buf), m).is_none() {
                    continue;
                }
            }
            if let Some(col_idx) = self.column_index_for_issue(issue) {
                buckets[col_idx].push(idx);
            }
        }

        buckets
    }

    /// Returns the matching column index for `issue`, if its status maps to any configured column.
    #[must_use]
    pub fn column_index_for_issue(&self, issue: &Issue) -> Option<usize> {
        self.columns
            .iter()
            .position(|col| col.matches_status(issue.status_id.as_deref(), &issue.status))
    }

    /// Returns the total number of visible cards across all columns after filters.
    #[must_use]
    pub fn visible_card_count(&self) -> usize {
        self.column_issue_indices().iter().map(Vec::len).sum()
    }

    /// Returns the currently focused [`BoardColumn`], if any.
    #[must_use]
    pub fn focused_column(&self) -> Option<&BoardColumn> {
        self.columns.get(self.focused_col)
    }

    /// Returns the currently selected [`Issue`] inside the focused column, if any.
    #[must_use]
    pub fn selected_issue(&self) -> Option<&Issue> {
        let buckets = self.column_issue_indices();
        let col_cards = buckets.get(self.focused_col)?;
        if col_cards.is_empty() {
            return None;
        }
        let sel = self
            .col_selected
            .get(self.focused_col)
            .copied()
            .unwrap_or(0)
            .min(col_cards.len() - 1);
        let issue_idx = *col_cards.get(sel)?;
        self.issues.get(issue_idx)
    }

    /// Returns `(selected_1_based, total_in_column)` for the focused column badge.
    #[must_use]
    pub fn focused_card_position(&self) -> (usize, usize) {
        let buckets = self.column_issue_indices();
        let Some(col_cards) = buckets.get(self.focused_col) else {
            return (0, 0);
        };
        if col_cards.is_empty() {
            return (0, 0);
        }
        let sel = self
            .col_selected
            .get(self.focused_col)
            .copied()
            .unwrap_or(0)
            .min(col_cards.len() - 1);
        (sel + 1, col_cards.len())
    }

    /// Moves column focus horizontally by `delta` (`-1` for `h`, `+1` for `l`) and keeps it in view.
    pub fn move_column(&mut self, delta: isize, viewport_width: u16) {
        if self.columns.is_empty() {
            self.focused_col = 0;
            self.horizontal_offset = 0;
            return;
        }
        let next = (self.focused_col as isize + delta).clamp(0, (self.columns.len() - 1) as isize)
            as usize;
        self.focused_col = next;
        self.ensure_focused_column_visible(viewport_width);
        self.clamp_selections();
    }

    /// Moves card selection vertically inside the focused column by `delta`.
    pub fn move_card(&mut self, delta: isize) {
        let buckets = self.column_issue_indices();
        let len = buckets.get(self.focused_col).map_or(0, Vec::len);
        if self.col_selected.len() < self.columns.len() {
            self.col_selected.resize(self.columns.len(), 0);
        }
        if len == 0 {
            if let Some(slot) = self.col_selected.get_mut(self.focused_col) {
                *slot = 0;
            }
            return;
        }
        if let Some(slot) = self.col_selected.get_mut(self.focused_col) {
            let clamped = (*slot).min(len - 1);
            *slot = (clamped as isize + delta).clamp(0, (len - 1) as isize) as usize;
        }
    }

    /// Jumps to the top card in the focused column (`g`).
    pub fn jump_top(&mut self) {
        if let Some(slot) = self.col_selected.get_mut(self.focused_col) {
            *slot = 0;
        }
        if let Some(scroll) = self.col_scroll.get_mut(self.focused_col) {
            *scroll = 0;
        }
    }

    /// Jumps to the bottom card in the focused column (`G`).
    pub fn jump_bottom(&mut self) {
        let buckets = self.column_issue_indices();
        let len = buckets.get(self.focused_col).map_or(0, Vec::len);
        if self.col_selected.len() < self.columns.len() {
            self.col_selected.resize(self.columns.len(), 0);
        }
        if let Some(slot) = self.col_selected.get_mut(self.focused_col) {
            *slot = len.saturating_sub(1);
        }
    }

    /// Returns `true` when the focused card is near the bottom and more issue pages remain.
    #[must_use]
    pub fn should_load_next_page(&self) -> bool {
        if self.loading_config || self.loading_issues || self.loading_more || self.is_last {
            return false;
        }
        if self.next_cursor.is_none() || !self.fuzzy_query.trim().is_empty() {
            return false;
        }
        let buckets = self.column_issue_indices();
        let Some(cards) = buckets.get(self.focused_col) else {
            return false;
        };
        let sel = self
            .col_selected
            .get(self.focused_col)
            .copied()
            .unwrap_or(0);
        !cards.is_empty() && sel + 2 >= cards.len()
    }

    /// Clamps `col_selected` and `col_scroll` entries to valid bounds for every column.
    pub fn clamp_selections(&mut self) {
        let buckets = self.column_issue_indices();
        self.col_selected.resize(self.columns.len(), 0);
        self.col_scroll.resize(self.columns.len(), 0);
        for (idx, cards) in buckets.iter().enumerate() {
            if cards.is_empty() {
                self.col_selected[idx] = 0;
                self.col_scroll[idx] = 0;
            } else {
                self.col_selected[idx] = self.col_selected[idx].min(cards.len() - 1);
                self.col_scroll[idx] = self.col_scroll[idx].min(cards.len() - 1);
            }
        }
    }

    /// Returns how many columns fit side-by-side in `viewport_width`.
    #[must_use]
    pub fn visible_column_count(&self, viewport_width: u16) -> usize {
        if self.columns.is_empty() {
            return 0;
        }
        let max_fit = (viewport_width / MIN_BOARD_COLUMN_WIDTH).max(1) as usize;
        max_fit.min(self.columns.len())
    }

    /// Computes an effective horizontal column offset that keeps `focused_col` visible.
    #[must_use]
    pub fn effective_horizontal_offset(&self, viewport_width: u16) -> usize {
        let total = self.columns.len();
        if total == 0 {
            return 0;
        }
        let visible = self.visible_column_count(viewport_width).max(1);
        let max_offset = total.saturating_sub(visible);
        let mut offset = self.horizontal_offset.min(max_offset);
        if self.focused_col < offset {
            offset = self.focused_col;
        } else if self.focused_col >= offset + visible {
            offset = self.focused_col + 1 - visible;
        }
        offset.min(max_offset)
    }

    /// Updates `horizontal_offset` so `focused_col` stays visible inside `viewport_width`.
    pub fn ensure_focused_column_visible(&mut self, viewport_width: u16) {
        self.horizontal_offset = self.effective_horizontal_offset(viewport_width);
    }

    /// Returns the adjacent target column index and reference for `H` (`delta = -1`) or `L` (`delta = 1`).
    #[must_use]
    pub fn adjacent_column(&self, delta: isize) -> Option<(usize, &BoardColumn)> {
        if self.columns.is_empty() {
            return None;
        }
        let target = self.focused_col as isize + delta;
        if target < 0 || target as usize >= self.columns.len() {
            return None;
        }
        let idx = target as usize;
        Some((idx, &self.columns[idx]))
    }

    /// Optimistically moves an issue to a new status after a successful transition,
    /// optionally shifting focus to the issue's destination column and keeping it selected.
    pub fn apply_issue_status_update(
        &mut self,
        key: &str,
        new_status: &str,
        new_status_id: Option<&str>,
        new_category: StatusCategory,
        follow_moved_card: bool,
        viewport_width: u16,
    ) {
        if let Some(issue) = self.issues.iter_mut().find(|i| i.key == key) {
            if !new_status.is_empty() {
                issue.status = new_status.to_string();
            }
            if let Some(id) = new_status_id {
                issue.status_id = Some(id.to_string());
            }
            if new_category != StatusCategory::Unknown {
                issue.status_category = new_category;
            }
        }
        if follow_moved_card {
            let buckets = self.column_issue_indices();
            for (col_idx, cards) in buckets.iter().enumerate() {
                if let Some(pos) = cards
                    .iter()
                    .position(|&idx| self.issues.get(idx).is_some_and(|i| i.key == key))
                {
                    self.focused_col = col_idx;
                    self.col_selected.resize(self.columns.len(), 0);
                    self.col_selected[col_idx] = pos;
                    self.ensure_focused_column_visible(viewport_width);
                    break;
                }
            }
        }
        self.clamp_selections();
    }

    /// Selects the first non-empty column if the current focused column is empty on initial load.
    pub fn focus_first_non_empty_if_empty(&mut self, viewport_width: u16) {
        let buckets = self.column_issue_indices();
        if buckets
            .get(self.focused_col)
            .is_some_and(|cards| !cards.is_empty())
        {
            return;
        }
        if let Some(first) = buckets.iter().position(|cards| !cards.is_empty()) {
            self.focused_col = first;
            self.ensure_focused_column_visible(viewport_width);
        }
    }
}

fn board_card_haystack(issue: &Issue) -> String {
    let assignee = issue
        .assignee
        .as_ref()
        .map(|u| format!("{} {}", u.display_name, u.short_handle()))
        .unwrap_or_default();
    let priority = issue.priority.as_deref().unwrap_or_default();
    let labels = issue.labels.join(" ");
    format!(
        "{} {} {} {} {} {} {}",
        issue.key, issue.issue_type, issue.status, priority, issue.summary, assignee, labels
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{BoardStatus, FieldMeta};

    fn make_transition(id: &str, name: &str, to_id: Option<&str>, to_status: &str) -> Transition {
        Transition {
            id: id.to_string(),
            name: name.to_string(),
            to_status: to_status.to_string(),
            to_status_id: to_id.map(ToString::to_string),
            to_category: StatusCategory::from_jira(None, to_status),
            has_screen: false,
            fields: Vec::new(),
        }
    }

    #[test]
    fn resolves_single_transition_by_status_id() {
        let col = BoardColumn {
            name: "Ready for Staging".into(),
            statuses: vec![BoardStatus {
                id: "10001".into(),
                name: None,
            }],
            min: None,
            max: None,
        };
        let mut tr_staging =
            make_transition("31", "Send to Staging", Some("10001"), "Ready for staging");
        tr_staging.fields = vec![FieldMeta {
            key: "components".into(),
            name: "Components".into(),
            required: true,
            ..FieldMeta::default()
        }];
        let transitions = vec![
            make_transition("21", "Start Progress", Some("3"), "In Progress"),
            tr_staging.clone(),
            make_transition("41", "Done", Some("10002"), "Done"),
        ];

        assert_eq!(
            resolve_board_column_transitions(&transitions, &col),
            BoardMoveResolution::Single(tr_staging)
        );
    }

    #[test]
    fn resolves_multiple_transitions_when_column_maps_several_statuses() {
        let col = BoardColumn {
            name: "Review & Staging".into(),
            statuses: vec![
                BoardStatus {
                    id: "10005".into(),
                    name: Some("Code Review".into()),
                },
                BoardStatus {
                    id: "10001".into(),
                    name: Some("Ready for staging".into()),
                },
            ],
            min: None,
            max: None,
        };
        let t_review = make_transition("30", "Request Review", Some("10005"), "Code Review");
        let t_staging = make_transition("31", "Stage Build", Some("10001"), "Ready for staging");
        let transitions = vec![
            make_transition("21", "Start Progress", Some("3"), "In Progress"),
            t_staging.clone(),
            t_review.clone(),
        ];

        // Column status order preserved: Code Review (10005) before Ready for staging (10001).
        assert_eq!(
            resolve_board_column_transitions(&transitions, &col),
            BoardMoveResolution::Multiple(vec![t_review, t_staging])
        );
    }

    #[test]
    fn resolves_by_status_name_and_column_name_fallback_and_handles_none() {
        let col_named = BoardColumn {
            name: "New / To Do".into(),
            statuses: vec![BoardStatus {
                id: "99999".into(),
                name: Some("To Do".into()),
            }],
            min: None,
            max: None,
        };
        let t_todo = make_transition("11", "Reopen", None, "To Do");
        assert_eq!(
            resolve_board_column_transitions(std::slice::from_ref(&t_todo), &col_named),
            BoardMoveResolution::Single(t_todo)
        );

        let col_slash = BoardColumn {
            name: "New / To Do".into(),
            statuses: Vec::new(),
            min: None,
            max: None,
        };
        let t_new = make_transition("12", "Reset", None, "New");
        assert_eq!(
            resolve_board_column_transitions(std::slice::from_ref(&t_new), &col_slash),
            BoardMoveResolution::Single(t_new)
        );

        let col_done = BoardColumn {
            name: "Done".into(),
            statuses: vec![BoardStatus {
                id: "10002".into(),
                name: Some("Done".into()),
            }],
            min: None,
            max: None,
        };
        let only_progress = vec![make_transition("21", "Start", Some("3"), "In Progress")];
        assert_eq!(
            resolve_board_column_transitions(&only_progress, &col_done),
            BoardMoveResolution::None
        );
    }

    #[test]
    fn horizontal_scroll_tracks_focused_column_when_viewport_is_narrow() {
        let mut board = BoardState::default();
        board.apply_config(BoardConfig {
            id: 42,
            name: "PROJ Board".into(),
            board_type: "scrum".into(),
            columns: (0..5)
                .map(|i| BoardColumn {
                    name: format!("Col {i}"),
                    ..BoardColumn::default()
                })
                .collect(),
            constraint_type: None,
        });

        // At width 60, MIN_BOARD_COLUMN_WIDTH=28 => 2 visible columns.
        assert_eq!(board.visible_column_count(60), 2);
        assert_eq!(board.effective_horizontal_offset(60), 0);

        board.move_column(1, 60); // col 1 still visible in [0..2)
        assert_eq!(board.focused_col, 1);
        assert_eq!(board.horizontal_offset, 0);

        board.move_column(1, 60); // col 2 scrolls offset to 1 ([1..3))
        assert_eq!(board.focused_col, 2);
        assert_eq!(board.horizontal_offset, 1);

        board.move_column(2, 60); // col 4 scrolls offset to 3 ([3..5))
        assert_eq!(board.focused_col, 4);
        assert_eq!(board.horizontal_offset, 3);

        board.move_column(-3, 60); // col 1 scrolls back to 1
        assert_eq!(board.focused_col, 1);
        assert_eq!(board.horizontal_offset, 1);
    }
}
