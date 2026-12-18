//! Application state, TEA update loop, screen stack, fuzzy filtering, and keymap dispatch.

pub mod board;
pub mod composer;
pub mod detail;
pub mod image_viewer;
pub mod input;
pub mod keymap;
pub mod media_state;
pub mod overlay;
pub mod palette;
pub mod panels;
pub mod profile;
pub mod runtime;
pub mod status_filter;
pub mod terminal;
pub mod upload;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};

pub use crate::app::board::{
    BoardMoveResolution, BoardState, MAX_BOARD_AUTO_PAGES, MIN_BOARD_COLUMN_WIDTH,
    resolve_board_column_transitions,
};
pub use crate::app::composer::{
    ComposerKeyOutcome, ComposerMode, ComposerOverlay, ComposerTarget, DeleteConfirmState,
    MENTION_SEARCH_FIELD_KEY, MentionPopupState,
};
pub use crate::app::detail::{DetailState, DetailTab, LinkNavItem};
pub use crate::app::image_viewer::{ImageViewerState, ZoomMode};
pub use crate::app::input::{InputKeyOutcome, InputWindow, TextInput, sanitize_single_line_paste};
pub use crate::app::keymap::{
    Action, HelpRow, HelpSection, KeyContext, Keymap, KeymapOverrideError, has_non_text_modifier,
    normalize_key_event, shift_char_us_fallback,
};
pub use crate::app::media_state::{
    EncodeTarget, EncodedImage, ImageLoadState, InlineProtoKey, MediaState, ThumbProtoKey,
    ViewerProtoKey, kitty_clear_sequence,
};
pub use crate::app::overlay::{
    BoardPickerOverlay, BoardPickerState, BoardPickerStep, ConfirmAction, ConfirmOverlay,
    CreateIssueOverlay, CreateIssueStep, CreateIssueTypePickerState, CreatePickerItem,
    EditFieldOverlay, EditFieldStep, FieldPickerState, HelpOverlay, LinkPickerOverlay, Overlay,
    TransitionOverlay, TransitionPickerState, TransitionStep, match_boards, match_links,
    resolve_create_picker_hint, resolve_issue_type_for_template, resolve_target_field,
    resolve_target_transition,
};
pub use crate::app::palette::{
    MAX_RECENT_ISSUES, PaletteCommand, PaletteEntry, PaletteEntryKind, PaletteOverlay,
    PaletteSubmit, PanelsCmd, RecentIssue, StatusFilterCmd, ThemeChoice, is_likely_issue_key,
    parse_palette_command,
};
pub use crate::app::panels::{
    MIN_PANEL_WIDTH, MIN_TWO_COL_WIDTH, PANEL_SPLIT_STEP, PanelActionOutcome,
    PanelLayoutResolution, PanelState, PanelTarget, PanelVisibility, SingleColumnReason,
    clamp_pct_for_width, compute_split_widths, effective_pct_bounds, format_ratio_toast,
    remap_scroll_for_resize, rounded_left_cols,
};
pub use crate::app::profile::{
    AddProfileField, AddProfileFormState, AddProfileKeyOutcome, ProfileListItem, ProfileOverlay,
    ProfilePickerKeyOutcome, ProfilePickerState, ProfileTestStatus, TokenSourceKind,
    format_token_resolution_error, match_profile_items, resolve_profile_name_match,
};
pub use crate::app::status_filter::{
    StatusPickerOverlay, StatusPickerState, StatusPickerStep,
    base_query_restricts_status_or_resolution, collect_statuses_from_issues,
    combine_jql_with_statuses, escape_jql_string, match_statuses, merge_active_status_names,
    resolve_status_fuzzy_match, split_jql_order_by,
};
pub use crate::app::upload::{
    PathCandidate, UploadAttachmentOverlay, UploadKeyOutcome, UploadSource, resolve_local_path,
};
use crate::cache::{
    CacheHydration, CachedComments, CachedSearchResult, DetailChangeHighlight, LastSeenRecord,
    PersistedPanelLayout, detect_detail_changes, is_issue_changed_since_seen, is_timestamp_newer,
    merge_summary_into_full, normalize_jql_key,
};
use crate::config::{Config, IssueTemplate, ProfileConfig, SavedFilter, mine_all_statuses_jql};
use crate::doc::DocError;
use crate::doc::compose::compose_body;
use crate::doc::links::{escape_control_chars, extract_issue_links, validate_openable_url};
use crate::doc::lossless::SavePlan;
use crate::domain::{
    Attachment, Board, BoardConfig, BoardPage, Comment, CommentPage, ComposedBody, DeploymentType,
    FieldMeta, Issue, IssueStub, IssueTypeMeta, PageCursor, SearchPage, Sprint, StatusCategory,
    Transition, User, WorkflowStatus, format_bytes,
};
use crate::media::{
    AttachmentIndex, ClipboardPayload, DecodedImage, PickerInit, format_pasted_image_markdown,
};
use crate::ui::detail::inline_media::{
    LAZY_LOOKAHEAD_ROWS, attachments_thumbnail_canvas_size, build_scrollable_comments,
    build_scrollable_overview, comments_pane_inner_size, image_viewer_canvas_size,
    overview_pane_inner_size_with_panels,
};
use crate::ui::form::{
    FormKeyOutcome, FormState, FormSubmitError, check_field_edit_support, is_description_field,
};
use crate::ui::theme::{ColorDepth, Theme, ThemeKind};

/// Number of rows/lines moved by `PageUp` / `PageDown` (`Ctrl+U` / `Ctrl+D`).
const PAGE_JUMP_ROWS: usize = 10;

/// Debounce delay in milliseconds for assignable-user search requests.
const USER_SEARCH_DEBOUNCE_MS: u64 = 300;

/// Default auto-dismiss duration for footer toast notifications in seconds.
const TOAST_TTL_SECS: i64 = 6;

/// Braille spinner animation frames cycled during async network/image operations.
const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Active screen pushed onto the application navigation stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    /// Root issue list screen (saved filters, JQL bar, fuzzy filter, issue table).
    List,
    /// Stacked issue detail screen with Overview, Comments, Attachments, and Links tabs.
    Detail(Box<DetailState>),
    /// Full-screen attachment image viewer with zoom and prev/next navigation.
    ImageViewer(Box<ImageViewerState>),
    /// Kanban / Scrum board screen driven by Jira Agile board configuration (`B` / `:board`).
    Board,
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

/// Network connectivity state powering the offline banner and sync status indicators.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OfflineState {
    /// `true` when the latest Jira network request failed due to connectivity issues.
    pub is_offline: bool,
    /// Short human-readable description of the connectivity error.
    pub reason: Option<String>,
    /// Unix timestamp (seconds) of the most recent successful Jira sync.
    pub last_synced_at: Option<i64>,
}

/// Display name for the built-in "assigned to me, every status" quick filter (`m` / `:mine`).
pub const MINE_FILTER_NAME: &str = "Mine · all statuses";

/// Filter or custom JQL active prior to toggling the built-in "Mine · all statuses" quick filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviousFilterState {
    /// Previously active saved filter index, or `None` when a custom JQL query was active.
    pub active_filter: Option<usize>,
    /// Previously active JQL query string.
    pub active_jql: String,
}

/// Internal panel layout operation dispatched from keymap actions and `:panels`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelOp {
    Adjust(i16),
    SetRatio(u16),
    Reset,
    Toggle,
}

