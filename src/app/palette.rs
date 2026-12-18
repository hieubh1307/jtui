//! Command palette (`:` / `Ctrl+P`) state, command parser, and fuzzy matcher over actions and recent issues.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};

use crate::app::App;
use crate::app::input::TextInput;
use crate::app::keymap::{Action, KeyContext};
use crate::domain::StatusCategory;
use crate::ui::theme::ThemeKind;

/// Maximum number of recently opened/viewed issues retained for palette search.
pub const MAX_RECENT_ISSUES: usize = 20;

/// Theme switch target parsed from `:theme`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeChoice {
    /// Switch to dark theme.
    Dark,
    /// Switch to light theme.
    Light,
    /// Toggle between dark and light themes.
    Toggle,
}

impl ThemeChoice {
    /// Resolves this choice against the currently active [`ThemeKind`].
    #[must_use]
    pub const fn resolve(self, current: ThemeKind) -> ThemeKind {
        match self {
            Self::Dark => ThemeKind::Dark,
            Self::Light => ThemeKind::Light,
            Self::Toggle => current.toggle(),
        }
    }
}

/// Subcommand parsed from `:status [<name>|clear]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusFilterCmd {
    /// Open the interactive multi-select workflow status picker (`:status`).
    OpenPicker,
    /// Apply a single workflow status by fuzzy name match (`:status <name>`).
    ApplyOne(String),
    /// Clear the active workflow status filter (`:status clear`).
    Clear,
}

/// Subcommand parsed from `:panels <left %>|reset|toggle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelsCmd {
    /// Set the left panel width percentage (clamped to valid bounds).
    SetRatio(u16),
    /// Reset the active screen's panel ratio to the configured default.
    Reset,
    /// Hide or show the right panel on the active screen.
    Toggle,
}

/// Parsed command executed by the command palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteCommand {
    /// Open any Jira issue by key from anywhere (`open KEY` or bare `PROJ-123`).
    OpenIssue(String),
    /// Transition active issue, optionally matching `<status>` (`move <status>` / `transition`).
    Move(Option<String>),
    /// Edit any editable field on the active issue (`edit` or `edit <field>`).
    EditField(Option<String>),
    /// Open the Markdown comment composer for the active issue (`comment`).
    Comment,
    /// Assign active issue (`assign`, `assign me`, `assign none`, or `assign <user>`).
    Assign(Option<String>),
    /// Change priority on active issue (`priority` or `priority <name>`).
    Priority(Option<String>),
    /// Edit labels on active issue (`label` or `label <tag>`).
    Label(Option<String>),
    /// Create a new Jira issue (`new` or `new <issue-type|template>`).
    NewIssue(Option<String>),
    /// Create a new sub-task under the active issue (`subtask` or `subtask <template>`).
    NewSubtask(Option<String>),
    /// Execute a JQL query directly (`jql <query>`) or focus the JQL bar (`jql`).
    Jql(Option<String>),
    /// Switch to a saved JQL filter by name or 1-based number (`filter <name>`).
    Filter(Option<String>),
    /// Toggle the built-in "Mine · all statuses" quick filter (`mine`).
    ToggleMine,
    /// Filter the issue list by workflow status (`status`, `status <name>`, or `status clear`).
    StatusFilter(StatusFilterCmd),
    /// Open the active issue in the system web browser (`browser`).
    OpenBrowser,
    /// Open the rich-text link picker for URLs in the active issue (`link`).
    OpenLink,
    /// Copy the active issue key to clipboard (`copy key`).
    CopyKey,
    /// Copy the active issue URL to clipboard (`copy url`).
    CopyUrl,
    /// Open the full-screen attachment Image Viewer (`image`).
    OpenImageViewer,
    /// Upload a local file attachment (`upload` or `upload <path>`).
    Upload(Option<String>),
    /// Switch UI theme (`theme dark|light|toggle`).
    SetTheme(ThemeChoice),
    /// Resize, reset, or toggle split panels (`panels <left %>|reset|toggle`).
    Panels(PanelsCmd),
    /// Open Kanban board view (`board`, `board pick`, or `board <id|query>`).
    Board(Option<String>),
    /// Switch Jira profile (`profile` opens picker; `profile <name>` switches directly).
    SwitchProfile(Option<String>),
    /// Refresh the active screen (`refresh`).
    Refresh,
    /// Open the `?` keyboard help overlay (`help`).
    Help,
    /// Quit the application (`quit`).
    Quit,
}

/// Recently viewed or opened issue shown in the command palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentIssue {
    /// Jira issue key (e.g. `PROJ-1042`).
    pub key: String,
    /// Issue summary text.
    pub summary: String,
    /// Current known workflow status label.
    pub status: String,
    /// Semantic workflow status category.
    pub status_category: StatusCategory,
}

/// Category of an entry inside the command palette list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteEntryKind {
    /// Action / command item (e.g. `:transition`, `:jql`).
    Action,
    /// Recently viewed or loaded Jira issue (`PROJ-1042`).
    RecentIssue,
}

