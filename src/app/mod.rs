//! Application state, TEA update loop, screen stack, fuzzy filtering, and keymap dispatch.

pub mod keymap;
pub mod runtime;

use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};

use crate::app::keymap::{Action, KeyContext, Keymap};
use crate::config::{Config, ProfileConfig, SavedFilter};
use crate::domain::{DeploymentType, Issue, PageCursor, SearchPage, User};

/// Number of rows moved by `PageUp` / `PageDown`.
const PAGE_JUMP_ROWS: usize = 10;

/// Active screen pushed onto the application navigation stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    /// Root issue list screen (saved filters, JQL bar, fuzzy filter, issue table).
    List,
    /// Stacked issue detail screen (full rich view implemented in M2).
    Detail {
        /// Selected issue key.
        key: String,
    },
}

/// Active input mode inside the issue list screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListInputMode {
    /// Standard keyboard navigation mode.
    #[default]
    Normal,
    /// Typing inside the `/` quick fuzzy filter bar.
    FuzzyFilter,
    /// Editing the `J` custom JQL query bar.
    JqlEdit,
}

/// Severity level for transient footer toast notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLevel {
    /// Informational notification.
    Info,
    /// Error notification.
    Error,
}

/// Transient status message displayed in the footer bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    /// Message text.
    pub message: String,
    /// Severity level for styling.
    pub level: ToastLevel,
}

/// State backing the issue list screen.
#[derive(Debug, Clone)]
pub struct ListState {
    /// Saved JQL filters from the active profile.
    pub filters: Vec<SavedFilter>,
    /// Index of the active saved filter (or `None` when running an ad-hoc custom JQL).
    pub active_filter: Option<usize>,
    /// Last known result counts per saved filter for pill badges.
    pub filter_counts: Vec<Option<usize>>,
    /// Currently executed JQL query string.
    pub active_jql: String,
    /// Editable draft JQL buffer used while `input_mode == ListInputMode::JqlEdit`.
    pub jql_draft: String,
    /// Local fuzzy filter query string used with `nucleo-matcher`.
    pub fuzzy_query: String,
    /// Current keyboard input mode on the list screen.
    pub input_mode: ListInputMode,
    /// Loaded issues for the current JQL query.
    pub issues: Vec<Issue>,
    /// Indices into `issues` matching `fuzzy_query` in relevance or API order.
    pub filtered_indices: Vec<usize>,
    /// Currently highlighted row index inside `filtered_indices`.
    pub selected: usize,
    /// Next-page pagination cursor from Jira (`None` when on final page).
    pub next_cursor: Option<PageCursor>,
    /// Optional total issue count reported by Jira.
    pub total: Option<u32>,
    /// Whether the final page has been reached.
    pub is_last: bool,
    /// True while loading page 1 of a search.
    pub loading: bool,
    /// True while fetching an additional page on scroll-to-end.
    pub loading_more: bool,
    /// Monotonic query sequence number to discard stale async responses.
    pub search_seq: u64,
    /// Last search error message, if any.
    pub last_error: Option<String>,
}

impl ListState {
    /// Initializes list state from a profile's effective saved filters.
    #[must_use]
    pub fn from_filters(filters: Vec<SavedFilter>) -> Self {
        let active_filter = (!filters.is_empty()).then_some(0);
        let active_jql = filters
            .first()
            .map(|f| f.jql.clone())
            .unwrap_or_else(|| "ORDER BY updated DESC".to_string());
        let filter_counts = vec![None; filters.len()];

        Self {
            filters,
            active_filter,
            filter_counts,
            active_jql,
            jql_draft: String::new(),
            fuzzy_query: String::new(),
            input_mode: ListInputMode::Normal,
            issues: Vec::new(),
            filtered_indices: Vec::new(),
            selected: 0,
            next_cursor: None,
            total: None,
            is_last: true,
            loading: false,
            loading_more: false,
            search_seq: 0,
            last_error: None,
        }
    }