/// Snapshot of the active list filter/JQL restored if a newly submitted custom JQL is rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingJqlRollback {
    active_filter: Option<usize>,
    active_jql: String,
    mine_filter_active: bool,
    previous_before_mine: Option<PreviousFilterState>,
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
    /// JQL query executed when the built-in "Mine · all statuses" quick filter (`m`) is toggled on.
    pub mine_filter_jql: String,
    /// `true` while the built-in "Mine · all statuses" quick filter toggle is active.
    pub mine_filter_active: bool,
    /// Last known result count for the built-in "Mine · all statuses" quick filter.
    pub mine_filter_count: Option<usize>,
    /// Saved filter or custom JQL restored when toggling "Mine · all statuses" back off.
    pub previous_before_mine: Option<PreviousFilterState>,
    /// Currently executed base JQL query string (without the session status filter applied).
    pub active_jql: String,
    /// Session-only workflow status names applied server-side on top of `active_jql` (`s` / `:status`).
    pub status_filter: Vec<String>,
    /// Editable draft JQL buffer used while `input_mode == ListInputMode::JqlEdit`.
    pub jql_draft: TextInput,
    /// Rejected custom JQL query retained after Jira rejects a search so pressing `J` reopens it.
    pub rejected_jql_draft: Option<String>,
    /// Raw JQL string currently in flight from an explicit `J` / `:jql` submission.
    pending_jql_raw: Option<String>,
    /// Prior working filter/JQL to restore if the in-flight custom JQL is rejected by Jira.
    pending_jql_rollback: Option<PendingJqlRollback>,
    /// Local fuzzy filter query string used with `nucleo-matcher`.
    pub fuzzy_query: TextInput,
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
    /// `true` while currently displaying disk-cached rows awaiting a live refresh.
    pub from_cache: bool,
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
        Self::from_filters_with_project(filters, None)
    }

    /// Initializes list state from saved filters and an optional profile `default_project`.
    #[must_use]
    pub fn from_filters_with_project(
        filters: Vec<SavedFilter>,
        default_project: Option<&str>,
    ) -> Self {
        let active_filter = (!filters.is_empty()).then_some(0);
        let active_jql = filters
            .first()
            .map(|f| f.jql.clone())
            .unwrap_or_else(|| "ORDER BY updated DESC".to_string());
        let filter_counts = vec![None; filters.len()];
        let mine_filter_jql = mine_all_statuses_jql(default_project);

        Self {
            filters,
            active_filter,
            filter_counts,
            mine_filter_jql,
            mine_filter_active: false,
            mine_filter_count: None,
            previous_before_mine: None,
            active_jql,
            status_filter: Vec::new(),
            jql_draft: TextInput::empty(),
            rejected_jql_draft: None,
            pending_jql_raw: None,
            pending_jql_rollback: None,
            fuzzy_query: TextInput::empty(),
            input_mode: ListInputMode::Normal,
            issues: Vec::new(),
            filtered_indices: Vec::new(),
            selected: 0,
            next_cursor: None,
            total: None,
            is_last: true,
            from_cache: false,
            loading: false,
            loading_more: false,
            search_seq: 0,
            last_error: None,
        }
    }

    /// Returns the active filter display name (or `"Mine · all statuses"` / `"Custom JQL"`).
    #[must_use]
    pub fn active_filter_name(&self) -> &str {
        if let Some(filter) = self.active_filter.and_then(|idx| self.filters.get(idx)) {
            return filter.name.as_str();
        }
        if self.mine_filter_active {
            return MINE_FILTER_NAME;
        }
        "Custom JQL"
    }

    /// Returns `true` when one or more workflow statuses are filtering the issue list.
    #[must_use]
    pub fn has_status_filter(&self) -> bool {
        !self.status_filter.is_empty()
    }

    /// Returns the effective JQL query sent to Jira, combining `active_jql` with `status_filter`.
    #[must_use]
    pub fn effective_jql(&self) -> String {
        combine_jql_with_statuses(&self.active_jql, &self.status_filter)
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
    /// Optional modal overlay rendered above the active screen (e.g. workflow transition).
    pub overlay: Option<Overlay>,
    /// Issue list screen state.
    pub list: ListState,
    /// Kanban / Scrum board screen state (`B` / `:board`).
    pub board: BoardState,
    /// Active keymap table.
    pub keymap: Keymap,
    /// Active UI theme (`Dark` or `Light`), switchable via `config.toml` or `:theme`.
    pub theme_kind: ThemeKind,
    /// Resizable split-panel proportions and right-panel visibility for List and Detail Overview.
    pub panels: PanelState,
    /// Set when native terminal graphics (Kitty/Sixel/iTerm2) need a full clear before next draw.
    pub needs_terminal_clear: bool,
    /// Detected terminal colour depth controlling RGB, xterm-256, or ANSI-16 theme rendering.
    ///
    /// Defaults to [`ColorDepth::Rgb`] in [`App::new`] for deterministic tests; initialized at
    /// runtime from `COLORTERM` / `TERM` via [`crate::ui::theme::detect_color_depth`].
    pub color_depth: ColorDepth,
    /// Config/keymap validation warnings collected at startup and surfaced to the user.
    pub startup_warnings: Vec<String>,
    /// Loaded configuration.
    pub config: Config,
    /// Optional path to the active `config.toml` file (used for in-app default/add writes).
    pub config_path: Option<PathBuf>,
    /// Active profile name.
    pub profile_name: String,
    /// Monotonic profile generation counter incremented on every committed profile switch.
    pub profile_gen: u64,
    /// Monotonic sequence counter for profile switch, connection test, and config save requests.
    pub next_profile_seq: u64,
    /// Dirty overlay stashed while a discard-before-profile-switch confirmation prompt is shown.
    pub pending_resume_overlay: Option<Box<Overlay>>,
    /// Normalized Jira site base URL (no trailing slash) used to build `/browse/{key}` links.
    pub base_url: String,
    /// Short project/workspace breadcrumb label.
    pub project_label: String,
    /// Optional default project key configured on the active profile (used for `n` new issue).
    pub default_project: Option<String>,
    /// Optional default Jira Agile board ID configured on the active profile (`board_id`).
    pub default_board_id: Option<u64>,
    /// Optional issue creation templates configured on the active profile (`[[profiles.x.templates]]`).
    pub templates: Vec<IssueTemplate>,
    /// Connected Jira deployment flavour.
    pub deployment: DeploymentType,
    /// Authenticated Jira user once loaded.
    pub current_user: Option<User>,
    /// In-memory cache of fully loaded issues (used by responsive List preview & revisited details).
    pub issue_cache: HashMap<String, Issue>,
    /// Issue keys in `issue_cache` hydrated from SQLite that have not yet refreshed live this session.
    pub disk_cached_issue_keys: HashSet<String>,
    /// Cached per-filter/JQL search results keyed by normalized JQL string.
    pub cached_searches: HashMap<String, CachedSearchResult>,
    /// Cached comments per issue key hydrated from SQLite and updated on live comment fetches.
    pub cached_comments: HashMap<String, CachedComments>,
    /// Per-issue last-seen records driving list updated dots and detail change highlights.
    pub last_seen: HashMap<String, LastSeenRecord>,
    /// Whether a persistent SQLite cache is active for this session (emits persistence effects).
    pub cache_enabled: bool,
    /// Network connectivity state for the offline banner.
    pub offline: OfflineState,
    /// Recently opened/viewed issues ordered most-recent-first for Command Palette search.
    pub recent_issues: Vec<RecentIssue>,
    /// Decoded images, encoded graphics protocols, and terminal image picker state.
    pub media: MediaState,
    /// Issue key currently being fetched for the responsive List preview pane.
    pub preview_loading_key: Option<String>,
    /// Last preview fetch failure `(issue_key, error)` for inline preview error state.
    pub preview_error: Option<(String, String)>,
    /// Last known terminal viewport size `(cols, rows)`.
    pub terminal_size: (u16, u16),
    /// Monotonic sequence counter for detail fetches.
    pub next_detail_seq: u64,
    /// Monotonic sequence counter for transition fetches/submissions.
    pub next_transition_seq: u64,
    /// Monotonic sequence counter for edit-field fetches/submissions.
    pub next_edit_seq: u64,
    /// Monotonic sequence counter for create-issue / sub-task flows.
    pub next_create_seq: u64,
    /// Monotonic sequence counter for comment composer submissions and external editor launches.
    pub next_composer_seq: u64,
    /// Monotonic sequence counter for attachment uploads (Attachments tab and composer paste).
    pub next_upload_seq: u64,
    /// Monotonic sequence counter for Agile board picker fetches.
    pub next_board_picker_seq: u64,
    /// Workflow statuses fetched from Jira and cached for the current session only.
    pub cached_statuses: Option<Vec<WorkflowStatus>>,
    /// Monotonic sequence counter for workflow status fetches.
    pub next_status_picker_seq: u64,
    /// Number of attachment uploads currently in flight (keeps spinner active and progress toast visible).
    pub active_uploads: usize,
    /// Optional transient footer toast.
    pub toast: Option<Toast>,
    /// Optional Unix timestamp when `toast` auto-dismisses on `Msg::Tick`.
    pub toast_expires_at: Option<i64>,
    /// Frame counter incremented during active async work to animate loading spinners.
    pub spinner_tick: usize,
    /// Set to `true` when the app should exit the TEA loop.
    pub should_quit: bool,
    /// Whether Kitty keyboard enhancement flags (`DISAMBIGUATE_ESCAPE_CODES | REPORT_ALTERNATE_KEYS`) are active.
    pub keyboard_enhanced: bool,
    /// Whether hints, headers, and help should display `Cmd+P` instead of `Ctrl+P`.
    ///
    /// Defaults to `false` so unit and snapshot tests stay deterministic across platforms.
    /// Set to `true` at runtime on macOS only when `keyboard_enhanced` is active.
    pub show_cmd_p_hint: bool,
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
        let (keymap, keymap_errors) = Keymap::from_config_overrides_checked(&config.keys);
        let (theme, theme_warning) = Theme::from_name(&config.ui.theme);
        let mut startup_warnings: Vec<String> = keymap_errors
            .into_iter()
            .map(|err| err.to_string())
            .collect();
        if let Some(warn) = theme_warning {
            tracing::warn!(theme = %config.ui.theme, %warn, "invalid UI theme in config");
            startup_warnings.push(format!("[ui] {warn}"));
        }
        let (list_split, detail_split, split_warnings) = config.ui.resolved_panel_splits();
        for warn in split_warnings {
            tracing::warn!(%warn, "invalid UI panel split in config");
            startup_warnings.push(format!("[ui] {warn}"));
        }
        let panels = PanelState::from_defaults(list_split, detail_split);

        let media = MediaState::from_config_headless(&config.ui.image_protocol);
        let default_project = profile
            .default_project
            .clone()
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty());
        let templates = profile.templates.clone();
        let project_label = default_project
            .clone()
            .unwrap_or_else(|| profile_name.clone());
        let base_url = profile.base_url.trim().trim_end_matches('/').to_string();
        let list = ListState::from_filters_with_project(
            profile.effective_filters(),
            profile.default_project.as_deref(),
        );
        let now_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        Self {
            screens: vec![Screen::List],
            overlay: None,
            list,
            board: BoardState::default(),
            keymap,
            theme_kind: theme.kind,
            panels,
            needs_terminal_clear: false,
            color_depth: ColorDepth::Rgb,
            startup_warnings,
            config,
            config_path: None,
            profile_name,
            profile_gen: 1,
            next_profile_seq: 0,
            pending_resume_overlay: None,
            base_url,
            project_label,
            default_project,
            default_board_id: profile.board_id,
            templates,
            deployment,
            current_user: None,
            issue_cache: HashMap::new(),
            disk_cached_issue_keys: HashSet::new(),
            cached_searches: HashMap::new(),
            cached_comments: HashMap::new(),
            last_seen: HashMap::new(),
            cache_enabled: false,
            offline: OfflineState::default(),
            recent_issues: Vec::new(),
            media,
            preview_loading_key: None,
            preview_error: None,
            terminal_size: (120, 40),
            next_detail_seq: 0,
            next_transition_seq: 0,
            next_edit_seq: 0,
            next_create_seq: 0,
            next_composer_seq: 0,
            next_upload_seq: 0,
            next_board_picker_seq: 0,
            cached_statuses: None,
            next_status_picker_seq: 0,
            active_uploads: 0,
            toast: None,
            toast_expires_at: None,
            spinner_tick: 0,
            should_quit: false,
            keyboard_enhanced: false,
            show_cmd_p_hint: false,
            now_unix_secs,
        }
    }

    /// Returns the active [`Theme`] palette derived from [`Self::theme_kind`] and [`Self::color_depth`].
    #[must_use]
    pub const fn theme(&self) -> Theme {
        Theme::for_kind_and_depth(self.theme_kind, self.color_depth)
    }

    /// Returns colour-depth and canvas-background options for off-thread image encoding.
    #[must_use]
    pub const fn image_encode_options(&self) -> crate::media::ImageEncodeOptions {
        let theme = self.theme();
        crate::media::ImageEncodeOptions::from_theme_and_depth(&theme, self.color_depth)
    }

    /// Returns `"Cmd+P"` when macOS enhanced `Cmd+P` hints are active, otherwise `"Ctrl+P"`.
    #[must_use]
    pub const fn ctrl_or_cmd_p_label(&self) -> &'static str {
        if self.show_cmd_p_hint {
            "Cmd+P"
        } else {
            "Ctrl+P"
        }
    }

    /// Returns `(left_width, right_width)` for List when the preview pane is visible at `area_width`.
    #[must_use]
    pub fn list_split_widths(&self, area_width: u16) -> Option<(u16, u16)> {
        self.panels
            .list_split_widths(area_width, self.config.ui.preview_min_width)
    }

    /// Returns `true` when the List preview pane is currently visible at `area_width`.
    #[must_use]
    pub fn is_list_preview_visible(&self, area_width: u16) -> bool {
        self.list_split_widths(area_width).is_some()
    }

    /// Returns `(left_width, right_width)` for Detail Overview when two-column at `area_width`.
    #[must_use]
    pub fn detail_split_widths(&self, area_width: u16) -> Option<(u16, u16)> {
        self.panels.detail_split_widths(area_width)
    }

    /// Consumes and returns whether the terminal needs a graphics clear before the next draw.
    pub fn take_needs_terminal_clear(&mut self) -> bool {
        std::mem::take(&mut self.needs_terminal_clear)
    }

    fn apply_panel_op(&mut self, op: PanelOp) -> Vec<Effect> {
        let target = match self.active_screen() {
            Screen::List => PanelTarget::List,
            Screen::Detail(detail) if detail.tab == DetailTab::Overview => PanelTarget::Detail,
            Screen::Detail(_) => {
                self.set_toast(Toast {
                    message: "Panel resizing applies on Detail Overview tab.".to_string(),
                    level: ToastLevel::Info,
                });
                return Vec::new();
            }
            Screen::Board | Screen::ImageViewer(_) => {
                self.set_toast(Toast {
                    message: "Panel resizing is only available on List and Detail Overview."
                        .to_string(),
                    level: ToastLevel::Info,
                });
                return Vec::new();
            }
        };

        let old_detail_size = (target == PanelTarget::Detail)
            .then(|| overview_pane_inner_size_with_panels(self.terminal_size, &self.panels));
        let area_width = self.terminal_size.0;
        let preview_min_width = self.config.ui.preview_min_width;

        let outcome = match op {
            PanelOp::Adjust(delta) => {
                self.panels
                    .adjust_ratio(target, delta, area_width, preview_min_width)
            }
            PanelOp::SetRatio(pct) => {
                self.panels
                    .set_ratio(target, pct, area_width, preview_min_width)
            }
            PanelOp::Reset => self
                .panels
                .reset_ratio(target, area_width, preview_min_width),
            PanelOp::Toggle => {
                self.panels
                    .toggle_right_panel(target, area_width, preview_min_width)
            }
        };

        self.set_toast(Toast {
            message: outcome.toast,
            level: ToastLevel::Info,
        });

        let mut effects = Vec::new();
        if outcome.mutated && self.cache_enabled {
            effects.push(Effect::PersistPanelLayout(self.panels.persisted_snapshot()));
        }
        if outcome.layout_changed {
            match target {
                PanelTarget::List => {
                    effects.extend(maybe_fetch_preview(self));
                }
                PanelTarget::Detail => {
                    if let Some((old_w, old_h)) = old_detail_size {
                        let (new_w, new_h) =
                            overview_pane_inner_size_with_panels(self.terminal_size, &self.panels);
                        if old_w != new_w || old_h != new_h {
                            self.remap_detail_overview_scrolls(old_w, old_h, new_w, new_h);
                        }
                    }
                    if self.media.uses_native_graphics() {
                        self.media.clear_all_encoded();
                        self.needs_terminal_clear = true;
                    } else if self.media.is_enabled() {
                        self.media.clear_inline_protocols();
                    }
                    effects.extend(plan_visible_media_effects(self));
                }
            }
        }
        effects
    }

    fn remap_detail_overview_scrolls(&mut self, old_w: u16, old_h: u16, new_w: u16, new_h: u16) {
        if old_w == new_w && old_h == new_h {
            return;
        }
        let theme = self.theme();
        let now_unix_secs = self.now_unix_secs;
        let media = &self.media;
        for screen in &mut self.screens {
            let Screen::Detail(detail) = screen else {
                continue;
            };
            if detail.overview_scroll == 0 || detail.overview_scroll == usize::MAX {
                continue;
            }
            let Some(issue) = &detail.issue else {
                continue;
            };
            let highlight = detail.change_highlight();
            let comments = detail.effective_comments();
            let old_content = build_scrollable_overview(
                issue,
                comments,
                old_w,
                now_unix_secs,
                media,
                &theme,
                3,
                Some(&highlight),
            );
            let new_content = build_scrollable_overview(
                issue,
                comments,
                new_w,
                now_unix_secs,
                media,
                &theme,
                3,
                Some(&highlight),
            );
            detail.overview_scroll = remap_scroll_for_resize(
                detail.overview_scroll,
                &old_content.lines,
                usize::from(old_h),
                &new_content.lines,
                usize::from(new_h),
            );
        }
    }

    /// Hydrates list, filter counts, issue/comment caches, user metadata, and last-seen state from SQLite.
    ///
    /// Called synchronously on startup so the UI renders cached data immediately while background
    /// network refresh effects run asynchronously.
    pub fn hydrate_from_cache(&mut self, hydration: CacheHydration) {
        self.cache_enabled = true;
        if hydration.last_synced_at.is_some() {
            self.offline.last_synced_at = hydration.last_synced_at;
        }
        if self.current_user.is_none() {
            self.current_user = hydration.current_user;
        }
        self.last_seen = hydration.last_seen;
        if let Some(layout) = hydration.panel_layout {
            self.panels.apply_persisted(layout);
        }

        for (key, mut issue) in hydration.full_issues {
            if issue.comments.is_empty()
                && let Some(cached_c) = hydration.comments_by_issue.get(&key)
            {
                issue.comments = cached_c.comments.clone();
                if let Some(total) = cached_c.total {
                    issue.comment_count = issue.comment_count.max(total as usize);
                }
            }
            self.disk_cached_issue_keys.insert(key.clone());
            self.issue_cache.insert(key, issue);
        }

        self.cached_comments = hydration.comments_by_issue;
        self.cached_searches = hydration.filter_searches;

        // Populate filter count pills from cached search results.
        for (idx, filter) in self.list.filters.iter().enumerate() {
            let norm = normalize_jql_key(&filter.jql);
            if let Some(cached) = self.cached_searches.get(&norm) {
                let count = cached
                    .total
                    .map(|t| t as usize)
                    .unwrap_or(cached.issues.len());
                if let Some(slot) = self.list.filter_counts.get_mut(idx) {
                    *slot = Some(count);
                }
            }
        }
        let mine_norm = normalize_jql_key(&self.list.mine_filter_jql);
        if let Some(cached) = self.cached_searches.get(&mine_norm) {
            let count = cached
                .total
                .map(|t| t as usize)
                .unwrap_or(cached.issues.len());
            self.list.mine_filter_count = Some(count);
        }

        if let Some(active) = hydration.active_search {
            self.apply_cached_search_result(&active);
        } else {
            self.apply_cached_search_for_active_jql();
        }
    }

    /// Populates the list view immediately from cached search results matching the effective JQL query.
    ///
    /// Returns `true` when cached rows were applied.
    pub fn apply_cached_search_for_active_jql(&mut self) -> bool {
        let effective = self.list.effective_jql();
        let norm = normalize_jql_key(&effective);
        let Some(cached) = self.cached_searches.get(&norm).cloned() else {
            return false;
        };
        self.apply_cached_search_result(&cached);
        true
    }

    /// Toggles the built-in "Mine · all statuses" quick filter on or off, restoring the prior filter or custom JQL.
    pub fn toggle_mine_filter(&mut self) -> Vec<Effect> {
        if self.list.mine_filter_active {
            self.list.mine_filter_active = false;
            if let Some(prev) = self.list.previous_before_mine.take() {
                self.list.active_jql = prev.active_jql;
                self.list.active_filter = prev
                    .active_filter
                    .filter(|&idx| idx < self.list.filters.len());
            } else if let Some(first) = self.list.filters.first() {
                self.list.active_filter = Some(0);
                self.list.active_jql = first.jql.clone();
            } else {
                self.list.active_filter = None;
                self.list.active_jql = "ORDER BY updated DESC".to_string();
            }
        } else {
            self.list.previous_before_mine = Some(PreviousFilterState {
                active_filter: self.list.active_filter,
                active_jql: self.list.active_jql.clone(),
            });
            self.list.mine_filter_active = true;
            self.list.active_jql = self.list.mine_filter_jql.clone();
            let target_norm = normalize_jql_key(&self.list.active_jql);
            self.list.active_filter = self
                .list
                .filters
                .iter()
                .position(|f| normalize_jql_key(&f.jql) == target_norm);
        }
        self.list.fuzzy_query.clear();
        self.list.rejected_jql_draft = None;
        self.list.pending_jql_raw = None;
        self.list.pending_jql_rollback = None;
        self.apply_cached_search_for_active_jql();
        vec![start_fresh_search(&mut self.list)]
    }

    fn apply_cached_search_result(&mut self, cached: &CachedSearchResult) {
        self.list.issues = cached.issues.clone();
        self.list.total = cached.total;
        self.list.is_last = cached.is_last;
        self.list.next_cursor = None;
        self.list.selected = 0;
        self.list.from_cache = true;
        self.list.last_error = None;

        let count = cached
            .total
            .map(|t| t as usize)
            .unwrap_or(cached.issues.len());
        if !self.list.has_status_filter() {
            if let Some(idx) = self.list.active_filter
                && let Some(slot) = self.list.filter_counts.get_mut(idx)
            {
                *slot = Some(count);
            }
            if normalize_jql_key(&self.list.active_jql)
                == normalize_jql_key(&self.list.mine_filter_jql)
            {
                self.list.mine_filter_count = Some(count);
            }
        }
        self.list.recompute_fuzzy();
    }

    /// Marks the app offline with a human-readable connectivity failure reason.
    pub fn mark_offline(&mut self, reason: impl Into<String>) {
        let clean = compact_error_reason(&reason.into());
        self.offline.is_offline = true;
        self.offline.reason = (!clean.is_empty()).then_some(clean);
    }

    /// Marks the app online after a successful Jira response and updates `last_synced_at`.
    pub fn mark_online(&mut self) {
        let was_offline = self.offline.is_offline;
        self.offline.is_offline = false;
        self.offline.reason = None;
        self.offline.last_synced_at = Some(self.now_unix_secs);
        if was_offline {
            self.set_toast(Toast {
                message: "Back online — synced with Jira.".to_string(),
                level: ToastLevel::Info,
            });
        }
    }

    /// Returns `true` when `issue` has changed since the user last opened it.
    #[must_use]
    pub fn is_issue_changed(&self, issue: &Issue) -> bool {
        self.last_seen
            .get(&issue.key)
            .is_some_and(|seen| is_issue_changed_since_seen(issue, seen))
    }

    /// Computes change highlights for `issue` against its stored `last_seen` record.
    #[must_use]
    pub fn issue_change_highlight(&self, issue: &Issue) -> DetailChangeHighlight {
        detect_detail_changes(issue, &issue.comments, self.last_seen.get(&issue.key))
    }

    /// Updates `self.last_seen` for `issue` and emits [`Effect::PersistLastSeen`] when cache is enabled.
    pub fn record_issue_seen(&mut self, issue: &Issue, comments: &[Comment]) -> Option<Effect> {
        if issue.key.is_empty() {
            return None;
        }
        let mut record = LastSeenRecord::from_issue(issue, comments, self.now_unix_secs);
        if let Some(prev) = self.last_seen.get(&issue.key) {
            record.merge_previous(prev);
        }
        self.last_seen.insert(issue.key.clone(), record.clone());
        self.cache_enabled
            .then_some(Effect::PersistLastSeen(record))
    }

    /// Returns a human-readable label for the connected Jira deployment.
    #[must_use]
    pub const fn deployment_label(&self) -> &'static str {
        match self.deployment {
            DeploymentType::Cloud => "Jira Cloud",
            DeploymentType::DataCenter => "Jira Data Center",
            DeploymentType::Server => "Jira Server",
        }
    }

    /// Sets a footer toast with automatic expiry on subsequent timer ticks.
    pub fn set_toast(&mut self, toast: Toast) {
        self.toast = Some(toast);
        self.toast_expires_at = Some(self.now_unix_secs.saturating_add(TOAST_TTL_SECS));
    }

    /// Sets a footer toast that remains visible until explicitly replaced or cleared (e.g. upload progress).
    pub fn set_persistent_toast(&mut self, toast: Toast) {
        self.toast = Some(toast);
        self.toast_expires_at = None;
    }

    /// Clears any active footer toast.
    pub fn clear_toast(&mut self) {
        self.toast = None;
        self.toast_expires_at = None;
    }

    /// Returns `true` while any asynchronous network or image operation is in flight.
    #[must_use]
    pub fn is_loading(&self) -> bool {
        if self.list.loading
            || self.list.loading_more
            || self.board.is_loading()
            || self.preview_loading_key.is_some()
            || self.active_uploads > 0
        {
            return true;
        }
        if self.screens.iter().any(|screen| match screen {
            Screen::Detail(d) => d.loading || d.comments_loading,
            Screen::List | Screen::Board | Screen::ImageViewer(_) => false,
        }) {
            return true;
        }
        if !self.media.in_flight_encodes.is_empty()
            || self
                .media
                .images
                .values()
                .any(|s| matches!(s, ImageLoadState::Loading))
        {
            return true;
        }
        match self.overlay.as_ref() {
            Some(Overlay::Transition(tr)) => {
                tr.submitting || matches!(tr.step, TransitionStep::Loading)
            }
            Some(Overlay::EditField(ef)) => {
                ef.submitting
                    || matches!(
                        ef.step,
                        EditFieldStep::Loading | EditFieldStep::LoadingFieldValue { .. }
                    )
            }
            Some(Overlay::CreateIssue(ci)) => {
                ci.submitting
                    || matches!(
                        ci.step,
                        CreateIssueStep::LoadingIssueTypes | CreateIssueStep::LoadingFields { .. }
                    )
                    || matches!(
                        &ci.step,
                        CreateIssueStep::ComposeDescription { composer, .. }
                            if composer.mention.as_ref().is_some_and(|m| m.loading)
                    )
            }
            Some(Overlay::Composer(c)) => {
                c.submitting
                    || c.uploading_image
                    || c.loading_source
                    || c.mention.as_ref().is_some_and(|m| m.loading)
            }
            Some(Overlay::UploadAttachment(_)) => false,
            Some(Overlay::BoardPicker(bp)) => matches!(bp.step, BoardPickerStep::Loading),
            Some(Overlay::StatusPicker(sp)) => matches!(sp.step, StatusPickerStep::Loading),
            Some(Overlay::Profile(po)) => match po.as_ref() {
                ProfileOverlay::Picker(picker) => picker.connecting_to.is_some(),
                ProfileOverlay::AddForm(form) => form.is_busy(),
            },
            _ => false,
        }
    }

    /// Returns the current spinner glyph for loading indicators.
    #[must_use]
    pub const fn spinner_frame(&self) -> &'static str {
        SPINNER_FRAMES[self.spinner_tick % SPINNER_FRAMES.len()]
    }

    /// Records an issue at the top of [`Self::recent_issues`] (deduplicated, capped at [`MAX_RECENT_ISSUES`]).
    pub fn record_recent_issue(
        &mut self,
        key: &str,
        summary: &str,
        status: &str,
        status_category: StatusCategory,
    ) {
        if key.trim().is_empty() {
            return;
        }
        self.recent_issues.retain(|r| r.key != key);
        self.recent_issues.insert(
            0,
            RecentIssue {
                key: key.to_string(),
                summary: summary.to_string(),
                status: status.to_string(),
                status_category,
            },
        );
        self.recent_issues.truncate(MAX_RECENT_ISSUES);
    }

    /// Returns a short description of an active dirty draft (composer, field edit, description,
    /// create-issue, or transition form), or `None` when no unsaved edits are in progress.
    #[must_use]
    pub fn dirty_draft_label(&self) -> Option<&'static str> {
        match self.overlay.as_ref() {
            Some(Overlay::Composer(c)) if c.is_dirty() => Some(if c.is_edit_description() {
                "unsaved description draft"
            } else {
                "unsaved comment draft"
            }),
            Some(Overlay::EditField(ef)) => match &ef.step {
                EditFieldStep::Form { form, .. } if form.is_dirty() => Some("unsaved field edit"),
                _ => None,
            },
            Some(Overlay::CreateIssue(ci)) => match &ci.step {
                CreateIssueStep::Form { form, .. } if form.is_dirty() => {
                    Some("unsaved issue draft")
                }
                CreateIssueStep::ComposeDescription { form, composer, .. }
                    if form.is_dirty() || composer.is_dirty() =>
                {
                    Some("unsaved description draft")
                }
                _ => None,
            },
            Some(Overlay::Transition(tr)) => match &tr.step {
                TransitionStep::Form { form, .. } if form.is_dirty() => {
                    Some("unsaved transition form")
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Returns `true` when `seq` matches the currently in-flight profile switch request.
    #[must_use]
    pub fn accepts_profile_switch(&self, seq: u64) -> bool {
        matches!(
            self.overlay.as_ref(),
            Some(Overlay::Profile(po))
                if matches!(po.as_ref(), ProfileOverlay::Picker(p) if p.connecting_to.is_some() && p.switch_seq == seq)
        )
    }

    /// Opens the profile switcher modal (`P` / `:profile`), prompting to discard if a draft is dirty.
    pub fn open_profile_picker(&mut self) -> Vec<Effect> {
        if let Some(label) = self.dirty_draft_label() {
            let stashed = self.overlay.take();
            self.pending_resume_overlay = stashed.map(Box::new);
            self.overlay = Some(Overlay::Confirm(ConfirmOverlay {
                title: "Discard Draft?".to_string(),
                message: format!("You have an {label}. Discard changes and switch profile?"),
                confirm_label: "Discard".to_string(),
                action: ConfirmAction::DiscardAndSwitchProfile {
                    target_profile: None,
                },
            }));
            return Vec::new();
        }
        self.pending_resume_overlay = None;
        self.overlay = Some(Overlay::Profile(Box::new(ProfileOverlay::Picker(
            ProfilePickerState::from_config(&self.config, &self.profile_name, self.deployment),
        ))));
        Vec::new()
    }

    /// Requests switching directly to `target_query` (`:profile <name>` or picker `Enter`),
    /// prompting to discard first if a composer / field edit / description draft is dirty.
    pub fn request_profile_switch(&mut self, target_query: &str) -> Vec<Effect> {
        let trimmed = target_query.trim();
        if trimmed.is_empty() {
            return self.open_profile_picker();
        }

        if let Some(label) = self.dirty_draft_label() {
            let stashed = self.overlay.take();
            self.pending_resume_overlay = stashed.map(Box::new);
            self.overlay = Some(Overlay::Confirm(ConfirmOverlay {
                title: "Discard Draft?".to_string(),
                message: format!(
                    "You have an {label}. Discard changes and switch to profile \"{trimmed}\"?"
                ),
                confirm_label: "Discard".to_string(),
                action: ConfirmAction::DiscardAndSwitchProfile {
                    target_profile: Some(trimmed.to_string()),
                },
            }));
            return Vec::new();
        }

        let Some(resolved_name) = resolve_profile_name_match(&self.config.profiles, trimmed) else {
            let err = format!("Profile \"{trimmed}\" not found in config.");
            if let Some(Overlay::Profile(po)) = self.overlay.as_mut()
                && let ProfileOverlay::Picker(picker) = po.as_mut()
            {
                picker.error = Some(err.clone());
            }
            self.set_toast(Toast {
                message: err,
                level: ToastLevel::Error,
            });
            return Vec::new();
        };

        if resolved_name == self.profile_name {
            self.overlay = None;
            self.set_toast(Toast {
                message: format!("Already using profile {resolved_name}."),
                level: ToastLevel::Info,
            });
            return Vec::new();
        }

        let Some(target_profile) = self.config.profiles.get(&resolved_name).cloned() else {
            return Vec::new();
        };

        self.next_profile_seq = self.next_profile_seq.saturating_add(1);
        let seq = self.next_profile_seq;

        let mut picker = match self.overlay.take() {
            Some(Overlay::Profile(po)) => match *po {
                ProfileOverlay::Picker(p) => p,
                ProfileOverlay::AddForm(_) => ProfilePickerState::from_config(
                    &self.config,
                    &self.profile_name,
                    self.deployment,
                ),
            },
            _ => ProfilePickerState::from_config(&self.config, &self.profile_name, self.deployment),
        };
        picker.error = None;
        picker.connecting_to = Some(resolved_name.clone());
        picker.switch_seq = seq;
        if let Some(pos) = picker.filtered_indices.iter().position(|&idx| {
            picker
                .items
                .get(idx)
                .is_some_and(|i| i.name == resolved_name)
        }) {
            picker.selected = pos;
        }
        self.overlay = Some(Overlay::Profile(Box::new(ProfileOverlay::Picker(picker))));

        vec![Effect::SwitchProfile {
            seq,
            from_gen: self.profile_gen,
            profile_name: resolved_name,
            profile: Box::new(target_profile),
        }]
    }

    /// Commits a prepared profile switch, resetting all per-profile runtime state, incrementing
    /// [`Self::profile_gen`], hydrating from the new profile's SQLite cache, and returning fresh
    /// `FetchMyself` + `Search` effects for the new profile.
    pub fn apply_profile_switch(
        &mut self,
        profile_name: String,
        profile: &ProfileConfig,
        deployment: DeploymentType,
        offline_reason: Option<String>,
        hydration: CacheHydration,
        cache_enabled: bool,
    ) -> Vec<Effect> {
        self.profile_gen = self.profile_gen.saturating_add(1);
        self.screens = vec![Screen::List];
        self.overlay = None;
        self.pending_resume_overlay = None;

        let (list_split, detail_split, _) = self.config.ui.resolved_panel_splits();
        self.panels = PanelState::from_defaults(list_split, detail_split);

        let default_project = profile
            .default_project
            .clone()
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty());
        let project_label = default_project
            .clone()
            .unwrap_or_else(|| profile_name.clone());
        let base_url = profile.base_url.trim().trim_end_matches('/').to_string();

        self.profile_name = profile_name.clone();
        self.base_url = base_url.clone();
        self.project_label = project_label;
        self.default_project = default_project;
        self.default_board_id = profile.board_id;
        self.templates = profile.templates.clone();
        self.deployment = deployment;
        self.current_user = None;

        self.list = ListState::from_filters_with_project(
            profile.effective_filters(),
            profile.default_project.as_deref(),
        );
        self.board = BoardState::default();
        self.issue_cache.clear();
        self.disk_cached_issue_keys.clear();
        self.cached_searches.clear();
        self.cached_comments.clear();
        self.last_seen.clear();
        self.recent_issues.clear();
        self.cached_statuses = None;
        self.preview_loading_key = None;
        self.preview_error = None;
        self.active_uploads = 0;
        self.offline = OfflineState::default();

        if self.media.uses_native_graphics() {
            self.needs_terminal_clear = true;
        }
        self.media.clear_for_profile_switch();

        self.cache_enabled = cache_enabled;
        if cache_enabled {
            self.hydrate_from_cache(hydration);
        } else {
            self.cache_enabled = false;
        }

        if let Some(reason) = offline_reason {
            self.mark_offline(reason);
        }

        let host = crate::config::extract_host(&base_url).unwrap_or_else(|| base_url.clone());
        tracing::info!(
            profile = %profile_name,
            deployment = ?deployment,
            profile_gen = self.profile_gen,
            "switched Jira profile"
        );
        self.set_toast(Toast {
            message: format!("Switched to {profile_name} ({host})"),
            level: ToastLevel::Info,
        });

        let search_effect = start_fresh_search(&mut self.list);
        vec![Effect::FetchMyself, search_effect]
    }

    /// Opens the command palette overlay (`:` / `Ctrl+P`).
    pub fn open_palette(&mut self) {
        self.overlay = Some(Overlay::Palette(Box::new(PaletteOverlay::from_app(self))));
    }

    /// Opens or toggles the keymap-driven `?` help overlay.
    pub fn open_help(&mut self) {
        let origin = self.active_key_context();
        self.overlay = Some(Overlay::Help(HelpOverlay::new(origin)));
    }

    /// Applies a live terminal [`PickerInit`] (queried before entering the alternate screen).
    pub fn set_picker_init(&mut self, init: PickerInit) {
        self.media.apply_picker_init(init);
    }

    /// Returns the topmost screen on the stack.
    #[must_use]
    pub fn active_screen(&self) -> &Screen {
        self.screens.last().unwrap_or(&Screen::List)
    }

    /// Returns the active issue key (top detail/viewer screen key, or selected list/board issue key).
    #[must_use]
    pub fn active_issue_key(&self) -> Option<&str> {
        match self.active_screen() {
            Screen::Detail(detail) => Some(detail.key.as_str()),
            Screen::ImageViewer(viewer) => Some(viewer.issue_key.as_str()),
            Screen::Board => self.board.selected_issue().map(|i| i.key.as_str()),
            Screen::List => self.list.selected_issue().map(|i| i.key.as_str()),
        }
    }

    /// Builds the browser browse URL (`{base_url}/browse/{key}`) for an issue key.
    #[must_use]
    pub fn issue_url(&self, key: &str) -> String {
        if self.base_url.is_empty() {
            key.to_string()
        } else {
            format!("{}/browse/{key}", self.base_url)
        }
    }

    /// Returns the best available [`Issue`] for the responsive List preview pane.
    ///
    /// Prefers the full cached issue (with parsed description, links, and comments) over the
    /// summary-only row returned by list search.
    #[must_use]
    pub fn preview_issue(&self) -> Option<&Issue> {
        let selected = self.list.selected_issue()?;
        self.issue_cache.get(&selected.key).or(Some(selected))
    }

    /// Returns the sequence of issue keys currently stacked as detail screens.
    #[must_use]
    pub fn detail_breadcrumb_keys(&self) -> Vec<&str> {
        self.screens
            .iter()
            .filter_map(|screen| match screen {
                Screen::Detail(d) => Some(d.key.as_str()),
                Screen::List | Screen::Board | Screen::ImageViewer(_) => None,
            })
            .collect()
    }

    /// Returns the active [`KeyContext`] for keymap resolution and footer hints.
    #[must_use]
    pub fn active_key_context(&self) -> KeyContext {
        if let Some(overlay) = &self.overlay {
            return match overlay {
                Overlay::Transition(tr) => match tr.step {
                    TransitionStep::Form { .. } => KeyContext::TransitionForm,
                    TransitionStep::Loading
                    | TransitionStep::LoadError(_)
                    | TransitionStep::PickTransition(_) => KeyContext::TransitionPicker,
                },
                Overlay::EditField(ef) => match ef.step {
                    EditFieldStep::Form { .. } => KeyContext::EditFieldForm,
                    EditFieldStep::Loading
                    | EditFieldStep::LoadError(_)
                    | EditFieldStep::PickField(_)
                    | EditFieldStep::LoadingFieldValue { .. }
                    | EditFieldStep::FieldLoadError { .. } => KeyContext::EditFieldPicker,
                },
                Overlay::CreateIssue(ci) => match &ci.step {
                    CreateIssueStep::EnterProject { .. } => KeyContext::CreateProject,
                    CreateIssueStep::LoadingIssueTypes
                    | CreateIssueStep::LoadIssueTypesError(_)
                    | CreateIssueStep::PickIssueType(_)
                    | CreateIssueStep::LoadingFields { .. }
                    | CreateIssueStep::LoadFieldsError { .. } => KeyContext::CreateIssueType,
                    CreateIssueStep::Form { .. } => KeyContext::CreateForm,
                    CreateIssueStep::ComposeDescription { composer, .. } => {
                        if composer.confirm_discard {
                            KeyContext::Confirm
                        } else if composer.mention.is_some() {
                            KeyContext::ComposerMention
                        } else {
                            KeyContext::Composer
                        }
                    }
                },
                Overlay::Composer(c) => {
                    if c.confirm_discard || c.confirm_delete.is_some() {
                        KeyContext::Confirm
                    } else if c.mention.is_some() {
                        KeyContext::ComposerMention
                    } else {
                        KeyContext::Composer
                    }
                }
                Overlay::UploadAttachment(_) => KeyContext::UploadAttachment,
                Overlay::BoardPicker(_) => KeyContext::BoardPicker,
                Overlay::LinkPicker(_) => KeyContext::LinkPicker,
                Overlay::StatusPicker(_) => KeyContext::StatusPicker,
                Overlay::Profile(po) => match po.as_ref() {
                    ProfileOverlay::Picker(_) => KeyContext::ProfilePicker,
                    ProfileOverlay::AddForm(_) => KeyContext::AddProfileForm,
                },
                Overlay::Confirm(_) => KeyContext::Confirm,
                Overlay::Palette(_) => KeyContext::Palette,
                Overlay::Help(_) => KeyContext::Help,
            };
        }
        match self.active_screen() {
            Screen::List => match self.list.input_mode {
                ListInputMode::Normal => KeyContext::List,
                ListInputMode::FuzzyFilter => KeyContext::ListFilter,
                ListInputMode::JqlEdit => KeyContext::ListJql,
            },
            Screen::Board => {
                if self.board.filter_input_active {
                    KeyContext::BoardFilter
                } else {
                    KeyContext::Board
                }
            }
            Screen::Detail(_) => KeyContext::Detail,
            Screen::ImageViewer(_) => KeyContext::ImageViewer,
        }
    }

    /// Opens the workflow transition modal for the active issue (optionally targeting `<status>`).
    ///
    /// Used both by pressing `t` on List/Detail and by the `move <status>` command action.
    pub fn open_transition_modal(&mut self, target_status: Option<String>) -> Vec<Effect> {
        let Some((key, summary, status, category)) = self.active_issue_metadata() else {
            self.toast = Some(Toast {
                message: "No issue selected to transition.".to_string(),
                level: ToastLevel::Info,
            });
            return Vec::new();
        };

        self.next_transition_seq = self.next_transition_seq.saturating_add(1);
        let seq = self.next_transition_seq;
        self.overlay = Some(Overlay::Transition(Box::new(TransitionOverlay::loading(
            seq,
            key.clone(),
            summary,
            status,
            category,
            target_status.filter(|s| !s.trim().is_empty()),
        ))));
        vec![Effect::FetchTransitions { seq, key }]
    }

    /// Opens the edit-fields modal for the active issue (`e`, `p`, `l`, `:edit <field>`, `:priority`, `:label`).
    pub fn open_edit_field_modal(
        &mut self,
        target_field: Option<String>,
        preset_value: Option<String>,
    ) -> Vec<Effect> {
        let Some((key, summary, _, _)) = self.active_issue_metadata() else {
            self.set_toast(Toast {
                message: "No issue selected to edit.".to_string(),
                level: ToastLevel::Info,
            });
            return Vec::new();
        };

        self.next_edit_seq = self.next_edit_seq.saturating_add(1);
        let seq = self.next_edit_seq;
        self.overlay = Some(Overlay::EditField(Box::new(EditFieldOverlay::loading(
            seq,
            key.clone(),
            summary,
            target_field.filter(|s| !s.trim().is_empty()),
            preset_value.filter(|s| !s.trim().is_empty()),
        ))));
        vec![Effect::FetchEditMeta { seq, key }]
    }

    /// Opens the quick assign flow (`a`, `:assign`, `:assign me`, `:assign none`, `:assign <user>`).
    pub fn open_assign_modal(&mut self, target_user: Option<String>) -> Vec<Effect> {
        let Some((key, summary, _, _)) = self.active_issue_metadata() else {
            self.set_toast(Toast {
                message: "No issue selected to assign.".to_string(),
                level: ToastLevel::Info,
            });
            return Vec::new();
        };

        let trimmed_target = target_user
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if let Some(target) = trimmed_target {
            if target.eq_ignore_ascii_case("me") {
                let Some(me) = self.current_user.clone() else {
                    self.set_toast(Toast {
                        message: "Current user not loaded yet; retry shortly or search by name."
                            .to_string(),
                        level: ToastLevel::Error,
                    });
                    return Vec::new();
                };
                self.next_edit_seq = self.next_edit_seq.saturating_add(1);
                let seq = self.next_edit_seq;
                let assignee_val = if self.deployment.is_cloud() {
                    serde_json::json!({ "accountId": me.id })
                } else {
                    serde_json::json!({ "name": me.id })
                };
                return vec![Effect::EditIssue {
                    seq,
                    key,
                    field_label: format!("Assignee → @{}", me.short_handle()),
                    fields: serde_json::json!({ "assignee": assignee_val }),
                }];
            }

            if matches!(
                target.to_ascii_lowercase().as_str(),
                "none" | "unassign" | "unassigned" | "clear"
            ) {
                self.next_edit_seq = self.next_edit_seq.saturating_add(1);
                let seq = self.next_edit_seq;
                return vec![Effect::EditIssue {
                    seq,
                    key,
                    field_label: "Assignee → Unassigned".to_string(),
                    fields: serde_json::json!({ "assignee": null }),
                }];
            }
        }

        let assignee_meta = FieldMeta {
            key: "assignee".to_string(),
            name: "Assignee".to_string(),
            required: false,
            schema_type: "user".to_string(),
            schema_system: Some("assignee".to_string()),
            operations: vec!["set".to_string()],
            ..FieldMeta::default()
        };
        let issue_snapshot = self.active_issue_snapshot(&key);
        let mut form = FormState::from_edit_fields(
            std::slice::from_ref(&assignee_meta),
            issue_snapshot.as_ref(),
            self.current_user.as_ref(),
        );
        let initial_query = trimmed_target.unwrap_or("").to_string();
        if !initial_query.is_empty() {
            form.apply_preset_filter(&initial_query);
        }
        let initial_user_queries = form.take_initial_user_picker_queries();

        self.next_edit_seq = self.next_edit_seq.saturating_add(1);
        let seq = self.next_edit_seq;
        self.overlay = Some(Overlay::EditField(Box::new(EditFieldOverlay::direct_form(
            seq,
            key.clone(),
            summary,
            assignee_meta,
            form,
        ))));

        initial_user_queries
            .into_iter()
            .map(|(field_key, user_seq)| Effect::SearchAssignableUsers {
                field_key,
                issue_key: key.clone(),
                query: initial_query.clone(),
                seq: user_seq,
                debounce_ms: 0,
            })
            .collect()
    }

    /// Opens the create-issue modal (`n`, `:new [type|template]`).
    ///
    /// Resolves the target project from `default_project` (or the active/listed issue key prefix),
    /// prompting for a project key when none can be inferred.
    pub fn open_create_issue_modal(&mut self, target_hint: Option<String>) -> Vec<Effect> {
        let project = self.infer_default_project();
        let clean_hint = target_hint
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        self.next_create_seq = self.next_create_seq.saturating_add(1);
        let seq = self.next_create_seq;

        if let Some(proj) = project {
            self.overlay = Some(Overlay::CreateIssue(Box::new(
                CreateIssueOverlay::loading_types(seq, proj.clone(), None, None, clean_hint),
            )));
            vec![Effect::FetchCreateIssueTypes { seq, project: proj }]
        } else {
            self.overlay = Some(Overlay::CreateIssue(Box::new(
                CreateIssueOverlay::enter_project(seq, String::new(), None, None, clean_hint),
            )));
            Vec::new()
        }
    }

    /// Opens the create-subtask modal (`N` on Detail, `:subtask [template]`) parented to the active issue.
    pub fn open_create_subtask_modal(&mut self, target_hint: Option<String>) -> Vec<Effect> {
        let Some((parent_key, parent_summary, _, _)) = self.active_issue_metadata() else {
            self.set_toast(Toast {
                message: "Open or select a parent issue to create a sub-task.".to_string(),
                level: ToastLevel::Info,
            });
            return Vec::new();
        };

        let project = project_key_from_issue_key(&parent_key)
            .or_else(|| self.infer_default_project())
            .unwrap_or_default();
        let clean_hint = target_hint
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let parent_sum = (!parent_summary.trim().is_empty()).then_some(parent_summary);

        self.next_create_seq = self.next_create_seq.saturating_add(1);
        let seq = self.next_create_seq;

        if project.is_empty() {
            self.overlay = Some(Overlay::CreateIssue(Box::new(
                CreateIssueOverlay::enter_project(
                    seq,
                    String::new(),
                    Some(parent_key),
                    parent_sum,
                    clean_hint,
                ),
            )));
            Vec::new()
        } else {
            self.overlay = Some(Overlay::CreateIssue(Box::new(
                CreateIssueOverlay::loading_types(
                    seq,
                    project.clone(),
                    Some(parent_key),
                    parent_sum,
                    clean_hint,
                ),
            )));
            vec![Effect::FetchCreateIssueTypes { seq, project }]
        }
    }

    fn infer_default_project(&self) -> Option<String> {
        if let Some(proj) = self
            .default_project
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(proj.to_ascii_uppercase());
        }
        if let Some(active_key) = self.active_issue_key()
            && let Some(proj) = project_key_from_issue_key(active_key)
        {
            return Some(proj);
        }
        self.list
            .issues
            .first()
            .and_then(|issue| project_key_from_issue_key(&issue.key))
    }

    /// Returns the best available [`Issue`] snapshot for `key` (Detail screen, issue cache, or list row).
    #[must_use]
    pub fn active_issue_snapshot(&self, key: &str) -> Option<Issue> {
        for screen in self.screens.iter().rev() {
            if let Screen::Detail(detail) = screen
                && detail.key == key
                && let Some(issue) = &detail.issue
            {
                return Some(issue.clone());
            }
        }
        if let Some(cached) = self.issue_cache.get(key) {
            return Some(cached.clone());
        }
        if let Some(issue) = self.board.issues.iter().find(|i| i.key == key) {
            return Some(issue.clone());
        }
        self.list.issues.iter().find(|i| i.key == key).cloned()
    }

    /// Opens the comment composer overlay for the active issue (`c`).
    ///
    /// When triggered on a Detail screen, switches to the Comments tab so the Comments Timeline
    /// stays visible above the composer panel.
    pub fn open_comment_composer(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        let key = match self.screens.last_mut() {
            Some(Screen::Detail(detail)) => {
                detail.tab = DetailTab::Comments;
                effects.extend(maybe_load_comments_on_tab_open(detail));
                detail.key.clone()
            }
            Some(Screen::List) => match self.list.selected_issue() {
                Some(issue) => issue.key.clone(),
                None => {
                    self.toast = Some(Toast {
                        message: "No issue selected to comment on.".to_string(),
                        level: ToastLevel::Info,
                    });
                    return Vec::new();
                }
            },
            Some(Screen::Board) => match self.board.selected_issue() {
                Some(issue) => issue.key.clone(),
                None => {
                    self.set_toast(Toast {
                        message: "No card selected to comment on.".to_string(),
                        level: ToastLevel::Info,
                    });
                    return Vec::new();
                }
            },
            Some(Screen::ImageViewer(_)) | None => return Vec::new(),
        };

        self.next_composer_seq = self.next_composer_seq.saturating_add(1);
        let seq = self.next_composer_seq;
        self.overlay = Some(Overlay::Composer(Box::new(ComposerOverlay::new_comment(
            seq,
            key,
            self.deployment,
        ))));
        effects
    }

    /// Opens the attachment upload modal (`u` on Attachments tab / `:upload [path]`).
    ///
    /// When `initial_path` resolves directly to an existing local regular file, starts uploading
    /// immediately with a progress toast; otherwise opens the path completion modal pre-filled.
    pub fn open_upload_modal(&mut self, initial_path: Option<String>) -> Vec<Effect> {
        let Some(key) = self.active_issue_key().map(ToString::to_string) else {
            self.set_toast(Toast {
                message: "No issue selected to upload an attachment.".to_string(),
                level: ToastLevel::Info,
            });
            return Vec::new();
        };

        let prefill = initial_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        if let Some(raw_path) = &prefill {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            if let Some(resolved) = resolve_local_path(raw_path, &cwd)
                && let Ok(meta) = std::fs::metadata(&resolved)
                && meta.is_file()
            {
                let filename = resolved
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("attachment")
                    .to_string();
                return begin_attachment_upload(
                    self,
                    key,
                    resolved,
                    filename,
                    meta.len(),
                    UploadSource::AttachmentTab,
                );
            }
        }

        self.next_upload_seq = self.next_upload_seq.saturating_add(1);
        let seq = self.next_upload_seq;
        self.overlay = Some(Overlay::UploadAttachment(Box::new(
            UploadAttachmentOverlay::new(seq, key, prefill.unwrap_or_default()),
        )));
        Vec::new()
    }

    /// Opens the composer to edit the current user's latest comment on the Comments tab (`e`),
    /// fetching the fresh raw comment from Jira first for lossless editing.
    pub fn open_edit_own_comment(&mut self) -> Vec<Effect> {
        let Some((key, comment)) = self.latest_own_comment_on_comments_tab() else {
            self.toast = Some(Toast {
                message: "No comment authored by you to edit on this issue.".to_string(),
                level: ToastLevel::Info,
            });
            return Vec::new();
        };

        self.next_composer_seq = self.next_composer_seq.saturating_add(1);
        let seq = self.next_composer_seq;
        let comment_id = comment.id;
        self.overlay = Some(Overlay::Composer(Box::new(
            ComposerOverlay::loading_edit_comment(
                seq,
                key.clone(),
                self.deployment,
                comment_id.clone(),
            ),
        )));
        vec![Effect::FetchComment {
            seq,
            key,
            comment_id,
        }]
    }

    /// Opens a confirmation dialog to delete the current user's latest comment on the Comments tab (`d`).
    pub fn open_delete_own_comment(&mut self) -> Vec<Effect> {
        let Some((key, comment)) = self.latest_own_comment_on_comments_tab() else {
            self.toast = Some(Toast {
                message: "No comment authored by you to delete on this issue.".to_string(),
                level: ToastLevel::Info,
            });
            return Vec::new();
        };

        self.overlay = Some(Overlay::Confirm(ConfirmOverlay {
            title: "Delete Comment?".to_string(),
            message: format!("Permanently delete your latest comment on {key}?"),
            confirm_label: "Delete".to_string(),
            action: ConfirmAction::DeleteComment {
                issue_key: key,
                comment_id: comment.id,
            },
        }));
        Vec::new()
    }

    fn latest_own_comment_on_comments_tab(&self) -> Option<(String, Comment)> {
        let me = self.current_user.as_ref()?;
        let Screen::Detail(detail) = self.active_screen() else {
            return None;
        };
        if detail.tab != DetailTab::Comments {
            return None;
        }
        let comment = detail
            .effective_comments()
            .iter()
            .rev()
            .find(|c| {
                c.author.as_ref().is_some_and(|a| {
                    (!me.id.is_empty() && a.id == me.id)
                        || (me.id.is_empty()
                            && !me.display_name.is_empty()
                            && a.display_name == me.display_name)
                })
            })
            .cloned()?;
        Some((detail.key.clone(), comment))
    }

    fn active_issue_metadata(&self) -> Option<(String, String, String, StatusCategory)> {
        match self.active_screen() {
            Screen::Detail(detail) => {
                if let Some(issue) = &detail.issue {
                    Some((
                        issue.key.clone(),
                        issue.summary.clone(),
                        issue.status.clone(),
                        issue.status_category,
                    ))
                } else {
                    Some((
                        detail.key.clone(),
                        String::new(),
                        String::new(),
                        StatusCategory::Unknown,
                    ))
                }
            }
            Screen::List => self.list.selected_issue().map(|issue| {
                let effective = self.issue_cache.get(&issue.key).unwrap_or(issue);
                (
                    effective.key.clone(),
                    effective.summary.clone(),
                    effective.status.clone(),
                    effective.status_category,
                )
            }),
            Screen::Board => self.board.selected_issue().map(|issue| {
                let effective = self.issue_cache.get(&issue.key).unwrap_or(issue);
                (
                    effective.key.clone(),
                    effective.summary.clone(),
                    effective.status.clone(),
                    effective.status_category,
                )
            }),
            Screen::ImageViewer(_) => None,
        }
    }

    /// Opens the Kanban / Scrum board screen (`B`, `:board [pick|<id>|<query>]`).
    ///
    /// Uses the already-loaded board or `default_board_id` from `config.toml` when present;
    /// otherwise opens the fuzzy Agile board picker modal.
    pub fn open_board(&mut self, arg: Option<String>) -> Vec<Effect> {
        let trimmed = arg.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if let Some(raw) = trimmed {
            if matches!(
                raw.to_ascii_lowercase().as_str(),
                "pick" | "list" | "select" | "switch"
            ) {
                return self.open_board_picker(String::new());
            }
            if let Ok(board_id) = raw.parse::<u64>() {
                return self.activate_board(board_id, None);
            }
            return self.open_board_picker(raw.to_string());
        }

        if let Some(board_id) = self.board.board_id {
            self.ensure_board_screen_active();
            if self.board.has_loaded_config() {
                self.board
                    .ensure_focused_column_visible(self.terminal_size.0);
                return Vec::new();
            }
            return self.activate_board(board_id, None);
        }

        if let Some(default_id) = self.default_board_id {
            return self.activate_board(default_id, None);
        }

        self.open_board_picker(String::new())
    }

    /// Opens the fuzzy Agile board picker modal (`b` on Board or when `board_id` is absent).
    pub fn open_board_picker(&mut self, initial_query: String) -> Vec<Effect> {
        self.next_board_picker_seq = self.next_board_picker_seq.saturating_add(1);
        let seq = self.next_board_picker_seq;
        self.overlay = Some(Overlay::BoardPicker(Box::new(BoardPickerOverlay::loading(
            seq,
            initial_query,
        ))));
        vec![Effect::FetchBoards {
            seq,
            project_key: self.default_project.clone(),
        }]
    }

    /// Opens the multi-select workflow status filter picker (`s` / `:status`) or applies a single
    /// fuzzy-matched status when `pending_match` is `Some` (`:status <name>`).
    pub fn open_status_picker(&mut self, pending_match: Option<String>) -> Vec<Effect> {
        self.screens.truncate(1);
        self.list.input_mode = ListInputMode::Normal;
        let clean_match = pending_match
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        if let Some(statuses) = self.cached_statuses.clone() {
            if let Some(query) = clean_match {
                return self.apply_single_status_fuzzy_match(&statuses, &query, false);
            }
            self.next_status_picker_seq = self.next_status_picker_seq.saturating_add(1);
            let seq = self.next_status_picker_seq;
            self.overlay = Some(Overlay::StatusPicker(Box::new(StatusPickerOverlay::ready(
                seq,
                self.default_project.clone(),
                statuses,
                &self.list.status_filter,
                None,
            ))));
            return Vec::new();
        }

        if self.offline.is_offline {
            let fallback = collect_statuses_from_issues(&self.list.issues);
            if let Some(query) = clean_match {
                if !fallback.is_empty() {
                    return self.apply_single_status_fuzzy_match(&fallback, &query, true);
                }
                self.set_toast(Toast {
                    message: "Offline and no loaded issues have statuses to match.".to_string(),
                    level: ToastLevel::Error,
                });
                return Vec::new();
            }
            self.next_status_picker_seq = self.next_status_picker_seq.saturating_add(1);
            let seq = self.next_status_picker_seq;
            if !fallback.is_empty() {
                self.overlay = Some(Overlay::StatusPicker(Box::new(StatusPickerOverlay::ready(
                    seq,
                    self.default_project.clone(),
                    fallback,
                    &self.list.status_filter,
                    Some("Offline · showing loaded-issue statuses · Ctrl+R retry".to_string()),
                ))));
            } else {
                let mut overlay =
                    StatusPickerOverlay::loading(seq, self.default_project.clone(), None);
                overlay.step = StatusPickerStep::LoadError(
                    "Offline — cannot reach Jira and no issues are loaded.".to_string(),
                );
                self.overlay = Some(Overlay::StatusPicker(Box::new(overlay)));
            }
            return Vec::new();
        }

        self.next_status_picker_seq = self.next_status_picker_seq.saturating_add(1);
        let seq = self.next_status_picker_seq;
        let project_key = self.default_project.clone();
        self.overlay = Some(Overlay::StatusPicker(Box::new(
            StatusPickerOverlay::loading(seq, project_key.clone(), clean_match),
        )));
        vec![Effect::FetchStatuses { seq, project_key }]
    }

    /// Replaces the session workflow status filter and triggers a server-side search.
    pub fn apply_status_filter(&mut self, statuses: Vec<String>) -> Vec<Effect> {
        self.list.status_filter = statuses;
        self.list.fuzzy_query.clear();
        self.list.rejected_jql_draft = None;
        self.list.pending_jql_raw = None;
        self.list.pending_jql_rollback = None;
        self.apply_cached_search_for_active_jql();
        vec![start_fresh_search(&mut self.list)]
    }

    /// Clears the active session workflow status filter and reloads the unfiltered base query.
    pub fn clear_status_filter(&mut self) -> Vec<Effect> {
        if !self.list.has_status_filter() {
            self.set_toast(Toast {
                message: "No status filter is active.".to_string(),
                level: ToastLevel::Info,
            });
            return Vec::new();
        }
        self.screens.truncate(1);
        self.list.input_mode = ListInputMode::Normal;
        self.set_toast(Toast {
            message: "Cleared status filter.".to_string(),
            level: ToastLevel::Info,
        });
        self.apply_status_filter(Vec::new())
    }

    fn apply_single_status_fuzzy_match(
        &mut self,
        statuses: &[WorkflowStatus],
        query: &str,
        from_fallback: bool,
    ) -> Vec<Effect> {
        if let Some(idx) = resolve_status_fuzzy_match(statuses, query) {
            let name = statuses[idx].name.clone();
            let message = if from_fallback {
                format!("Filtered by status: {name} (from loaded issues)")
            } else {
                format!("Filtered by status: {name}")
            };
            self.set_toast(Toast {
                message,
                level: ToastLevel::Info,
            });
            self.apply_status_filter(vec![name])
        } else {
            self.set_toast(Toast {
                message: format!("No status matched \"{query}\"."),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
    }

    /// Resolves the best known [`StatusCategory`] for a status name (for chip colouring).
    #[must_use]
    pub fn resolve_status_category(&self, status_name: &str) -> StatusCategory {
        if let Some(statuses) = &self.cached_statuses
            && let Some(found) = statuses
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(status_name))
        {
            return found.category;
        }
        if let Some(found) = self
            .list
            .issues
            .iter()
            .find(|i| i.status.eq_ignore_ascii_case(status_name))
        {
            return found.status_category;
        }
        StatusCategory::from_jira(None, status_name)
    }

    /// Opens the rich-text link picker modal (`f` on Detail / `:link`) for URLs in the active
    /// issue's description and loaded comments.
    ///
    /// Always shows the picker when at least one link exists (including when there is exactly one),
    /// and displays an informational toast when no links are present.
    pub fn open_link_picker(&mut self) -> Vec<Effect> {
        let base_url = (!self.base_url.is_empty()).then_some(self.base_url.as_str());
        let extracted = match self.active_screen() {
            Screen::Detail(detail) => {
                let key = detail.key.clone();
                let summary = detail
                    .issue
                    .as_ref()
                    .map(|i| i.summary.clone())
                    .unwrap_or_default();
                let links = extract_issue_links(
                    detail.issue.as_ref().map(|i| &i.description),
                    detail.effective_comments(),
                    base_url,
                );
                Some((key, summary, links))
            }
            Screen::List | Screen::Board | Screen::ImageViewer(_) => {
                if let Some(key) = self.active_issue_key().map(ToString::to_string)
                    && let Some(cached) = self.issue_cache.get(&key)
                {
                    let comments = self
                        .cached_comments
                        .get(&key)
                        .map(|c| c.comments.as_slice())
                        .unwrap_or(&cached.comments);
                    let links = extract_issue_links(Some(&cached.description), comments, base_url);
                    Some((key, cached.summary.clone(), links))
                } else {
                    None
                }
            }
        };

        let Some((key, summary, links)) = extracted else {
            self.set_toast(Toast {
                message: "Open an issue detail screen (Enter) to view links.".to_string(),
                level: ToastLevel::Info,
            });
            return Vec::new();
        };

        if links.is_empty() {
            self.set_toast(Toast {
                message: format!("No links found in {key}."),
                level: ToastLevel::Info,
            });
            return Vec::new();
        }

        self.overlay = Some(Overlay::LinkPicker(Box::new(LinkPickerOverlay::new(
            key, summary, links,
        ))));
        Vec::new()
    }

    /// Refreshes an open [`Overlay::LinkPicker`] for `key` when the issue or comments finish loading,
    /// preserving the currently selected URL so selection never jumps.
    pub fn sync_link_picker_if_open(&mut self, key: &str) {
        if !matches!(self.overlay, Some(Overlay::LinkPicker(ref lp)) if lp.issue_key == key) {
            return;
        }
        let base_url = (!self.base_url.is_empty()).then_some(self.base_url.as_str());
        let refreshed = self
            .screens
            .iter()
            .rev()
            .find_map(|screen| match screen {
                Screen::Detail(detail) if detail.key == key => {
                    let summary = detail
                        .issue
                        .as_ref()
                        .map(|i| i.summary.clone())
                        .unwrap_or_default();
                    let links = extract_issue_links(
                        detail.issue.as_ref().map(|i| &i.description),
                        detail.effective_comments(),
                        base_url,
                    );
                    Some((summary, links))
                }
                _ => None,
            })
            .or_else(|| {
                let cached = self.issue_cache.get(key)?;
                let comments = self
                    .cached_comments
                    .get(key)
                    .map(|c| c.comments.as_slice())
                    .unwrap_or(&cached.comments);
                let links = extract_issue_links(Some(&cached.description), comments, base_url);
                Some((cached.summary.clone(), links))
            });

        if let (Some((summary, links)), Some(Overlay::LinkPicker(lp))) =
            (refreshed, self.overlay.as_mut())
        {
            if !summary.is_empty() {
                lp.issue_summary = summary;
            }
            lp.refresh_links(links);
        }
    }

    /// Switches to `Screen::Board` and begins loading `board_id` configuration, sprint, and issues.
    pub fn activate_board(&mut self, board_id: u64, board_meta: Option<&Board>) -> Vec<Effect> {
        self.ensure_board_screen_active();
        let seq = self.board.begin_load(board_id, board_meta);
        vec![Effect::FetchBoardConfig { seq, board_id }]
    }

    /// Ensures `Screen::Board` is the active screen directly above the root `Screen::List`.
    fn ensure_board_screen_active(&mut self) {
        self.screens.truncate(1);
        self.screens.push(Screen::Board);
        self.board.filter_input_active = false;
    }

    /// Returns from the Kanban board back to the issue list screen (`v`).
    pub fn switch_to_list(&mut self) {
        self.board.filter_input_active = false;
        self.screens.truncate(1);
    }

    /// Initiates a Kanban card move left (`delta = -1`, `H`) or right (`delta = 1`, `L`)
    /// by resolving a workflow transition into a status of the adjacent target column.
    pub fn move_board_card(&mut self, delta: isize) -> Vec<Effect> {
        let Some(issue) = self.board.selected_issue().cloned() else {
            self.set_toast(Toast {
                message: "No card selected to move.".to_string(),
                level: ToastLevel::Info,
            });
            return Vec::new();
        };
        let Some((_, target_col)) = self.board.adjacent_column(delta) else {
            let edge = if delta < 0 { "first" } else { "last" };
            self.set_toast(Toast {
                message: format!("{} is already in the {edge} column.", issue.key),
                level: ToastLevel::Info,
            });
            return Vec::new();
        };

        let target_col = target_col.clone();
        self.next_transition_seq = self.next_transition_seq.saturating_add(1);
        let seq = self.next_transition_seq;
        self.overlay = Some(Overlay::Transition(Box::new(
            TransitionOverlay::loading_for_board_move(
                seq,
                issue.key.clone(),
                issue.summary,
                issue.status,
                issue.status_category,
                target_col,
            ),
        )));
        vec![Effect::FetchTransitions {
            seq,
            key: issue.key,
        }]
    }

    /// Produces initial startup effects (`myself` + default filter search) and surfaces one-time startup hints.
    pub fn startup_effects(&mut self) -> Vec<Effect> {
        if !self.startup_warnings.is_empty() {
            let count = self.startup_warnings.len();
            let first = &self.startup_warnings[0];
            let msg = if count == 1 {
                format!("Config warning: {first}")
            } else {
                format!("Config warnings ({count}): {first} (see log file for all)")
            };
            self.set_toast(Toast {
                message: msg,
                level: ToastLevel::Error,
            });
        } else if let Some(hint) = self.media.take_tmux_fallback_hint() {
            self.set_toast(Toast {
                message: hint,
                level: ToastLevel::Info,
            });
        }
        let search_effect = start_fresh_search(&mut self.list);
        vec![Effect::FetchMyself, search_effect]
    }

    /// Executes a parsed [`PaletteCommand`] from any screen and returns follow-up [`Effect`]s.
    pub fn execute_palette_command(&mut self, command: PaletteCommand) -> Vec<Effect> {
        match command {
            PaletteCommand::OpenIssue(key) => {
                // Pop an active ImageViewer so Esc returns cleanly to the underlying Detail/List.
                if matches!(self.active_screen(), Screen::ImageViewer(_)) && self.screens.len() > 1
                {
                    self.screens.pop();
                }
                let seed = self
                    .issue_cache
                    .get(&key)
                    .cloned()
                    .or_else(|| self.list.issues.iter().find(|i| i.key == key).cloned());
                push_detail_screen(self, key, seed)
            }
            PaletteCommand::Move(target_status) => self.open_transition_modal(target_status),
            PaletteCommand::EditField(target_field) => {
                self.open_edit_field_modal(target_field, None)
            }
            PaletteCommand::Comment => self.open_comment_composer(),
            PaletteCommand::Assign(target) => self.open_assign_modal(target),
            PaletteCommand::Priority(preset) => {
                self.open_edit_field_modal(Some("priority".to_string()), preset)
            }
            PaletteCommand::Label(preset) => {
                self.open_edit_field_modal(Some("labels".to_string()), preset)
            }
            PaletteCommand::NewIssue(hint) => self.open_create_issue_modal(hint),
            PaletteCommand::NewSubtask(hint) => self.open_create_subtask_modal(hint),
            PaletteCommand::Jql(Some(query)) => {
                self.screens.truncate(1);
                self.list.input_mode = ListInputMode::Normal;
                let rollback = PendingJqlRollback {
                    active_filter: self.list.active_filter,
                    active_jql: self.list.active_jql.clone(),
                    mine_filter_active: self.list.mine_filter_active,
                    previous_before_mine: self.list.previous_before_mine.clone(),
                };
                self.list.pending_jql_rollback = Some(rollback);
                self.list.pending_jql_raw = Some(query.clone());
                self.list.rejected_jql_draft = None;
                self.list.mine_filter_active = false;
                self.list.previous_before_mine = None;
                self.list.active_jql = query;
                self.list.active_filter = self
                    .list
                    .filters
                    .iter()
                    .position(|f| f.jql == self.list.active_jql);
                self.list.fuzzy_query.clear();
                self.apply_cached_search_for_active_jql();
                vec![start_fresh_search(&mut self.list)]
            }
            PaletteCommand::Jql(None) => {
                self.screens.truncate(1);
                let initial = self
                    .list
                    .rejected_jql_draft
                    .clone()
                    .unwrap_or_else(|| self.list.active_jql.clone());
                self.list.jql_draft = TextInput::new(initial);
                self.list.input_mode = ListInputMode::JqlEdit;
                Vec::new()
            }
            PaletteCommand::Filter(Some(query)) => {
                let Some(idx) = resolve_saved_filter_index(&self.list.filters, &query) else {
                    self.set_toast(Toast {
                        message: format!("No saved filter matched \"{query}\"."),
                        level: ToastLevel::Error,
                    });
                    return Vec::new();
                };
                self.screens.truncate(1);
                self.list.input_mode = ListInputMode::Normal;
                self.list.mine_filter_active = false;
                self.list.previous_before_mine = None;
                self.list.rejected_jql_draft = None;
                self.list.pending_jql_raw = None;
                self.list.pending_jql_rollback = None;
                self.list.active_filter = Some(idx);
                self.list.active_jql = self.list.filters[idx].jql.clone();
                self.list.fuzzy_query.clear();
                self.apply_cached_search_for_active_jql();
                vec![start_fresh_search(&mut self.list)]
            }
            PaletteCommand::Filter(None) => {
                self.screens.truncate(1);
                let names: Vec<String> = self
                    .list
                    .filters
                    .iter()
                    .enumerate()
                    .take(9)
                    .map(|(i, f)| format!("{}:{}", i + 1, f.name))
                    .collect();
                self.set_toast(Toast {
                    message: format!("Saved filters: {} (use :filter <name>)", names.join("  ")),
                    level: ToastLevel::Info,
                });
                Vec::new()
            }
            PaletteCommand::ToggleMine => {
                self.screens.truncate(1);
                self.list.input_mode = ListInputMode::Normal;
                self.toggle_mine_filter()
            }
            PaletteCommand::StatusFilter(cmd) => match cmd {
                StatusFilterCmd::OpenPicker => self.open_status_picker(None),
                StatusFilterCmd::ApplyOne(name) => self.open_status_picker(Some(name)),
                StatusFilterCmd::Clear => self.clear_status_filter(),
            },
            PaletteCommand::OpenBrowser => {
                if let Some(key) = self.active_issue_key().map(ToString::to_string) {
                    let url = self.issue_url(&key);
                    vec![Effect::OpenBrowser { url, key }]
                } else {
                    self.set_toast(Toast {
                        message: "No active issue to open in browser.".to_string(),
                        level: ToastLevel::Info,
                    });
                    Vec::new()
                }
            }
            PaletteCommand::OpenLink => self.open_link_picker(),
            PaletteCommand::CopyKey => {
                if let Some(key) = self.active_issue_key().map(ToString::to_string) {
                    vec![Effect::CopyToClipboard {
                        label: "key",
                        text: key,
                    }]
                } else {
                    self.set_toast(Toast {
                        message: "No active issue key to copy.".to_string(),
                        level: ToastLevel::Info,
                    });
                    Vec::new()
                }
            }
            PaletteCommand::CopyUrl => {
                if let Some(key) = self.active_issue_key().map(ToString::to_string) {
                    let url = self.issue_url(&key);
                    vec![Effect::CopyToClipboard {
                        label: "URL",
                        text: url,
                    }]
                } else {
                    self.set_toast(Toast {
                        message: "No active issue URL to copy.".to_string(),
                        level: ToastLevel::Info,
                    });
                    Vec::new()
                }
            }
            PaletteCommand::OpenImageViewer => match self.active_screen() {
                Screen::Detail(_) => open_image_viewer_from_detail(self, None),
                Screen::ImageViewer(_) => Vec::new(),
                Screen::List | Screen::Board => {
                    if let Some(key) = self.active_issue_key().map(ToString::to_string)
                        && let Some(cached) = self.issue_cache.get(&key).cloned()
                        && let Some(viewer) = ImageViewerState::new(key, cached.attachments, None)
                    {
                        self.screens.push(Screen::ImageViewer(Box::new(viewer)));
                        return plan_visible_media_effects(self);
                    }
                    self.set_toast(Toast {
                        message: "Open an issue detail screen (Enter) to view attachments."
                            .to_string(),
                        level: ToastLevel::Info,
                    });
                    Vec::new()
                }
            },
            PaletteCommand::Upload(path) => self.open_upload_modal(path),
            PaletteCommand::SetTheme(choice) => {
                let next = choice.resolve(self.theme_kind);
                let changed = next != self.theme_kind;
                self.theme_kind = next;
                self.config.ui.theme = next.as_str().to_string();
                self.set_toast(Toast {
                    message: format!("Theme switched to {}.", next.as_str()),
                    level: ToastLevel::Info,
                });
                if changed && self.media.is_halfblocks() {
                    self.media.clear_all_encoded();
                    return plan_visible_media_effects(self);
                }
                Vec::new()
            }
            PaletteCommand::Panels(cmd) => match cmd {
                PanelsCmd::SetRatio(pct) => self.apply_panel_op(PanelOp::SetRatio(pct)),
                PanelsCmd::Reset => self.apply_panel_op(PanelOp::Reset),
                PanelsCmd::Toggle => self.apply_panel_op(PanelOp::Toggle),
            },
            PaletteCommand::Board(arg) => self.open_board(arg),
            PaletteCommand::SwitchProfile(None) => self.open_profile_picker(),
            PaletteCommand::SwitchProfile(Some(name)) => self.request_profile_switch(&name),
            PaletteCommand::Refresh => match self.active_screen() {
                Screen::List => vec![start_fresh_search(&mut self.list)],
                Screen::Board => {
                    if let Some(board_id) = self.board.board_id {
                        self.activate_board(board_id, None)
                    } else {
                        self.open_board_picker(String::new())
                    }
                }
                Screen::Detail(_) => apply_detail_action(self, Action::Refresh),
                Screen::ImageViewer(_) => plan_visible_media_effects(self),
            },
            PaletteCommand::Help => {
                self.open_help();
                Vec::new()
            }
            PaletteCommand::Quit => {
                self.should_quit = true;
                Vec::new()
            }
        }
    }
}

/// Messages fed into the pure [`update`] function.
#[derive(Debug, Clone)]
pub enum Msg {
    /// Terminal key press event.
    Key(KeyEvent),
    /// Terminal bracketed paste event (inserts at cursor in active text inputs, never triggers shortcuts).
    Paste(String),
    /// Terminal resize notification.
    Resize(u16, u16),
    /// Periodic wall-clock update for relative timestamps and toast auto-expiry.
    Tick {
        /// Current Unix timestamp in seconds.
        now_unix_secs: i64,
    },
    /// Lightweight animation frame tick emitted only while async loading work is in flight.
    SpinnerTick,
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
    /// Result of fetching a single full issue for a stacked detail screen.
    IssueLoaded {
        /// Sequence number matching `DetailState::seq`.
        seq: u64,
        /// Issue key requested.
        key: String,
        /// Loaded full issue or error string.
        result: Result<Issue, String>,
    },
    /// Result of fetching a page of comments for a detail screen.
    CommentsLoaded {
        /// Sequence number matching `DetailState::seq`.
        seq: u64,
        /// Issue key requested.
        key: String,
        /// Whether comments append to existing entries.
        append: bool,
        /// Loaded comment page or error string.
        result: Result<CommentPage, String>,
    },
    /// Result of background-fetching full details for the responsive List preview pane.
    PreviewLoaded {
        /// Issue key fetched.
        key: String,
        /// Loaded full issue or error string.
        result: Result<Issue, String>,
    },
    /// Result of downloading (or loading from disk cache) and decoding an image attachment.
    AttachmentDecoded {
        /// Jira attachment ID.
        attachment_id: String,
        /// Decoded image buffer + dimensions or error string.
        result: Result<DecodedImage, String>,
    },
    /// Result of off-thread `ratatui-image` protocol encoding for a specific viewport slot.
    ImageEncoded {
        /// Encoded slot target key.
        target: EncodeTarget,
        /// Encoded terminal protocol widget or error string.
        result: Result<EncodedImage, String>,
    },
    /// Result of fetching available workflow transitions for an issue.
    TransitionsLoaded {
        /// Sequence number matching `TransitionOverlay::seq`.
        seq: u64,
        /// Issue key requested.
        key: String,
        /// Loaded transitions or error string.
        result: Result<Vec<Transition>, String>,
    },
    /// Result of submitting a workflow transition to Jira.
    TransitionSubmitted {
        /// Sequence number matching `TransitionOverlay::seq`.
        seq: u64,
        /// Issue key transitioned.
        key: String,
        /// Name of the transition executed.
        transition_name: String,
        /// Target status name.
        to_status: String,
        /// Ok on HTTP 204/2xx or structured field/general server errors.
        result: Result<(), FormSubmitError>,
    },
    /// Result of fetching editable field metadata (`/editmeta`) for an issue.
    EditMetaLoaded {
        /// Sequence number matching `EditFieldOverlay::seq`.
        seq: u64,
        /// Issue key requested.
        key: String,
        /// Loaded editable fields or error string.
        result: Result<Vec<FieldMeta>, String>,
    },
    /// Result of fetching the current raw JSON value for a single field before opening its editor.
    IssueFieldLoaded {
        /// Sequence number matching `EditFieldOverlay::seq`.
        seq: u64,
        /// Issue key requested.
        key: String,
        /// Jira field key requested (e.g. `"description"`, `"duedate"`, `"customfield_10010"`).
        field_key: String,
        /// Raw JSON field value (`Value::Null` when unset) or error string.
        result: Result<serde_json::Value, String>,
    },
    /// Result of fetching a fresh single comment before starting a lossless comment edit.
    CommentLoaded {
        /// Sequence number matching `ComposerOverlay::seq`.
        seq: u64,
        /// Issue key owning the comment.
        key: String,
        /// Jira comment ID requested.
        comment_id: String,
        /// Loaded comment (with `raw_body`) or error string.
        result: Result<Comment, String>,
    },
    /// Result of re-fetching the server's description right before saving to detect conflicts.
    DescriptionCheckedBeforeSave {
        /// Sequence number matching `ComposerOverlay::seq`.
        seq: u64,
        /// Issue key checked.
        key: String,
        /// Current raw JSON description on Jira (`Value::Null` when unset) or error string.
        result: Result<serde_json::Value, String>,
    },
    /// Result of re-fetching the server's comment right before saving to detect conflicts.
    CommentCheckedBeforeSave {
        /// Sequence number matching `ComposerOverlay::seq`.
        seq: u64,
        /// Issue key owning the comment.
        key: String,
        /// Jira comment ID checked.
        comment_id: String,
        /// Current comment on Jira (with `raw_body`) or error string.
        result: Result<Comment, String>,
    },
    /// Result of applying field edits (`PUT /issue/{key}`) on Jira.
    IssueEdited {
        /// Sequence number matching `EditFieldOverlay::seq` (or `App::next_edit_seq` for quick edits).
        seq: u64,
        /// Issue key edited.
        key: String,
        /// Human-readable field label shown in toast feedback.
        field_label: String,
        /// Ok on HTTP 204/2xx or structured field/general server errors.
        result: Result<(), FormSubmitError>,
    },
    /// Result of listing creatable issue types for a project (`createmeta/{project}/issuetypes`).
    CreateIssueTypesLoaded {
        /// Sequence number matching `CreateIssueOverlay::seq`.
        seq: u64,
        /// Target Jira project key.
        project: String,
        /// Loaded creatable issue types or error string.
        result: Result<Vec<IssueTypeMeta>, String>,
    },
    /// Result of loading create field metadata (`createmeta/{project}/issuetypes/{id}`).
    CreateMetaLoaded {
        /// Sequence number matching `CreateIssueOverlay::seq`.
        seq: u64,
        /// Target Jira project key.
        project: String,
        /// Selected issue type ID.
        issue_type_id: String,
        /// Loaded create fields or error string.
        result: Result<Vec<FieldMeta>, String>,
    },
    /// Result of creating a new issue or sub-task (`POST /issue`).
    IssueCreated {
        /// Sequence number matching `CreateIssueOverlay::seq`.
        seq: u64,
        /// Target Jira project key.
        project: String,
        /// Display name of the created issue type.
        issue_type_name: String,
        /// Summary text submitted when creating the issue.
        summary: String,
        /// Parent issue key when creating a sub-task.
        parent_key: Option<String>,
        /// Created issue stub (`key`, `id`) or structured Jira field validation errors.
        result: Result<Issue, FormSubmitError>,
    },
    /// Result of searching assignable users for a form user-picker field or `@` mention popup.
    AssignableUsersLoaded {
        /// Jira field key owning the picker (or [`MENTION_SEARCH_FIELD_KEY`] for the composer).
        field_key: String,
        /// Monotonic per-field search sequence number.
        seq: u64,
        /// Matching assignable users or error string.
        result: Result<Vec<User>, String>,
    },
    /// Result of posting or updating a comment on Jira.
    CommentSubmitted {
        /// Sequence number matching `ComposerOverlay::seq`.
        seq: u64,
        /// Target issue key.
        key: String,
        /// `true` when updating an existing comment, `false` when adding a new one.
        is_edit: bool,
        /// Created/updated comment or error string.
        result: Result<Comment, String>,
    },
    /// Result of deleting a comment on Jira.
    CommentDeleted {
        /// Issue key owning the comment.
        key: String,
        /// Deleted Jira comment ID.
        comment_id: String,
        /// Ok on HTTP 204/2xx or error string.
        result: Result<(), String>,
    },
    /// Result of launching `$VISUAL`/`$EDITOR` on a temp `.md` file from the composer.
    ExternalEditorFinished {
        /// Sequence number matching `ComposerOverlay::seq`.
        seq: u64,
        /// Updated Markdown text read from the temp file, or an error string.
        result: Result<String, String>,
    },
    /// Result of inspecting the OS clipboard after pressing `Ctrl+V` inside the composer.
    ComposerClipboardRead {
        /// Sequence number matching `ComposerOverlay::seq`.
        seq: u64,
        /// Issue key (or project key for description composer) owning the composer.
        issue_key: String,
        /// Extracted clipboard image (saved as temp PNG) or text, or an error string.
        result: Result<ClipboardPayload, String>,
    },
    /// Result of uploading a local attachment file to Jira (`POST /issue/{key}/attachments`).
    AttachmentUploaded {
        /// Monotonic upload sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
        /// Uploaded filename for toast feedback on failure.
        filename: String,
        /// Origin of the upload (Attachments tab vs Composer `Ctrl+V` image paste).
        source: UploadSource,
        /// Created Jira attachment metadata or error string.
        result: Result<Attachment, String>,
    },
    /// Result of listing Jira Agile boards (`GET /rest/agile/1.0/board`).
    BoardsLoaded {
        /// Sequence number matching `BoardPickerOverlay::seq`.
        seq: u64,
        /// Loaded Agile boards page or error string.
        result: Result<BoardPage, String>,
    },
    /// Result of listing workflow statuses (`/project/{key}/statuses` or `/status`).
    StatusesLoaded {
        /// Sequence number matching `StatusPickerOverlay::seq`.
        seq: u64,
        /// Loaded deduplicated workflow statuses or error string.
        result: Result<Vec<WorkflowStatus>, String>,
    },
    /// Result of fetching Agile board column configuration (`GET /rest/agile/1.0/board/{id}/configuration`).
    BoardConfigLoaded {
        /// Sequence number matching `BoardState::seq`.
        seq: u64,
        /// Requested board ID.
        board_id: u64,
        /// Loaded board configuration or error string.
        result: Result<BoardConfig, String>,
    },
    /// Result of fetching the active sprint for a Scrum board (`GET /rest/agile/1.0/board/{id}/sprint?state=active`).
    BoardActiveSprintLoaded {
        /// Sequence number matching `BoardState::seq`.
        seq: u64,
        /// Requested board ID.
        board_id: u64,
        /// Active sprint (`None` for Kanban or sprintless Scrum boards) or error string.
        result: Result<Option<Sprint>, String>,
    },
    /// Result of fetching a page of board or active-sprint issues.
    BoardIssuesLoaded {
        /// Sequence number matching `BoardState::seq`.
        seq: u64,
        /// Requested board ID.
        board_id: u64,
        /// `true` when appending a subsequent page; `false` when replacing page 1.
        append: bool,
        /// Loaded issues page or error string.
        result: Result<SearchPage, String>,
    },
    /// Async message tagged with the profile generation that originated it (dropped if stale).
    ForProfile {
        /// Profile generation (`App::profile_gen`) active when the effect was spawned.
        profile_gen: u64,
        /// Inner message produced by the async task.
        msg: Box<Msg>,
    },
    /// Committed profile switch prepared by the runtime (new backend, cache, and hydration ready).
    ProfileSwitchCommitted {
        /// Sequence number matching the in-flight switch request.
        seq: u64,
        /// Newly activated profile name.
        profile_name: String,
        /// Newly activated profile configuration.
        profile: Box<ProfileConfig>,
        /// Resolved Jira deployment flavour.
        deployment: DeploymentType,
        /// Optional offline fallback reason if `serverInfo` failed with cached deployment.
        offline_reason: Option<String>,
        /// Hydrated SQLite cache data for the new profile.
        hydration: Box<CacheHydration>,
        /// Whether persistent SQLite cache is active for the new profile.
        cache_enabled: bool,
    },
    /// Failed attempt to switch profiles (missing token, bad token command, or connection error).
    ProfileSwitchFailed {
        /// Sequence number matching the in-flight switch request.
        seq: u64,
        /// Profile name that failed to activate.
        profile_name: String,
        /// Human-readable diagnostic error (never contains token values).
        error: String,
    },
    /// Result of updating `default_profile` in `config.toml`.
    ProfileDefaultSaved {
        /// Profile name written as `default_profile`.
        profile_name: String,
        /// Ok on success or human-readable error message.
        result: Result<(), String>,
    },
    /// Result of running "Test connection" inside the "Add profile" form.
    ProfileTestResult {
        /// Monotonic test sequence number matching `AddProfileFormState::test_seq`.
        seq: u64,
        /// Ok with human-readable connection summary or Err with diagnostic message.
        result: Result<String, String>,
    },
    /// Result of appending a newly created profile to `config.toml`.
    ProfileSaved {
        /// Monotonic save sequence number matching `AddProfileFormState::save_seq`.
        seq: u64,
        /// Name of the newly created profile.
        profile_name: String,
        /// Saved profile configuration.
        profile: Box<ProfileConfig>,
        /// Ok on success or human-readable error message.
        result: Result<(), String>,
    },
    /// Transient toast notification emitted by an external effect (browser / clipboard / files).
    ActionFeedback(Toast),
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
    /// Call `backend.issue(key)` for a stacked detail screen.
    FetchIssue {
        /// Monotonic detail sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
    },
    /// Call `backend.comments(key, cursor)` for a stacked detail screen.
    FetchComments {
        /// Monotonic detail sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
        /// Optional pagination cursor (`None` for page 1).
        cursor: Option<PageCursor>,
        /// Whether the result appends to existing comments.
        append: bool,
    },
    /// Call `backend.issue(key)` to populate the responsive List preview cache.
    FetchPreview {
        /// Target issue key.
        key: String,
    },
    /// Download (via LRU disk cache) and decode an image attachment on a blocking worker.
    LoadAttachmentImage {
        /// Attachment metadata including `id` and `content_url`.
        attachment: Attachment,
    },
    /// Encode a decoded image for a specific inline, thumbnail, or viewer viewport slot.
    EncodeImage {
        /// Slot target dimensions and mode.
        target: EncodeTarget,
    },
    /// Ensure an attachment is cached locally and open it with the OS default application.
    OpenAttachmentFile {
        /// Attachment to open.
        attachment: Attachment,
    },
    /// Ensure an attachment is fetched and save a copy into the user's Downloads directory.
    SaveAttachmentToDownloads {
        /// Attachment to save.
        attachment: Attachment,
    },
    /// Open an issue URL in the OS web browser.
    OpenBrowser {
        /// Target browse URL.
        url: String,
        /// Issue key for user-facing toast feedback.
        key: String,
    },
    /// Copy text to the OS clipboard via `arboard`.
    CopyToClipboard {
        /// Short label for toast feedback (`"key"` or `"URL"`).
        label: &'static str,
        /// Text placed into the clipboard.
        text: String,
    },
    /// Call `backend.transitions(key)` with `expand=transitions.fields`.
    FetchTransitions {
        /// Monotonic transition modal sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
    },
    /// Call `backend.transition(key, transition_id, fields, comment)`.
    SubmitTransition {
        /// Monotonic transition modal sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
        /// Jira transition ID.
        transition_id: String,
        /// Display name of the transition.
        transition_name: String,
        /// Target status display name.
        to_status: String,
        /// Serialized Jira `fields` JSON object.
        fields: serde_json::Value,
        /// Optional transition comment payload.
        comment: Option<ComposedBody>,
    },
    /// Call `backend.edit_meta(key)` to load editable issue fields.
    FetchEditMeta {
        /// Monotonic edit-field modal sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
    },
    /// Call `backend.issue_fields(key, &[field_key])` to prefill the chosen field before editing.
    FetchIssueField {
        /// Monotonic edit-field modal sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
        /// Jira field key to fetch (e.g. `"description"`, `"duedate"`, `"customfield_10010"`).
        field_key: String,
    },
    /// Call `backend.comment(key, comment_id)` to load the latest raw comment before editing.
    FetchComment {
        /// Monotonic composer sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
        /// Jira comment ID to fetch.
        comment_id: String,
    },
    /// Re-fetch `description` from Jira immediately before `PUT` to detect concurrent server edits.
    CheckDescriptionBeforeSave {
        /// Monotonic composer sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
    },
    /// Re-fetch a comment from Jira immediately before `PUT` to detect concurrent server edits.
    CheckCommentBeforeSave {
        /// Monotonic composer sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
        /// Jira comment ID to verify.
        comment_id: String,
    },
    /// Call `backend.edit(key, fields)` to update fields on an issue.
    EditIssue {
        /// Monotonic edit-field sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
        /// Human-readable label for toast feedback (e.g. `"Priority"`, `"Labels"`).
        field_label: String,
        /// Serialized Jira `fields` JSON object (wrapped in `{ "fields": ... }` by backend).
        fields: serde_json::Value,
    },
    /// Call `backend.create_issue_types(project)` to list creatable issue types.
    FetchCreateIssueTypes {
        /// Monotonic create-issue modal sequence number.
        seq: u64,
        /// Target Jira project key (e.g. `"PROJ"`).
        project: String,
    },
    /// Call `backend.create_meta(project, issue_type_id)` to load createmeta fields.
    FetchCreateMeta {
        /// Monotonic create-issue modal sequence number.
        seq: u64,
        /// Target Jira project key.
        project: String,
        /// Selected issue type ID.
        issue_type_id: String,
    },
    /// Call `backend.create(fields)` to create a new Jira issue or sub-task.
    CreateIssue {
        /// Monotonic create-issue modal sequence number.
        seq: u64,
        /// Target Jira project key.
        project: String,
        /// Display name of the issue type being created.
        issue_type_name: String,
        /// Submitted summary text for seeding the pushed Detail screen.
        summary: String,
        /// Optional parent issue key when creating a sub-task.
        parent_key: Option<String>,
        /// Serialized Jira `fields` JSON object (wrapped in `{ "fields": ... }` by backend).
        fields: serde_json::Value,
    },
    /// Call `backend.assignable_users(issue_key, query)` after optional debounce delay.
    SearchAssignableUsers {
        /// Jira field key owning the user picker (or [`MENTION_SEARCH_FIELD_KEY`]).
        field_key: String,
        /// Issue key used to scope assignable users.
        issue_key: String,
        /// User search query string.
        query: String,
        /// Monotonic per-field sequence number for stale-response and debounce cancellation.
        seq: u64,
        /// Debounce delay in milliseconds (`0` for immediate initial load).
        debounce_ms: u64,
    },
    /// Call `backend.add_comment(key, body)`.
    AddComment {
        /// Monotonic composer sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
        /// Composed ADF (Cloud) or Jira wiki markup (DC) comment body.
        body: ComposedBody,
    },
    /// Call `backend.update_comment(key, comment_id, body)`.
    UpdateComment {
        /// Monotonic composer sequence number.
        seq: u64,
        /// Target issue key.
        key: String,
        /// Jira comment ID to update.
        comment_id: String,
        /// Composed ADF (Cloud) or Jira wiki markup (DC) comment body.
        body: ComposedBody,
    },
    /// Call `backend.delete_comment(key, comment_id)`.
    DeleteComment {
        /// Target issue key.
        key: String,
        /// Jira comment ID to delete.
        comment_id: String,
    },
    /// Suspend the TUI, edit `initial_text` in `$VISUAL`/`$EDITOR` on a temp `.md` file, and restore.
    OpenExternalEditor {
        /// Monotonic composer sequence number.
        seq: u64,
        /// Issue key used in the temporary `.md` filename.
        issue_key: String,
        /// Current draft text written into the temp file before invoking the editor.
        initial_text: String,
    },
    /// Read the OS clipboard via `arboard` on a blocking worker for composer `Ctrl+V` paste.
    ReadClipboardForComposer {
        /// Sequence number matching `ComposerOverlay::seq`.
        seq: u64,
        /// Target issue key (or project key when creating a new issue).
        issue_key: String,
    },
    /// Upload a local file via multipart `POST /rest/api/{3|2}/issue/{key}/attachments`.
    UploadAttachment {
        /// Monotonic upload sequence number.
        seq: u64,
        /// Target Jira issue key.
        key: String,
        /// Local filesystem path to upload.
        path: PathBuf,
        /// Basename sent to Jira and shown in toast feedback.
        filename: String,
        /// Origin of the upload (Attachments tab vs Composer image paste).
        source: UploadSource,
    },
    /// Delete a temporary pasted PNG file (and its enclosing temp dir) when upload is skipped.
    CleanupTempFile {
        /// Path to the temporary PNG file to remove.
        path: PathBuf,
    },
    /// Call `backend.boards(project_key, None)` to populate the Agile board picker.
    FetchBoards {
        /// Monotonic board picker sequence number.
        seq: u64,
        /// Optional project key filter from the active profile.
        project_key: Option<String>,
    },
    /// Call `backend.statuses(project_key)` to populate the status filter picker.
    FetchStatuses {
        /// Monotonic status picker sequence number.
        seq: u64,
        /// Optional default project key (`/project/{key}/statuses` when set, else `/status`).
        project_key: Option<String>,
    },
    /// Call `backend.board_configuration(board_id)` to fetch columns and status mappings.
    FetchBoardConfig {
        /// Monotonic board load sequence number.
        seq: u64,
        /// Target Jira Agile board ID.
        board_id: u64,
    },
    /// Call `backend.board_active_sprint(board_id)` to discover the active Scrum sprint.
    FetchBoardActiveSprint {
        /// Monotonic board load sequence number.
        seq: u64,
        /// Target Jira Agile board ID.
        board_id: u64,
    },
    /// Call `backend.board_issues(board_id, DEFAULT_LIST_FIELDS, cursor)` for Kanban/sprintless boards.
    FetchBoardIssues {
        /// Monotonic board load sequence number.
        seq: u64,
        /// Target Jira Agile board ID.
        board_id: u64,
        /// Pagination cursor (`None` for page 1).
        cursor: Option<PageCursor>,
        /// Whether results append to existing board issues.
        append: bool,
    },
    /// Call `backend.sprint_issues(sprint_id, DEFAULT_LIST_FIELDS, cursor)` for active Scrum sprints.
    FetchSprintIssues {
        /// Monotonic board load sequence number.
        seq: u64,
        /// Owning Jira Agile board ID.
        board_id: u64,
        /// Active sprint ID.
        sprint_id: u64,
        /// Pagination cursor (`None` for page 1).
        cursor: Option<PageCursor>,
        /// Whether results append to existing board issues.
        append: bool,
    },
    /// Persist an updated [`LastSeenRecord`] to the local per-profile SQLite cache.
    PersistLastSeen(LastSeenRecord),
    /// Persist updated panel split ratios and right-panel visibility to the per-profile SQLite cache.
    PersistPanelLayout(PersistedPanelLayout),
    /// Resolve token, connect backend, open per-profile cache, and prepare a live profile switch.
    SwitchProfile {
        /// Monotonic sequence number for stale/cancelled switch discarding.
        seq: u64,
        /// Originating profile generation before the switch.
        from_gen: u64,
        /// Target profile name.
        profile_name: String,
        /// Target profile configuration.
        profile: Box<ProfileConfig>,
    },
    /// Update `default_profile` in `config.toml` using format-preserving atomic write with `.bak`.
    SetDefaultProfile {
        /// Path to the active `config.toml`.
        config_path: PathBuf,
        /// Target default profile name.
        profile_name: String,
    },
    /// Probe `serverInfo` and `myself` with resolved token for a candidate new profile.
    TestProfileConnection {
        /// Monotonic sequence number matching `AddProfileFormState::test_seq`.
        seq: u64,
        /// Candidate profile configuration.
        profile: Box<ProfileConfig>,
    },
    /// Append `[profiles.<profile_name>]` (with starter filters) to `config.toml` atomically.
    SaveNewProfile {
        /// Monotonic sequence number matching `AddProfileFormState::save_seq`.
        seq: u64,
        /// Path to the active `config.toml`.
        config_path: PathBuf,
        /// Unique new profile name.
        profile_name: String,
        /// Profile configuration to persist.
        profile: Box<ProfileConfig>,
    },
}

/// Pure TEA state transition: applies `msg` to `app` and returns async [`Effect`]s to run.
pub fn update(app: &mut App, msg: Msg) -> Vec<Effect> {
    match msg {
        Msg::ForProfile { profile_gen, msg } => {
            if profile_gen != app.profile_gen {
                tracing::debug!(
                    stale_gen = profile_gen,
                    active_gen = app.profile_gen,
                    "dropping stale async response from previous profile"
                );
                return Vec::new();
            }
            update(app, *msg)
        }
        Msg::ProfileSwitchCommitted {
            seq,
            profile_name,
            profile,
            deployment,
            offline_reason,
            hydration,
            cache_enabled,
        } => {
            if !app.accepts_profile_switch(seq) {
                return Vec::new();
            }
            app.apply_profile_switch(
                profile_name,
                &profile,
                deployment,
                offline_reason,
                *hydration,
                cache_enabled,
            )
        }
        Msg::ProfileSwitchFailed {
            seq,
            profile_name,
            error,
        } => {
            if !app.accepts_profile_switch(seq) {
                return Vec::new();
            }
            if let Some(Overlay::Profile(po)) = app.overlay.as_mut()
                && let ProfileOverlay::Picker(picker) = po.as_mut()
            {
                picker.connecting_to = None;
                picker.error = Some(format!("Cannot switch to {profile_name}: {error}"));
            }
            app.set_toast(Toast {
                message: format!("Switch to {profile_name} failed: {error}"),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
        Msg::ProfileDefaultSaved {
            profile_name,
            result,
        } => match result {
            Ok(()) => {
                app.config.default_profile = Some(profile_name.clone());
                if let Some(Overlay::Profile(po)) = app.overlay.as_mut()
                    && let ProfileOverlay::Picker(picker) = po.as_mut()
                {
                    picker.mark_default(&profile_name);
                    picker.error = None;
                }
                app.set_toast(Toast {
                    message: format!("Default profile set to {profile_name}."),
                    level: ToastLevel::Info,
                });
                Vec::new()
            }
            Err(err) => {
                if let Some(Overlay::Profile(po)) = app.overlay.as_mut()
                    && let ProfileOverlay::Picker(picker) = po.as_mut()
                {
                    picker.error = Some(format!("Failed to update default_profile: {err}"));
                }
                app.set_toast(Toast {
                    message: format!("Failed to save default profile: {err}"),
                    level: ToastLevel::Error,
                });
                Vec::new()
            }
        },
        Msg::ProfileTestResult { seq, result } => {
            if let Some(Overlay::Profile(po)) = app.overlay.as_mut()
                && let ProfileOverlay::AddForm(form) = po.as_mut()
                && form.test_seq == seq
            {
                form.test_status = match result {
                    Ok(summary) => ProfileTestStatus::Passed { summary },
                    Err(message) => ProfileTestStatus::Failed { message },
                };
            }
            Vec::new()
        }
        Msg::ProfileSaved {
            seq,
            profile_name,
            profile,
            result,
        } => {
            let matches_form = matches!(
                app.overlay.as_ref(),
                Some(Overlay::Profile(po))
                    if matches!(po.as_ref(), ProfileOverlay::AddForm(f) if f.save_seq == seq)
            );
            if !matches_form {
                return Vec::new();
            }
            match result {
                Ok(()) => {
                    app.config.profiles.insert(profile_name.clone(), *profile);
                    app.overlay = Some(Overlay::Confirm(ConfirmOverlay {
                        title: "Profile Saved".to_string(),
                        message: format!(
                            "Saved profile \"{profile_name}\" to config.toml. Switch to \"{profile_name}\" now?"
                        ),
                        confirm_label: "Switch".to_string(),
                        action: ConfirmAction::SwitchToNewProfile {
                            profile_name: profile_name.clone(),
                        },
                    }));
                    app.set_toast(Toast {
                        message: format!("Saved profile \"{profile_name}\"."),
                        level: ToastLevel::Info,
                    });
                    Vec::new()
                }
                Err(err) => {
                    if let Some(Overlay::Profile(po)) = app.overlay.as_mut()
                        && let ProfileOverlay::AddForm(form) = po.as_mut()
                    {
                        form.saving = false;
                        form.general_error = Some(err.clone());
                    }
                    app.set_toast(Toast {
                        message: format!("Failed to save profile: {err}"),
                        level: ToastLevel::Error,
                    });
                    Vec::new()
                }
            }
        }
        Msg::Quit => {
            app.should_quit = true;
            Vec::new()
        }
        Msg::Resize(w, h) => {
            let (old_w, old_h) =
                overview_pane_inner_size_with_panels(app.terminal_size, &app.panels);
            app.terminal_size = (w, h);
            app.board.ensure_focused_column_visible(w);
            let (new_w, new_h) =
                overview_pane_inner_size_with_panels(app.terminal_size, &app.panels);
            if old_w != new_w || old_h != new_h {
                app.remap_detail_overview_scrolls(old_w, old_h, new_w, new_h);
                if app.media.uses_native_graphics()
                    && matches!(
                        app.active_screen(),
                        Screen::Detail(_) | Screen::ImageViewer(_)
                    )
                {
                    app.media.clear_all_encoded();
                    app.needs_terminal_clear = true;
                } else if app.media.is_enabled() && matches!(app.active_screen(), Screen::Detail(_))
                {
                    app.media.clear_inline_protocols();
                }
            }
            let mut effects = maybe_fetch_preview(app);
            effects.extend(plan_visible_media_effects(app));
            effects
        }
        Msg::Tick { now_unix_secs } => {
            app.now_unix_secs = now_unix_secs;
            if let Some(expires_at) = app.toast_expires_at
                && now_unix_secs >= expires_at
            {
                app.clear_toast();
            }
            Vec::new()
        }
        Msg::SpinnerTick => {
            if app.is_loading() {
                app.spinner_tick = app.spinner_tick.wrapping_add(1);
            }
            Vec::new()
        }
        Msg::ActionFeedback(toast) => {
            app.set_toast(toast);
            Vec::new()
        }
        Msg::MyselfLoaded(result) => {
            match result {
                Ok(user) => {
                    app.mark_online();
                    app.current_user = Some(user);
                }
                Err(err) => {
                    if is_likely_network_error(&err) {
                        app.mark_offline(&err);
                    } else {
                        app.toast = Some(Toast {
                            message: format!("Could not load current user: {err}"),
                            level: ToastLevel::Error,
                        });
                    }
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
                    app.mark_online();
                    app.list.from_cache = false;
                    app.list.last_error = None;
                    app.list.rejected_jql_draft = None;
                    app.list.pending_jql_raw = None;
                    app.list.pending_jql_rollback = None;

                    // Keep cached full issues fresh when search reveals a newer updated timestamp.
                    for summary in &page.issues {
                        if let Some(existing) = app.issue_cache.get(&summary.key).cloned() {
                            let newer = is_timestamp_newer(
                                summary.updated.as_deref(),
                                existing.updated.as_deref(),
                            ) || existing.status != summary.status
                                || summary.comment_count > existing.comment_count;
                            if newer {
                                app.disk_cached_issue_keys.insert(summary.key.clone());
                            }
                            let merged = merge_summary_into_full(&existing, summary);
                            app.issue_cache.insert(summary.key.clone(), merged);
                        }
                    }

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
                    if !app.list.has_status_filter() {
                        if let Some(idx) = app.list.active_filter
                            && let Some(slot) = app.list.filter_counts.get_mut(idx)
                        {
                            *slot = Some(observed_count);
                        }
                        if normalize_jql_key(&app.list.active_jql)
                            == normalize_jql_key(&app.list.mine_filter_jql)
                        {
                            app.list.mine_filter_count = Some(observed_count);
                        }
                    }

                    let effective_jql = app.list.effective_jql();
                    let norm_jql = normalize_jql_key(&effective_jql);
                    app.cached_searches.insert(
                        norm_jql,
                        CachedSearchResult {
                            filter_name: if app.list.has_status_filter() {
                                None
                            } else {
                                app.list
                                    .active_filter
                                    .and_then(|idx| app.list.filters.get(idx))
                                    .map(|f| f.name.clone())
                                    .or_else(|| {
                                        app.list
                                            .mine_filter_active
                                            .then(|| MINE_FILTER_NAME.to_string())
                                    })
                            },
                            jql: effective_jql,
                            issues: app.list.issues.clone(),
                            total: app.list.total,
                            is_last: app.list.is_last,
                            cached_at: app.now_unix_secs,
                        },
                    );

                    app.list.recompute_fuzzy();
                    return maybe_fetch_preview(app);
                }
                Err(err) => {
                    app.list.last_error = Some(err.clone());
                    let is_net = is_likely_network_error(&err);
                    if let Some(rejected) = app.list.pending_jql_raw.take() {
                        app.list.rejected_jql_draft = Some(rejected.clone());
                        app.list.jql_draft = TextInput::new(rejected);
                        if !is_net && let Some(prev) = app.list.pending_jql_rollback.take() {
                            app.list.active_filter = prev.active_filter;
                            app.list.active_jql = prev.active_jql;
                            app.list.mine_filter_active = prev.mine_filter_active;
                            app.list.previous_before_mine = prev.previous_before_mine;
                        } else {
                            app.list.pending_jql_rollback = None;
                        }
                    }
                    if is_net {
                        app.mark_offline(&err);
                        if app.list.issues.is_empty() {
                            app.set_toast(Toast {
                                message: format!("Offline: {err}"),
                                level: ToastLevel::Error,
                            });
                        }
                    } else {
                        app.toast = Some(Toast {
                            message: format!("Search failed: {err}"),
                            level: ToastLevel::Error,
                        });
                    }
                }
            }
            Vec::new()
        }
        Msg::IssueLoaded { seq, key, result } => {
            match result {
                Ok(issue) => {
                    app.mark_online();
                    app.disk_cached_issue_keys.remove(&issue.key);
                    app.record_recent_issue(
                        &issue.key,
                        &issue.summary,
                        &issue.status,
                        issue.status_category,
                    );
                    app.issue_cache.insert(issue.key.clone(), issue.clone());
                    if !issue.comments.is_empty() {
                        app.cached_comments.insert(
                            issue.key.clone(),
                            CachedComments {
                                comments: issue.comments.clone(),
                                total: Some(issue.comment_count.max(issue.comments.len()) as u32),
                                cached_at: app.now_unix_secs,
                            },
                        );
                    }
                    let mut effective_comments = issue.comments.clone();
                    for screen in &mut app.screens {
                        if let Screen::Detail(detail) = screen
                            && detail.key == key
                            && detail.seq == seq
                        {
                            detail.apply_loaded_issue(issue.clone());
                            effective_comments = detail.effective_comments().to_vec();
                        }
                    }
                    let mut effects = Vec::new();
                    if let Some(persist) = app.record_issue_seen(&issue, &effective_comments) {
                        effects.push(persist);
                    }
                    app.sync_link_picker_if_open(&key);
                    effects.extend(plan_visible_media_effects(app));
                    return effects;
                }
                Err(err) => {
                    let is_net = is_likely_network_error(&err);
                    if is_net {
                        app.mark_offline(&err);
                    }
                    let mut showing_cached = false;
                    for screen in &mut app.screens {
                        if let Screen::Detail(detail) = screen
                            && detail.key == key
                            && detail.seq == seq
                        {
                            detail.loading = false;
                            detail.error = Some(err.clone());
                            if detail.issue.is_some() && detail.full_loaded {
                                showing_cached = true;
                            }
                        }
                    }
                    if !(is_net && showing_cached) {
                        app.toast = Some(Toast {
                            message: format!("Failed to load {key}: {err}"),
                            level: ToastLevel::Error,
                        });
                    }
                }
            }
            Vec::new()
        }
        Msg::CommentsLoaded {
            seq,
            key,
            append,
            result,
        } => {
            match result {
                Ok(page) => {
                    app.mark_online();
                    let mut latest_comments: Option<(Vec<Comment>, Option<u32>)> = None;
                    for screen in &mut app.screens {
                        if let Screen::Detail(detail) = screen
                            && detail.key == key
                            && detail.seq == seq
                        {
                            detail.comments_loading = false;
                            detail.comments_error = None;
                            if append {
                                detail.comments.extend(page.comments.clone());
                            } else {
                                detail.comments = page.comments.clone();
                            }
                            detail.comments_next = page.next.clone();
                            if page.total.is_some() {
                                detail.comments_total = page.total;
                            }
                            latest_comments =
                                Some((detail.comments.clone(), detail.comments_total));
                        }
                    }
                    let mut effects = Vec::new();
                    if let Some((all_comments, total)) = latest_comments {
                        app.cached_comments.insert(
                            key.clone(),
                            CachedComments {
                                comments: all_comments.clone(),
                                total,
                                cached_at: app.now_unix_secs,
                            },
                        );
                        if let Some(rec) = app.last_seen.get_mut(&key) {
                            rec.merge_comments(
                                &all_comments,
                                total.map(|t| t as usize),
                                app.now_unix_secs,
                            );
                            if app.cache_enabled {
                                effects.push(Effect::PersistLastSeen(rec.clone()));
                            }
                        }
                    }
                    app.sync_link_picker_if_open(&key);
                    effects.extend(plan_visible_media_effects(app));
                    return effects;
                }
                Err(err) => {
                    if is_likely_network_error(&err) {
                        app.mark_offline(&err);
                    }
                    for screen in &mut app.screens {
                        if let Screen::Detail(detail) = screen
                            && detail.key == key
                            && detail.seq == seq
                        {
                            detail.comments_loading = false;
                            detail.comments_error = Some(err.clone());
                        }
                    }
                    app.set_toast(Toast {
                        message: format!("Failed to load comments for {key}: {err}"),
                        level: ToastLevel::Error,
                    });
                }
            }
            Vec::new()
        }
        Msg::PreviewLoaded { key, result } => {
            if app.preview_loading_key.as_deref() == Some(key.as_str()) {
                app.preview_loading_key = None;
            }
            match result {
                Ok(issue) => {
                    app.mark_online();
                    app.disk_cached_issue_keys.remove(&issue.key);
                    if app
                        .preview_error
                        .as_ref()
                        .is_some_and(|(err_key, _)| err_key == &issue.key)
                    {
                        app.preview_error = None;
                    }
                    app.issue_cache.insert(issue.key.clone(), issue);
                }
                Err(err) => {
                    if is_likely_network_error(&err) {
                        app.mark_offline(&err);
                    }
                    app.preview_error = Some((key, err));
                }
            }
            Vec::new()
        }
        Msg::AttachmentDecoded {
            attachment_id,
            result,
        } => {
            match result {
                Ok(decoded) => {
                    app.media
                        .images
                        .insert(attachment_id, ImageLoadState::Ready(decoded));
                    return plan_visible_media_effects(app);
                }
                Err(err) => {
                    app.media
                        .images
                        .insert(attachment_id, ImageLoadState::Failed(err));
                }
            }
            Vec::new()
        }
        Msg::ImageEncoded { target, result } => {
            match result {
                Ok(encoded) => {
                    app.media.store_encoded(target, encoded);
                }
                Err(err) => {
                    let att_id = target.attachment_id().to_string();
                    app.media.in_flight_encodes.remove(&target);
                    tracing::warn!(attachment_id = %att_id, error = %err, "image protocol encoding failed");
                    app.media.images.insert(att_id, ImageLoadState::Failed(err));
                }
            }
            Vec::new()
        }
        Msg::TransitionsLoaded { seq, key, result } => {
            handle_transitions_loaded(app, seq, &key, result)
        }
        Msg::TransitionSubmitted {
            seq,
            key,
            transition_name,
            to_status,
            result,
        } => handle_transition_submitted(app, seq, &key, &transition_name, &to_status, result),
        Msg::EditMetaLoaded { seq, key, result } => handle_edit_meta_loaded(app, seq, &key, result),
        Msg::IssueFieldLoaded {
            seq,
            key,
            field_key,
            result,
        } => handle_issue_field_loaded(app, seq, &key, &field_key, result),
        Msg::CommentLoaded {
            seq,
            key,
            comment_id,
            result,
        } => handle_comment_loaded(app, seq, &key, &comment_id, result),
        Msg::DescriptionCheckedBeforeSave { seq, key, result } => {
            handle_description_checked_before_save(app, seq, &key, result)
        }
        Msg::CommentCheckedBeforeSave {
            seq,
            key,
            comment_id,
            result,
        } => handle_comment_checked_before_save(app, seq, &key, &comment_id, result),
        Msg::IssueEdited {
            seq,
            key,
            field_label,
            result,
        } => handle_issue_edited(app, seq, &key, &field_label, result),
        Msg::CreateIssueTypesLoaded {
            seq,
            project,
            result,
        } => handle_create_issue_types_loaded(app, seq, &project, result),
        Msg::CreateMetaLoaded {
            seq,
            project,
            issue_type_id,
            result,
        } => handle_create_meta_loaded(app, seq, &project, &issue_type_id, result),
        Msg::IssueCreated {
            seq,
            project,
            issue_type_name,
            summary,
            parent_key,
            result,
        } => handle_issue_created(
            app,
            seq,
            &project,
            &issue_type_name,
            &summary,
            parent_key,
            result,
        ),
        Msg::AssignableUsersLoaded {
            field_key,
            seq,
            result,
        } => {
            if field_key == MENTION_SEARCH_FIELD_KEY {
                if let Some(Overlay::Composer(composer)) = &mut app.overlay {
                    composer.apply_mention_results(seq, result);
                } else if let Some(Overlay::CreateIssue(ci)) = &mut app.overlay
                    && let CreateIssueStep::ComposeDescription { composer, .. } = &mut ci.step
                {
                    composer.apply_mention_results(seq, result);
                }
            } else if let Some(Overlay::Transition(tr)) = &mut app.overlay
                && let TransitionStep::Form { form, .. } = &mut tr.step
            {
                form.apply_user_search_results(&field_key, seq, result);
            } else if let Some(Overlay::EditField(ef)) = &mut app.overlay
                && let EditFieldStep::Form { form, .. } = &mut ef.step
            {
                form.apply_user_search_results(&field_key, seq, result);
            } else if let Some(Overlay::CreateIssue(ci)) = &mut app.overlay
                && let CreateIssueStep::Form { form, .. } = &mut ci.step
            {
                form.apply_user_search_results(&field_key, seq, result);
            }
            Vec::new()
        }
        Msg::CommentSubmitted {
            seq,
            key,
            is_edit,
            result,
        } => handle_comment_submitted(app, seq, &key, is_edit, result),
        Msg::CommentDeleted {
            key,
            comment_id,
            result,
        } => handle_comment_deleted(app, &key, &comment_id, result),
        Msg::ExternalEditorFinished { seq, result } => {
            handle_external_editor_finished(app, seq, result);
            Vec::new()
        }
        Msg::ComposerClipboardRead {
            seq,
            issue_key,
            result,
        } => handle_composer_clipboard_read(app, seq, issue_key, result),
        Msg::AttachmentUploaded {
            seq,
            key,
            filename,
            source,
            result,
        } => handle_attachment_uploaded(app, seq, &key, &filename, source, result),
        Msg::BoardsLoaded { seq, result } => handle_boards_loaded(app, seq, result),
        Msg::StatusesLoaded { seq, result } => handle_statuses_loaded(app, seq, result),
        Msg::BoardConfigLoaded {
            seq,
            board_id,
            result,
        } => handle_board_config_loaded(app, seq, board_id, result),
        Msg::BoardActiveSprintLoaded {
            seq,
            board_id,
            result,
        } => handle_board_active_sprint_loaded(app, seq, board_id, result),
        Msg::BoardIssuesLoaded {
            seq,
            board_id,
            append,
            result,
        } => handle_board_issues_loaded(app, seq, board_id, append, result),
        Msg::Key(key) => handle_key(app, key),
        Msg::Paste(text) => handle_paste(app, &text),
    }
}

fn handle_paste(app: &mut App, text: &str) -> Vec<Effect> {
    if text.is_empty() {
        return Vec::new();
    }

    if let Some(overlay) = app.overlay.as_mut() {
        let mut user_search: Option<(String, String, String, u64)> = None;
        match overlay {
            Overlay::Palette(palette) => {
                if palette.query.paste(text) {
                    palette.error = None;
                    palette.recompute_fuzzy();
                }
            }
            Overlay::Transition(tr) => match &mut tr.step {
                TransitionStep::PickTransition(picker) => {
                    if picker.query.paste(text) {
                        picker.recompute_fuzzy(&tr.transitions);
                    }
                }
                TransitionStep::Form { form, .. } => {
                    if let FormKeyOutcome::SearchUsers {
                        field_key,
                        query,
                        seq,
                    } = form.handle_paste(text)
                    {
                        user_search = Some((field_key, tr.issue_key.clone(), query, seq));
                    }
                }
                TransitionStep::Loading | TransitionStep::LoadError(_) => {}
            },
            Overlay::EditField(ef) => match &mut ef.step {
                EditFieldStep::PickField(picker) => {
                    if picker.query.paste(text) {
                        picker.recompute_fuzzy(&ef.fields);
                    }
                }
                EditFieldStep::Form { form, .. } => {
                    if let FormKeyOutcome::SearchUsers {
                        field_key,
                        query,
                        seq,
                    } = form.handle_paste(text)
                    {
                        user_search = Some((field_key, ef.issue_key.clone(), query, seq));
                    }
                }
                EditFieldStep::Loading
                | EditFieldStep::LoadError(_)
                | EditFieldStep::LoadingFieldValue { .. }
                | EditFieldStep::FieldLoadError { .. } => {}
            },
            Overlay::CreateIssue(ci) => {
                let project = ci.project.clone();
                match &mut ci.step {
                    CreateIssueStep::EnterProject {
                        project_input,
                        error,
                    } => {
                        if project_input.paste_filtered(text, |c| {
                            (c.is_ascii_alphanumeric() || c == '_').then(|| c.to_ascii_uppercase())
                        }) {
                            *error = None;
                        }
                    }
                    CreateIssueStep::PickIssueType(picker) => {
                        if picker.query.paste(text) {
                            picker.recompute_fuzzy();
                        }
                    }
                    CreateIssueStep::Form { form, .. } => {
                        if let FormKeyOutcome::SearchUsers {
                            field_key,
                            query,
                            seq,
                        } = form.handle_paste(text)
                        {
                            user_search = Some((field_key, project, query, seq));
                        }
                    }
                    CreateIssueStep::ComposeDescription { composer, .. } => {
                        composer.handle_paste(text);
                    }
                    CreateIssueStep::LoadingIssueTypes
                    | CreateIssueStep::LoadIssueTypesError(_)
                    | CreateIssueStep::LoadingFields { .. }
                    | CreateIssueStep::LoadFieldsError { .. } => {}
                }
            }
            Overlay::Composer(composer) => {
                composer.handle_paste(text);
            }
            Overlay::UploadAttachment(upload) => {
                upload.handle_paste(text);
            }
            Overlay::BoardPicker(bp) => {
                if let BoardPickerStep::Pick(picker) = &mut bp.step
                    && picker.query.paste(text)
                {
                    picker.recompute_fuzzy(&bp.boards);
                }
            }
            Overlay::LinkPicker(picker) => {
                if picker.query.paste(text) {
                    picker.recompute_fuzzy();
                }
            }
            Overlay::StatusPicker(sp) => {
                if let StatusPickerStep::Pick(picker) = &mut sp.step
                    && picker.query.paste(text)
                {
                    picker.recompute_fuzzy(&sp.statuses);
                }
            }
            Overlay::Profile(po) => match po.as_mut() {
                ProfileOverlay::Picker(picker) => {
                    picker.handle_paste(text);
                }
                ProfileOverlay::AddForm(form) => {
                    form.handle_paste(text);
                }
            },
            Overlay::Confirm(_) | Overlay::Help(_) => {}
        }

        if let Some((field_key, issue_key, query, seq)) = user_search {
            return vec![Effect::SearchAssignableUsers {
                field_key,
                issue_key,
                query,
                seq,
                debounce_ms: 300,
            }];
        }
        return Vec::new();
    }

    if matches!(app.active_screen(), Screen::List) {
        match app.list.input_mode {
            ListInputMode::JqlEdit => {
                app.list.jql_draft.paste(text);
            }
            ListInputMode::FuzzyFilter => {
                if app.list.fuzzy_query.paste(text) {
                    app.list.recompute_fuzzy_reset_selection();
                }
            }
            ListInputMode::Normal => {}
        }
        return Vec::new();
    }

    if matches!(app.active_screen(), Screen::Board)
        && app.board.filter_input_active
        && app.board.fuzzy_query.paste(text)
    {
        app.board.clamp_selections();
    }

    Vec::new()
}

fn handle_key(app: &mut App, raw_key: KeyEvent) -> Vec<Effect> {
    if matches!(raw_key.code, KeyCode::Char('c' | 'C'))
        && raw_key.modifiers.contains(KeyModifiers::CONTROL)
    {
        app.should_quit = true;
        return Vec::new();
    }

    // Clear transient toast on next interaction.
    app.clear_toast();

    // Respect explicit `[keys]` bindings for `cmd+...` / `super+...` on normal screens
    // before normalizing `Cmd+P` to `Ctrl+P`.
    let in_normal_screen = app.overlay.is_none()
        && !(matches!(app.active_screen(), Screen::List)
            && app.list.input_mode != ListInputMode::Normal)
        && !(matches!(app.active_screen(), Screen::Board) && app.board.filter_input_active);

    if in_normal_screen
        && raw_key.modifiers.contains(KeyModifiers::SUPER)
        && let Some(action) = app.keymap.resolve(app.active_key_context(), raw_key)
    {
        return apply_action(app, action);
    }

    let key = normalize_key_event(raw_key);

    if app.overlay.is_some() {
        if has_non_text_modifier(key.modifiers)
            && app.keymap.resolve_global(key) == Some(Action::ProfileSwitch)
            && !matches!(app.overlay.as_ref(), Some(Overlay::Profile(_)))
        {
            return app.open_profile_picker();
        }
        return handle_overlay_key(app, key);
    }

    if matches!(app.active_screen(), Screen::List) {
        match app.list.input_mode {
            ListInputMode::FuzzyFilter => return handle_fuzzy_input(app, key),
            ListInputMode::JqlEdit => return handle_jql_input(app, key),
            ListInputMode::Normal => {}
        }
    }

    if matches!(app.active_screen(), Screen::Board) && app.board.filter_input_active {
        return handle_board_filter_input(app, key);
    }

    let context = app.active_key_context();
    let Some(action) = app.keymap.resolve(context, key) else {
        tracing::debug!(
            ?context,
            code = ?key.code,
            modifiers = ?key.modifiers,
            "unmatched key event"
        );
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
        KeyCode::Up => {
            move_selection(&mut app.list, -1);
        }
        KeyCode::Down => {
            move_selection(&mut app.list, 1);
        }
        _ => {
            if app.list.fuzzy_query.handle_key(key).changed() {
                app.list.recompute_fuzzy_reset_selection();
            }
        }
    }
    Vec::new()
}

fn handle_jql_input(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    match key.code {
        KeyCode::Esc => {
            if app.list.rejected_jql_draft.is_none() {
                app.list.jql_draft.clear();
            }
            app.list.input_mode = ListInputMode::Normal;
            Vec::new()
        }
        KeyCode::Enter => {
            let trimmed = app.list.jql_draft.trim().to_string();
            app.list.input_mode = ListInputMode::Normal;
            if trimmed.is_empty() {
                return Vec::new();
            }
            let rollback = PendingJqlRollback {
                active_filter: app.list.active_filter,
                active_jql: app.list.active_jql.clone(),
                mine_filter_active: app.list.mine_filter_active,
                previous_before_mine: app.list.previous_before_mine.clone(),
            };
            app.list.pending_jql_rollback = Some(rollback);
            app.list.pending_jql_raw = Some(trimmed.clone());
            app.list.rejected_jql_draft = None;
            app.list.mine_filter_active = false;
            app.list.previous_before_mine = None;
            app.list.active_jql = trimmed;
            app.list.active_filter = app
                .list
                .filters
                .iter()
                .position(|f| f.jql == app.list.active_jql);
            app.list.fuzzy_query.clear();
            app.apply_cached_search_for_active_jql();
            vec![start_fresh_search(&mut app.list)]
        }
        _ => {
            app.list.jql_draft.handle_key(key);
            Vec::new()
        }
    }
}

fn apply_action(app: &mut App, action: Action) -> Vec<Effect> {
    // Actions shared across both List and Detail screens.
    match action {
        Action::Quit => {
            if app.screens.len() <= 1 {
                app.should_quit = true;
            } else {
                app.screens.pop();
            }
            return Vec::new();
        }
        Action::Back => {
            if matches!(app.active_screen(), Screen::Board) && !app.board.fuzzy_query.is_empty() {
                app.board.fuzzy_query.clear();
                app.board.clamp_selections();
                return Vec::new();
            }
            if app.screens.len() > 1 {
                app.screens.pop();
                return plan_visible_media_effects(app);
            } else if !app.list.fuzzy_query.is_empty() {
                app.list.fuzzy_query.clear();
                app.list.recompute_fuzzy();
            }
            return Vec::new();
        }
        Action::OpenBrowser => {
            // On Detail > Attachments tab, `o` opens the selected attachment with the OS app.
            if let Screen::Detail(detail) = app.active_screen()
                && detail.tab == DetailTab::Attachments
            {
                if let Some(att) = selected_detail_attachment(detail) {
                    return vec![Effect::OpenAttachmentFile { attachment: att }];
                }
                return Vec::new();
            }
            if let Some(key) = app.active_issue_key().map(ToString::to_string) {
                let url = app.issue_url(&key);
                return vec![Effect::OpenBrowser { url, key }];
            }
            return Vec::new();
        }
        Action::CopyKey => {
            if let Some(key) = app.active_issue_key().map(ToString::to_string) {
                return vec![Effect::CopyToClipboard {
                    label: "key",
                    text: key,
                }];
            }
            return Vec::new();
        }
        Action::CopyUrl => {
            if let Some(key) = app.active_issue_key().map(ToString::to_string) {
                let url = app.issue_url(&key);
                return vec![Effect::CopyToClipboard {
                    label: "URL",
                    text: url,
                }];
            }
            return Vec::new();
        }
        Action::OpenPalette => {
            app.open_palette();
            return Vec::new();
        }
        Action::Transition => {
            return app.open_transition_modal(None);
        }
        Action::EditField => {
            if matches!(
                app.active_screen(),
                Screen::Detail(detail) if detail.tab == DetailTab::Comments
            ) && app.latest_own_comment_on_comments_tab().is_some()
            {
                return app.open_edit_own_comment();
            }
            return app.open_edit_field_modal(None, None);
        }
        Action::Assign => {
            return app.open_assign_modal(None);
        }
        Action::EditPriority => {
            return app.open_edit_field_modal(Some("priority".to_string()), None);
        }
        Action::EditLabels => {
            return app.open_edit_field_modal(Some("labels".to_string()), None);
        }
        Action::NewIssue => {
            return app.open_create_issue_modal(None);
        }
        Action::NewSubtask => {
            return app.open_create_subtask_modal(None);
        }
        Action::Comment => {
            return app.open_comment_composer();
        }
        Action::EditComment => {
            return app.open_edit_own_comment();
        }
        Action::DeleteComment => {
            return app.open_delete_own_comment();
        }
        Action::ToggleHelp => {
            app.open_help();
            return Vec::new();
        }
        Action::OpenBoard => {
            return app.open_board(None);
        }
        Action::ToggleMine => {
            app.screens.truncate(1);
            app.list.input_mode = ListInputMode::Normal;
            return app.toggle_mine_filter();
        }
        Action::FilterStatus => {
            return app.open_status_picker(None);
        }
        Action::PanelWider => {
            return app.apply_panel_op(PanelOp::Adjust(PANEL_SPLIT_STEP as i16));
        }
        Action::PanelNarrower => {
            return app.apply_panel_op(PanelOp::Adjust(-(PANEL_SPLIT_STEP as i16)));
        }
        Action::PanelReset => {
            return app.apply_panel_op(PanelOp::Reset);
        }
        Action::PanelToggle => {
            return app.apply_panel_op(PanelOp::Toggle);
        }
        Action::ProfileSwitch => {
            return app.open_profile_picker();
        }
        _ => {}
    }

    match app.active_screen() {
        Screen::List => apply_list_action(app, action),
        Screen::Board => apply_board_action(app, action),
        Screen::Detail(_) => apply_detail_action(app, action),
        Screen::ImageViewer(_) => apply_image_viewer_action(app, action),
    }
}

fn apply_list_action(app: &mut App, action: Action) -> Vec<Effect> {
    match action {
        Action::MoveDown => {
            move_selection(&mut app.list, 1);
            let mut effects = maybe_paginate(&mut app.list);
            effects.extend(maybe_fetch_preview(app));
            effects
        }
        Action::MoveUp => {
            move_selection(&mut app.list, -1);
            maybe_fetch_preview(app)
        }
        Action::PageDown => {
            move_selection(&mut app.list, PAGE_JUMP_ROWS as isize);
            let mut effects = maybe_paginate(&mut app.list);
            effects.extend(maybe_fetch_preview(app));
            effects
        }
        Action::PageUp => {
            move_selection(&mut app.list, -(PAGE_JUMP_ROWS as isize));
            maybe_fetch_preview(app)
        }
        Action::JumpTop => {
            app.list.selected = 0;
            maybe_fetch_preview(app)
        }
        Action::JumpBottom => {
            if !app.list.filtered_indices.is_empty() {
                app.list.selected = app.list.filtered_indices.len() - 1;
            }
            let mut effects = maybe_paginate(&mut app.list);
            effects.extend(maybe_fetch_preview(app));
            effects
        }
        Action::OpenSelected => {
            if let Some(issue) = app.list.selected_issue().cloned() {
                push_detail_screen(app, issue.key.clone(), Some(issue))
            } else {
                Vec::new()
            }
        }
        Action::SelectFilter(idx) => {
            if let Some(filter) = app.list.filters.get(idx) {
                app.list.mine_filter_active = false;
                app.list.previous_before_mine = None;
                app.list.rejected_jql_draft = None;
                app.list.pending_jql_raw = None;
                app.list.pending_jql_rollback = None;
                app.list.active_filter = Some(idx);
                app.list.active_jql = filter.jql.clone();
                app.list.fuzzy_query.clear();
                app.apply_cached_search_for_active_jql();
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
            let initial = app
                .list
                .rejected_jql_draft
                .clone()
                .unwrap_or_else(|| app.list.active_jql.clone());
            app.list.jql_draft = TextInput::new(initial);
            app.list.input_mode = ListInputMode::JqlEdit;
            Vec::new()
        }
        Action::Refresh => {
            app.list.rejected_jql_draft = None;
            app.list.pending_jql_raw = None;
            app.list.pending_jql_rollback = None;
            let mut effects = vec![start_fresh_search(&mut app.list)];
            if app.offline.is_offline && app.current_user.is_none() {
                effects.push(Effect::FetchMyself);
            }
            effects
        }
        _ => Vec::new(),
    }
}

fn apply_detail_action(app: &mut App, action: Action) -> Vec<Effect> {
    // Handle actions that push onto `app.screens` separately to avoid overlapping borrows.
    if action == Action::OpenImageViewer {
        return open_image_viewer_from_detail(app, None);
    }

    if action == Action::OpenLink {
        return app.open_link_picker();
    }

    if action == Action::SaveAttachment {
        if let Screen::Detail(detail) = app.active_screen()
            && detail.tab == DetailTab::Attachments
            && let Some(att) = selected_detail_attachment(detail)
        {
            return vec![Effect::SaveAttachmentToDownloads { attachment: att }];
        }
        return Vec::new();
    }

    if action == Action::UploadAttachment {
        return app.open_upload_modal(None);
    }

    if action == Action::OpenSelected {
        match app.active_screen() {
            Screen::Detail(detail) if detail.tab == DetailTab::Links => {
                if let Some(stub) = detail.selected_link().map(|item| item.target) {
                    let seed = Issue {
                        key: stub.key.clone(),
                        summary: stub.summary,
                        issue_type: stub.issue_type,
                        status: stub.status,
                        status_category: stub.status_category,
                        ..Issue::default()
                    };
                    return push_detail_screen(app, stub.key, Some(seed));
                }
            }
            Screen::Detail(detail) if detail.tab == DetailTab::Attachments => {
                if let Some(att) = selected_detail_attachment(detail) {
                    if att.is_image() {
                        return open_image_viewer_from_detail(app, Some(att.id));
                    }
                    return vec![Effect::OpenAttachmentFile { attachment: att }];
                }
            }
            Screen::Detail(detail)
                if matches!(detail.tab, DetailTab::Overview | DetailTab::Comments) =>
            {
                if let Some(att_id) = first_visible_inline_image_id(detail, app) {
                    return open_image_viewer_from_detail(app, Some(att_id));
                }
            }
            _ => {}
        }
        return Vec::new();
    }

    if action == Action::Refresh {
        app.next_detail_seq = app.next_detail_seq.saturating_add(1);
        let seq = app.next_detail_seq;
        let failed_att_ids: Vec<String> = match app.active_screen() {
            Screen::Detail(detail) => detail
                .issue
                .as_ref()
                .map(|i| i.attachments.iter().map(|a| a.id.clone()).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        for id in failed_att_ids {
            if matches!(app.media.images.get(&id), Some(ImageLoadState::Failed(_))) {
                app.media.images.remove(&id);
                app.media.clear_encoded_for(&id);
            }
        }
        if let Some(Screen::Detail(detail)) = app.screens.last_mut() {
            detail.seq = seq;
            detail.loading = true;
            detail.error = None;
            let key = detail.key.clone();
            return vec![Effect::FetchIssue { seq, key }];
        }
        return Vec::new();
    }

    let mut effects = {
        let Some(Screen::Detail(detail)) = app.screens.last_mut() else {
            return Vec::new();
        };

        match action {
            Action::SelectDetailTab(idx) => {
                if let Some(tab) = DetailTab::from_index(idx) {
                    detail.tab = tab;
                    maybe_load_comments_on_tab_open(detail)
                } else {
                    Vec::new()
                }
            }
            Action::NextTab => {
                detail.tab = detail.tab.next();
                maybe_load_comments_on_tab_open(detail)
            }
            Action::PrevTab => {
                detail.tab = detail.tab.prev();
                maybe_load_comments_on_tab_open(detail)
            }
            Action::MoveDown => scroll_or_select_detail(detail, 1),
            Action::MoveUp => scroll_or_select_detail(detail, -1),
            Action::PageDown => scroll_or_select_detail(detail, PAGE_JUMP_ROWS as isize),
            Action::PageUp => scroll_or_select_detail(detail, -(PAGE_JUMP_ROWS as isize)),
            Action::JumpTop => {
                match detail.tab {
                    DetailTab::Overview => detail.overview_scroll = 0,
                    DetailTab::Comments => detail.comments_scroll = 0,
                    DetailTab::Attachments => detail.attachment_selected = 0,
                    DetailTab::Links => detail.link_selected = 0,
                }
                Vec::new()
            }
            Action::JumpBottom => match detail.tab {
                DetailTab::Overview => {
                    detail.overview_scroll = usize::MAX;
                    Vec::new()
                }
                DetailTab::Comments => {
                    detail.comments_scroll = usize::MAX;
                    maybe_paginate_comments(detail)
                }
                DetailTab::Attachments => {
                    let len = detail.issue.as_ref().map_or(0, |i| i.attachments.len());
                    detail.attachment_selected = len.saturating_sub(1);
                    Vec::new()
                }
                DetailTab::Links => {
                    let len = detail.navigable_links().len();
                    detail.link_selected = len.saturating_sub(1);
                    Vec::new()
                }
            },
            _ => Vec::new(),
        }
    };

    effects.extend(plan_visible_media_effects(app));
    effects
}

fn apply_image_viewer_action(app: &mut App, action: Action) -> Vec<Effect> {
    match action {
        Action::OpenAttachment => {
            if let Screen::ImageViewer(viewer) = app.active_screen()
                && let Some(att) = viewer.active_attachment().cloned()
            {
                return vec![Effect::OpenAttachmentFile { attachment: att }];
            }
            return Vec::new();
        }
        Action::SaveAttachment => {
            if let Screen::ImageViewer(viewer) = app.active_screen()
                && let Some(att) = viewer.active_attachment().cloned()
            {
                return vec![Effect::SaveAttachmentToDownloads { attachment: att }];
            }
            return Vec::new();
        }
        _ => {}
    }

    let changed = if let Some(Screen::ImageViewer(viewer)) = app.screens.last_mut() {
        match action {
            Action::PrevImage => viewer.prev_image(),
            Action::NextImage => viewer.next_image(),
            Action::ZoomIn => {
                let next = viewer.zoom.zoom_in();
                let changed = next != viewer.zoom;
                viewer.zoom = next;
                changed
            }
            Action::ZoomOut => {
                let next = viewer.zoom.zoom_out();
                let changed = next != viewer.zoom;
                viewer.zoom = next;
                changed
            }
            Action::ZoomFit => {
                let next = viewer.zoom.toggle_fit();
                let changed = next != viewer.zoom;
                viewer.zoom = next;
                changed
            }
            _ => false,
        }
    } else {
        false
    };

    if changed {
        plan_visible_media_effects(app)
    } else {
        Vec::new()
    }
}

fn selected_detail_attachment(detail: &DetailState) -> Option<Attachment> {
    let issue = detail.issue.as_ref()?;
    if issue.attachments.is_empty() {
        return None;
    }
    let idx = detail.attachment_selected.min(issue.attachments.len() - 1);
    issue.attachments.get(idx).cloned()
}

fn first_visible_inline_image_id(detail: &DetailState, app: &App) -> Option<String> {
    let issue = detail.issue.as_ref()?;
    let theme = app.theme();
    match detail.tab {
        DetailTab::Overview => {
            let (inner_w, inner_h) =
                overview_pane_inner_size_with_panels(app.terminal_size, &app.panels);
            let highlight = detail.change_highlight();
            let content = build_scrollable_overview(
                issue,
                detail.effective_comments(),
                inner_w,
                app.now_unix_secs,
                &app.media,
                &theme,
                3,
                Some(&highlight),
            );
            content
                .visible_slots(detail.overview_scroll, usize::from(inner_h), 0)
                .into_iter()
                .find_map(|slot| slot.attachment_id.clone())
        }
        DetailTab::Comments => {
            let (inner_w, inner_h) = comments_pane_inner_size(app.terminal_size);
            let content =
                build_scrollable_comments(detail, inner_w, app.now_unix_secs, &app.media, &theme);
            content
                .visible_slots(detail.comments_scroll, usize::from(inner_h), 0)
                .into_iter()
                .find_map(|slot| slot.attachment_id.clone())
        }
        DetailTab::Attachments | DetailTab::Links => None,
    }
}

fn open_image_viewer_from_detail(app: &mut App, explicit_att_id: Option<String>) -> Vec<Effect> {
    let (key, attachments, start_id) = match app.active_screen() {
        Screen::Detail(detail) => {
            let Some(issue) = &detail.issue else {
                app.toast = Some(Toast {
                    message: "Issue is still loading.".to_string(),
                    level: ToastLevel::Info,
                });
                return Vec::new();
            };
            let inferred = explicit_att_id.or_else(|| match detail.tab {
                DetailTab::Attachments => selected_detail_attachment(detail)
                    .filter(Attachment::is_image)
                    .map(|a| a.id),
                DetailTab::Overview | DetailTab::Comments => {
                    first_visible_inline_image_id(detail, app)
                }
                DetailTab::Links => None,
            });
            (detail.key.clone(), issue.attachments.clone(), inferred)
        }
        _ => return Vec::new(),
    };

    if let Some(viewer) = ImageViewerState::new(key, attachments, start_id.as_deref()) {
        app.screens.push(Screen::ImageViewer(Box::new(viewer)));
        plan_visible_media_effects(app)
    } else {
        app.toast = Some(Toast {
            message: "No image attachments on this issue.".to_string(),
            level: ToastLevel::Info,
        });
        Vec::new()
    }
}

fn push_detail_screen(app: &mut App, key: String, fallback_seed: Option<Issue>) -> Vec<Effect> {
    app.next_detail_seq = app.next_detail_seq.saturating_add(1);
    let seq = app.next_detail_seq;

    let previous_seen = app.last_seen.get(&key).cloned();
    let cached = app.issue_cache.get(&key).cloned();
    let from_disk_cache = cached.is_some() && app.disk_cached_issue_keys.contains(&key);
    let cached_comments = app
        .cached_comments
        .get(&key)
        .map(|c| (c.comments.clone(), c.total));

    let (seed, full_loaded) = match cached {
        Some(full) => (Some(full), true),
        None => (fallback_seed, false),
    };

    if let Some(issue) = &seed {
        app.record_recent_issue(
            &issue.key,
            &issue.summary,
            &issue.status,
            issue.status_category,
        );
    } else {
        app.record_recent_issue(&key, "", "", StatusCategory::Unknown);
    }

    let detail = DetailState::new_with_cache(
        key.clone(),
        seed.clone(),
        full_loaded,
        from_disk_cache,
        cached_comments,
        previous_seen,
        seq,
    );
    let effective_comments = detail.effective_comments().to_vec();
    app.screens.push(Screen::Detail(Box::new(detail)));

    let mut effects = Vec::new();
    if full_loaded {
        if let Some(issue) = &seed
            && let Some(persist) = app.record_issue_seen(issue, &effective_comments)
        {
            effects.push(persist);
        }
        effects.extend(plan_visible_media_effects(app));
        if from_disk_cache {
            effects.push(Effect::FetchIssue { seq, key });
        }
    } else {
        effects.push(Effect::FetchIssue { seq, key });
    }
    effects
}

/// Plans lazy image download and off-thread protocol encode effects for the currently visible screen.
pub fn plan_visible_media_effects(app: &mut App) -> Vec<Effect> {
    if !app.media.is_enabled() {
        return Vec::new();
    }

    let mut needed_downloads: Vec<Attachment> = Vec::new();
    let mut needed_encodes: Vec<EncodeTarget> = Vec::new();
    let theme = app.theme();

    match app.active_screen() {
        Screen::List | Screen::Board => return Vec::new(),
        Screen::Detail(detail) => match detail.tab {
            DetailTab::Overview => {
                if let Some(issue) = &detail.issue {
                    let (inner_w, inner_h) =
                        overview_pane_inner_size_with_panels(app.terminal_size, &app.panels);
                    let highlight = detail.change_highlight();
                    let content = build_scrollable_overview(
                        issue,
                        detail.effective_comments(),
                        inner_w,
                        app.now_unix_secs,
                        &app.media,
                        &theme,
                        3,
                        Some(&highlight),
                    );
                    let index = AttachmentIndex::from_attachments(&issue.attachments);
                    for slot in content.visible_slots(
                        detail.overview_scroll,
                        usize::from(inner_h),
                        LAZY_LOOKAHEAD_ROWS,
                    ) {
                        if let Some(att_id) = slot.attachment_id.as_deref()
                            && let Some(att) = index
                                .attachments()
                                .iter()
                                .find(|a| a.id == att_id && a.is_image())
                        {
                            collect_slot_work(
                                &app.media,
                                att,
                                EncodeTarget::Inline(InlineProtoKey {
                                    attachment_id: att.id.clone(),
                                    width: slot.canvas_width,
                                    height: slot.canvas_height,
                                }),
                                &mut needed_downloads,
                                &mut needed_encodes,
                            );
                        }
                    }
                }
            }
            DetailTab::Comments => {
                if let Some(issue) = &detail.issue {
                    let (inner_w, inner_h) = comments_pane_inner_size(app.terminal_size);
                    let content = build_scrollable_comments(
                        detail,
                        inner_w,
                        app.now_unix_secs,
                        &app.media,
                        &theme,
                    );
                    let index = AttachmentIndex::from_attachments(&issue.attachments);
                    for slot in content.visible_slots(
                        detail.comments_scroll,
                        usize::from(inner_h),
                        LAZY_LOOKAHEAD_ROWS,
                    ) {
                        if let Some(att_id) = slot.attachment_id.as_deref()
                            && let Some(att) = index
                                .attachments()
                                .iter()
                                .find(|a| a.id == att_id && a.is_image())
                        {
                            collect_slot_work(
                                &app.media,
                                att,
                                EncodeTarget::Inline(InlineProtoKey {
                                    attachment_id: att.id.clone(),
                                    width: slot.canvas_width,
                                    height: slot.canvas_height,
                                }),
                                &mut needed_downloads,
                                &mut needed_encodes,
                            );
                        }
                    }
                }
            }
            DetailTab::Attachments => {
                if let Some((thumb_w, thumb_h)) =
                    attachments_thumbnail_canvas_size(app.terminal_size)
                    && let Some(att) = selected_detail_attachment(detail)
                    && att.is_image()
                {
                    collect_slot_work(
                        &app.media,
                        &att,
                        EncodeTarget::Thumbnail(ThumbProtoKey {
                            attachment_id: att.id.clone(),
                            width: thumb_w,
                            height: thumb_h,
                        }),
                        &mut needed_downloads,
                        &mut needed_encodes,
                    );
                }
            }
            DetailTab::Links => {}
        },
        Screen::ImageViewer(viewer) => {
            let (canvas_w, canvas_h) = image_viewer_canvas_size(app.terminal_size);
            if let Some(att) = viewer.active_attachment() {
                collect_slot_work(
                    &app.media,
                    att,
                    EncodeTarget::Viewer(ViewerProtoKey {
                        attachment_id: att.id.clone(),
                        width: canvas_w,
                        height: canvas_h,
                        zoom_pct: viewer.zoom.as_pct(),
                    }),
                    &mut needed_downloads,
                    &mut needed_encodes,
                );
            }
            // Prefetch immediate prev/next images so gallery navigation is snappy.
            for neighbor in viewer.neighbor_attachments() {
                if !app.media.images.contains_key(&neighbor.id)
                    && !needed_downloads.iter().any(|a| a.id == neighbor.id)
                {
                    needed_downloads.push(neighbor);
                }
            }
        }
    }

    let mut effects = Vec::new();
    for att in needed_downloads {
        app.media
            .images
            .insert(att.id.clone(), ImageLoadState::Loading);
        effects.push(Effect::LoadAttachmentImage { attachment: att });
    }
    for target in needed_encodes {
        if app.media.in_flight_encodes.insert(target.clone()) {
            effects.push(Effect::EncodeImage { target });
        }
    }
    effects
}

fn collect_slot_work(
    media: &MediaState,
    attachment: &Attachment,
    target: EncodeTarget,
    needed_downloads: &mut Vec<Attachment>,
    needed_encodes: &mut Vec<EncodeTarget>,
) {
    match media.images.get(&attachment.id) {
        None => {
            if !needed_downloads.iter().any(|a| a.id == attachment.id) {
                needed_downloads.push(attachment.clone());
            }
        }
        Some(ImageLoadState::Ready(_)) => {
            let already_encoded = match &target {
                EncodeTarget::Inline(k) => media.inline_protocols.contains_key(k),
                EncodeTarget::Thumbnail(k) => media.thumb_protocols.contains_key(k),
                EncodeTarget::Viewer(k) => media.viewer_protocols.contains_key(k),
            };
            if !already_encoded
                && !media.in_flight_encodes.contains(&target)
                && !needed_encodes.contains(&target)
            {
                needed_encodes.push(target);
            }
        }
        Some(ImageLoadState::Loading | ImageLoadState::Failed(_)) => {}
    }
}

fn scroll_or_select_detail(detail: &mut DetailState, delta: isize) -> Vec<Effect> {
    match detail.tab {
        DetailTab::Overview => {
            apply_scroll_delta(&mut detail.overview_scroll, delta);
            Vec::new()
        }
        DetailTab::Comments => {
            apply_scroll_delta(&mut detail.comments_scroll, delta);
            if delta > 0 {
                maybe_paginate_comments(detail)
            } else {
                Vec::new()
            }
        }
        DetailTab::Attachments => {
            let len = detail.issue.as_ref().map_or(0, |i| i.attachments.len());
            if len == 0 {
                detail.attachment_selected = 0;
            } else {
                detail.attachment_selected = (detail.attachment_selected as isize + delta)
                    .clamp(0, (len - 1) as isize)
                    as usize;
            }
            Vec::new()
        }
        DetailTab::Links => {
            let len = detail.navigable_links().len();
            if len == 0 {
                detail.link_selected = 0;
            } else {
                detail.link_selected =
                    (detail.link_selected as isize + delta).clamp(0, (len - 1) as isize) as usize;
            }
            Vec::new()
        }
    }
}

fn apply_scroll_delta(offset: &mut usize, delta: isize) {
    if delta >= 0 {
        *offset = offset.saturating_add(delta as usize);
    } else {
        let step = delta.unsigned_abs();
        if *offset == usize::MAX {
            // Coming back up from a bottom-snap sentinel: step back conservatively.
            *offset = 0;
        } else {
            *offset = offset.saturating_sub(step);
        }
    }
}

fn maybe_load_comments_on_tab_open(detail: &mut DetailState) -> Vec<Effect> {
    if detail.tab != DetailTab::Comments || detail.comments_loading {
        return Vec::new();
    }
    let expected = detail.effective_comment_count();
    if detail.comments.is_empty() && expected > 0 {
        detail.comments_loading = true;
        return vec![Effect::FetchComments {
            seq: detail.seq,
            key: detail.key.clone(),
            cursor: None,
            append: false,
        }];
    }
    Vec::new()
}

fn maybe_paginate_comments(detail: &mut DetailState) -> Vec<Effect> {
    if detail.comments_loading {
        return Vec::new();
    }
    if let Some(cursor) = detail.comments_next.clone() {
        detail.comments_loading = true;
        return vec![Effect::FetchComments {
            seq: detail.seq,
            key: detail.key.clone(),
            cursor: Some(cursor),
            append: true,
        }];
    }
    Vec::new()
}

fn maybe_fetch_preview(app: &mut App) -> Vec<Effect> {
    if !matches!(app.active_screen(), Screen::List) {
        return Vec::new();
    }
    if !app.is_list_preview_visible(app.terminal_size.0) {
        return Vec::new();
    }
    let Some(key) = app.list.selected_issue().map(|i| i.key.clone()) else {
        return Vec::new();
    };
    if app.issue_cache.contains_key(&key)
        || app.preview_loading_key.as_deref() == Some(key.as_str())
    {
        return Vec::new();
    }
    app.preview_loading_key = Some(key.clone());
    vec![Effect::FetchPreview { key }]
}

fn start_fresh_search(list: &mut ListState) -> Effect {
    list.search_seq = list.search_seq.saturating_add(1);
    list.loading = true;
    list.loading_more = false;
    list.last_error = None;
    list.next_cursor = None;
    Effect::Search {
        seq: list.search_seq,
        jql: list.effective_jql(),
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
            jql: list.effective_jql(),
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

fn handle_transitions_loaded(
    app: &mut App,
    seq: u64,
    key: &str,
    result: Result<Vec<Transition>, String>,
) -> Vec<Effect> {
    let matches_overlay = matches!(
        app.overlay.as_ref(),
        Some(Overlay::Transition(tr)) if tr.seq == seq && tr.issue_key == key
    );
    if !matches_overlay {
        return Vec::new();
    }

    match result {
        Ok(transitions) => {
            if transitions.is_empty() {
                app.overlay = None;
                app.toast = Some(Toast {
                    message: format!("No transitions available for {key}."),
                    level: ToastLevel::Info,
                });
                return Vec::new();
            }

            let (target_query, target_column, from_status) = match app.overlay.as_ref() {
                Some(Overlay::Transition(tr)) => (
                    tr.target_status.clone(),
                    tr.target_column.clone(),
                    tr.from_status.clone(),
                ),
                _ => (None, None, String::new()),
            };

            if let Some(Overlay::Transition(tr)) = app.overlay.as_mut() {
                tr.transitions = transitions;
            }

            if let Some(target_col) = target_column {
                let resolution = match app.overlay.as_ref() {
                    Some(Overlay::Transition(tr)) => {
                        resolve_board_column_transitions(&tr.transitions, &target_col)
                    }
                    _ => BoardMoveResolution::None,
                };
                match resolution {
                    BoardMoveResolution::Single(chosen) => {
                        return choose_transition(app, chosen);
                    }
                    BoardMoveResolution::Multiple(matching) => {
                        if let Some(Overlay::Transition(tr)) = app.overlay.as_mut() {
                            tr.transitions = matching;
                            tr.step = TransitionStep::PickTransition(TransitionPickerState::new(
                                &tr.transitions,
                                String::new(),
                            ));
                        }
                        return Vec::new();
                    }
                    BoardMoveResolution::None => {
                        app.overlay = None;
                        let from_label = if from_status.trim().is_empty() {
                            "current status"
                        } else {
                            from_status.as_str()
                        };
                        app.set_toast(Toast {
                            message: format!(
                                "No transition from \"{from_label}\" into \"{}\" for {key}.",
                                target_col.name
                            ),
                            level: ToastLevel::Error,
                        });
                        return Vec::new();
                    }
                }
            }

            if let Some(query) = target_query {
                let matched_idx = match app.overlay.as_ref() {
                    Some(Overlay::Transition(tr)) => {
                        resolve_target_transition(&tr.transitions, &query)
                    }
                    _ => None,
                };
                if let Some(idx) = matched_idx {
                    let chosen = match app.overlay.as_ref() {
                        Some(Overlay::Transition(tr)) => tr.transitions[idx].clone(),
                        _ => return Vec::new(),
                    };
                    return choose_transition(app, chosen);
                }
                if let Some(Overlay::Transition(tr)) = app.overlay.as_mut() {
                    tr.step = TransitionStep::PickTransition(TransitionPickerState::new(
                        &tr.transitions,
                        query,
                    ));
                }
                return Vec::new();
            }

            if let Some(Overlay::Transition(tr)) = app.overlay.as_mut() {
                tr.step = TransitionStep::PickTransition(TransitionPickerState::new(
                    &tr.transitions,
                    String::new(),
                ));
            }
            Vec::new()
        }
        Err(err) => {
            if let Some(Overlay::Transition(tr)) = app.overlay.as_mut() {
                tr.step = TransitionStep::LoadError(err);
            }
            Vec::new()
        }
    }
}

fn choose_transition(app: &mut App, transition: Transition) -> Vec<Effect> {
    if transition.fields.is_empty() {
        let Some(Overlay::Transition(tr)) = app.overlay.as_mut() else {
            return Vec::new();
        };
        tr.submitting = true;
        tr.submitting_transition = Some(transition.clone());
        return vec![Effect::SubmitTransition {
            seq: tr.seq,
            key: tr.issue_key.clone(),
            transition_id: transition.id,
            transition_name: transition.name,
            to_status: transition.to_status,
            fields: serde_json::json!({}),
            comment: None,
        }];
    }

    let mut form = FormState::from_fields(&transition.fields, true);
    let initial_user_queries = form.take_initial_user_picker_queries();
    let issue_key = match app.overlay.as_mut() {
        Some(Overlay::Transition(tr)) => {
            tr.step = TransitionStep::Form { transition, form };
            tr.issue_key.clone()
        }
        _ => return Vec::new(),
    };

    initial_user_queries
        .into_iter()
        .map(|(field_key, seq)| Effect::SearchAssignableUsers {
            field_key,
            issue_key: issue_key.clone(),
            query: String::new(),
            seq,
            debounce_ms: 0,
        })
        .collect()
}

fn handle_transition_submitted(
    app: &mut App,
    seq: u64,
    key: &str,
    transition_name: &str,
    to_status: &str,
    result: Result<(), FormSubmitError>,
) -> Vec<Effect> {
    let matches_overlay = matches!(
        app.overlay.as_ref(),
        Some(Overlay::Transition(tr)) if tr.seq == seq && tr.issue_key == key
    );
    if !matches_overlay {
        return Vec::new();
    }

    match result {
        Ok(()) => {
            let (was_board_move, to_status_id, to_category) = match app.overlay.as_ref() {
                Some(Overlay::Transition(tr)) => (
                    tr.target_column.is_some(),
                    tr.submitting_transition
                        .as_ref()
                        .and_then(|t| t.to_status_id.clone()),
                    tr.submitting_transition
                        .as_ref()
                        .map_or(StatusCategory::Unknown, |t| t.to_category),
                ),
                _ => (false, None, StatusCategory::Unknown),
            };
            app.overlay = None;
            app.issue_cache.remove(key);
            let target_label = if to_status.is_empty() {
                transition_name
            } else {
                to_status
            };
            app.set_toast(Toast {
                message: format!("Transitioned {key} → {target_label}"),
                level: ToastLevel::Info,
            });

            let mut effects = Vec::new();
            // Refresh any open Detail screens showing this issue.
            for screen in &mut app.screens {
                if let Screen::Detail(detail) = screen
                    && detail.key == key
                {
                    app.next_detail_seq = app.next_detail_seq.saturating_add(1);
                    let detail_seq = app.next_detail_seq;
                    detail.seq = detail_seq;
                    detail.loading = true;
                    detail.error = None;
                    effects.push(Effect::FetchIssue {
                        seq: detail_seq,
                        key: detail.key.clone(),
                    });
                }
            }
            if app.board.board_id.is_some() {
                app.board.apply_issue_status_update(
                    key,
                    target_label,
                    to_status_id.as_deref(),
                    to_category,
                    was_board_move,
                    app.terminal_size.0,
                );
                if let Some(refresh_eff) = start_board_issues_refresh(&mut app.board) {
                    effects.push(refresh_eff);
                }
            }
            // Refresh the list so updated status is reflected immediately.
            effects.push(start_fresh_search(&mut app.list));
            effects
        }
        Err(submit_err) => {
            let summary = submit_err
                .messages
                .first()
                .cloned()
                .or_else(|| {
                    submit_err
                        .field_errors
                        .iter()
                        .next()
                        .map(|(k, v)| format!("{k}: {v}"))
                })
                .unwrap_or_else(|| "Transition rejected by Jira".to_string());

            if let Some(Overlay::Transition(tr)) = app.overlay.as_mut() {
                tr.submitting = false;
                tr.submitting_transition = None;
                match &mut tr.step {
                    TransitionStep::Form { form, .. } => {
                        form.apply_server_errors(submit_err);
                    }
                    TransitionStep::PickTransition(picker) => {
                        picker.error = Some(summary.clone());
                    }
                    TransitionStep::Loading | TransitionStep::LoadError(_) => {
                        tr.step = TransitionStep::LoadError(summary.clone());
                    }
                }
            }
            app.toast = Some(Toast {
                message: format!("Transition failed for {key}: {summary}"),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
    }
}

fn handle_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    if matches!(app.overlay.as_ref(), Some(Overlay::Palette(_))) {
        return handle_palette_overlay_key(app, key);
    }
    if matches!(app.overlay.as_ref(), Some(Overlay::Help(_))) {
        return handle_help_overlay_key(app, key);
    }
    if matches!(app.overlay.as_ref(), Some(Overlay::Composer(_))) {
        return handle_composer_overlay_key(app, key);
    }
    if matches!(app.overlay.as_ref(), Some(Overlay::UploadAttachment(_))) {
        return handle_upload_overlay_key(app, key);
    }
    if matches!(app.overlay.as_ref(), Some(Overlay::Confirm(_))) {
        return handle_confirm_overlay_key(app, key);
    }
    if matches!(app.overlay.as_ref(), Some(Overlay::EditField(_))) {
        return handle_edit_field_overlay_key(app, key);
    }
    if matches!(app.overlay.as_ref(), Some(Overlay::CreateIssue(_))) {
        return handle_create_issue_overlay_key(app, key);
    }
    if matches!(app.overlay.as_ref(), Some(Overlay::BoardPicker(_))) {
        return handle_board_picker_overlay_key(app, key);
    }
    if matches!(app.overlay.as_ref(), Some(Overlay::LinkPicker(_))) {
        return handle_link_picker_overlay_key(app, key);
    }
    if matches!(app.overlay.as_ref(), Some(Overlay::StatusPicker(_))) {
        return handle_status_picker_overlay_key(app, key);
    }
    if matches!(app.overlay.as_ref(), Some(Overlay::Profile(_))) {
        return handle_profile_overlay_key(app, key);
    }

    let is_submitting = matches!(
        app.overlay.as_ref(),
        Some(Overlay::Transition(tr)) if tr.submitting
    );
    if is_submitting {
        if key.code == KeyCode::Esc {
            app.overlay = None;
        }
        return Vec::new();
    }

    enum OverlayAction {
        None,
        Close,
        RetryLoad,
        Choose(Transition),
        SubmitForm,
        BackToPicker,
        SearchUsers {
            field_key: String,
            issue_key: String,
            query: String,
            seq: u64,
        },
    }

    let action = match app.overlay.as_mut() {
        Some(Overlay::Transition(tr)) => match &mut tr.step {
            TransitionStep::Loading => {
                if key.code == KeyCode::Esc {
                    OverlayAction::Close
                } else {
                    OverlayAction::None
                }
            }
            TransitionStep::LoadError(_) => match key.code {
                KeyCode::Esc => OverlayAction::Close,
                KeyCode::Char('r') if !has_non_text_modifier(key.modifiers) => {
                    OverlayAction::RetryLoad
                }
                KeyCode::Enter => OverlayAction::RetryLoad,
                _ => OverlayAction::None,
            },
            TransitionStep::PickTransition(picker) => match key.code {
                KeyCode::Esc => {
                    if !picker.query.is_empty() {
                        picker.query.clear();
                        picker.recompute_fuzzy(&tr.transitions);
                        OverlayAction::None
                    } else {
                        OverlayAction::Close
                    }
                }
                KeyCode::Up => {
                    picker.move_selection(-1);
                    OverlayAction::None
                }
                KeyCode::Down => {
                    picker.move_selection(1);
                    OverlayAction::None
                }
                KeyCode::Char('p' | 'P' | 'k' | 'K')
                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    picker.move_selection(-1);
                    OverlayAction::None
                }
                KeyCode::Char('n' | 'N' | 'j' | 'J')
                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    picker.move_selection(1);
                    OverlayAction::None
                }
                KeyCode::Enter => {
                    if let Some(chosen) = picker.selected_transition(&tr.transitions).cloned() {
                        picker.error = None;
                        OverlayAction::Choose(chosen)
                    } else {
                        OverlayAction::None
                    }
                }
                _ => {
                    if picker.query.handle_key(key).changed() {
                        picker.recompute_fuzzy(&tr.transitions);
                    }
                    OverlayAction::None
                }
            },
            TransitionStep::Form { form, .. } => match form.handle_key(key) {
                FormKeyOutcome::Consumed => OverlayAction::None,
                FormKeyOutcome::Submit => OverlayAction::SubmitForm,
                FormKeyOutcome::Cancel => {
                    if tr.transitions.len() > 1 {
                        OverlayAction::BackToPicker
                    } else {
                        OverlayAction::Close
                    }
                }
                FormKeyOutcome::SearchUsers {
                    field_key,
                    query,
                    seq,
                } => OverlayAction::SearchUsers {
                    field_key,
                    issue_key: tr.issue_key.clone(),
                    query,
                    seq,
                },
            },
        },
        _ => OverlayAction::None,
    };

    match action {
        OverlayAction::None => Vec::new(),
        OverlayAction::Close => {
            app.overlay = None;
            Vec::new()
        }
        OverlayAction::RetryLoad => {
            if let Some(Overlay::Transition(tr)) = app.overlay.as_mut() {
                tr.step = TransitionStep::Loading;
                vec![Effect::FetchTransitions {
                    seq: tr.seq,
                    key: tr.issue_key.clone(),
                }]
            } else {
                Vec::new()
            }
        }
        OverlayAction::Choose(transition) => choose_transition(app, transition),
        OverlayAction::BackToPicker => {
            if let Some(Overlay::Transition(tr)) = app.overlay.as_mut() {
                tr.step = TransitionStep::PickTransition(TransitionPickerState::new(
                    &tr.transitions,
                    String::new(),
                ));
            }
            Vec::new()
        }
        OverlayAction::SearchUsers {
            field_key,
            issue_key,
            query,
            seq,
        } => vec![Effect::SearchAssignableUsers {
            field_key,
            issue_key,
            query,
            seq,
            debounce_ms: USER_SEARCH_DEBOUNCE_MS,
        }],
        OverlayAction::SubmitForm => submit_transition_form(app),
    }
}

fn submit_transition_form(app: &mut App) -> Vec<Effect> {
    let deployment = app.deployment;
    let Some(Overlay::Transition(tr)) = app.overlay.as_mut() else {
        return Vec::new();
    };
    let TransitionStep::Form { transition, form } = &mut tr.step else {
        return Vec::new();
    };

    if !form.validate() {
        return Vec::new();
    }

    let fields = form.build_fields_payload(deployment);
    let comment = form
        .comment_text()
        .and_then(|text| compose_body(&text, deployment));
    let effect = Effect::SubmitTransition {
        seq: tr.seq,
        key: tr.issue_key.clone(),
        transition_id: transition.id.clone(),
        transition_name: transition.name.clone(),
        to_status: transition.to_status.clone(),
        fields,
        comment,
    };
    tr.submitting = true;
    tr.submitting_transition = Some(transition.clone());
    vec![effect]
}

fn handle_edit_meta_loaded(
    app: &mut App,
    seq: u64,
    key: &str,
    result: Result<Vec<FieldMeta>, String>,
) -> Vec<Effect> {
    let matches_overlay = matches!(
        app.overlay.as_ref(),
        Some(Overlay::EditField(ef)) if ef.seq == seq && ef.issue_key == key
    );
    if !matches_overlay {
        return Vec::new();
    }

    match result {
        Ok(fields) => {
            if fields.is_empty() {
                app.overlay = None;
                app.set_toast(Toast {
                    message: format!("No editable fields available for {key}."),
                    level: ToastLevel::Info,
                });
                return Vec::new();
            }

            let (target_field, preset_value) = match app.overlay.as_ref() {
                Some(Overlay::EditField(ef)) => (ef.target_field.clone(), ef.preset_value.clone()),
                _ => (None, None),
            };

            if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
                ef.fields = fields;
            }

            if let Some(target) = target_field {
                let matched_idx = match app.overlay.as_ref() {
                    Some(Overlay::EditField(ef)) => resolve_target_field(&ef.fields, &target),
                    _ => None,
                };
                if let Some(idx) = matched_idx {
                    let chosen = match app.overlay.as_ref() {
                        Some(Overlay::EditField(ef)) => ef.fields[idx].clone(),
                        _ => return Vec::new(),
                    };

                    // One-shot shortcut for `:priority High` when preset uniquely matches an option.
                    if let Some(preset) = preset_value.as_deref()
                        && let Some(one_shot) = try_one_shot_single_select(&chosen, preset)
                    {
                        let field_label = format!("{} → {}", chosen.name, one_shot.0);
                        let mut map = serde_json::Map::new();
                        map.insert(chosen.key.clone(), one_shot.1);
                        if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
                            ef.submitting = true;
                        }
                        return vec![Effect::EditIssue {
                            seq,
                            key: key.to_string(),
                            field_label,
                            fields: serde_json::Value::Object(map),
                        }];
                    }

                    return choose_edit_field(app, chosen, preset_value);
                }

                if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
                    let mut picker = FieldPickerState::new(&ef.fields, target.clone());
                    if picker.filtered_indices.is_empty() {
                        picker = FieldPickerState::new(&ef.fields, String::new());
                        picker.error = Some(format!(
                            "Field \"{target}\" not found in editmeta; pick from editable fields."
                        ));
                    }
                    ef.allow_back_to_picker = true;
                    ef.step = EditFieldStep::PickField(picker);
                }
                return Vec::new();
            }

            if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
                ef.step =
                    EditFieldStep::PickField(FieldPickerState::new(&ef.fields, String::new()));
            }
            Vec::new()
        }
        Err(err) => {
            if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
                ef.step = EditFieldStep::LoadError(err);
            }
            Vec::new()
        }
    }
}

fn try_one_shot_single_select(
    meta: &FieldMeta,
    preset: &str,
) -> Option<(String, serde_json::Value)> {
    if meta.allowed_values.is_empty() || meta.schema_type.eq_ignore_ascii_case("array") {
        return None;
    }
    let needle = preset.trim();
    if needle.is_empty() {
        return None;
    }
    let matched = meta
        .allowed_values
        .iter()
        .find(|o| o.name.eq_ignore_ascii_case(needle) || o.id == needle)
        .or_else(|| {
            let lower = needle.to_ascii_lowercase();
            let subs: Vec<_> = meta
                .allowed_values
                .iter()
                .filter(|o| o.name.to_ascii_lowercase().contains(&lower))
                .collect();
            (subs.len() == 1).then_some(subs[0])
        })?;
    let val = if meta.schema_type.eq_ignore_ascii_case("string") {
        serde_json::Value::String(matched.name.clone())
    } else if !matched.id.is_empty() {
        serde_json::json!({ "id": matched.id })
    } else {
        serde_json::json!({ "name": matched.name })
    };
    Some((matched.name.clone(), val))
}

fn choose_edit_field(
    app: &mut App,
    field_meta: FieldMeta,
    preset_value: Option<String>,
) -> Vec<Effect> {
    let (seq, issue_key) = match app.overlay.as_ref() {
        Some(Overlay::EditField(ef)) => (ef.seq, ef.issue_key.clone()),
        _ => return Vec::new(),
    };

    if !is_description_field(&field_meta)
        && let Err(reason) = check_field_edit_support(&field_meta)
    {
        if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
            ef.step = EditFieldStep::FieldLoadError {
                field_meta: Box::new(field_meta),
                preset_value,
                error: reason,
                retryable: false,
            };
        }
        return Vec::new();
    }

    let field_key = field_meta.key.clone();
    if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
        ef.step = EditFieldStep::LoadingFieldValue {
            field_meta: Box::new(field_meta),
            preset_value,
        };
    }

    vec![Effect::FetchIssueField {
        seq,
        key: issue_key,
        field_key,
    }]
}

fn handle_issue_field_loaded(
    app: &mut App,
    seq: u64,
    key: &str,
    field_key: &str,
    result: Result<serde_json::Value, String>,
) -> Vec<Effect> {
    let (field_meta, preset_value) = match app.overlay.as_ref() {
        Some(Overlay::EditField(ef)) if ef.seq == seq && ef.issue_key == key => match &ef.step {
            EditFieldStep::LoadingFieldValue {
                field_meta,
                preset_value,
            } if field_meta.key == field_key => ((**field_meta).clone(), preset_value.clone()),
            _ => return Vec::new(),
        },
        _ => return Vec::new(),
    };

    match result {
        Err(err) => {
            if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
                ef.step = EditFieldStep::FieldLoadError {
                    field_meta: Box::new(field_meta),
                    preset_value,
                    error: err,
                    retryable: true,
                };
            }
            Vec::new()
        }
        Ok(raw_value) => {
            if is_description_field(&field_meta) {
                app.next_composer_seq = app.next_composer_seq.saturating_add(1);
                let composer_seq = app.next_composer_seq;
                let composer = ComposerOverlay::edit_description_from_raw(
                    composer_seq,
                    key.to_string(),
                    app.deployment,
                    raw_value,
                );
                app.overlay = Some(Overlay::Composer(Box::new(composer)));
                return Vec::new();
            }

            match FormState::from_edit_field_with_raw(
                field_meta.clone(),
                &raw_value,
                app.current_user.as_ref(),
                app.deployment,
            ) {
                Ok(mut form) => {
                    if let Some(preset) = preset_value.as_deref() {
                        form.apply_preset_filter(preset);
                    }
                    let initial_user_queries = form.take_initial_user_picker_queries();
                    let initial_query = preset_value.unwrap_or_default();
                    if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
                        ef.step = EditFieldStep::Form {
                            field_meta: Box::new(field_meta),
                            form,
                        };
                    }
                    initial_user_queries
                        .into_iter()
                        .map(|(fk, user_seq)| Effect::SearchAssignableUsers {
                            field_key: fk,
                            issue_key: key.to_string(),
                            query: initial_query.clone(),
                            seq: user_seq,
                            debounce_ms: 0,
                        })
                        .collect()
                }
                Err(reason) => {
                    if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
                        ef.step = EditFieldStep::FieldLoadError {
                            field_meta: Box::new(field_meta),
                            preset_value,
                            error: reason,
                            retryable: false,
                        };
                    }
                    Vec::new()
                }
            }
        }
    }
}