/// Single searchable row inside [`PaletteOverlay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    /// Whether this entry is an action or a recent issue.
    pub kind: PaletteEntryKind,
    /// Primary label displayed in the left column (e.g. `":transition"` or `"PROJ-1042"`).
    pub label: String,
    /// Contextual description displayed in the middle column.
    pub description: String,
    /// Right-aligned shortcut keycap (for actions) or status badge (for recent issues).
    pub shortcut: String,
    /// Status category badge when `kind == PaletteEntryKind::RecentIssue`.
    pub status_category: Option<StatusCategory>,
    /// Extra search keywords included during fuzzy matching (not rendered).
    pub search_aliases: String,
    /// Text inserted into the palette input when pressing `Tab`.
    pub autocomplete: String,
    /// Optional command executed directly when pressing `Enter` on this row.
    ///
    /// `None` means the entry requires an argument first (pressing `Enter` autocompletes it).
    pub direct_command: Option<PaletteCommand>,
}

/// Outcome of pressing `Enter` in [`PaletteOverlay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteSubmit {
    /// Execute a parsed command and close the palette.
    Execute(PaletteCommand),
    /// Prefill the palette input with `prefix` so the user can supply an argument.
    Prefill(String),
}

/// Complete state of the command palette modal overlay (`:` / `Ctrl+P`).
#[derive(Debug, Clone)]
pub struct PaletteOverlay {
    /// Current user input inside the `: ` prompt.
    pub query: TextInput,
    /// Active issue key at the moment the palette was opened, if any.
    pub context_key: Option<String>,
    /// Candidate actions + recent issues (plus trailing profile-completion entries).
    pub entries: Vec<PaletteEntry>,
    /// Index into `entries` where dynamic `:profile <name>` completion entries begin.
    pub profile_entries_start: usize,
    /// Indices into `entries` matching `query` ordered by relevance.
    pub filtered_indices: Vec<usize>,
    /// Highlighted row index within `filtered_indices`.
    pub selected: usize,
    /// Optional inline error shown when direct command parsing fails.
    pub error: Option<String>,
}