    /// Returns the active filter display name (or `"Custom JQL"` for ad-hoc queries).
    #[must_use]
    pub fn active_filter_name(&self) -> &str {
        self.active_filter
            .and_then(|idx| self.filters.get(idx))
            .map_or("Custom JQL", |f| f.name.as_str())
    }

    /// Returns the currently selected issue, if any.
    #[must_use]
    pub fn selected_issue(&self) -> Option<&Issue> {
        let issue_idx = *self.filtered_indices.get(self.selected)?;
        self.issues.get(issue_idx)
    }

    /// Returns an iterator over the visible (fuzzy-filtered) issues.
    pub fn visible_issues(&self) -> impl Iterator<Item = &Issue> {
        self.filtered_indices
            .iter()
            .filter_map(|&idx| self.issues.get(idx))
    }

    /// Recomputes `filtered_indices` against `fuzzy_query` using `nucleo-matcher`.
    pub fn recompute_fuzzy(&mut self) {
        self.recompute_fuzzy_inner(true);
    }

    /// Recomputes `filtered_indices` and resets selection to the top match.
    pub fn recompute_fuzzy_reset_selection(&mut self) {
        self.recompute_fuzzy_inner(false);
    }

    fn recompute_fuzzy_inner(&mut self, preserve_selection: bool) {
        let prev_key = preserve_selection
            .then(|| self.selected_issue().map(|i| i.key.clone()))
            .flatten();
        let query = self.fuzzy_query.trim();
        if query.is_empty() {
            self.filtered_indices = (0..self.issues.len()).collect();
        } else {
            let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
            let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
            let mut buf = Vec::new();
            let mut scored: Vec<(u32, usize)> = self
                .issues
                .iter()
                .enumerate()
                .filter_map(|(idx, issue)| {
                    let haystack = issue_search_haystack(issue);
                    let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
                    Some((score, idx))
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            self.filtered_indices = scored.into_iter().map(|(_, idx)| idx).collect();
        }

        if self.filtered_indices.is_empty() {
            self.selected = 0;
        } else if let Some(key) = prev_key
            && let Some(pos) = self
                .filtered_indices
                .iter()
                .position(|&idx| self.issues.get(idx).is_some_and(|i| i.key == key))
        {
            self.selected = pos;
        } else if preserve_selection {
            self.selected = self.selected.min(self.filtered_indices.len() - 1);
        } else {
            self.selected = 0;
        }
    }

    /// Returns `true` when the selection is close enough to the end to prefetch the next page.
    #[must_use]
    pub fn should_load_next_page(&self) -> bool {
        if self.loading || self.loading_more || self.is_last || self.next_cursor.is_none() {
            return false;
        }
        if !self.fuzzy_query.trim().is_empty() {
            return false;
        }
        let len = self.filtered_indices.len();
        len > 0 && self.selected + 2 >= len
    }
}

fn issue_search_haystack(issue: &Issue) -> String {
    let assignee = issue
        .assignee
        .as_ref()
        .map(|u| format!("{} {}", u.display_name, u.short_handle()))
        .unwrap_or_default();
    let labels = issue.labels.join(" ");
    format!(
        "{} {} {} {} {} {}",
        issue.key, issue.issue_type, issue.status, issue.summary, assignee, labels
    )
}

/// Complete TEA application state.
#[derive(Debug, Clone)]
pub struct App {
    /// Navigation screen stack (root is always `Screen::List`).
    pub screens: Vec<Screen>,
    /// Issue list screen state.
    pub list: ListState,
    /// Active keymap table.
    pub keymap: Keymap,
    /// Loaded configuration.
    pub config: Config,
    /// Active profile name.
    pub profile_name: String,
    /// Short project/workspace breadcrumb label.
    pub project_label: String,
    /// Connected Jira deployment flavour.
    pub deployment: DeploymentType,
    /// Authenticated Jira user once loaded.
    pub current_user: Option<User>,
    /// Optional transient footer toast.
    pub toast: Option<Toast>,
    /// Set to `true` when the app should exit the TEA loop.
    pub should_quit: bool,
    /// Current wall-clock timestamp (Unix seconds) for deterministic relative times in `view()`.
    pub now_unix_secs: i64,
}

impl App {
    /// Creates a new [`App`] initialized on the root [`Screen::List`].
    #[must_use]
    pub fn new(
        config: Config,
        profile_name: String,
        profile: &ProfileConfig,
        deployment: DeploymentType,
    ) -> Self {
        let keymap = Keymap::from_config_overrides(&config.keys);
        let project_label = profile
            .default_project
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| profile_name.clone());
        let list = ListState::from_filters(profile.effective_filters());
        let now_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        Self {
            screens: vec![Screen::List],
            list,
            keymap,
            config,
            profile_name,
            project_label,
            deployment,
            current_user: None,
            toast: None,
            should_quit: false,
            now_unix_secs,
        }
    }

    /// Returns the topmost screen on the stack.
    #[must_use]
    pub fn active_screen(&self) -> &Screen {
        self.screens.last().unwrap_or(&Screen::List)
    }

    /// Returns the active [`KeyContext`] for keymap resolution and footer hints.
    #[must_use]
    pub fn active_key_context(&self) -> KeyContext {
        match self.active_screen() {
            Screen::List => match self.list.input_mode {
                ListInputMode::Normal => KeyContext::List,
                ListInputMode::FuzzyFilter => KeyContext::ListFilter,
                ListInputMode::JqlEdit => KeyContext::ListJql,
            },
            Screen::Detail { .. } => KeyContext::Detail,
        }
    }

    /// Produces initial startup effects (`myself` + first page of the default filter).
    pub fn startup_effects(&mut self) -> Vec<Effect> {
        let search_effect = start_fresh_search(&mut self.list);
        vec![Effect::FetchMyself, search_effect]
    }
}

/// Messages fed into the pure [`update`] function.
#[derive(Debug, Clone)]
pub enum Msg {
    /// Terminal key press event.
    Key(KeyEvent),
    /// Terminal resize notification.
    Resize(u16, u16),
    /// Periodic wall-clock update for relative timestamps.
    Tick {
        /// Current Unix timestamp in seconds.
        now_unix_secs: i64,
    },
    /// Result of fetching the authenticated Jira user.
    MyselfLoaded(Result<User, String>),
    /// Result of executing a JQL search page.
    SearchLoaded {
        /// Query sequence number matching `list.search_seq`.
        seq: u64,
        /// `true` when appending a subsequent page; `false` when replacing page 1.
        append: bool,
        /// Search result payload or error message.
        result: Result<SearchPage, String>,
    },
    /// Signal or explicit termination request.
    Quit,
}

/// Asynchronous side effects emitted by [`update`] and executed by the runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Call `backend.myself()`.
    FetchMyself,
    /// Call `backend.search(jql, DEFAULT_LIST_FIELDS, cursor)`.
    Search {
        /// Monotonic query sequence number.
        seq: u64,
        /// JQL query string.
        jql: String,
        /// Pagination cursor (`None` for page 1).
        cursor: Option<PageCursor>,
        /// Whether the result appends to existing rows.
        append: bool,
    },
}