fn handle_edit_field_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    let is_submitting = matches!(
        app.overlay.as_ref(),
        Some(Overlay::EditField(ef)) if ef.submitting
    );
    if is_submitting {
        if key.code == KeyCode::Esc {
            app.overlay = None;
        }
        return Vec::new();
    }

    enum EditAction {
        None,
        Close,
        RetryLoad,
        RetryFieldLoad {
            field_meta: FieldMeta,
            preset_value: Option<String>,
        },
        OpenInBrowser(String),
        Choose(FieldMeta),
        SubmitForm,
        BackToPicker,
        SearchUsers {
            field_key: String,
            issue_key: String,
            query: String,
            seq: u64,
        },
    }

    let action = match app.overlay.as_mut() {
        Some(Overlay::EditField(ef)) => match &mut ef.step {
            EditFieldStep::Loading => {
                if key.code == KeyCode::Esc {
                    EditAction::Close
                } else {
                    EditAction::None
                }
            }
            EditFieldStep::LoadingFieldValue { .. } => {
                if key.code == KeyCode::Esc {
                    if ef.allow_back_to_picker && ef.fields.len() > 1 {
                        EditAction::BackToPicker
                    } else {
                        EditAction::Close
                    }
                } else {
                    EditAction::None
                }
            }
            EditFieldStep::LoadError(_) => match key.code {
                KeyCode::Esc => EditAction::Close,
                KeyCode::Char('r') if !has_non_text_modifier(key.modifiers) => {
                    EditAction::RetryLoad
                }
                KeyCode::Enter => EditAction::RetryLoad,
                _ => EditAction::None,
            },
            EditFieldStep::FieldLoadError {
                field_meta,
                preset_value,
                retryable,
                ..
            } => {
                let plain = !has_non_text_modifier(key.modifiers);
                match key.code {
                    KeyCode::Esc => {
                        if ef.allow_back_to_picker && ef.fields.len() > 1 {
                            EditAction::BackToPicker
                        } else {
                            EditAction::Close
                        }
                    }
                    KeyCode::Char('r' | 'R') if plain && *retryable => EditAction::RetryFieldLoad {
                        field_meta: (**field_meta).clone(),
                        preset_value: preset_value.clone(),
                    },
                    KeyCode::Enter if *retryable => EditAction::RetryFieldLoad {
                        field_meta: (**field_meta).clone(),
                        preset_value: preset_value.clone(),
                    },
                    KeyCode::Char('o' | 'O') if plain => {
                        EditAction::OpenInBrowser(ef.issue_key.clone())
                    }
                    _ => EditAction::None,
                }
            }
            EditFieldStep::PickField(picker) => match key.code {
                KeyCode::Esc => {
                    if !picker.query.is_empty() {
                        picker.query.clear();
                        picker.recompute_fuzzy(&ef.fields);
                        EditAction::None
                    } else {
                        EditAction::Close
                    }
                }
                KeyCode::Up => {
                    picker.move_selection(-1);
                    EditAction::None
                }
                KeyCode::Down => {
                    picker.move_selection(1);
                    EditAction::None
                }
                KeyCode::Char('p' | 'P' | 'k' | 'K')
                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    picker.move_selection(-1);
                    EditAction::None
                }
                KeyCode::Char('n' | 'N' | 'j' | 'J')
                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    picker.move_selection(1);
                    EditAction::None
                }
                KeyCode::Enter => {
                    if let Some(chosen) = picker.selected_field(&ef.fields).cloned() {
                        picker.error = None;
                        EditAction::Choose(chosen)
                    } else {
                        EditAction::None
                    }
                }
                _ => {
                    if picker.query.handle_key(key).changed() {
                        picker.recompute_fuzzy(&ef.fields);
                    }
                    EditAction::None
                }
            },
            EditFieldStep::Form { form, .. } => match form.handle_key(key) {
                FormKeyOutcome::Consumed => EditAction::None,
                FormKeyOutcome::Submit => EditAction::SubmitForm,
                FormKeyOutcome::Cancel => {
                    if ef.allow_back_to_picker && ef.fields.len() > 1 {
                        EditAction::BackToPicker
                    } else {
                        EditAction::Close
                    }
                }
                FormKeyOutcome::SearchUsers {
                    field_key,
                    query,
                    seq,
                } => EditAction::SearchUsers {
                    field_key,
                    issue_key: ef.issue_key.clone(),
                    query,
                    seq,
                },
            },
        },
        _ => EditAction::None,
    };

    match action {
        EditAction::None => Vec::new(),
        EditAction::Close => {
            app.overlay = None;
            Vec::new()
        }
        EditAction::RetryLoad => {
            if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
                ef.step = EditFieldStep::Loading;
                vec![Effect::FetchEditMeta {
                    seq: ef.seq,
                    key: ef.issue_key.clone(),
                }]
            } else {
                Vec::new()
            }
        }
        EditAction::RetryFieldLoad {
            field_meta,
            preset_value,
        } => choose_edit_field(app, field_meta, preset_value),
        EditAction::OpenInBrowser(issue_key) => {
            let url = app.issue_url(&issue_key);
            vec![Effect::OpenBrowser {
                url,
                key: issue_key,
            }]
        }
        EditAction::Choose(field_meta) => choose_edit_field(app, field_meta, None),
        EditAction::BackToPicker => {
            if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
                ef.step =
                    EditFieldStep::PickField(FieldPickerState::new(&ef.fields, String::new()));
            }
            Vec::new()
        }
        EditAction::SearchUsers {
            field_key,
            issue_key,
            query,
            seq,
        } => vec![Effect::SearchAssignableUsers {
            field_key,
            issue_key,
            query,
            seq,
            debounce_ms: USER_SEARCH_DEBOUNCE_MS,
        }],
        EditAction::SubmitForm => submit_edit_field_form(app),
    }
}