impl PaletteOverlay {
    /// Opens a fresh command palette populated from `app`'s active context, keymap, filters, and recent issues.
    #[must_use]
    pub fn from_app(app: &App) -> Self {
        let context_key = app.active_issue_key().map(ToString::to_string);
        let key_ctx = match app.active_screen() {
            crate::app::Screen::List => KeyContext::List,
            crate::app::Screen::Detail(_) => KeyContext::Detail,
            crate::app::Screen::Board => KeyContext::Board,
            crate::app::Screen::ImageViewer(_) => KeyContext::ImageViewer,
        };

        let ctx_label = context_key.as_deref().unwrap_or("active issue");
        let filter_names: String = app
            .list
            .filters
            .iter()
            .take(4)
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let filter_desc = if filter_names.is_empty() {
            "Switch saved JQL filter".to_string()
        } else {
            format!("Switch saved filter ({filter_names})")
        };
        let filter_shortcut = if app.list.filters.len() > 1 {
            format!("1-{}", app.list.filters.len().min(9))
        } else {
            "1".to_string()
        };

        let browser_desc = match &context_key {
            Some(key) => format!("Open {}", app.issue_url(key)),
            None => "Open active issue in system web browser".to_string(),
        };

        let image_count = context_key
            .as_deref()
            .and_then(|k| {
                app.issue_cache.get(k).map(|i| {
                    i.attachments
                        .iter()
                        .filter(|a| a.is_image())
                        .count()
                        .max(i.image_count)
                })
            })
            .or_else(|| app.list.selected_issue().map(|i| i.image_count))
            .unwrap_or(0);
        let image_desc = if image_count > 0 {
            format!("Open full-screen image viewer for attachments ({image_count} images)")
        } else {
            "Open full-screen image viewer for attachments".to_string()
        };

        let next_theme = app.theme_kind.toggle().as_str();
        let mut entries = vec![
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":transition".to_string(),
                description: format!("Change status of {ctx_label} (opens required fields)"),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::Transition)
                    .unwrap_or_else(|| "t".to_string()),
                status_category: None,
                search_aliases: "move status workflow".to_string(),
                autocomplete: "move ".to_string(),
                direct_command: Some(PaletteCommand::Move(None)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":open".to_string(),
                description: "Jump directly to any issue by key (e.g. open PROJ-1042)".to_string(),
                shortcut: app
                    .keymap
                    .key_for(KeyContext::List, Action::OpenSelected)
                    .unwrap_or_else(|| "Enter".to_string()),
                status_category: None,
                search_aliases: "goto key issue".to_string(),
                autocomplete: "open ".to_string(),
                direct_command: None,
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":edit".to_string(),
                description: format!("Edit field on {ctx_label} (fuzzy over editmeta fields)"),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::EditField)
                    .unwrap_or_else(|| "e".to_string()),
                status_category: None,
                search_aliases: "field editmeta update summary description components".to_string(),
                autocomplete: "edit ".to_string(),
                direct_command: Some(PaletteCommand::EditField(None)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":assign".to_string(),
                description: format!("Assign {ctx_label} (assign me | none | <user>)"),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::Assign)
                    .unwrap_or_else(|| "a".to_string()),
                status_category: None,
                search_aliases: "assignee owner user".to_string(),
                autocomplete: "assign ".to_string(),
                direct_command: Some(PaletteCommand::Assign(None)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":priority".to_string(),
                description: format!("Change priority of {ctx_label} (e.g. priority High)"),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::EditPriority)
                    .unwrap_or_else(|| "p".to_string()),
                status_category: None,
                search_aliases: "pri severity urgency".to_string(),
                autocomplete: "priority ".to_string(),
                direct_command: Some(PaletteCommand::Priority(None)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":label".to_string(),
                description: format!("Edit labels on {ctx_label} (add or remove tags)"),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::EditLabels)
                    .unwrap_or_else(|| "l".to_string()),
                status_category: None,
                search_aliases: "labels tag tags".to_string(),
                autocomplete: "label ".to_string(),
                direct_command: Some(PaletteCommand::Label(None)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":new".to_string(),
                description: format!(
                    "Create a new issue in {} (pick issue type or template)",
                    app.default_project.as_deref().unwrap_or(&app.project_label)
                ),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::NewIssue)
                    .unwrap_or_else(|| "n".to_string()),
                status_category: None,
                search_aliases: "create issue bug story task template".to_string(),
                autocomplete: "new ".to_string(),
                direct_command: Some(PaletteCommand::NewIssue(None)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":subtask".to_string(),
                description: format!("Create a new sub-task under {ctx_label}"),
                shortcut: app
                    .keymap
                    .key_for(KeyContext::Detail, Action::NewSubtask)
                    .unwrap_or_else(|| "N".to_string()),
                status_category: None,
                search_aliases: "new sub-task child create".to_string(),
                autocomplete: "subtask ".to_string(),
                direct_command: Some(PaletteCommand::NewSubtask(None)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":comment".to_string(),
                description: format!("Write new comment on {ctx_label} (inline or $EDITOR)"),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::Comment)
                    .unwrap_or_else(|| "c".to_string()),
                status_category: None,
                search_aliases: "reply note markdown".to_string(),
                autocomplete: "comment".to_string(),
                direct_command: Some(PaletteCommand::Comment),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":jql".to_string(),
                description: format!(
                    "Run custom JQL query across Jira ({})",
                    app.deployment_label()
                ),
                shortcut: app
                    .keymap
                    .key_for(KeyContext::List, Action::StartJqlEdit)
                    .unwrap_or_else(|| "J".to_string()),
                status_category: None,
                search_aliases: "search query".to_string(),
                autocomplete: "jql ".to_string(),
                direct_command: Some(PaletteCommand::Jql(None)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":filter".to_string(),
                description: filter_desc,
                shortcut: filter_shortcut,
                status_category: None,
                search_aliases: "saved filters preset".to_string(),
                autocomplete: "filter ".to_string(),
                direct_command: None,
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":mine".to_string(),
                description: if app.list.mine_filter_active {
                    "Leave \"Mine · all statuses\" and restore previous filter".to_string()
                } else {
                    "Show all issues assigned to me (every status, including Done)".to_string()
                },
                shortcut: app
                    .keymap
                    .key_for(KeyContext::List, Action::ToggleMine)
                    .unwrap_or_else(|| "m".to_string()),
                status_category: None,
                search_aliases: "assigned me all statuses done resolved toggle_mine".to_string(),
                autocomplete: "mine".to_string(),
                direct_command: Some(PaletteCommand::ToggleMine),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":status".to_string(),
                description: if app.list.has_status_filter() {
                    format!(
                        "Filter list by status (active: {}) · :status clear",
                        app.list.status_filter.join(", ")
                    )
                } else {
                    "Filter issue list by workflow status (:status [<name>|clear])".to_string()
                },
                shortcut: app
                    .keymap
                    .key_for(KeyContext::List, Action::FilterStatus)
                    .unwrap_or_else(|| "s".to_string()),
                status_category: None,
                search_aliases: "filter_status statuses workflow clear".to_string(),
                autocomplete: "status ".to_string(),
                direct_command: Some(PaletteCommand::StatusFilter(StatusFilterCmd::OpenPicker)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":image".to_string(),
                description: image_desc,
                shortcut: app
                    .keymap
                    .key_for(KeyContext::Detail, Action::OpenImageViewer)
                    .unwrap_or_else(|| "i".to_string()),
                status_category: None,
                search_aliases: "images attachments media viewer".to_string(),
                autocomplete: "image".to_string(),
                direct_command: Some(PaletteCommand::OpenImageViewer),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":upload".to_string(),
                description: format!("Upload local file attachment to {ctx_label}"),
                shortcut: app
                    .keymap
                    .key_for(KeyContext::Detail, Action::UploadAttachment)
                    .unwrap_or_else(|| "u".to_string()),
                status_category: None,
                search_aliases: "attach attachment file image screenshot".to_string(),
                autocomplete: "upload ".to_string(),
                direct_command: Some(PaletteCommand::Upload(None)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":open-browser".to_string(),
                description: browser_desc,
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::OpenBrowser)
                    .unwrap_or_else(|| "o".to_string()),
                status_category: None,
                search_aliases: "browser web url".to_string(),
                autocomplete: "browser".to_string(),
                direct_command: Some(PaletteCommand::OpenBrowser),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":link".to_string(),
                description: format!("Open a link from {ctx_label} description or comments"),
                shortcut: app
                    .keymap
                    .key_for(KeyContext::Detail, Action::OpenLink)
                    .unwrap_or_else(|| "f".to_string()),
                status_category: None,
                search_aliases: "links url urls browser open_link".to_string(),
                autocomplete: "link".to_string(),
                direct_command: Some(PaletteCommand::OpenLink),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":copy key".to_string(),
                description: format!("Copy {ctx_label} key to system clipboard"),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::CopyKey)
                    .unwrap_or_else(|| "y".to_string()),
                status_category: None,
                search_aliases: "yank clipboard".to_string(),
                autocomplete: "copy key".to_string(),
                direct_command: Some(PaletteCommand::CopyKey),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":copy url".to_string(),
                description: format!("Copy {ctx_label} browse URL to system clipboard"),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::CopyUrl)
                    .unwrap_or_else(|| "Y".to_string()),
                status_category: None,
                search_aliases: "yank link clipboard".to_string(),
                autocomplete: "copy url".to_string(),
                direct_command: Some(PaletteCommand::CopyUrl),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":theme".to_string(),
                description: format!(
                    "Switch colour theme (current: {}, toggle → {next_theme})",
                    app.theme_kind.as_str()
                ),
                shortcut: String::new(),
                status_category: None,
                search_aliases: "dark light appearance color".to_string(),
                autocomplete: "theme ".to_string(),
                direct_command: Some(PaletteCommand::SetTheme(ThemeChoice::Toggle)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":panels".to_string(),
                description: "Resize or toggle split panels (:panels <left %> | reset | toggle)"
                    .to_string(),
                shortcut: format!(
                    "{}/{}/{}",
                    app.keymap
                        .key_for(KeyContext::List, Action::PanelNarrower)
                        .unwrap_or_else(|| "<".to_string()),
                    app.keymap
                        .key_for(KeyContext::List, Action::PanelWider)
                        .unwrap_or_else(|| ">".to_string()),
                    app.keymap
                        .key_for(KeyContext::List, Action::PanelToggle)
                        .unwrap_or_else(|| "z".to_string()),
                ),
                status_category: None,
                search_aliases: "panel split width resize preview sidebar hide show reset toggle"
                    .to_string(),
                autocomplete: "panels ".to_string(),
                direct_command: Some(PaletteCommand::Panels(PanelsCmd::Toggle)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":refresh".to_string(),
                description: "Reload active list or issue from Jira".to_string(),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::Refresh)
                    .unwrap_or_else(|| "r".to_string()),
                status_category: None,
                search_aliases: "reload sync".to_string(),
                autocomplete: "refresh".to_string(),
                direct_command: Some(PaletteCommand::Refresh),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":board".to_string(),
                description: "Switch to Kanban board view (or :board pick / :board <id>)"
                    .to_string(),
                shortcut: app
                    .keymap
                    .key_for(KeyContext::List, Action::OpenBoard)
                    .unwrap_or_else(|| "B".to_string()),
                status_category: None,
                search_aliases: "kanban sprint columns agile".to_string(),
                autocomplete: "board".to_string(),
                direct_command: Some(PaletteCommand::Board(None)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":profile".to_string(),
                description: format!("Switch profile… (active: {})", app.profile_name),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::ProfileSwitch)
                    .unwrap_or_else(|| "P".to_string()),
                status_category: None,
                search_aliases: "switch profile account site instance profile_switch".to_string(),
                autocomplete: "profile ".to_string(),
                direct_command: Some(PaletteCommand::SwitchProfile(None)),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":help".to_string(),
                description: "Show keyboard shortcuts generated from active keymap".to_string(),
                shortcut: app
                    .keymap
                    .key_for(key_ctx, Action::ToggleHelp)
                    .unwrap_or_else(|| "?".to_string()),
                status_category: None,
                search_aliases: "keys bindings shortcuts".to_string(),
                autocomplete: "help".to_string(),
                direct_command: Some(PaletteCommand::Help),
            },
            PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: ":quit".to_string(),
                description: "Exit jtui cleanly".to_string(),
                shortcut: app
                    .keymap
                    .key_for(KeyContext::List, Action::Quit)
                    .unwrap_or_else(|| "q".to_string()),
                status_category: None,
                search_aliases: "exit close".to_string(),
                autocomplete: "quit".to_string(),
                direct_command: Some(PaletteCommand::Quit),
            },
        ];