/// Pure TEA state transition: applies `msg` to `app` and returns async [`Effect`]s to run.
pub fn update(app: &mut App, msg: Msg) -> Vec<Effect> {
    match msg {
        Msg::Quit => {
            app.should_quit = true;
            Vec::new()
        }
        Msg::Resize(_, _) => Vec::new(),
        Msg::Tick { now_unix_secs } => {
            app.now_unix_secs = now_unix_secs;
            Vec::new()
        }
        Msg::MyselfLoaded(result) => {
            match result {
                Ok(user) => {
                    app.current_user = Some(user);
                }
                Err(err) => {
                    app.toast = Some(Toast {
                        message: format!("Could not load current user: {err}"),
                        level: ToastLevel::Error,
                    });
                }
            }
            Vec::new()
        }
        Msg::SearchLoaded {
            seq,
            append,
            result,
        } => {
            if seq != app.list.search_seq {
                return Vec::new();
            }
            app.list.loading = false;
            app.list.loading_more = false;

            match result {
                Ok(page) => {
                    app.list.last_error = None;
                    if append {
                        app.list.issues.extend(page.issues);
                    } else {
                        app.list.issues = page.issues;
                        app.list.selected = 0;
                    }
                    app.list.next_cursor = page.next;
                    app.list.total = page.total;
                    app.list.is_last = page.is_last;

                    let observed_count = page
                        .total
                        .map(|t| t as usize)
                        .unwrap_or(app.list.issues.len());
                    if let Some(idx) = app.list.active_filter
                        && let Some(slot) = app.list.filter_counts.get_mut(idx)
                    {
                        *slot = Some(observed_count);
                    }

                    app.list.recompute_fuzzy();
                }
                Err(err) => {
                    app.list.last_error = Some(err.clone());
                    app.toast = Some(Toast {
                        message: format!("Search failed: {err}"),
                        level: ToastLevel::Error,
                    });
                }
            }
            Vec::new()
        }
        Msg::Key(key) => handle_key(app, key),
    }
}