fn submit_edit_field_form(app: &mut App) -> Vec<Effect> {
    let deployment = app.deployment;
    let Some(Overlay::EditField(ef)) = app.overlay.as_mut() else {
        return Vec::new();
    };
    let EditFieldStep::Form { field_meta, form } = &mut ef.step else {
        return Vec::new();
    };

    form.resolve_pending_shortcuts();
    if !form.validate() {
        return Vec::new();
    }

    let fields = form.build_edit_fields_payload(deployment);
    let field_label = field_meta.name.clone();
    let effect = Effect::EditIssue {
        seq: ef.seq,
        key: ef.issue_key.clone(),
        field_label,
        fields,
    };
    ef.submitting = true;
    vec![effect]
}

fn handle_issue_edited(
    app: &mut App,
    seq: u64,
    key: &str,
    field_label: &str,
    result: Result<(), FormSubmitError>,
) -> Vec<Effect> {
    let matches_edit_overlay = matches!(
        app.overlay.as_ref(),
        Some(Overlay::EditField(ef)) if ef.seq == seq && ef.issue_key == key
    );
    let matches_desc_composer = matches!(
        app.overlay.as_ref(),
        Some(Overlay::Composer(c)) if c.seq == seq && c.issue_key == key && c.is_edit_description()
    );
    let matches_overlay = matches_edit_overlay || matches_desc_composer;
    let matches_direct = app.overlay.is_none() && app.next_edit_seq == seq;
    if !matches_overlay && !matches_direct {
        return Vec::new();
    }

    match result {
        Ok(()) => {
            if matches_overlay {
                app.overlay = None;
            }
            app.issue_cache.remove(key);
            app.set_toast(Toast {
                message: format!("Updated {field_label} on {key}"),
                level: ToastLevel::Info,
            });

            let mut effects = Vec::new();
            for screen in &mut app.screens {
                if let Screen::Detail(detail) = screen
                    && detail.key == key
                {
                    app.next_detail_seq = app.next_detail_seq.saturating_add(1);
                    let detail_seq = app.next_detail_seq;
                    detail.seq = detail_seq;
                    detail.loading = true;
                    detail.error = None;
                    effects.push(Effect::FetchIssue {
                        seq: detail_seq,
                        key: detail.key.clone(),
                    });
                }
            }
            if app.board.board_id.is_some()
                && let Some(refresh_eff) = start_board_issues_refresh(&mut app.board)
            {
                effects.push(refresh_eff);
            }
            effects.push(start_fresh_search(&mut app.list));
            effects
        }
        Err(submit_err) => {
            let summary = submit_err
                .messages
                .first()
                .cloned()
                .or_else(|| {
                    submit_err
                        .field_errors
                        .iter()
                        .next()
                        .map(|(k, v)| format!("{k}: {v}"))
                })
                .unwrap_or_else(|| "Edit rejected by Jira".to_string());

            if let Some(Overlay::EditField(ef)) = app.overlay.as_mut() {
                ef.submitting = false;
                match &mut ef.step {
                    EditFieldStep::Form { form, .. } => {
                        form.apply_server_errors(submit_err);
                    }
                    EditFieldStep::PickField(picker) => {
                        picker.error = Some(summary.clone());
                    }
                    EditFieldStep::Loading
                    | EditFieldStep::LoadError(_)
                    | EditFieldStep::LoadingFieldValue { .. }
                    | EditFieldStep::FieldLoadError { .. } => {
                        ef.step = EditFieldStep::LoadError(summary.clone());
                    }
                }
            } else if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
                // Keep the draft open and intact on PUT failure!
                c.submitting = false;
                c.pending_save_payload = None;
                c.error = Some(summary.clone());
            }
            app.set_toast(Toast {
                message: format!("Failed to update {field_label} on {key}: {summary}"),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
    }
}

fn handle_composer_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    let deployment = app.deployment;
    let outcome = match app.overlay.as_mut() {
        Some(Overlay::Composer(composer)) => (
            composer.handle_key(key),
            composer.seq,
            composer.issue_key.clone(),
        ),
        _ => return Vec::new(),
    };

    let (key_outcome, seq, issue_key) = outcome;
    match key_outcome {
        ComposerKeyOutcome::Consumed => Vec::new(),
        ComposerKeyOutcome::Close => {
            app.overlay = None;
            Vec::new()
        }
        ComposerKeyOutcome::OpenInBrowser => {
            let url = app.issue_url(&issue_key);
            vec![Effect::OpenBrowser {
                url,
                key: issue_key,
            }]
        }
        ComposerKeyOutcome::RetryLoad => {
            if let Some(Overlay::Composer(composer)) = app.overlay.as_mut()
                && let ComposerTarget::Edit { comment_id } = &composer.target
            {
                let cid = comment_id.clone();
                composer.loading_source = true;
                composer.load_error = None;
                return vec![Effect::FetchComment {
                    seq,
                    key: issue_key,
                    comment_id: cid,
                }];
            }
            Vec::new()
        }
        ComposerKeyOutcome::OpenEditor => {
            let initial_text = match app.overlay.as_ref() {
                Some(Overlay::Composer(c)) => c.markdown_text(),
                _ => return Vec::new(),
            };
            vec![Effect::OpenExternalEditor {
                seq,
                issue_key,
                initial_text,
            }]
        }
        ComposerKeyOutcome::PasteClipboard => {
            vec![Effect::ReadClipboardForComposer { seq, issue_key }]
        }
        ComposerKeyOutcome::SearchMention {
            query,
            seq: mention_seq,
        } => vec![Effect::SearchAssignableUsers {
            field_key: MENTION_SEARCH_FIELD_KEY.to_string(),
            issue_key,
            query,
            seq: mention_seq,
            debounce_ms: USER_SEARCH_DEBOUNCE_MS,
        }],
        ComposerKeyOutcome::SubmitConfirmed(payload) => begin_pre_save_check(app, payload),
        ComposerKeyOutcome::Submit => {
            let Some(Overlay::Composer(composer)) = app.overlay.as_mut() else {
                return Vec::new();
            };
            let markdown = composer.markdown_text();
            match &composer.target {
                ComposerTarget::New => {
                    let Some(body) = compose_body(&markdown, deployment) else {
                        composer.error = Some("Comment cannot be empty.".to_string());
                        return Vec::new();
                    };
                    composer.error = None;
                    composer.submitting = true;
                    vec![Effect::AddComment {
                        seq,
                        key: issue_key,
                        body,
                    }]
                }
                ComposerTarget::Edit { .. } | ComposerTarget::EditDescription => {
                    let allow_empty = matches!(composer.target, ComposerTarget::EditDescription);
                    let Some(session) = composer.lossless.as_ref() else {
                        composer.unpreservable_error = Some(
                            "Original Jira content is unavailable; refusing to save lossily."
                                .to_string(),
                        );
                        return Vec::new();
                    };
                    match session.prepare_save(&markdown, allow_empty) {
                        Ok(SavePlan::Unchanged) => {
                            app.overlay = None;
                            app.set_toast(Toast {
                                message: "No changes to save.".to_string(),
                                level: ToastLevel::Info,
                            });
                            Vec::new()
                        }
                        Ok(SavePlan::NeedsDeleteConfirmation {
                            summary,
                            deleted_count,
                            payload,
                        }) => {
                            composer.confirm_delete = Some(DeleteConfirmState {
                                summary,
                                deleted_count,
                                payload,
                            });
                            Vec::new()
                        }
                        Ok(SavePlan::Ready(payload)) => begin_pre_save_check(app, payload),
                        Err(DocError::EmptyContent) => {
                            composer.error = Some("Comment cannot be empty.".to_string());
                            Vec::new()
                        }
                        Err(err) => {
                            composer.unpreservable_error = Some(err.to_string());
                            Vec::new()
                        }
                    }
                }
                ComposerTarget::IssueDescription { .. } => Vec::new(),
            }
        }
    }
}

fn begin_pre_save_check(app: &mut App, payload: serde_json::Value) -> Vec<Effect> {
    let Some(Overlay::Composer(composer)) = app.overlay.as_mut() else {
        return Vec::new();
    };
    composer.error = None;
    composer.server_conflict = false;
    composer.submitting = true;
    composer.pending_save_payload = Some(payload);
    let seq = composer.seq;
    let key = composer.issue_key.clone();
    match &composer.target {
        ComposerTarget::EditDescription => vec![Effect::CheckDescriptionBeforeSave { seq, key }],
        ComposerTarget::Edit { comment_id } => vec![Effect::CheckCommentBeforeSave {
            seq,
            key,
            comment_id: comment_id.clone(),
        }],
        ComposerTarget::New | ComposerTarget::IssueDescription { .. } => {
            composer.submitting = false;
            composer.pending_save_payload = None;
            Vec::new()
        }
    }
}

fn handle_comment_loaded(
    app: &mut App,
    seq: u64,
    key: &str,
    comment_id: &str,
    result: Result<Comment, String>,
) -> Vec<Effect> {
    let Some(Overlay::Composer(composer)) = app.overlay.as_mut() else {
        return Vec::new();
    };
    let matches = composer.seq == seq
        && composer.issue_key == key
        && matches!(&composer.target, ComposerTarget::Edit { comment_id: cid } if cid == comment_id);
    if !matches {
        return Vec::new();
    }

    match result {
        Ok(comment) => {
            let raw = comment.raw_body.unwrap_or(serde_json::Value::Null);
            composer.apply_loaded_source(raw);
        }
        Err(err) => {
            composer.loading_source = false;
            composer.load_error = Some(err);
        }
    }
    Vec::new()
}

fn handle_description_checked_before_save(
    app: &mut App,
    seq: u64,
    key: &str,
    result: Result<serde_json::Value, String>,
) -> Vec<Effect> {
    let matches = matches!(
        app.overlay.as_ref(),
        Some(Overlay::Composer(c)) if c.seq == seq && c.issue_key == key && c.is_edit_description()
    );
    if !matches {
        return Vec::new();
    }

    match result {
        Err(err) => {
            if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
                c.submitting = false;
                c.pending_save_payload = None;
                c.error = Some(format!("Could not verify server version: {err}"));
            }
            app.set_toast(Toast {
                message: format!("Save aborted for {key}: could not verify server version ({err})"),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
        Ok(server_raw) => {
            let (changed_on_server, payload) = match app.overlay.as_mut() {
                Some(Overlay::Composer(c)) => {
                    let expected = c.lossless.as_ref().map(|s| s.original_raw());
                    let changed = expected != Some(&server_raw);
                    if changed {
                        c.submitting = false;
                        c.pending_save_payload = None;
                        c.server_conflict = true;
                        c.error = Some(
                            "Description changed on Jira since you started editing — not overwritten. Draft kept (Ctrl+O to open in browser)."
                                .to_string(),
                        );
                        (true, None)
                    } else {
                        (false, c.pending_save_payload.take())
                    }
                }
                _ => return Vec::new(),
            };
            if changed_on_server {
                app.set_toast(Toast {
                    message: format!(
                        "Description changed on {key} since editing began; draft kept, nothing overwritten."
                    ),
                    level: ToastLevel::Error,
                });
                return Vec::new();
            }
            let Some(new_desc) = payload else {
                if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
                    c.submitting = false;
                }
                return Vec::new();
            };
            vec![Effect::EditIssue {
                seq,
                key: key.to_string(),
                field_label: "Description".to_string(),
                fields: serde_json::json!({ "description": new_desc }),
            }]
        }
    }
}

fn handle_comment_checked_before_save(
    app: &mut App,
    seq: u64,
    key: &str,
    comment_id: &str,
    result: Result<Comment, String>,
) -> Vec<Effect> {
    let matches = matches!(
        app.overlay.as_ref(),
        Some(Overlay::Composer(c))
            if c.seq == seq
                && c.issue_key == key
                && matches!(&c.target, ComposerTarget::Edit { comment_id: cid } if cid == comment_id)
    );
    if !matches {
        return Vec::new();
    }

    match result {
        Err(err) => {
            if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
                c.submitting = false;
                c.pending_save_payload = None;
                c.error = Some(format!("Could not verify server version: {err}"));
            }
            app.set_toast(Toast {
                message: format!(
                    "Save aborted for {key}: could not verify comment on server ({err})"
                ),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
        Ok(latest_comment) => {
            let server_raw = latest_comment.raw_body.unwrap_or(serde_json::Value::Null);
            let (changed_on_server, body) = match app.overlay.as_mut() {
                Some(Overlay::Composer(c)) => {
                    let expected = c.lossless.as_ref().map(|s| s.original_raw());
                    let changed = expected != Some(&server_raw);
                    if changed {
                        c.submitting = false;
                        c.pending_save_payload = None;
                        c.server_conflict = true;
                        c.error = Some(
                            "Comment changed on Jira since you started editing — not overwritten. Draft kept (Ctrl+O to open in browser)."
                                .to_string(),
                        );
                        (true, None)
                    } else {
                        let draft = c.markdown_text();
                        let body = c.pending_save_payload.take().map(|payload| ComposedBody {
                            markdown: draft,
                            payload,
                        });
                        (false, body)
                    }
                }
                _ => return Vec::new(),
            };
            if changed_on_server {
                app.set_toast(Toast {
                    message: format!(
                        "Comment changed on {key} since editing began; draft kept, nothing overwritten."
                    ),
                    level: ToastLevel::Error,
                });
                return Vec::new();
            }
            let Some(body) = body else {
                if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
                    c.submitting = false;
                }
                return Vec::new();
            };
            vec![Effect::UpdateComment {
                seq,
                key: key.to_string(),
                comment_id: comment_id.to_string(),
                body,
            }]
        }
    }
}

fn handle_palette_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    enum PaletteOutcome {
        None,
        Close,
        Execute(PaletteCommand),
    }

    let outcome = match app.overlay.as_mut() {
        Some(Overlay::Palette(palette)) => match key.code {
            KeyCode::Esc => PaletteOutcome::Close,
            KeyCode::Up => {
                palette.move_selection(-1);
                PaletteOutcome::None
            }
            KeyCode::Down => {
                palette.move_selection(1);
                PaletteOutcome::None
            }
            KeyCode::Char('p' | 'P' | 'k' | 'K')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                palette.move_selection(-1);
                PaletteOutcome::None
            }
            KeyCode::Char('n' | 'N' | 'j' | 'J')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                palette.move_selection(1);
                PaletteOutcome::None
            }
            KeyCode::Tab => {
                palette.autocomplete_selected();
                PaletteOutcome::None
            }
            KeyCode::Enter => match palette.resolve_submit() {
                Ok(Some(PaletteSubmit::Execute(cmd))) => PaletteOutcome::Execute(cmd),
                Ok(Some(PaletteSubmit::Prefill(prefix))) => {
                    palette.query.set_text(prefix);
                    palette.error = None;
                    palette.recompute_fuzzy();
                    PaletteOutcome::None
                }
                Ok(None) => PaletteOutcome::Close,
                Err(err) => {
                    palette.error = Some(err);
                    PaletteOutcome::None
                }
            },
            _ => {
                if palette.query.handle_key(key).changed() {
                    palette.error = None;
                    palette.recompute_fuzzy();
                }
                PaletteOutcome::None
            }
        },
        _ => PaletteOutcome::None,
    };

    match outcome {
        PaletteOutcome::None => Vec::new(),
        PaletteOutcome::Close => {
            app.overlay = None;
            Vec::new()
        }
        PaletteOutcome::Execute(cmd) => {
            app.overlay = None;
            app.execute_palette_command(cmd)
        }
    }
}