        // Append recently opened issues (deduplicated), falling back to top loaded list issues
        // so recent issues search works immediately even on first screen.
        let mut seen_keys: Vec<String> = Vec::new();
        for recent in &app.recent_issues {
            if seen_keys.iter().any(|k| k == &recent.key) {
                continue;
            }
            seen_keys.push(recent.key.clone());
            entries.push(PaletteEntry {
                kind: PaletteEntryKind::RecentIssue,
                label: recent.key.clone(),
                description: recent.summary.clone(),
                shortcut: recent.status.clone(),
                status_category: Some(recent.status_category),
                search_aliases: format!("open {} {}", recent.key, recent.status),
                autocomplete: format!("open {}", recent.key),
                direct_command: Some(PaletteCommand::OpenIssue(recent.key.clone())),
            });
        }
        for issue in app.list.issues.iter().take(8) {
            if seen_keys.iter().any(|k| k == &issue.key) {
                continue;
            }
            seen_keys.push(issue.key.clone());
            entries.push(PaletteEntry {
                kind: PaletteEntryKind::RecentIssue,
                label: issue.key.clone(),
                description: issue.summary.clone(),
                shortcut: issue.status.clone(),
                status_category: Some(issue.status_category),
                search_aliases: format!("open {} {}", issue.key, issue.status),
                autocomplete: format!("open {}", issue.key),
                direct_command: Some(PaletteCommand::OpenIssue(issue.key.clone())),
            });
        }