fn handle_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    if matches!(key.code, KeyCode::Char('c' | 'C')) && key.modifiers.contains(KeyModifiers::CONTROL)
    {
        app.should_quit = true;
        return Vec::new();
    }

    // Clear transient info toast on next interaction.
    app.toast = None;

    if matches!(app.active_screen(), Screen::List) {
        match app.list.input_mode {
            ListInputMode::FuzzyFilter => return handle_fuzzy_input(app, key),
            ListInputMode::JqlEdit => return handle_jql_input(app, key),
            ListInputMode::Normal => {}
        }
    }

    let context = app.active_key_context();
    let Some(action) = app.keymap.resolve(context, key) else {
        return Vec::new();
    };

    apply_action(app, action)
}

fn handle_fuzzy_input(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    match key.code {
        KeyCode::Esc => {
            app.list.fuzzy_query.clear();
            app.list.input_mode = ListInputMode::Normal;
            app.list.recompute_fuzzy();
        }
        KeyCode::Enter => {
            app.list.input_mode = ListInputMode::Normal;
        }
        KeyCode::Backspace => {
            app.list.fuzzy_query.pop();
            app.list.recompute_fuzzy_reset_selection();
        }
        KeyCode::Up => {
            move_selection(&mut app.list, -1);
        }
        KeyCode::Down => {
            move_selection(&mut app.list, 1);
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.list.fuzzy_query.clear();
            app.list.recompute_fuzzy_reset_selection();
        }
        KeyCode::Char(c)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            app.list.fuzzy_query.push(c);
            app.list.recompute_fuzzy_reset_selection();
        }
        _ => {}
    }
    Vec::new()
}

fn handle_jql_input(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    match key.code {
        KeyCode::Esc => {
            app.list.jql_draft.clear();
            app.list.input_mode = ListInputMode::Normal;
            Vec::new()
        }
        KeyCode::Enter => {
            let trimmed = app.list.jql_draft.trim().to_string();
            app.list.input_mode = ListInputMode::Normal;
            if trimmed.is_empty() {
                return Vec::new();
            }
            app.list.active_jql = trimmed;
            app.list.active_filter = app
                .list
                .filters
                .iter()
                .position(|f| f.jql == app.list.active_jql);
            app.list.fuzzy_query.clear();
            vec![start_fresh_search(&mut app.list)]
        }
        KeyCode::Backspace => {
            app.list.jql_draft.pop();
            Vec::new()
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.list.jql_draft.clear();
            Vec::new()
        }
        KeyCode::Char(c)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            app.list.jql_draft.push(c);
            Vec::new()
        }
        _ => Vec::new(),
    }
}