fn handle_help_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    let Some(Overlay::Help(help)) = app.overlay.as_mut() else {
        return Vec::new();
    };
    let plain = !has_non_text_modifier(key.modifiers);
    match key.code {
        KeyCode::Esc => {
            app.overlay = None;
        }
        KeyCode::Char('?' | 'q') if plain => {
            app.overlay = None;
        }
        KeyCode::Down => {
            apply_scroll_delta(&mut help.scroll, 1);
        }
        KeyCode::Char('j') if plain => {
            apply_scroll_delta(&mut help.scroll, 1);
        }
        KeyCode::Up => {
            apply_scroll_delta(&mut help.scroll, -1);
        }
        KeyCode::Char('k') if plain => {
            apply_scroll_delta(&mut help.scroll, -1);
        }
        KeyCode::PageDown => {
            apply_scroll_delta(&mut help.scroll, PAGE_JUMP_ROWS as isize);
        }
        KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            apply_scroll_delta(&mut help.scroll, PAGE_JUMP_ROWS as isize);
        }
        KeyCode::PageUp => {
            apply_scroll_delta(&mut help.scroll, -(PAGE_JUMP_ROWS as isize));
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            apply_scroll_delta(&mut help.scroll, -(PAGE_JUMP_ROWS as isize));
        }
        KeyCode::Home => {
            help.scroll = 0;
        }
        KeyCode::Char('g') if plain => {
            help.scroll = 0;
        }
        KeyCode::End => {
            help.scroll = usize::MAX;
        }
        KeyCode::Char('G') if plain => {
            help.scroll = usize::MAX;
        }
        _ => {
            tracing::debug!(
                context = ?KeyContext::Help,
                code = ?key.code,
                modifiers = ?key.modifiers,
                "unmatched key event"
            );
        }
    }
    Vec::new()
}