        let profile_entries_start = entries.len();
        for (name, profile) in &app.config.profiles {
            let host = crate::config::extract_host(&profile.base_url)
                .unwrap_or_else(|| profile.base_url.trim().to_string());
            let is_active = name == &app.profile_name;
            let active_suffix = if is_active { " · active" } else { "" };
            let proj = profile
                .default_project
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_default();
            entries.push(PaletteEntry {
                kind: PaletteEntryKind::Action,
                label: format!(":profile {name}"),
                description: format!("Switch profile to {name} ({host}){active_suffix}"),
                shortcut: if is_active {
                    "● active".to_string()
                } else {
                    match profile.deployment {
                        crate::config::DeploymentMode::Cloud => "Cloud".to_string(),
                        crate::config::DeploymentMode::DataCenter => "DC".to_string(),
                        crate::config::DeploymentMode::Auto => "Auto".to_string(),
                    }
                },
                status_category: None,
                search_aliases: format!("profile switch {name} {host} {proj}"),
                autocomplete: format!("profile {name}"),
                direct_command: Some(PaletteCommand::SwitchProfile(Some(name.clone()))),
            });
        }

        let mut overlay = Self {
            query: TextInput::empty(),
            context_key,
            entries,
            profile_entries_start,
            filtered_indices: Vec::new(),
            selected: 0,
            error: None,
        };
        overlay.recompute_fuzzy();
        overlay
    }

    /// Recomputes `filtered_indices` against `query` using `nucleo-matcher`.
    pub fn recompute_fuzzy(&mut self) {
        let raw_trimmed = self.query.as_str().trim_start().trim_start_matches(':');
        let needle = raw_trimmed.trim();
        let base_end = self.profile_entries_start.min(self.entries.len());

        // When typing `:profile <partial>` (or `:profile `), fuzzy-complete configured profile names.
        if let Some(profile_arg) = extract_profile_completion_arg(raw_trimmed)
            && base_end < self.entries.len()
        {
            if profile_arg.is_empty() {
                self.filtered_indices = (base_end..self.entries.len()).collect();
            } else {
                let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
                let pattern =
                    Pattern::parse(profile_arg, CaseMatching::Smart, Normalization::Smart);
                let mut buf = Vec::new();
                let mut scored: Vec<(u32, usize)> = (base_end..self.entries.len())
                    .filter_map(|idx| {
                        let entry = &self.entries[idx];
                        let haystack = format!("{} {}", entry.label, entry.search_aliases);
                        let score =
                            pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
                        Some((score, idx))
                    })
                    .collect();
                scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                self.filtered_indices = scored.into_iter().map(|(_, idx)| idx).collect();
            }
            self.selected = 0;
            return;
        }

        if needle.is_empty() {
            self.filtered_indices = (0..base_end).collect();
            self.selected = 0;
            return;
        }

        let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
        let pattern = Pattern::parse(needle, CaseMatching::Smart, Normalization::Smart);
        let mut buf = Vec::new();
        let mut actions_scored: Vec<(u32, usize)> = Vec::new();
        let mut recent_scored: Vec<(u32, usize)> = Vec::new();

        for (idx, entry) in self.entries[..base_end].iter().enumerate() {
            let haystack = format!(
                "{} {} {} {}",
                entry.label, entry.description, entry.shortcut, entry.search_aliases
            );
            if let Some(score) = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher) {
                match entry.kind {
                    PaletteEntryKind::Action => actions_scored.push((score, idx)),
                    PaletteEntryKind::RecentIssue => recent_scored.push((score, idx)),
                }
            }
        }

        actions_scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        recent_scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

        let recent_leads = match (recent_scored.first(), actions_scored.first()) {
            (Some((r, _)), Some((a, _))) => r > a,
            (Some(_), None) => true,
            _ => false,
        };

        self.filtered_indices = if recent_leads {
            recent_scored
                .into_iter()
                .chain(actions_scored)
                .map(|(_, idx)| idx)
                .collect()
        } else {
            actions_scored
                .into_iter()
                .chain(recent_scored)
                .map(|(_, idx)| idx)
                .collect()
        };
        self.selected = 0;
    }

    /// Moves the highlighted row by `delta` entries, wrapping cleanly or clamping at bounds.
    pub fn move_selection(&mut self, delta: isize) {
        let len = self.filtered_indices.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, (len - 1) as isize) as usize;
    }

    /// Returns the currently highlighted [`PaletteEntry`], if any.
    #[must_use]
    pub fn selected_entry(&self) -> Option<&PaletteEntry> {
        let idx = *self.filtered_indices.get(self.selected)?;
        self.entries.get(idx)
    }

    /// Autocompletes the highlighted entry's command prefix into `query` (`Tab`).
    pub fn autocomplete_selected(&mut self) -> bool {
        let Some(entry) = self.selected_entry().cloned() else {
            return false;
        };
        self.query.set_text(entry.autocomplete);
        self.error = None;
        self.recompute_fuzzy();
        true
    }

    /// Resolves pressing `Enter` in the palette: parses explicit command syntax or executes the selected entry.
    pub fn resolve_submit(&self) -> Result<Option<PaletteSubmit>, String> {
        let trimmed = strip_leading_colon(self.query.as_str());

        // Explicit command with arguments (e.g. `open PROJ-1042`, `move staging`, `jql ...`)
        // or a bare issue key (e.g. `PROJ-1042`) always parses directly.
        // Exception: when fuzzy-completing `:profile <partial>`, prefer the highlighted completion row.
        let raw_trimmed = self.query.as_str().trim_start().trim_start_matches(':');
        if extract_profile_completion_arg(raw_trimmed).is_some()
            && let Some(entry) = self.selected_entry()
            && let Some(cmd) = &entry.direct_command
        {
            return Ok(Some(PaletteSubmit::Execute(cmd.clone())));
        }

        let has_args = trimmed.contains(char::is_whitespace);
        if has_args || is_likely_issue_key(trimmed) {
            return parse_palette_command(trimmed).map(|opt| opt.map(PaletteSubmit::Execute));
        }

        // Exact command name match takes priority over fuzzy ordering.
        if !trimmed.is_empty()
            && let Ok(Some(cmd)) = parse_palette_command(trimmed)
        {
            return Ok(Some(PaletteSubmit::Execute(cmd)));
        }

        if let Some(entry) = self.selected_entry() {
            if let Some(cmd) = &entry.direct_command {
                return Ok(Some(PaletteSubmit::Execute(cmd.clone())));
            }
            return Ok(Some(PaletteSubmit::Prefill(entry.autocomplete.clone())));
        }

        parse_palette_command(trimmed).map(|opt| opt.map(PaletteSubmit::Execute))
    }
}