fn apply_action(app: &mut App, action: Action) -> Vec<Effect> {
    match action {
        Action::Quit => {
            if app.screens.len() <= 1 {
                app.should_quit = true;
            } else {
                app.screens.pop();
            }
            Vec::new()
        }
        Action::Back => {
            if app.screens.len() > 1 {
                app.screens.pop();
            } else if !app.list.fuzzy_query.is_empty() {
                app.list.fuzzy_query.clear();
                app.list.recompute_fuzzy();
            }
            Vec::new()
        }
        Action::MoveDown => {
            move_selection(&mut app.list, 1);
            maybe_paginate(&mut app.list)
        }
        Action::MoveUp => {
            move_selection(&mut app.list, -1);
            Vec::new()
        }
        Action::PageDown => {
            move_selection(&mut app.list, PAGE_JUMP_ROWS as isize);
            maybe_paginate(&mut app.list)
        }
        Action::PageUp => {
            move_selection(&mut app.list, -(PAGE_JUMP_ROWS as isize));
            Vec::new()
        }
        Action::JumpTop => {
            app.list.selected = 0;
            Vec::new()
        }
        Action::JumpBottom => {
            if !app.list.filtered_indices.is_empty() {
                app.list.selected = app.list.filtered_indices.len() - 1;
            }
            maybe_paginate(&mut app.list)
        }
        Action::OpenSelected => {
            if let Some(issue) = app.list.selected_issue() {
                let key = issue.key.clone();
                app.screens.push(Screen::Detail { key });
            }
            Vec::new()
        }
        Action::SelectFilter(idx) => {
            if let Some(filter) = app.list.filters.get(idx) {
                app.list.active_filter = Some(idx);
                app.list.active_jql = filter.jql.clone();
                app.list.fuzzy_query.clear();
                vec![start_fresh_search(&mut app.list)]
            } else {
                Vec::new()
            }
        }
        Action::StartFuzzyFilter => {
            app.list.input_mode = ListInputMode::FuzzyFilter;
            Vec::new()
        }
        Action::StartJqlEdit => {
            app.list.jql_draft = app.list.active_jql.clone();
            app.list.input_mode = ListInputMode::JqlEdit;
            Vec::new()
        }
        Action::Refresh => vec![start_fresh_search(&mut app.list)],
        Action::OpenPalette => {
            app.toast = Some(Toast {
                message: "Command palette will be enabled in M6.".to_string(),
                level: ToastLevel::Info,
            });
            Vec::new()
        }
        Action::ToggleHelp => {
            app.toast = Some(Toast {
                message: "Keys: j/k move · Enter open · 1-9 filters · J edit JQL · / fuzzy · r refresh · q quit".to_string(),
                level: ToastLevel::Info,
            });
            Vec::new()
        }
    }
}

fn start_fresh_search(list: &mut ListState) -> Effect {
    list.search_seq = list.search_seq.saturating_add(1);
    list.loading = true;
    list.loading_more = false;
    list.last_error = None;
    list.next_cursor = None;
    Effect::Search {
        seq: list.search_seq,
        jql: list.active_jql.clone(),
        cursor: None,
        append: false,
    }
}

fn maybe_paginate(list: &mut ListState) -> Vec<Effect> {
    if list.should_load_next_page()
        && let Some(cursor) = list.next_cursor.clone()
    {
        list.loading_more = true;
        return vec![Effect::Search {
            seq: list.search_seq,
            jql: list.active_jql.clone(),
            cursor: Some(cursor),
            append: true,
        }];
    }
    Vec::new()
}