fn resolve_saved_filter_index(filters: &[SavedFilter], query: &str) -> Option<usize> {
    let needle = query.trim();
    if needle.is_empty() || filters.is_empty() {
        return None;
    }
    if let Ok(num) = needle.parse::<usize>()
        && num >= 1
        && num <= filters.len()
    {
        return Some(num - 1);
    }
    if let Some(exact) = filters
        .iter()
        .position(|f| f.name.eq_ignore_ascii_case(needle))
    {
        return Some(exact);
    }
    let lower = needle.to_ascii_lowercase();
    if let Some(substr) = filters
        .iter()
        .position(|f| f.name.to_ascii_lowercase().contains(&lower))
    {
        return Some(substr);
    }
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(needle, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut best: Option<(u32, usize)> = None;
    for (idx, filter) in filters.iter().enumerate() {
        if let Some(score) = pattern.score(Utf32Str::new(&filter.name, &mut buf), &mut matcher)
            && best.is_none_or(|(best_score, _)| score > best_score)
        {
            best = Some((score, idx));
        }
    }
    best.map(|(_, idx)| idx)
}

fn handle_confirm_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    let plain = !has_non_text_modifier(key.modifiers);
    match key.code {
        KeyCode::Enter => confirm_active_overlay(app),
        KeyCode::Char('y' | 'Y') if plain => confirm_active_overlay(app),
        KeyCode::Esc => cancel_confirm_overlay(app),
        KeyCode::Char('n' | 'N') if plain => cancel_confirm_overlay(app),
        _ => {
            tracing::debug!(
                context = ?KeyContext::Confirm,
                code = ?key.code,
                modifiers = ?key.modifiers,
                "unmatched key event"
            );
            Vec::new()
        }
    }
}