/// Strips optional whitespace and leading `:` characters from palette input.
#[must_use]
pub fn strip_leading_colon(raw: &str) -> &str {
    raw.trim().trim_start_matches(':').trim()
}

/// If `raw_without_colon` starts with `profile ` or `profiles ` (case-insensitive),
/// returns the trimmed profile-name query after the space for fuzzy completion.
#[must_use]
pub fn extract_profile_completion_arg(raw_without_colon: &str) -> Option<&str> {
    let trimmed_start = raw_without_colon.trim_start();
    let (head, rest) = trimmed_start.split_once(char::is_whitespace)?;
    if head.eq_ignore_ascii_case("profile") || head.eq_ignore_ascii_case("profiles") {
        Some(rest.trim())
    } else {
        None
    }
}

/// Returns `true` when `token` matches a Jira issue key format (e.g. `PROJ-1042`, `P2-7`).
#[must_use]
pub fn is_likely_issue_key(token: &str) -> bool {
    let trimmed = token.trim();
    let Some((project, number)) = trimmed.split_once('-') else {
        return false;
    };
    if project.len() < 2 || number.is_empty() {
        return false;
    }
    let mut proj_chars = project.chars();
    let first_is_alpha = proj_chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    first_is_alpha
        && proj_chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && number.chars().all(|c| c.is_ascii_digit())
}