fn move_selection(list: &mut ListState, delta: isize) {
    let len = list.filtered_indices.len();
    if len == 0 {
        list.selected = 0;
        return;
    }
    let next = (list.selected as isize + delta).clamp(0, (len - 1) as isize) as usize;
    list.selected = next;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::StatusCategory;

    fn sample_app() -> App {
        let profile = ProfileConfig {
            base_url: "https://example.atlassian.net".into(),
            default_project: Some("PROJ".into()),
            filters: vec![
                SavedFilter {
                    name: "My issues".into(),
                    jql: "assignee = currentUser()".into(),
                },
                SavedFilter {
                    name: "Sprint".into(),
                    jql: "sprint in openSprints()".into(),
                },
            ],
            ..ProfileConfig::default()
        };
        App::new(
            Config::default(),
            "work".into(),
            &profile,
            DeploymentType::Cloud,
        )
    }

    fn sample_issues() -> Vec<Issue> {
        vec![
            Issue {
                key: "PROJ-1042".into(),
                summary: "Sửa lỗi hiển thị danh sách khi tên dài có dấu".into(),
                issue_type: "Bug".into(),
                status: "In Progress".into(),
                status_category: StatusCategory::InProgress,
                ..Issue::default()
            },
            Issue {
                key: "PROJ-1048".into(),
                summary: "Add multi-currency rounding for VND and USD".into(),
                issue_type: "Story".into(),
                status: "New".into(),
                status_category: StatusCategory::ToDo,
                ..Issue::default()
            },
            Issue {
                key: "PROJ-1045".into(),
                summary: "Update booking search filter".into(),
                issue_type: "Task".into(),
                status: "Ready for staging".into(),
                status_category: StatusCategory::Review,
                ..Issue::default()
            },
        ]
    }

    #[test]
    fn fuzzy_filter_matches_vietnamese_and_ascii_queries() {
        let mut app = sample_app();
        app.list.issues = sample_issues();
        app.list.recompute_fuzzy();
        assert_eq!(app.list.filtered_indices, vec![0, 1, 2]);

        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)),
        );
        assert_eq!(app.list.input_mode, ListInputMode::FuzzyFilter);

        for ch in "rounding".chars() {
            update(
                &mut app,
                Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
            );
        }
        assert_eq!(app.list.filtered_indices, vec![1]);
        assert_eq!(
            app.list.selected_issue().map(|i| i.key.as_str()),
            Some("PROJ-1048")
        );

        // Esc clears query and restores all issues.
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        );
        assert_eq!(app.list.input_mode, ListInputMode::Normal);
        assert_eq!(app.list.filtered_indices.len(), 3);
    }

    #[test]
    fn scrolling_to_end_triggers_next_page_effect() {
        let mut app = sample_app();
        let startup = app.startup_effects();
        assert_eq!(startup.len(), 2);

        let seq = app.list.search_seq;
        update(
            &mut app,
            Msg::SearchLoaded {
                seq,
                append: false,
                result: Ok(SearchPage {
                    issues: sample_issues(),
                    next: Some(PageCursor::Token("page-2-token".into())),
                    total: Some(6),
                    is_last: false,
                }),
            },
        );
        assert_eq!(app.list.issues.len(), 3);
        assert_eq!(app.list.filter_counts[0], Some(6));

        // Move down to index 1 (len=3 -> 1 + 2 >= 3 triggers pagination).
        let effects = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
        );
        assert_eq!(effects.len(), 1);
        match &effects[0] {
            Effect::Search {
                cursor,
                append: true,
                ..
            } => {
                assert_eq!(
                    cursor.as_ref(),
                    Some(&PageCursor::Token("page-2-token".into()))
                );
            }
            other => panic!("expected append search effect, got {other:?}"),
        }
    }

    #[test]
    fn jql_edit_and_screen_stack_push_pop_work() {
        let mut app = sample_app();
        app.list.issues = sample_issues();
        app.list.recompute_fuzzy();

        // Enter pushes Detail screen; Esc pops back to List; q quits at root.
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        assert_eq!(
            app.active_screen(),
            &Screen::Detail {
                key: "PROJ-1042".into()
            }
        );
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        );
        assert_eq!(app.active_screen(), &Screen::List);
        assert!(!app.should_quit);

        // Press J, clear draft with Ctrl+U, type new JQL, press Enter.
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT)),
        );
        assert_eq!(app.list.input_mode, ListInputMode::JqlEdit);
        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)),
        );
        for ch in "project = PROJ".chars() {
            update(
                &mut app,
                Msg::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
            );
        }
        let effects = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        assert_eq!(app.list.active_jql, "project = PROJ");
        assert!(app.list.active_filter.is_none());
        assert_eq!(effects.len(), 1);

        update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
        );
        assert!(app.should_quit);
    }
}