fn confirm_active_overlay(app: &mut App) -> Vec<Effect> {
    let Some(Overlay::Confirm(confirm)) = app.overlay.take() else {
        return Vec::new();
    };
    app.pending_resume_overlay = None;
    match confirm.action {
        ConfirmAction::DeleteComment {
            issue_key,
            comment_id,
        } => vec![Effect::DeleteComment {
            key: issue_key,
            comment_id,
        }],
        ConfirmAction::DiscardAndSwitchProfile { target_profile } => match target_profile {
            Some(name) => app.request_profile_switch(&name),
            None => app.open_profile_picker(),
        },
        ConfirmAction::SwitchToNewProfile { profile_name } => {
            app.request_profile_switch(&profile_name)
        }
    }
}

fn cancel_confirm_overlay(app: &mut App) -> Vec<Effect> {
    let prev = app.overlay.take();
    if let Some(resume) = app.pending_resume_overlay.take() {
        app.overlay = Some(*resume);
    } else if let Some(Overlay::Confirm(ConfirmOverlay {
        action: ConfirmAction::SwitchToNewProfile { profile_name },
        ..
    })) = prev
    {
        app.set_toast(Toast {
            message: format!(
                "Saved profile \"{profile_name}\" (staying on {}).",
                app.profile_name
            ),
            level: ToastLevel::Info,
        });
    }
    Vec::new()
}

fn handle_profile_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    enum ProfileUiAction {
        None,
        Close,
        BackToPicker,
        SwitchTo(String),
        SetDefault(String),
        OpenAddForm,
        TestConnection,
        SaveNewProfile,
    }

    let action = match app.overlay.as_mut() {
        Some(Overlay::Profile(po)) => match po.as_mut() {
            ProfileOverlay::Picker(picker) => match picker.handle_key(key) {
                ProfilePickerKeyOutcome::Consumed => ProfileUiAction::None,
                ProfilePickerKeyOutcome::Close => ProfileUiAction::Close,
                ProfilePickerKeyOutcome::SwitchTo(name) => ProfileUiAction::SwitchTo(name),
                ProfilePickerKeyOutcome::SetDefault(name) => ProfileUiAction::SetDefault(name),
                ProfilePickerKeyOutcome::OpenAddForm => ProfileUiAction::OpenAddForm,
            },
            ProfileOverlay::AddForm(form) => match form.handle_key(key) {
                AddProfileKeyOutcome::Consumed => ProfileUiAction::None,
                AddProfileKeyOutcome::Cancel => ProfileUiAction::BackToPicker,
                AddProfileKeyOutcome::TestConnection => ProfileUiAction::TestConnection,
                AddProfileKeyOutcome::Save => ProfileUiAction::SaveNewProfile,
            },
        },
        _ => ProfileUiAction::None,
    };

    match action {
        ProfileUiAction::None => Vec::new(),
        ProfileUiAction::Close => {
            app.overlay = None;
            Vec::new()
        }
        ProfileUiAction::BackToPicker => {
            app.overlay = Some(Overlay::Profile(Box::new(ProfileOverlay::Picker(
                ProfilePickerState::from_config(&app.config, &app.profile_name, app.deployment),
            ))));
            Vec::new()
        }
        ProfileUiAction::OpenAddForm => {
            app.overlay = Some(Overlay::Profile(Box::new(ProfileOverlay::AddForm(
                Box::default(),
            ))));
            Vec::new()
        }
        ProfileUiAction::SwitchTo(name) => app.request_profile_switch(&name),
        ProfileUiAction::SetDefault(name) => {
            if app.config.default_profile.as_deref() == Some(name.as_str()) {
                app.set_toast(Toast {
                    message: format!("Profile \"{name}\" is already the default."),
                    level: ToastLevel::Info,
                });
                return Vec::new();
            }
            let Some(config_path) = app.config_path.clone() else {
                let msg = "Cannot save default_profile: config file path is not set.".to_string();
                if let Some(Overlay::Profile(po)) = app.overlay.as_mut()
                    && let ProfileOverlay::Picker(picker) = po.as_mut()
                {
                    picker.error = Some(msg.clone());
                }
                app.set_toast(Toast {
                    message: msg,
                    level: ToastLevel::Error,
                });
                return Vec::new();
            };
            vec![Effect::SetDefaultProfile {
                config_path,
                profile_name: name,
            }]
        }
        ProfileUiAction::TestConnection => {
            app.next_profile_seq = app.next_profile_seq.saturating_add(1);
            let seq = app.next_profile_seq;
            let validated = match app.overlay.as_mut() {
                Some(Overlay::Profile(po)) => match po.as_mut() {
                    ProfileOverlay::AddForm(form) => match form.validate_for_connection_test() {
                        Some(profile) => {
                            form.test_seq = seq;
                            form.test_status = ProfileTestStatus::Testing { seq };
                            Some(profile)
                        }
                        None => None,
                    },
                    ProfileOverlay::Picker(_) => None,
                },
                _ => None,
            };
            match validated {
                Some(profile) => vec![Effect::TestProfileConnection {
                    seq,
                    profile: Box::new(profile),
                }],
                None => Vec::new(),
            }
        }
        ProfileUiAction::SaveNewProfile => {
            let existing = app.config.profiles.clone();
            let config_path = app.config_path.clone();
            app.next_profile_seq = app.next_profile_seq.saturating_add(1);
            let seq = app.next_profile_seq;
            let validated = match app.overlay.as_mut() {
                Some(Overlay::Profile(po)) => match po.as_mut() {
                    ProfileOverlay::AddForm(form) => match form.validate_and_build(&existing) {
                        Some((name, profile)) => {
                            let Some(path) = config_path else {
                                form.general_error = Some(
                                    "Cannot save profile: config file path is not set.".to_string(),
                                );
                                return Vec::new();
                            };
                            form.saving = true;
                            form.save_seq = seq;
                            Some((path, name, profile))
                        }
                        None => None,
                    },
                    ProfileOverlay::Picker(_) => None,
                },
                _ => None,
            };
            match validated {
                Some((config_path, profile_name, profile)) => vec![Effect::SaveNewProfile {
                    seq,
                    config_path,
                    profile_name,
                    profile: Box::new(profile),
                }],
                None => Vec::new(),
            }
        }
    }
}

fn handle_comment_submitted(
    app: &mut App,
    seq: u64,
    key: &str,
    is_edit: bool,
    result: Result<Comment, String>,
) -> Vec<Effect> {
    let matches_overlay = matches!(
        app.overlay.as_ref(),
        Some(Overlay::Composer(c)) if c.seq == seq && c.issue_key == key
    );
    if !matches_overlay {
        return Vec::new();
    }

    match result {
        Ok(comment) => {
            app.overlay = None;
            apply_comment_update_to_state(app, key, comment, is_edit);
            let verb = if is_edit { "Updated" } else { "Posted" };
            app.toast = Some(Toast {
                message: format!("{verb} comment on {key}"),
                level: ToastLevel::Info,
            });

            let mut effects = Vec::new();
            for screen in &mut app.screens {
                if let Screen::Detail(detail) = screen
                    && detail.key == key
                {
                    app.next_detail_seq = app.next_detail_seq.saturating_add(1);
                    let detail_seq = app.next_detail_seq;
                    detail.seq = detail_seq;
                    detail.loading = true;
                    detail.error = None;
                    effects.push(Effect::FetchIssue {
                        seq: detail_seq,
                        key: detail.key.clone(),
                    });
                }
            }
            effects
        }
        Err(err) => {
            if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
                c.submitting = false;
                c.error = Some(err.clone());
            }
            let verb = if is_edit { "update" } else { "post" };
            app.toast = Some(Toast {
                message: format!("Failed to {verb} comment on {key}: {err}"),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
    }
}

fn apply_comment_update_to_state(app: &mut App, key: &str, comment: Comment, is_edit: bool) {
    if let Some(cached) = app.issue_cache.get_mut(key) {
        if is_edit {
            if let Some(slot) = cached.comments.iter_mut().find(|c| c.id == comment.id) {
                *slot = comment.clone();
            }
        } else {
            cached.comments.push(comment.clone());
            cached.comment_count = cached
                .comment_count
                .saturating_add(1)
                .max(cached.comments.len());
        }
    }

    for issue in &mut app.list.issues {
        if issue.key == key && !is_edit {
            issue.comment_count = issue.comment_count.saturating_add(1);
        }
    }

    for screen in &mut app.screens {
        if let Screen::Detail(detail) = screen
            && detail.key == key
        {
            if is_edit {
                if let Some(slot) = detail.comments.iter_mut().find(|c| c.id == comment.id) {
                    *slot = comment.clone();
                }
                if let Some(issue) = detail.issue.as_mut()
                    && let Some(slot) = issue.comments.iter_mut().find(|c| c.id == comment.id)
                {
                    *slot = comment.clone();
                }
            } else {
                detail.comments.push(comment.clone());
                let new_total = detail
                    .comments_total
                    .unwrap_or(0)
                    .saturating_add(1)
                    .max(detail.comments.len() as u32);
                detail.comments_total = Some(new_total);
                if let Some(issue) = detail.issue.as_mut() {
                    issue.comments.push(comment.clone());
                    issue.comment_count = issue
                        .comment_count
                        .saturating_add(1)
                        .max(issue.comments.len());
                }
                detail.comments_scroll = usize::MAX;
            }
        }
    }
}

fn handle_comment_deleted(
    app: &mut App,
    key: &str,
    comment_id: &str,
    result: Result<(), String>,
) -> Vec<Effect> {
    match result {
        Ok(()) => {
            if let Some(cached) = app.issue_cache.get_mut(key) {
                let before = cached.comments.len();
                cached.comments.retain(|c| c.id != comment_id);
                if cached.comments.len() < before {
                    cached.comment_count = cached.comment_count.saturating_sub(1);
                }
            }
            for issue in &mut app.list.issues {
                if issue.key == key {
                    issue.comment_count = issue.comment_count.saturating_sub(1);
                }
            }
            for screen in &mut app.screens {
                if let Screen::Detail(detail) = screen
                    && detail.key == key
                {
                    let before = detail.comments.len();
                    detail.comments.retain(|c| c.id != comment_id);
                    if detail.comments.len() < before
                        && let Some(total) = detail.comments_total.as_mut()
                    {
                        *total = total.saturating_sub(1);
                    }
                    if let Some(issue) = detail.issue.as_mut() {
                        let b = issue.comments.len();
                        issue.comments.retain(|c| c.id != comment_id);
                        if issue.comments.len() < b {
                            issue.comment_count = issue.comment_count.saturating_sub(1);
                        }
                    }
                }
            }
            app.toast = Some(Toast {
                message: format!("Deleted comment on {key}"),
                level: ToastLevel::Info,
            });
            Vec::new()
        }
        Err(err) => {
            app.toast = Some(Toast {
                message: format!("Failed to delete comment on {key}: {err}"),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
    }
}

fn handle_external_editor_finished(app: &mut App, seq: u64, result: Result<String, String>) {
    let composer = match app.overlay.as_mut() {
        Some(Overlay::Composer(c)) if c.seq == seq => c.as_mut(),
        Some(Overlay::CreateIssue(ci)) => match &mut ci.step {
            CreateIssueStep::ComposeDescription { composer, .. } if composer.seq == seq => {
                composer.as_mut()
            }
            _ => return,
        },
        _ => return,
    };

    let toast = match result {
        Ok(text) => {
            composer.replace_text(text);
            let editor_name = composer.detected_editor.clone();
            Toast {
                message: format!("Synced draft from {editor_name}"),
                level: ToastLevel::Info,
            }
        }
        Err(err) => {
            composer.error = Some(err.clone());
            Toast {
                message: format!("External editor failed: {err}"),
                level: ToastLevel::Error,
            }
        }
    };
    app.set_toast(toast);
}

fn begin_attachment_upload(
    app: &mut App,
    key: String,
    path: PathBuf,
    filename: String,
    size_bytes: u64,
    source: UploadSource,
) -> Vec<Effect> {
    app.next_upload_seq = app.next_upload_seq.saturating_add(1);
    let seq = app.next_upload_seq;
    app.active_uploads = app.active_uploads.saturating_add(1);

    let size_hint = if size_bytes > 0 {
        format!(" ({})", format_bytes(size_bytes))
    } else {
        String::new()
    };
    app.set_persistent_toast(Toast {
        message: format!("Uploading {filename}{size_hint} to {key}…"),
        level: ToastLevel::Info,
    });

    vec![Effect::UploadAttachment {
        seq,
        key,
        path,
        filename,
        source,
    }]
}

fn handle_upload_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    let outcome = match app.overlay.as_mut() {
        Some(Overlay::UploadAttachment(upload)) => {
            let issue_key = upload.issue_key.clone();
            (upload.handle_key(key), issue_key)
        }
        _ => return Vec::new(),
    };

    match outcome.0 {
        UploadKeyOutcome::Consumed => Vec::new(),
        UploadKeyOutcome::Close => {
            app.overlay = None;
            Vec::new()
        }
        UploadKeyOutcome::Submit {
            path,
            filename,
            size_bytes,
        } => {
            app.overlay = None;
            begin_attachment_upload(
                app,
                outcome.1,
                path,
                filename,
                size_bytes,
                UploadSource::AttachmentTab,
            )
        }
    }
}

fn handle_composer_clipboard_read(
    app: &mut App,
    seq: u64,
    issue_key: String,
    result: Result<ClipboardPayload, String>,
) -> Vec<Effect> {
    let is_description_composer = match app.overlay.as_ref() {
        Some(Overlay::Composer(c)) if c.seq == seq => false,
        Some(Overlay::CreateIssue(ci)) => matches!(
            &ci.step,
            CreateIssueStep::ComposeDescription { composer, .. } if composer.seq == seq
        ),
        _ => {
            // Composer closed before clipboard read finished; clean up any temp PNG file.
            if let Ok(ClipboardPayload::Image { temp_path, .. }) = result {
                return vec![Effect::CleanupTempFile { path: temp_path }];
            }
            return Vec::new();
        }
    };

    match result {
        Ok(ClipboardPayload::Text(text)) => {
            if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
                c.insert_text_at_cursor(&text);
            } else if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut()
                && let CreateIssueStep::ComposeDescription { composer, .. } = &mut ci.step
            {
                composer.insert_text_at_cursor(&text);
            }
            Vec::new()
        }
        Ok(ClipboardPayload::Image {
            temp_path,
            filename,
            byte_len,
            ..
        }) => {
            if is_description_composer {
                app.set_toast(Toast {
                    message: "Create the issue first before pasting image attachments (Jira requires an issue key)."
                        .to_string(),
                    level: ToastLevel::Info,
                });
                return vec![Effect::CleanupTempFile { path: temp_path }];
            }
            if let Some(Overlay::Composer(c)) = app.overlay.as_mut() {
                c.uploading_image = true;
                c.error = None;
            }
            begin_attachment_upload(
                app,
                issue_key,
                temp_path,
                filename,
                byte_len,
                UploadSource::Composer {
                    composer_seq: seq,
                    delete_temp_after: true,
                },
            )
        }
        Err(err) => {
            app.set_toast(Toast {
                message: err,
                level: ToastLevel::Info,
            });
            Vec::new()
        }
    }
}

fn handle_attachment_uploaded(
    app: &mut App,
    _seq: u64,
    key: &str,
    filename: &str,
    source: UploadSource,
    result: Result<Attachment, String>,
) -> Vec<Effect> {
    app.active_uploads = app.active_uploads.saturating_sub(1);

    let composer_seq = match &source {
        UploadSource::Composer { composer_seq, .. } => Some(*composer_seq),
        UploadSource::AttachmentTab => None,
    };

    if let Some(c_seq) = composer_seq
        && let Some(Overlay::Composer(c)) = app.overlay.as_mut()
        && c.seq == c_seq
    {
        c.uploading_image = false;
    }

    match result {
        Ok(attachment) => {
            apply_uploaded_attachment_to_state(
                app,
                key,
                &attachment,
                matches!(source, UploadSource::AttachmentTab),
            );

            let size_label = format_bytes(attachment.size_bytes);
            if let Some(c_seq) = composer_seq {
                if let Some(Overlay::Composer(c)) = app.overlay.as_mut()
                    && c.seq == c_seq
                {
                    let inserted = if c.is_raw_wiki() {
                        format!("!{}|thumbnail!", attachment.filename)
                    } else {
                        format_pasted_image_markdown(&attachment.filename)
                    };
                    c.insert_text_at_cursor(&inserted);
                }
                let toast_msg = if app.deployment.is_cloud() {
                    format!(
                        "Attached {} ({size_label}) & inserted reference (Cloud REST lacks media UUID for inline ADF)",
                        attachment.filename
                    )
                } else {
                    format!(
                        "Attached {} ({size_label}) & inserted !{}|thumbnail!",
                        attachment.filename, attachment.filename
                    )
                };
                app.set_toast(Toast {
                    message: toast_msg,
                    level: ToastLevel::Info,
                });
            } else {
                app.set_toast(Toast {
                    message: format!("Uploaded {} ({size_label}) to {key}", attachment.filename),
                    level: ToastLevel::Info,
                });
            }

            let mut effects = Vec::new();
            for screen in &mut app.screens {
                if let Screen::Detail(detail) = screen
                    && detail.key == key
                {
                    app.next_detail_seq = app.next_detail_seq.saturating_add(1);
                    let detail_seq = app.next_detail_seq;
                    detail.seq = detail_seq;
                    detail.loading = true;
                    detail.error = None;
                    effects.push(Effect::FetchIssue {
                        seq: detail_seq,
                        key: detail.key.clone(),
                    });
                }
            }
            effects.extend(plan_visible_media_effects(app));
            effects
        }
        Err(err) => {
            if let Some(c_seq) = composer_seq
                && let Some(Overlay::Composer(c)) = app.overlay.as_mut()
                && c.seq == c_seq
            {
                c.error = Some(format!("Image upload failed: {err}"));
            }
            app.set_toast(Toast {
                message: format!("Upload failed for {filename}: {err}"),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
    }
}

fn apply_uploaded_attachment_to_state(
    app: &mut App,
    key: &str,
    attachment: &Attachment,
    select_on_attachments_tab: bool,
) {
    let is_image = attachment.is_image();

    if let Some(cached) = app.issue_cache.get_mut(key) {
        if !cached.attachments.iter().any(|a| a.id == attachment.id) {
            cached.attachments.push(attachment.clone());
        }
        cached.attachment_count = cached.attachments.len();
        cached.image_count = cached.attachments.iter().filter(|a| a.is_image()).count();
    }

    for issue in &mut app.list.issues {
        if issue.key == key {
            issue.attachment_count = issue.attachment_count.saturating_add(1);
            if is_image {
                issue.image_count = issue.image_count.saturating_add(1);
            }
        }
    }

    for screen in &mut app.screens {
        if let Screen::Detail(detail) = screen
            && detail.key == key
            && let Some(issue) = detail.issue.as_mut()
        {
            if !issue.attachments.iter().any(|a| a.id == attachment.id) {
                issue.attachments.push(attachment.clone());
            }
            issue.attachment_count = issue.attachments.len();
            issue.image_count = issue.attachments.iter().filter(|a| a.is_image()).count();
            if select_on_attachments_tab && detail.tab == DetailTab::Attachments {
                detail.attachment_selected = issue.attachments.len().saturating_sub(1);
            }
        }
    }
}

fn project_key_from_issue_key(key: &str) -> Option<String> {
    let (prefix, _) = key.trim().split_once('-')?;
    let clean = prefix.trim();
    (!clean.is_empty()).then(|| clean.to_ascii_uppercase())
}

fn handle_create_issue_types_loaded(
    app: &mut App,
    seq: u64,
    project: &str,
    result: Result<Vec<IssueTypeMeta>, String>,
) -> Vec<Effect> {
    let matches_overlay = matches!(
        app.overlay.as_ref(),
        Some(Overlay::CreateIssue(ci)) if ci.seq == seq && ci.project == project
    );
    if !matches_overlay {
        return Vec::new();
    }

    match result {
        Ok(issue_types) => {
            if issue_types.is_empty() {
                if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                    ci.step = CreateIssueStep::LoadIssueTypesError(format!(
                        "No creatable issue types returned for project {project}."
                    ));
                }
                return Vec::new();
            }

            let (is_subtask, target_hint) = match app.overlay.as_ref() {
                Some(Overlay::CreateIssue(ci)) => (ci.is_subtask(), ci.target_hint.clone()),
                _ => return Vec::new(),
            };

            let mut picker = CreateIssueTypePickerState::new(
                &issue_types,
                &app.templates,
                is_subtask,
                String::new(),
            );
            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                ci.issue_types = issue_types;
            }

            if let Some(hint) = target_hint {
                if let Some(idx) = resolve_create_picker_hint(&picker.items, &hint) {
                    let chosen = picker.items[idx].clone();
                    return choose_create_picker_item(app, chosen);
                }
                picker.query.set_text(hint);
                picker.recompute_fuzzy();
            } else if is_subtask && picker.items.len() == 1 {
                let chosen = picker.items[0].clone();
                return choose_create_picker_item(app, chosen);
            }

            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                ci.step = CreateIssueStep::PickIssueType(picker);
            }
            Vec::new()
        }
        Err(err) => {
            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                ci.step = CreateIssueStep::LoadIssueTypesError(err);
            }
            Vec::new()
        }
    }
}

fn choose_create_picker_item(app: &mut App, item: CreatePickerItem) -> Vec<Effect> {
    let issue_type = item.issue_type().clone();
    let template = item.template().cloned();
    let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() else {
        return Vec::new();
    };
    let seq = ci.seq;
    let project = ci.project.clone();
    let issue_type_id = if issue_type.id.is_empty() {
        issue_type.name.clone()
    } else {
        issue_type.id.clone()
    };
    ci.step = CreateIssueStep::LoadingFields {
        issue_type,
        template,
    };
    vec![Effect::FetchCreateMeta {
        seq,
        project,
        issue_type_id,
    }]
}

fn handle_create_meta_loaded(
    app: &mut App,
    seq: u64,
    project: &str,
    issue_type_id: &str,
    result: Result<Vec<FieldMeta>, String>,
) -> Vec<Effect> {
    let matches_overlay = matches!(
        app.overlay.as_ref(),
        Some(Overlay::CreateIssue(ci))
            if ci.seq == seq
                && ci.project == project
                && matches!(
                    &ci.step,
                    CreateIssueStep::LoadingFields { issue_type, .. }
                        if issue_type.id == issue_type_id || issue_type.name == issue_type_id
                )
    );
    if !matches_overlay {
        return Vec::new();
    }

    let current_user = app.current_user.clone();
    let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() else {
        return Vec::new();
    };
    let (issue_type, template) = match &ci.step {
        CreateIssueStep::LoadingFields {
            issue_type,
            template,
        } => (issue_type.clone(), template.clone()),
        _ => return Vec::new(),
    };

    match result {
        Ok(fields_meta) => {
            let mut form = FormState::from_create_fields(
                &fields_meta,
                ci.parent_key.as_deref(),
                template.as_ref(),
                current_user.as_ref(),
            );
            let initial_user_queries = form.take_initial_user_picker_queries();
            let template_name = template.map(|t| t.name);
            let proj = ci.project.clone();
            ci.step = CreateIssueStep::Form {
                issue_type,
                template_name,
                form,
            };
            initial_user_queries
                .into_iter()
                .map(|(field_key, user_seq)| Effect::SearchAssignableUsers {
                    field_key,
                    issue_key: proj.clone(),
                    query: String::new(),
                    seq: user_seq,
                    debounce_ms: 0,
                })
                .collect()
        }
        Err(err) => {
            ci.step = CreateIssueStep::LoadFieldsError {
                issue_type,
                template,
                error: err,
            };
            Vec::new()
        }
    }
}

fn handle_create_issue_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    let is_submitting = matches!(
        app.overlay.as_ref(),
        Some(Overlay::CreateIssue(ci)) if ci.submitting
    );
    if is_submitting {
        if key.code == KeyCode::Esc {
            app.overlay = None;
        }
        return Vec::new();
    }

    // Handle embedded Markdown composer step separately for clean ownership transitions.
    if matches!(
        app.overlay.as_ref(),
        Some(Overlay::CreateIssue(ci)) if matches!(ci.step, CreateIssueStep::ComposeDescription { .. })
    ) {
        return handle_create_description_composer_key(app, key);
    }

    enum CreateAction {
        None,
        Close,
        LoadProject(String),
        RetryIssueTypes,
        EditProject,
        ChooseItem(CreatePickerItem),
        RetryFields,
        BackToPicker,
        OpenDescriptionComposer,
        SubmitForm,
        SearchUsers {
            field_key: String,
            project: String,
            query: String,
            seq: u64,
        },
    }

    let action = match app.overlay.as_mut() {
        Some(Overlay::CreateIssue(ci)) => {
            let is_subtask = ci.is_subtask();
            let issue_types_len = ci.issue_types.len();
            let project_for_search = ci.project.clone();
            match &mut ci.step {
                CreateIssueStep::EnterProject {
                    project_input,
                    error,
                } => match key.code {
                    KeyCode::Esc => CreateAction::Close,
                    KeyCode::Enter => {
                        let clean = project_input.trim().to_ascii_uppercase();
                        if clean.is_empty() {
                            *error = Some("Enter a Jira project key (e.g. PROJ).".to_string());
                            CreateAction::None
                        } else {
                            CreateAction::LoadProject(clean)
                        }
                    }
                    _ => {
                        if project_input
                            .handle_key_filtered(key, |c| {
                                (c.is_ascii_alphanumeric() || c == '_')
                                    .then(|| c.to_ascii_uppercase())
                            })
                            .changed()
                        {
                            *error = None;
                        }
                        CreateAction::None
                    }
                },
                CreateIssueStep::LoadingIssueTypes => {
                    if key.code == KeyCode::Esc {
                        CreateAction::Close
                    } else {
                        CreateAction::None
                    }
                }
                CreateIssueStep::LoadIssueTypesError(_) => match key.code {
                    KeyCode::Esc => CreateAction::Close,
                    KeyCode::Enter => CreateAction::RetryIssueTypes,
                    KeyCode::Char('r') if !has_non_text_modifier(key.modifiers) => {
                        CreateAction::RetryIssueTypes
                    }
                    KeyCode::Tab if !is_subtask => CreateAction::EditProject,
                    KeyCode::Char('p') if !is_subtask && !has_non_text_modifier(key.modifiers) => {
                        CreateAction::EditProject
                    }
                    _ => CreateAction::None,
                },
                CreateIssueStep::PickIssueType(picker) => match key.code {
                    KeyCode::Esc => {
                        if !picker.query.is_empty() {
                            picker.query.clear();
                            picker.recompute_fuzzy();
                            CreateAction::None
                        } else {
                            CreateAction::Close
                        }
                    }
                    KeyCode::Tab if !is_subtask => CreateAction::EditProject,
                    KeyCode::Up => {
                        picker.move_selection(-1);
                        CreateAction::None
                    }
                    KeyCode::Down => {
                        picker.move_selection(1);
                        CreateAction::None
                    }
                    KeyCode::Char('p' | 'P' | 'k' | 'K')
                        if key.modifiers.contains(KeyModifiers::CONTROL) =>
                    {
                        picker.move_selection(-1);
                        CreateAction::None
                    }
                    KeyCode::Char('n' | 'N' | 'j' | 'J')
                        if key.modifiers.contains(KeyModifiers::CONTROL) =>
                    {
                        picker.move_selection(1);
                        CreateAction::None
                    }
                    KeyCode::Enter => {
                        if let Some(chosen) = picker.selected_item().cloned() {
                            picker.error = None;
                            CreateAction::ChooseItem(chosen)
                        } else {
                            CreateAction::None
                        }
                    }
                    _ => {
                        if picker.query.handle_key(key).changed() {
                            picker.recompute_fuzzy();
                        }
                        CreateAction::None
                    }
                },
                CreateIssueStep::LoadingFields { .. } => {
                    if key.code == KeyCode::Esc {
                        if issue_types_len > 0 {
                            CreateAction::BackToPicker
                        } else {
                            CreateAction::Close
                        }
                    } else {
                        CreateAction::None
                    }
                }
                CreateIssueStep::LoadFieldsError { .. } => match key.code {
                    KeyCode::Esc => {
                        if issue_types_len > 0 {
                            CreateAction::BackToPicker
                        } else {
                            CreateAction::Close
                        }
                    }
                    KeyCode::Enter => CreateAction::RetryFields,
                    KeyCode::Char('r') if !has_non_text_modifier(key.modifiers) => {
                        CreateAction::RetryFields
                    }
                    _ => CreateAction::None,
                },
                CreateIssueStep::Form { form, .. } => {
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('e' | 'E' | 'g' | 'G'))
                        && form.has_description_field()
                    {
                        CreateAction::OpenDescriptionComposer
                    } else {
                        match form.handle_key(key) {
                            FormKeyOutcome::Consumed => CreateAction::None,
                            FormKeyOutcome::Submit => CreateAction::SubmitForm,
                            FormKeyOutcome::Cancel => {
                                if issue_types_len > 1 {
                                    CreateAction::BackToPicker
                                } else {
                                    CreateAction::Close
                                }
                            }
                            FormKeyOutcome::SearchUsers {
                                field_key,
                                query,
                                seq,
                            } => CreateAction::SearchUsers {
                                field_key,
                                project: project_for_search,
                                query,
                                seq,
                            },
                        }
                    }
                }
                CreateIssueStep::ComposeDescription { .. } => CreateAction::None,
            }
        }
        _ => CreateAction::None,
    };

    match action {
        CreateAction::None => Vec::new(),
        CreateAction::Close => {
            app.overlay = None;
            Vec::new()
        }
        CreateAction::LoadProject(project) => {
            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                ci.project = project.clone();
                ci.issue_types.clear();
                ci.step = CreateIssueStep::LoadingIssueTypes;
                vec![Effect::FetchCreateIssueTypes {
                    seq: ci.seq,
                    project,
                }]
            } else {
                Vec::new()
            }
        }
        CreateAction::RetryIssueTypes => {
            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                ci.step = CreateIssueStep::LoadingIssueTypes;
                vec![Effect::FetchCreateIssueTypes {
                    seq: ci.seq,
                    project: ci.project.clone(),
                }]
            } else {
                Vec::new()
            }
        }
        CreateAction::EditProject => {
            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                ci.step = CreateIssueStep::EnterProject {
                    project_input: TextInput::new(ci.project.clone()),
                    error: None,
                };
            }
            Vec::new()
        }
        CreateAction::ChooseItem(item) => choose_create_picker_item(app, item),
        CreateAction::RetryFields => {
            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut()
                && let CreateIssueStep::LoadFieldsError {
                    issue_type,
                    template,
                    ..
                } = &ci.step
            {
                let it = issue_type.clone();
                let tpl = template.clone();
                let it_id = if it.id.is_empty() {
                    it.name.clone()
                } else {
                    it.id.clone()
                };
                let seq = ci.seq;
                let project = ci.project.clone();
                ci.step = CreateIssueStep::LoadingFields {
                    issue_type: it,
                    template: tpl,
                };
                vec![Effect::FetchCreateMeta {
                    seq,
                    project,
                    issue_type_id: it_id,
                }]
            } else {
                Vec::new()
            }
        }
        CreateAction::BackToPicker => {
            let templates = app.templates.clone();
            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                let picker = CreateIssueTypePickerState::new(
                    &ci.issue_types,
                    &templates,
                    ci.is_subtask(),
                    String::new(),
                );
                ci.step = CreateIssueStep::PickIssueType(picker);
            }
            Vec::new()
        }
        CreateAction::OpenDescriptionComposer => {
            let deployment = app.deployment;
            app.next_composer_seq = app.next_composer_seq.saturating_add(1);
            let composer_seq = app.next_composer_seq;
            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                let project = ci.project.clone();
                let prev = std::mem::replace(&mut ci.step, CreateIssueStep::LoadingIssueTypes);
                if let CreateIssueStep::Form {
                    issue_type,
                    template_name,
                    form,
                } = prev
                {
                    let initial_markdown = form.description_text();
                    let composer = ComposerOverlay::issue_description(
                        composer_seq,
                        project,
                        issue_type.name.clone(),
                        deployment,
                        initial_markdown,
                    );
                    ci.step = CreateIssueStep::ComposeDescription {
                        issue_type,
                        template_name,
                        form,
                        composer: Box::new(composer),
                    };
                } else {
                    ci.step = prev;
                }
            }
            Vec::new()
        }
        CreateAction::SearchUsers {
            field_key,
            project,
            query,
            seq,
        } => vec![Effect::SearchAssignableUsers {
            field_key,
            issue_key: project,
            query,
            seq,
            debounce_ms: USER_SEARCH_DEBOUNCE_MS,
        }],
        CreateAction::SubmitForm => submit_create_issue_form(app),
    }
}