/// Parses a palette command string (with or without leading `:`) into a [`PaletteCommand`].
pub fn parse_palette_command(raw: &str) -> Result<Option<PaletteCommand>, String> {
    let cleaned = strip_leading_colon(raw);
    if cleaned.is_empty() {
        return Ok(None);
    }

    let (head, rest) = match cleaned.split_once(char::is_whitespace) {
        Some((h, r)) => (h, r.trim()),
        None => (cleaned, ""),
    };
    let head_lower = head.to_ascii_lowercase();
    let non_empty_rest = (!rest.is_empty()).then(|| rest.to_string());

    match head_lower.as_str() {
        "open" | "o" => match non_empty_rest {
            Some(key) => Ok(Some(PaletteCommand::OpenIssue(
                key.trim().to_ascii_uppercase(),
            ))),
            None => Err("Usage: open <ISSUE-KEY> (e.g. open PROJ-1042)".to_string()),
        },
        "move" | "transition" | "t" => Ok(Some(PaletteCommand::Move(non_empty_rest))),
        "edit" | "e" => Ok(Some(PaletteCommand::EditField(non_empty_rest))),
        "comment" | "c" => Ok(Some(PaletteCommand::Comment)),
        "assign" | "a" => Ok(Some(PaletteCommand::Assign(non_empty_rest))),
        "priority" | "pri" | "p" => Ok(Some(PaletteCommand::Priority(non_empty_rest))),
        "label" | "labels" | "l" => Ok(Some(PaletteCommand::Label(non_empty_rest))),
        "new" | "create" | "n" => Ok(Some(PaletteCommand::NewIssue(non_empty_rest))),
        "subtask" | "sub-task" => Ok(Some(PaletteCommand::NewSubtask(non_empty_rest))),
        "jql" => Ok(Some(PaletteCommand::Jql(non_empty_rest))),
        "filter" | "f" => Ok(Some(PaletteCommand::Filter(non_empty_rest))),
        "mine" | "toggle_mine" | "toggle-mine" => Ok(Some(PaletteCommand::ToggleMine)),
        "status" | "statuses" | "filter_status" | "filter-status" => match non_empty_rest {
            None => Ok(Some(PaletteCommand::StatusFilter(
                StatusFilterCmd::OpenPicker,
            ))),
            Some(arg) if arg.eq_ignore_ascii_case("clear") => {
                Ok(Some(PaletteCommand::StatusFilter(StatusFilterCmd::Clear)))
            }
            Some(name) => Ok(Some(PaletteCommand::StatusFilter(
                StatusFilterCmd::ApplyOne(name),
            ))),
        },
        "browser" | "open-browser" | "open_browser" | "web" => {
            Ok(Some(PaletteCommand::OpenBrowser))
        }
        "link" | "links" | "open-link" | "open_link" => Ok(Some(PaletteCommand::OpenLink)),
        "copy" => match rest.to_ascii_lowercase().as_str() {
            "" | "key" => Ok(Some(PaletteCommand::CopyKey)),
            "url" | "link" => Ok(Some(PaletteCommand::CopyUrl)),
            other => Err(format!(
                "Unknown copy target \"{other}\" (expected `copy key` or `copy url`)"
            )),
        },
        "copy-key" | "copy_key" => Ok(Some(PaletteCommand::CopyKey)),
        "copy-url" | "copy_url" => Ok(Some(PaletteCommand::CopyUrl)),
        "image" | "images" | "viewer" => Ok(Some(PaletteCommand::OpenImageViewer)),
        "upload" | "attach" | "u" => Ok(Some(PaletteCommand::Upload(non_empty_rest))),
        "theme" => match rest.to_ascii_lowercase().as_str() {
            "" | "toggle" => Ok(Some(PaletteCommand::SetTheme(ThemeChoice::Toggle))),
            "dark" => Ok(Some(PaletteCommand::SetTheme(ThemeChoice::Dark))),
            "light" => Ok(Some(PaletteCommand::SetTheme(ThemeChoice::Light))),
            other => Err(format!(
                "Unknown theme \"{other}\" (expected `theme dark`, `theme light`, or `theme toggle`)"
            )),
        },
        "panels" | "panel" | "split" => parse_panels_command(rest).map(Some),
        "board" | "kanban" => Ok(Some(PaletteCommand::Board(non_empty_rest))),
        "boards" => Ok(Some(PaletteCommand::Board(Some("pick".to_string())))),
        "profile" | "profiles" => Ok(Some(PaletteCommand::SwitchProfile(non_empty_rest))),
        "refresh" | "reload" | "r" => Ok(Some(PaletteCommand::Refresh)),
        "help" | "?" => Ok(Some(PaletteCommand::Help)),
        "quit" | "q" | "exit" => Ok(Some(PaletteCommand::Quit)),
        _ if rest.is_empty() && is_likely_issue_key(head) => {
            Ok(Some(PaletteCommand::OpenIssue(head.to_ascii_uppercase())))
        }
        _ => Err(format!(
            "Unknown command \"{cleaned}\". Try: open <KEY>, move <status>, edit <field>, assign me, priority, label, jql <query>"
        )),
    }
}