fn handle_create_description_composer_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    let outcome = {
        let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() else {
            return Vec::new();
        };
        let CreateIssueStep::ComposeDescription { composer, .. } = &mut ci.step else {
            return Vec::new();
        };
        let project = ci.project.clone();
        let composer_seq = composer.seq;
        let outcome = composer.handle_key(key);
        let text = match outcome {
            ComposerKeyOutcome::Submit | ComposerKeyOutcome::OpenEditor => composer.markdown_text(),
            _ => String::new(),
        };
        (outcome, project, composer_seq, text)
    };

    match outcome.0 {
        ComposerKeyOutcome::Consumed => Vec::new(),
        ComposerKeyOutcome::Close => {
            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                let prev = std::mem::replace(&mut ci.step, CreateIssueStep::LoadingIssueTypes);
                if let CreateIssueStep::ComposeDescription {
                    issue_type,
                    template_name,
                    form,
                    ..
                } = prev
                {
                    ci.step = CreateIssueStep::Form {
                        issue_type,
                        template_name,
                        form,
                    };
                } else {
                    ci.step = prev;
                }
            }
            Vec::new()
        }
        ComposerKeyOutcome::Submit => {
            let markdown = outcome.3;
            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                let prev = std::mem::replace(&mut ci.step, CreateIssueStep::LoadingIssueTypes);
                if let CreateIssueStep::ComposeDescription {
                    issue_type,
                    template_name,
                    mut form,
                    ..
                } = prev
                {
                    form.set_description_text(markdown);
                    ci.step = CreateIssueStep::Form {
                        issue_type,
                        template_name,
                        form,
                    };
                } else {
                    ci.step = prev;
                }
            }
            Vec::new()
        }
        ComposerKeyOutcome::OpenEditor => vec![Effect::OpenExternalEditor {
            seq: outcome.2,
            issue_key: outcome.1,
            initial_text: outcome.3,
        }],
        ComposerKeyOutcome::PasteClipboard => vec![Effect::ReadClipboardForComposer {
            seq: outcome.2,
            issue_key: outcome.1,
        }],
        ComposerKeyOutcome::SearchMention { query, seq } => vec![Effect::SearchAssignableUsers {
            field_key: MENTION_SEARCH_FIELD_KEY.to_string(),
            issue_key: outcome.1,
            query,
            seq,
            debounce_ms: USER_SEARCH_DEBOUNCE_MS,
        }],
        ComposerKeyOutcome::SubmitConfirmed(_)
        | ComposerKeyOutcome::RetryLoad
        | ComposerKeyOutcome::OpenInBrowser => Vec::new(),
    }
}

fn submit_create_issue_form(app: &mut App) -> Vec<Effect> {
    let deployment = app.deployment;
    let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() else {
        return Vec::new();
    };
    let CreateIssueStep::Form {
        issue_type, form, ..
    } = &mut ci.step
    else {
        return Vec::new();
    };

    form.resolve_pending_shortcuts();
    if !form.validate() {
        return Vec::new();
    }

    let mut payload = form.build_fields_payload(deployment);
    let Some(obj) = payload.as_object_mut() else {
        return Vec::new();
    };
    obj.insert(
        "project".to_string(),
        serde_json::json!({ "key": ci.project }),
    );
    let it_val = if !issue_type.id.is_empty() {
        serde_json::json!({ "id": issue_type.id })
    } else {
        serde_json::json!({ "name": issue_type.name })
    };
    obj.insert("issuetype".to_string(), it_val);
    if let Some(parent_key) = &ci.parent_key {
        obj.insert(
            "parent".to_string(),
            serde_json::json!({ "key": parent_key }),
        );
    }

    let summary = form.summary_text();
    let effect = Effect::CreateIssue {
        seq: ci.seq,
        project: ci.project.clone(),
        issue_type_name: issue_type.name.clone(),
        summary,
        parent_key: ci.parent_key.clone(),
        fields: payload,
    };
    ci.submitting = true;
    vec![effect]
}

fn handle_issue_created(
    app: &mut App,
    seq: u64,
    project: &str,
    issue_type_name: &str,
    summary: &str,
    parent_key: Option<String>,
    result: Result<Issue, FormSubmitError>,
) -> Vec<Effect> {
    let matches_overlay = matches!(
        app.overlay.as_ref(),
        Some(Overlay::CreateIssue(ci)) if ci.seq == seq && ci.project == project
    );
    if !matches_overlay {
        return Vec::new();
    }

    match result {
        Ok(mut created) => {
            app.overlay = None;
            let key = created.key.clone();
            if created.summary.is_empty() && !summary.is_empty() {
                created.summary = summary.to_string();
            }
            if created.issue_type.is_empty() && !issue_type_name.is_empty() {
                created.issue_type = issue_type_name.to_string();
            }
            if let Some(ref pkey) = parent_key
                && created.parent.is_none()
            {
                created.parent = Some(IssueStub {
                    key: pkey.clone(),
                    ..IssueStub::default()
                });
                created.epic_key = Some(pkey.clone());
            }

            let toast_msg = match &parent_key {
                Some(pkey) => format!("Created sub-task {key} under {pkey}"),
                None => format!("Created {key} ({issue_type_name})"),
            };
            app.set_toast(Toast {
                message: toast_msg,
                level: ToastLevel::Info,
            });

            let mut effects = Vec::new();
            // Refresh any open parent Detail screen so the new sub-task shows up on Esc back.
            if let Some(ref pkey) = parent_key {
                app.issue_cache.remove(pkey);
                for screen in &mut app.screens {
                    if let Screen::Detail(detail) = screen
                        && detail.key == *pkey
                    {
                        app.next_detail_seq = app.next_detail_seq.saturating_add(1);
                        let detail_seq = app.next_detail_seq;
                        detail.seq = detail_seq;
                        detail.loading = true;
                        detail.error = None;
                        effects.push(Effect::FetchIssue {
                            seq: detail_seq,
                            key: detail.key.clone(),
                        });
                    }
                }
            }

            // Push Detail screen of the newly created issue (fetches full issue details).
            effects.extend(push_detail_screen(app, key, Some(created)));
            // Refresh list in background so the new issue appears in the table.
            if app.board.board_id.is_some()
                && let Some(refresh_eff) = start_board_issues_refresh(&mut app.board)
            {
                effects.push(refresh_eff);
            }
            effects.push(start_fresh_search(&mut app.list));
            effects
        }
        Err(submit_err) => {
            let summary_msg = submit_err
                .messages
                .first()
                .cloned()
                .or_else(|| {
                    submit_err
                        .field_errors
                        .iter()
                        .next()
                        .map(|(k, v)| format!("{k}: {v}"))
                })
                .unwrap_or_else(|| "Issue creation rejected by Jira".to_string());

            if let Some(Overlay::CreateIssue(ci)) = app.overlay.as_mut() {
                ci.submitting = false;
                match &mut ci.step {
                    CreateIssueStep::Form { form, .. } => {
                        form.apply_server_errors(submit_err);
                    }
                    CreateIssueStep::PickIssueType(picker) => {
                        picker.error = Some(summary_msg.clone());
                    }
                    _ => {}
                }
            }
            app.set_toast(Toast {
                message: format!("Failed to create issue in {project}: {summary_msg}"),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
    }
}

fn apply_board_action(app: &mut App, action: Action) -> Vec<Effect> {
    match action {
        Action::PrevColumn => {
            app.board.move_column(-1, app.terminal_size.0);
            Vec::new()
        }
        Action::NextColumn => {
            app.board.move_column(1, app.terminal_size.0);
            Vec::new()
        }
        Action::MoveDown => {
            app.board.move_card(1);
            maybe_paginate_board(&mut app.board)
        }
        Action::MoveUp => {
            app.board.move_card(-1);
            Vec::new()
        }
        Action::JumpTop => {
            app.board.jump_top();
            Vec::new()
        }
        Action::JumpBottom => {
            app.board.jump_bottom();
            maybe_paginate_board(&mut app.board)
        }
        Action::MoveCardLeft => app.move_board_card(-1),
        Action::MoveCardRight => app.move_board_card(1),
        Action::OpenSelected => {
            if let Some(issue) = app.board.selected_issue().cloned() {
                push_detail_screen(app, issue.key.clone(), Some(issue))
            } else {
                Vec::new()
            }
        }
        Action::SwitchToList => {
            app.switch_to_list();
            Vec::new()
        }
        Action::StartFuzzyFilter => {
            app.board.filter_input_active = true;
            Vec::new()
        }
        Action::CycleAssigneeFilter => {
            app.board.cycle_assignee_filter();
            Vec::new()
        }
        Action::PickBoard => app.open_board_picker(String::new()),
        Action::Refresh => {
            if let Some(board_id) = app.board.board_id {
                app.activate_board(board_id, None)
            } else {
                app.open_board_picker(String::new())
            }
        }
        _ => Vec::new(),
    }
}

fn handle_board_filter_input(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    match key.code {
        KeyCode::Esc => {
            app.board.fuzzy_query.clear();
            app.board.filter_input_active = false;
            app.board.clamp_selections();
        }
        KeyCode::Enter => {
            app.board.filter_input_active = false;
            app.board.clamp_selections();
        }
        _ => {
            if app.board.fuzzy_query.handle_key(key).changed() {
                app.board.clamp_selections();
            }
        }
    }
    Vec::new()
}

fn handle_board_picker_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    enum PickerAction {
        None,
        Close,
        Retry,
        Select(Board),
    }

    let action = match app.overlay.as_mut() {
        Some(Overlay::BoardPicker(bp)) => match &mut bp.step {
            BoardPickerStep::Loading => {
                if key.code == KeyCode::Esc {
                    PickerAction::Close
                } else {
                    PickerAction::None
                }
            }
            BoardPickerStep::LoadError(_) => match key.code {
                KeyCode::Esc => PickerAction::Close,
                KeyCode::Enter => PickerAction::Retry,
                KeyCode::Char('r') if !has_non_text_modifier(key.modifiers) => PickerAction::Retry,
                _ => PickerAction::None,
            },
            BoardPickerStep::Pick(picker) => match key.code {
                KeyCode::Esc => {
                    if !picker.query.is_empty() {
                        picker.query.clear();
                        picker.recompute_fuzzy(&bp.boards);
                        PickerAction::None
                    } else {
                        PickerAction::Close
                    }
                }
                KeyCode::Up => {
                    picker.move_selection(-1);
                    PickerAction::None
                }
                KeyCode::Down => {
                    picker.move_selection(1);
                    PickerAction::None
                }
                KeyCode::Char('p' | 'P' | 'k' | 'K')
                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    picker.move_selection(-1);
                    PickerAction::None
                }
                KeyCode::Char('n' | 'N' | 'j' | 'J')
                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    picker.move_selection(1);
                    PickerAction::None
                }
                KeyCode::Enter => {
                    if let Some(board) = picker.selected_board(&bp.boards).cloned() {
                        PickerAction::Select(board)
                    } else {
                        PickerAction::None
                    }
                }
                _ => {
                    if picker.query.handle_key(key).changed() {
                        picker.recompute_fuzzy(&bp.boards);
                    }
                    PickerAction::None
                }
            },
        },
        _ => PickerAction::None,
    };

    match action {
        PickerAction::None => Vec::new(),
        PickerAction::Close => {
            app.overlay = None;
            Vec::new()
        }
        PickerAction::Retry => {
            let project_key = app.default_project.clone();
            if let Some(Overlay::BoardPicker(bp)) = app.overlay.as_mut() {
                bp.step = BoardPickerStep::Loading;
                vec![Effect::FetchBoards {
                    seq: bp.seq,
                    project_key,
                }]
            } else {
                Vec::new()
            }
        }
        PickerAction::Select(board) => {
            app.overlay = None;
            app.activate_board(board.id, Some(&board))
        }
    }
}

fn handle_link_picker_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    enum LinkAction {
        None,
        Close,
        Open { url: String, label: String },
        Copy(String),
    }

    let action = match app.overlay.as_mut() {
        Some(Overlay::LinkPicker(picker)) => match key.code {
            KeyCode::Esc => {
                if !picker.query.is_empty() {
                    picker.query.clear();
                    picker.recompute_fuzzy();
                    LinkAction::None
                } else {
                    LinkAction::Close
                }
            }
            KeyCode::Up => {
                picker.move_selection(-1);
                LinkAction::None
            }
            KeyCode::Down => {
                picker.move_selection(1);
                LinkAction::None
            }
            KeyCode::PageUp => {
                picker.move_selection(-(PAGE_JUMP_ROWS as isize));
                LinkAction::None
            }
            KeyCode::PageDown => {
                picker.move_selection(PAGE_JUMP_ROWS as isize);
                LinkAction::None
            }
            KeyCode::Home => {
                picker.selected = 0;
                LinkAction::None
            }
            KeyCode::End => {
                if !picker.filtered_indices.is_empty() {
                    picker.selected = picker.filtered_indices.len() - 1;
                }
                LinkAction::None
            }
            KeyCode::Char('p' | 'P' | 'k' | 'K')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                picker.move_selection(-1);
                LinkAction::None
            }
            KeyCode::Char('n' | 'N' | 'j' | 'J')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                picker.move_selection(1);
                LinkAction::None
            }
            KeyCode::Char('y' | 'Y') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(link) = picker.selected_link() {
                    LinkAction::Copy(link.url.clone())
                } else {
                    LinkAction::None
                }
            }
            KeyCode::Enter => {
                if let Some(link) = picker.selected_link() {
                    LinkAction::Open {
                        url: link.url.clone(),
                        label: escape_control_chars(&link.text),
                    }
                } else {
                    LinkAction::None
                }
            }
            _ => {
                if picker.query.handle_key(key).changed() {
                    picker.recompute_fuzzy();
                }
                LinkAction::None
            }
        },
        _ => LinkAction::None,
    };

    match action {
        LinkAction::None => Vec::new(),
        LinkAction::Close => {
            app.overlay = None;
            Vec::new()
        }
        LinkAction::Copy(url) => {
            app.overlay = None;
            vec![Effect::CopyToClipboard {
                label: "URL",
                text: url,
            }]
        }
        LinkAction::Open { url, label } => match validate_openable_url(&url) {
            Ok(()) => {
                app.overlay = None;
                vec![Effect::OpenBrowser { url, key: label }]
            }
            Err(reason) => {
                app.set_toast(Toast {
                    message: reason,
                    level: ToastLevel::Error,
                });
                Vec::new()
            }
        },
    }
}

fn handle_status_picker_overlay_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    enum StatusAction {
        None,
        Close,
        Retry,
        Apply(Vec<String>),
    }

    let action = match app.overlay.as_mut() {
        Some(Overlay::StatusPicker(sp)) => match &mut sp.step {
            StatusPickerStep::Loading => {
                if key.code == KeyCode::Esc {
                    StatusAction::Close
                } else {
                    StatusAction::None
                }
            }
            StatusPickerStep::LoadError(_) => match key.code {
                KeyCode::Esc => StatusAction::Close,
                KeyCode::Enter => StatusAction::Retry,
                KeyCode::Char('r' | 'R') if !has_non_text_modifier(key.modifiers) => {
                    StatusAction::Retry
                }
                _ => StatusAction::None,
            },
            StatusPickerStep::Pick(picker) => match key.code {
                KeyCode::Esc => {
                    if !picker.query.is_empty() {
                        picker.query.clear();
                        picker.recompute_fuzzy(&sp.statuses);
                        StatusAction::None
                    } else {
                        StatusAction::Close
                    }
                }
                KeyCode::Up => {
                    picker.move_selection(-1);
                    StatusAction::None
                }
                KeyCode::Down => {
                    picker.move_selection(1);
                    StatusAction::None
                }
                KeyCode::PageUp => {
                    picker.move_selection(-(PAGE_JUMP_ROWS as isize));
                    StatusAction::None
                }
                KeyCode::PageDown => {
                    picker.move_selection(PAGE_JUMP_ROWS as isize);
                    StatusAction::None
                }
                KeyCode::Char('p' | 'P' | 'k' | 'K')
                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    picker.move_selection(-1);
                    StatusAction::None
                }
                KeyCode::Char('n' | 'N' | 'j' | 'J')
                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    picker.move_selection(1);
                    StatusAction::None
                }
                KeyCode::Char(' ') if !has_non_text_modifier(key.modifiers) => {
                    picker.toggle_selected();
                    StatusAction::None
                }
                KeyCode::Char('x' | 'X') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    picker.clear_all();
                    StatusAction::None
                }
                KeyCode::Char('r' | 'R') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    StatusAction::Retry
                }
                KeyCode::Enter => StatusAction::Apply(picker.checked_names(&sp.statuses)),
                _ => {
                    if picker.query.handle_key(key).changed() {
                        picker.recompute_fuzzy(&sp.statuses);
                    }
                    StatusAction::None
                }
            },
        },
        _ => StatusAction::None,
    };

    match action {
        StatusAction::None => Vec::new(),
        StatusAction::Close => {
            app.overlay = None;
            Vec::new()
        }
        StatusAction::Retry => {
            app.next_status_picker_seq = app.next_status_picker_seq.saturating_add(1);
            let seq = app.next_status_picker_seq;
            let project_key = app.default_project.clone();
            if let Some(Overlay::StatusPicker(sp)) = app.overlay.as_mut() {
                sp.seq = seq;
                sp.project_key = project_key.clone();
                sp.step = StatusPickerStep::Loading;
                vec![Effect::FetchStatuses { seq, project_key }]
            } else {
                Vec::new()
            }
        }
        StatusAction::Apply(selected) => {
            app.overlay = None;
            if selected == app.list.status_filter {
                return Vec::new();
            }
            if selected.is_empty() {
                app.set_toast(Toast {
                    message: "Cleared status filter.".to_string(),
                    level: ToastLevel::Info,
                });
            }
            app.apply_status_filter(selected)
        }
    }
}

fn handle_statuses_loaded(
    app: &mut App,
    seq: u64,
    result: Result<Vec<WorkflowStatus>, String>,
) -> Vec<Effect> {
    let matches_overlay = matches!(
        app.overlay.as_ref(),
        Some(Overlay::StatusPicker(sp)) if sp.seq == seq
    );
    if !matches_overlay {
        return Vec::new();
    }

    match result {
        Ok(statuses) => {
            app.mark_online();
            let effective = if statuses.is_empty() {
                collect_statuses_from_issues(&app.list.issues)
            } else {
                app.cached_statuses = Some(statuses.clone());
                statuses
            };

            let pending_match = match app.overlay.as_mut() {
                Some(Overlay::StatusPicker(sp)) => sp.pending_match.take(),
                _ => None,
            };
            if let Some(query) = pending_match {
                app.overlay = None;
                return app.apply_single_status_fuzzy_match(&effective, &query, false);
            }

            let merged = merge_active_status_names(effective, &app.list.status_filter);
            let picker =
                StatusPickerState::new(&merged, &app.list.status_filter, String::new(), None);
            if let Some(Overlay::StatusPicker(sp)) = app.overlay.as_mut() {
                sp.statuses = merged;
                sp.step = StatusPickerStep::Pick(picker);
            }
            Vec::new()
        }
        Err(err) => {
            if is_likely_network_error(&err) {
                app.mark_offline(&err);
            }
            let fallback = collect_statuses_from_issues(&app.list.issues);
            let pending_match = match app.overlay.as_mut() {
                Some(Overlay::StatusPicker(sp)) => sp.pending_match.take(),
                _ => None,
            };

            if let Some(query) = pending_match {
                app.overlay = None;
                if !fallback.is_empty() {
                    return app.apply_single_status_fuzzy_match(&fallback, &query, true);
                }
                app.set_toast(Toast {
                    message: format!("Failed to load statuses: {err}"),
                    level: ToastLevel::Error,
                });
                return Vec::new();
            }

            if !fallback.is_empty() {
                let compact = compact_error_reason(&err);
                let notice = format!("Showing loaded-issue statuses · Ctrl+R retry ({compact})");
                let merged = merge_active_status_names(fallback, &app.list.status_filter);
                let picker = StatusPickerState::new(
                    &merged,
                    &app.list.status_filter,
                    String::new(),
                    Some(notice),
                );
                if let Some(Overlay::StatusPicker(sp)) = app.overlay.as_mut() {
                    sp.statuses = merged;
                    sp.step = StatusPickerStep::Pick(picker);
                }
            } else if let Some(Overlay::StatusPicker(sp)) = app.overlay.as_mut() {
                sp.step = StatusPickerStep::LoadError(err);
            }
            Vec::new()
        }
    }
}

fn handle_boards_loaded(app: &mut App, seq: u64, result: Result<BoardPage, String>) -> Vec<Effect> {
    let matches_overlay = matches!(
        app.overlay.as_ref(),
        Some(Overlay::BoardPicker(bp)) if bp.seq == seq
    );
    if !matches_overlay {
        return Vec::new();
    }

    match result {
        Ok(page) => {
            app.mark_online();
            if page.boards.is_empty() {
                app.overlay = None;
                app.set_toast(Toast {
                    message: "No Jira Agile boards found for this account.".to_string(),
                    level: ToastLevel::Info,
                });
                return Vec::new();
            }

            if let Some(Overlay::BoardPicker(bp)) = app.overlay.as_mut() {
                let query = bp.initial_query.clone();
                bp.boards = page.boards;
                bp.step = BoardPickerStep::Pick(BoardPickerState::new(&bp.boards, query));
            }
            Vec::new()
        }
        Err(err) => {
            if is_likely_network_error(&err) {
                app.mark_offline(&err);
            }
            if let Some(Overlay::BoardPicker(bp)) = app.overlay.as_mut() {
                bp.step = BoardPickerStep::LoadError(err);
            }
            Vec::new()
        }
    }
}

fn handle_board_config_loaded(
    app: &mut App,
    seq: u64,
    board_id: u64,
    result: Result<BoardConfig, String>,
) -> Vec<Effect> {
    if app.board.seq != seq || app.board.board_id != Some(board_id) {
        return Vec::new();
    }

    match result {
        Ok(config) => {
            app.mark_online();
            let is_kanban = config.board_type.eq_ignore_ascii_case("kanban");
            app.board.apply_config(config);
            app.board.ensure_focused_column_visible(app.terminal_size.0);

            if is_kanban {
                app.board.loading_issues = true;
                vec![Effect::FetchBoardIssues {
                    seq,
                    board_id,
                    cursor: None,
                    append: false,
                }]
            } else {
                app.board.loading_issues = true;
                vec![Effect::FetchBoardActiveSprint { seq, board_id }]
            }
        }
        Err(err) => {
            app.board.loading_config = false;
            app.board.loading_issues = false;
            app.board.error = Some(err.clone());
            if is_likely_network_error(&err) {
                app.mark_offline(&err);
            }
            app.set_toast(Toast {
                message: format!("Failed to load board #{board_id}: {err}"),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
    }
}

fn handle_board_active_sprint_loaded(
    app: &mut App,
    seq: u64,
    board_id: u64,
    result: Result<Option<Sprint>, String>,
) -> Vec<Effect> {
    if app.board.seq != seq || app.board.board_id != Some(board_id) {
        return Vec::new();
    }

    match result {
        Ok(Some(sprint)) => {
            let sprint_id = sprint.id;
            app.board.active_sprint = Some(sprint);
            app.board.loading_issues = true;
            vec![Effect::FetchSprintIssues {
                seq,
                board_id,
                sprint_id,
                cursor: None,
                append: false,
            }]
        }
        Ok(None) | Err(_) => {
            // Kanban or Scrum board without an active sprint: fall back cleanly to board issues.
            app.board.active_sprint = None;
            app.board.loading_issues = true;
            vec![Effect::FetchBoardIssues {
                seq,
                board_id,
                cursor: None,
                append: false,
            }]
        }
    }
}

fn handle_board_issues_loaded(
    app: &mut App,
    seq: u64,
    board_id: u64,
    append: bool,
    result: Result<SearchPage, String>,
) -> Vec<Effect> {
    if app.board.seq != seq || app.board.board_id != Some(board_id) {
        return Vec::new();
    }

    app.board.loading_issues = false;
    app.board.loading_more = false;

    match result {
        Ok(page) => {
            app.mark_online();
            app.board.error = None;
            if append {
                for issue in page.issues {
                    if !app
                        .board
                        .issues
                        .iter()
                        .any(|existing| existing.key == issue.key)
                    {
                        app.board.issues.push(issue);
                    }
                }
            } else {
                app.board.issues = page.issues;
                app.board.pages_loaded = 0;
            }
            app.board.pages_loaded = app.board.pages_loaded.saturating_add(1);
            app.board.next_cursor = page.next;
            app.board.total = page.total;
            app.board.is_last = page.is_last;

            if !append {
                app.board
                    .focus_first_non_empty_if_empty(app.terminal_size.0);
            }
            app.board.clamp_selections();

            // Auto-fetch remaining pages up to MAX_BOARD_AUTO_PAGES so every column shows complete cards.
            if !app.board.is_last
                && app.board.pages_loaded < MAX_BOARD_AUTO_PAGES
                && let Some(cursor) = app.board.next_cursor.clone()
            {
                app.board.loading_more = true;
                return vec![next_board_issues_effect(&app.board, Some(cursor), true)];
            }
            Vec::new()
        }
        Err(err) => {
            app.board.error = Some(err.clone());
            if is_likely_network_error(&err) {
                app.mark_offline(&err);
            }
            app.set_toast(Toast {
                message: format!("Failed to load board issues: {err}"),
                level: ToastLevel::Error,
            });
            Vec::new()
        }
    }
}

fn start_board_issues_refresh(board: &mut BoardState) -> Option<Effect> {
    board.board_id?;
    board.seq = board.seq.saturating_add(1);
    board.loading_issues = true;
    board.loading_more = false;
    board.next_cursor = None;
    board.pages_loaded = 0;
    Some(next_board_issues_effect(board, None, false))
}

fn maybe_paginate_board(board: &mut BoardState) -> Vec<Effect> {
    if board.should_load_next_page()
        && let Some(cursor) = board.next_cursor.clone()
    {
        board.loading_more = true;
        return vec![next_board_issues_effect(board, Some(cursor), true)];
    }
    Vec::new()
}

fn next_board_issues_effect(
    board: &BoardState,
    cursor: Option<PageCursor>,
    append: bool,
) -> Effect {
    let board_id = board.board_id.unwrap_or_default();
    if let Some(sprint) = &board.active_sprint {
        Effect::FetchSprintIssues {
            seq: board.seq,
            board_id,
            sprint_id: sprint.id,
            cursor,
            append,
        }
    } else {
        Effect::FetchBoardIssues {
            seq: board.seq,
            board_id,
            cursor,
            append,
        }
    }
}

/// Returns `true` when an async error string indicates a network/connectivity failure.
#[must_use]
pub fn is_likely_network_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("http request error")
        || lower.contains("error sending request")
        || lower.contains("connection refused")
        || lower.contains("connection reset")
        || lower.contains("dns error")
        || lower.contains("failed to lookup address")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("network is unreachable")
        || lower.contains("host is unreachable")
        || lower.contains("no route to host")
        || lower.contains("broken pipe")
        || lower.contains("offline")
        || lower.contains("http 502")
        || lower.contains("http 503")
        || lower.contains("http 504")
}

/// Condenses a verbose reqwest/backend error into a compact single-line reason for the offline banner.
#[must_use]
pub fn compact_error_reason(err: &str) -> String {
    let stripped = err
        .trim()
        .strip_prefix("HTTP request error:")
        .unwrap_or(err)
        .trim();
    let single_line = stripped
        .lines()
        .next()
        .unwrap_or(stripped)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if single_line.len() > 80 {
        format!("{}…", single_line.chars().take(79).collect::<String>())
    } else {
        single_line
    }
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

        // Enter pushes Detail screen and emits FetchIssue; Esc pops back to List; q quits at root.
        let open_effects = update(
            &mut app,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        assert!(matches!(
            app.active_screen(),
            Screen::Detail(d) if d.key == "PROJ-1042"
        ));
        assert!(matches!(
            open_effects.as_slice(),
            [Effect::FetchIssue { key, .. }] if key == "PROJ-1042"
        ));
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