fn parse_panels_command(rest: &str) -> Result<PaletteCommand, String> {
    let trimmed = rest.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "" | "toggle" => Ok(PaletteCommand::Panels(PanelsCmd::Toggle)),
        "reset" | "default" => Ok(PaletteCommand::Panels(PanelsCmd::Reset)),
        _ => {
            let numeric = trimmed.trim_end_matches('%').trim();
            if let Ok(pct) = numeric.parse::<u16>()
                && pct <= 100
            {
                Ok(PaletteCommand::Panels(PanelsCmd::SetRatio(pct)))
            } else {
                Err(format!(
                    "Invalid panels argument \"{trimmed}\" (expected `panels <30-85>`, `panels reset`, or `panels toggle`)"
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_plan_palette_commands_and_aliases() {
        assert_eq!(
            parse_palette_command(":open proj-1042"),
            Ok(Some(PaletteCommand::OpenIssue("PROJ-1042".to_string())))
        );
        assert_eq!(
            parse_palette_command("PROJ-980"),
            Ok(Some(PaletteCommand::OpenIssue("PROJ-980".to_string())))
        );
        assert_eq!(
            parse_palette_command("move Ready for staging"),
            Ok(Some(PaletteCommand::Move(Some(
                "Ready for staging".to_string()
            ))))
        );
        assert_eq!(
            parse_palette_command(":transition"),
            Ok(Some(PaletteCommand::Move(None)))
        );
        assert_eq!(
            parse_palette_command("assign me"),
            Ok(Some(PaletteCommand::Assign(Some("me".to_string()))))
        );
        assert_eq!(
            parse_palette_command("edit summary"),
            Ok(Some(PaletteCommand::EditField(Some("summary".to_string()))))
        );
        assert_eq!(
            parse_palette_command(":edit"),
            Ok(Some(PaletteCommand::EditField(None)))
        );
        assert_eq!(
            parse_palette_command("priority High"),
            Ok(Some(PaletteCommand::Priority(Some("High".to_string()))))
        );
        assert_eq!(
            parse_palette_command("label hotfix"),
            Ok(Some(PaletteCommand::Label(Some("hotfix".to_string()))))
        );
        assert_eq!(
            parse_palette_command("labels"),
            Ok(Some(PaletteCommand::Label(None)))
        );
        assert_eq!(
            parse_palette_command("new Bug"),
            Ok(Some(PaletteCommand::NewIssue(Some("Bug".to_string()))))
        );
        assert_eq!(
            parse_palette_command(":create"),
            Ok(Some(PaletteCommand::NewIssue(None)))
        );
        assert_eq!(
            parse_palette_command("subtask"),
            Ok(Some(PaletteCommand::NewSubtask(None)))
        );
        assert_eq!(
            parse_palette_command(":jql project = PROJ ORDER BY updated DESC"),
            Ok(Some(PaletteCommand::Jql(Some(
                "project = PROJ ORDER BY updated DESC".to_string()
            ))))
        );
        assert_eq!(
            parse_palette_command("filter Current sprint"),
            Ok(Some(PaletteCommand::Filter(Some(
                "Current sprint".to_string()
            ))))
        );
        assert_eq!(
            parse_palette_command("mine"),
            Ok(Some(PaletteCommand::ToggleMine))
        );
        assert_eq!(
            parse_palette_command(":mine"),
            Ok(Some(PaletteCommand::ToggleMine))
        );
        assert_eq!(
            parse_palette_command("browser"),
            Ok(Some(PaletteCommand::OpenBrowser))
        );
        assert_eq!(
            parse_palette_command("copy key"),
            Ok(Some(PaletteCommand::CopyKey))
        );
        assert_eq!(
            parse_palette_command("copy url"),
            Ok(Some(PaletteCommand::CopyUrl))
        );
        assert_eq!(
            parse_palette_command(":upload ./screenshot.png"),
            Ok(Some(PaletteCommand::Upload(Some(
                "./screenshot.png".to_string()
            ))))
        );
        assert_eq!(
            parse_palette_command("attach"),
            Ok(Some(PaletteCommand::Upload(None)))
        );
        assert_eq!(
            parse_palette_command("theme light"),
            Ok(Some(PaletteCommand::SetTheme(ThemeChoice::Light)))
        );
        assert_eq!(
            parse_palette_command("panels 70"),
            Ok(Some(PaletteCommand::Panels(PanelsCmd::SetRatio(70))))
        );
        assert_eq!(
            parse_palette_command(":panels 65%"),
            Ok(Some(PaletteCommand::Panels(PanelsCmd::SetRatio(65))))
        );
        assert_eq!(
            parse_palette_command("panels reset"),
            Ok(Some(PaletteCommand::Panels(PanelsCmd::Reset)))
        );
        assert_eq!(
            parse_palette_command("panels toggle"),
            Ok(Some(PaletteCommand::Panels(PanelsCmd::Toggle)))
        );
        assert_eq!(
            parse_palette_command("panels"),
            Ok(Some(PaletteCommand::Panels(PanelsCmd::Toggle)))
        );
        assert_eq!(
            parse_palette_command("split 45"),
            Ok(Some(PaletteCommand::Panels(PanelsCmd::SetRatio(45))))
        );
        assert!(parse_palette_command("panels foo").is_err());
        assert!(parse_palette_command("panels -5").is_err());
        assert!(parse_palette_command("panels 150").is_err());
        assert_eq!(
            parse_palette_command("board"),
            Ok(Some(PaletteCommand::Board(None)))
        );
        assert_eq!(
            parse_palette_command(":board 42"),
            Ok(Some(PaletteCommand::Board(Some("42".to_string()))))
        );
        assert_eq!(
            parse_palette_command("boards"),
            Ok(Some(PaletteCommand::Board(Some("pick".to_string()))))
        );
        assert_eq!(
            parse_palette_command("refresh"),
            Ok(Some(PaletteCommand::Refresh))
        );
        assert_eq!(
            parse_palette_command("quit"),
            Ok(Some(PaletteCommand::Quit))
        );
        assert!(parse_palette_command("open").is_err());
        assert!(parse_palette_command("copy banana").is_err());
        assert!(parse_palette_command("theme neon").is_err());
        assert!(parse_palette_command("totally_unknown_cmd").is_err());
    }

    #[test]
    fn recognizes_valid_issue_keys_and_rejects_non_keys() {
        assert!(is_likely_issue_key("PROJ-123"));
        assert!(is_likely_issue_key("ab-1"));
        assert!(is_likely_issue_key("P2_CORE-42"));
        assert!(!is_likely_issue_key("123-456"));
        assert!(!is_likely_issue_key("PROJ-"));
        assert!(!is_likely_issue_key("PROJ-abc"));
        assert!(!is_likely_issue_key("A-1"));
        assert!(!is_likely_issue_key("open"));
    }
}
