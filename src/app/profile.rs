//! Profile switcher picker and in-app "Add profile" form state models.

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};

use crate::app::input::TextInput;
use crate::app::keymap::has_non_text_modifier;
use crate::config::{
    AuthMode, Config, DeploymentMode, ProfileConfig, extract_host, starter_filters,
    validate_env_var_name, validate_profile_base_url, validate_profile_name,
};
use crate::domain::DeploymentType;

/// Summary row for one configured profile inside [`ProfilePickerState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileListItem {
    /// Profile name from `[profiles.<name>]`.
    pub name: String,
    /// Configured deployment mode (`Auto`, `Cloud`, or `DataCenter`).
    pub configured_deployment: DeploymentMode,
    /// Resolved runtime deployment type for the currently active profile (if active).
    pub active_deployment: Option<DeploymentType>,
    /// Compact host extracted from `base_url` (e.g. `example-site.atlassian.net`).
    pub host: String,
    /// Optional default project key (e.g. `PROJ`).
    pub default_project: Option<String>,
    /// `true` when this profile is currently active in the session.
    pub is_active: bool,
    /// `true` when this profile is configured as `default_profile` in `config.toml`.
    pub is_default: bool,
}

impl ProfileListItem {
    /// Returns a compact human-readable deployment label (`"Cloud"`, `"DC"`, `"Server"`, or `"Auto"`).
    #[must_use]
    pub const fn deployment_badge(&self) -> &'static str {
        if let Some(dep) = self.active_deployment {
            return match dep {
                DeploymentType::Cloud => "Cloud",
                DeploymentType::DataCenter => "DC",
                DeploymentType::Server => "Server",
            };
        }
        match self.configured_deployment {
            DeploymentMode::Cloud => "Cloud",
            DeploymentMode::DataCenter => "DC",
            DeploymentMode::Auto => "Auto",
        }
    }
}

/// Outcome of routing a key event to [`ProfilePickerState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfilePickerKeyOutcome {
    /// Key was consumed locally inside the picker.
    Consumed,
    /// Close the picker overlay (`Esc`).
    Close,
    /// Switch to the selected profile name (`Enter`).
    SwitchTo(String),
    /// Persist the highlighted profile as `default_profile` (`d`).
    SetDefault(String),
    /// Open the in-app "Add profile" form (`a` or selecting `"＋ Add profile…"`).
    OpenAddForm,
}

/// Interactive fuzzy-filterable profile switcher state (`P` / `:profile`).
#[derive(Debug, Clone)]
pub struct ProfilePickerState {
    /// All profiles configured in `config.toml`.
    pub items: Vec<ProfileListItem>,
    /// Fuzzy filter input buffer.
    pub query: TextInput,
    /// `true` while typing into the fuzzy filter box (activated by `/` or any non-shortcut char).
    pub filtering: bool,
    /// Indices into `items` matching `query`.
    pub filtered_indices: Vec<usize>,
    /// Highlighted row index in `0..=filtered_indices.len()` (last row is `"＋ Add profile…"`).
    pub selected: usize,
    /// Inline error banner (e.g. missing token env var or connection error on switch).
    pub error: Option<String>,
    /// Profile name currently being connected asynchronously, if any.
    pub connecting_to: Option<String>,
    /// Monotonic sequence number of an in-flight switch attempt.
    pub switch_seq: u64,
}

impl ProfilePickerState {
    /// Builds a profile picker from `config`, marking `active_profile` and `config.default_profile`.
    #[must_use]
    pub fn from_config(
        config: &Config,
        active_profile: &str,
        active_deployment: DeploymentType,
    ) -> Self {
        let mut items = Vec::with_capacity(config.profiles.len());
        for (name, profile) in &config.profiles {
            let is_active = name == active_profile;
            let is_default = config.default_profile.as_deref() == Some(name.as_str());
            let host =
                extract_host(&profile.base_url).unwrap_or_else(|| profile.base_url.trim().into());
            let default_project = profile
                .default_project
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_uppercase);
            items.push(ProfileListItem {
                name: name.clone(),
                configured_deployment: profile.deployment,
                active_deployment: is_active.then_some(active_deployment),
                host,
                default_project,
                is_active,
                is_default,
            });
        }

        // If `active_profile` is somehow absent from `config.profiles` (e.g. minimal test App),
        // keep the list consistent without panicking.
        let initial_selected = items.iter().position(|item| item.is_active).unwrap_or(0);
        let filtered_indices: Vec<usize> = (0..items.len()).collect();

        Self {
            items,
            query: TextInput::empty(),
            filtering: false,
            filtered_indices,
            selected: initial_selected,
            error: None,
            connecting_to: None,
            switch_seq: 0,
        }
    }

    /// Recomputes `filtered_indices` against `query` using `nucleo-matcher`, focusing the top match.
    pub fn recompute_fuzzy(&mut self) {
        self.filtered_indices = match_profile_items(&self.items, self.query.as_str());
        self.selected = 0;
    }

    /// Returns total selectable rows including the trailing `"＋ Add profile…"` action row.
    #[must_use]
    pub fn total_rows(&self) -> usize {
        self.filtered_indices.len() + 1
    }

    /// Returns `true` when the trailing `"＋ Add profile…"` row is highlighted.
    #[must_use]
    pub fn is_add_row_selected(&self) -> bool {
        self.selected >= self.filtered_indices.len()
    }

    /// Returns the currently highlighted [`ProfileListItem`], or `None` when on `"＋ Add profile…"`.
    #[must_use]
    pub fn selected_item(&self) -> Option<&ProfileListItem> {
        let idx = *self.filtered_indices.get(self.selected)?;
        self.items.get(idx)
    }

    /// Moves the highlighted selection by `delta` rows, clamped to `0..=filtered_indices.len()`.
    pub fn move_selection(&mut self, delta: isize) {
        let max_idx = self.filtered_indices.len() as isize;
        self.selected = (self.selected as isize + delta).clamp(0, max_idx) as usize;
    }

    /// Updates `is_default` flags after `default_profile` is updated in `config.toml`.
    pub fn mark_default(&mut self, profile_name: &str) {
        for item in &mut self.items {
            item.is_default = item.name == profile_name;
        }
    }

    /// Handles a normalized terminal [`KeyEvent`] inside the profile picker.
    pub fn handle_key(&mut self, key: KeyEvent) -> ProfilePickerKeyOutcome {
        if self.connecting_to.is_some() {
            if key.code == KeyCode::Esc {
                self.connecting_to = None;
                return ProfilePickerKeyOutcome::Close;
            }
            return ProfilePickerKeyOutcome::Consumed;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !has_non_text_modifier(key.modifiers);

        match key.code {
            KeyCode::Esc => {
                if !self.query.is_empty() {
                    self.query.clear();
                    self.filtering = false;
                    self.recompute_fuzzy();
                    self.error = None;
                    ProfilePickerKeyOutcome::Consumed
                } else {
                    ProfilePickerKeyOutcome::Close
                }
            }
            KeyCode::Up => {
                self.move_selection(-1);
                ProfilePickerKeyOutcome::Consumed
            }
            KeyCode::Down => {
                self.move_selection(1);
                ProfilePickerKeyOutcome::Consumed
            }
            KeyCode::Char('p' | 'P' | 'k' | 'K') if ctrl => {
                self.move_selection(-1);
                ProfilePickerKeyOutcome::Consumed
            }
            KeyCode::Char('n' | 'N' | 'j' | 'J') if ctrl => {
                self.move_selection(1);
                ProfilePickerKeyOutcome::Consumed
            }
            KeyCode::Char('d' | 'D') if ctrl => {
                if let Some(item) = self.selected_item() {
                    ProfilePickerKeyOutcome::SetDefault(item.name.clone())
                } else {
                    ProfilePickerKeyOutcome::Consumed
                }
            }
            KeyCode::Enter => {
                if self.is_add_row_selected() {
                    ProfilePickerKeyOutcome::OpenAddForm
                } else if let Some(item) = self.selected_item() {
                    ProfilePickerKeyOutcome::SwitchTo(item.name.clone())
                } else {
                    ProfilePickerKeyOutcome::Consumed
                }
            }
            KeyCode::Char('j') if plain && !self.filtering => {
                self.move_selection(1);
                ProfilePickerKeyOutcome::Consumed
            }
            KeyCode::Char('k') if plain && !self.filtering => {
                self.move_selection(-1);
                ProfilePickerKeyOutcome::Consumed
            }
            KeyCode::Char('d') if plain && !self.filtering => {
                if let Some(item) = self.selected_item() {
                    ProfilePickerKeyOutcome::SetDefault(item.name.clone())
                } else {
                    ProfilePickerKeyOutcome::Consumed
                }
            }
            KeyCode::Char('a') if plain && !self.filtering => ProfilePickerKeyOutcome::OpenAddForm,
            KeyCode::Char('/') if plain && !self.filtering => {
                self.filtering = true;
                self.error = None;
                ProfilePickerKeyOutcome::Consumed
            }
            KeyCode::Backspace if self.filtering && self.query.is_empty() => {
                self.filtering = false;
                ProfilePickerKeyOutcome::Consumed
            }
            _ => {
                let was_filtering = self.filtering;
                if let KeyCode::Char(_) = key.code
                    && plain
                    && !was_filtering
                {
                    self.filtering = true;
                }
                if self.filtering && self.query.handle_key(key).changed() {
                    self.error = None;
                    self.recompute_fuzzy();
                    if self.query.is_empty() && !was_filtering {
                        self.filtering = false;
                    }
                }
                ProfilePickerKeyOutcome::Consumed
            }
        }
    }

    /// Pastes text into the profile picker's fuzzy filter input.
    pub fn handle_paste(&mut self, text: &str) -> bool {
        if self.connecting_to.is_some() {
            return false;
        }
        self.filtering = true;
        if self.query.paste(text) {
            self.error = None;
            self.recompute_fuzzy();
            true
        } else {
            false
        }
    }
}

/// Token credential source configured in the in-app "Add profile" form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TokenSourceKind {
    /// Read token/PAT from an environment variable (`token_env`).
    #[default]
    EnvVar,
    /// Read token/PAT from a shell command's stdout (`token_command`).
    Command,
}

impl TokenSourceKind {
    /// Toggles between [`Self::EnvVar`] and [`Self::Command`].
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::EnvVar => Self::Command,
            Self::Command => Self::EnvVar,
        }
    }
}

/// Focusable field or action button inside [`AddProfileFormState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AddProfileField {
    /// Unique profile name (`[a-z0-9_-]`).
    Name,
    /// Jira deployment flavour (`Cloud` or `Data Center`).
    Deployment,
    /// HTTPS base URL (`https://your-site.atlassian.net`).
    BaseUrl,
    /// Authentication mode (`Basic` or `Bearer PAT`).
    Auth,
    /// Account email (Cloud) or Basic username (Data Center).
    Email,
    /// Token source mode (`Env var` or `Command`).
    TokenSource,
    /// Environment variable name (`token_env`) or shell command (`token_command`).
    TokenValue,
    /// Optional default project key (`PROJ`).
    DefaultProject,
    /// Optional default Agile board ID (`42`).
    BoardId,
    /// Action button: test connection against Jira before saving.
    TestButton,
    /// Action button: save `[profiles.<name>]` to `config.toml`.
    SaveButton,
}

/// Outcome of routing a key event to [`AddProfileFormState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddProfileKeyOutcome {
    /// Key was consumed locally inside the form.
    Consumed,
    /// Cancel and return to the profile picker (`Esc`).
    Cancel,
    /// Run a live connection test against `serverInfo` + `myself` (`Ctrl+T` or Test button).
    TestConnection,
    /// Validate and save the new profile to `config.toml` (`Ctrl+S` or Save button).
    Save,
}

/// Status of the "Test connection" probe inside [`AddProfileFormState`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ProfileTestStatus {
    /// No connection test has been run for the current inputs.
    #[default]
    Idle,
    /// Connection test is currently in flight.
    Testing {
        /// Monotonic test sequence number.
        seq: u64,
    },
    /// Connection test succeeded (`serverInfo` and `myself` passed).
    Passed {
        /// Human-readable summary (e.g. `"Connected as Alice (@alice) · Jira Cloud"`).
        summary: String,
    },
    /// Connection test failed (token missing/failed or HTTP/auth error; never contains secrets).
    Failed {
        /// Human-readable diagnostic message.
        message: String,
    },
}

/// Complete state of the in-app "Add profile" modal form.
#[derive(Debug, Clone)]
pub struct AddProfileFormState {
    /// Profile name input (`[a-z0-9_-]`, unique).
    pub name: TextInput,
    /// Selected deployment (`DeploymentMode::Cloud` or `DeploymentMode::DataCenter`).
    pub deployment: DeploymentMode,
    /// Instance base URL input (`https://...`).
    pub base_url: TextInput,
    /// Authentication mode (`AuthMode::Basic` or `AuthMode::Bearer`).
    pub auth: AuthMode,
    /// Whether the user explicitly toggled `auth` (prevents auto-default overwrite).
    pub auth_touched: bool,
    /// Account email (Cloud) or username (Data Center Basic).
    pub email: TextInput,
    /// Selected token source (`EnvVar` or `Command`).
    pub token_source: TokenSourceKind,
    /// Environment variable name (default `"JIRA_API_TOKEN"`).
    pub token_env: TextInput,
    /// Shell command string returning token on stdout.
    pub token_command: TextInput,
    /// Optional default project key (e.g. `PROJ`).
    pub default_project: TextInput,
    /// Optional default Agile board ID (positive integer).
    pub board_id: TextInput,
    /// Currently focused field or action button.
    pub focused: AddProfileField,
    /// Inline per-field validation errors.
    pub field_errors: BTreeMap<AddProfileField, String>,
    /// Top-level error message (e.g. filesystem write failure).
    pub general_error: Option<String>,
    /// Live "Test connection" state.
    pub test_status: ProfileTestStatus,
    /// `true` while saving to `config.toml` is in flight.
    pub saving: bool,
    /// Monotonic sequence number for connection tests.
    pub test_seq: u64,
    /// Monotonic sequence number for profile saves.
    pub save_seq: u64,
}

impl Default for AddProfileFormState {
    fn default() -> Self {
        Self::new()
    }
}

impl AddProfileFormState {
    /// Creates a fresh "Add profile" form defaulted for Jira Cloud + `JIRA_API_TOKEN`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            name: TextInput::empty(),
            deployment: DeploymentMode::Cloud,
            base_url: TextInput::empty(),
            auth: AuthMode::Basic,
            auth_touched: false,
            email: TextInput::empty(),
            token_source: TokenSourceKind::EnvVar,
            token_env: TextInput::new("JIRA_API_TOKEN"),
            token_command: TextInput::empty(),
            default_project: TextInput::empty(),
            board_id: TextInput::empty(),
            focused: AddProfileField::Name,
            field_errors: BTreeMap::new(),
            general_error: None,
            test_status: ProfileTestStatus::Idle,
            saving: false,
            test_seq: 0,
            save_seq: 0,
        }
    }

    /// Returns whether the Email / Username input is applicable for the current deployment/auth.
    #[must_use]
    pub const fn shows_email(&self) -> bool {
        matches!(self.deployment, DeploymentMode::Cloud) || matches!(self.auth, AuthMode::Basic)
    }

    /// Returns the ordered list of currently visible/focusable fields and action buttons.
    #[must_use]
    pub fn visible_fields(&self) -> Vec<AddProfileField> {
        let mut fields = vec![
            AddProfileField::Name,
            AddProfileField::Deployment,
            AddProfileField::BaseUrl,
            AddProfileField::Auth,
        ];
        if self.shows_email() {
            fields.push(AddProfileField::Email);
        }
        fields.extend([
            AddProfileField::TokenSource,
            AddProfileField::TokenValue,
            AddProfileField::DefaultProject,
            AddProfileField::BoardId,
            AddProfileField::TestButton,
            AddProfileField::SaveButton,
        ]);
        fields
    }

    /// Moves focus forward to the next visible field/button (wrapping at the end).
    pub fn focus_next(&mut self) {
        let visible = self.visible_fields();
        let idx = visible.iter().position(|&f| f == self.focused).unwrap_or(0);
        self.focused = visible[(idx + 1) % visible.len()];
    }

    /// Moves focus backward to the previous visible field/button (wrapping at the start).
    pub fn focus_prev(&mut self) {
        let visible = self.visible_fields();
        let idx = visible.iter().position(|&f| f == self.focused).unwrap_or(0);
        let prev = if idx == 0 { visible.len() - 1 } else { idx - 1 };
        self.focused = visible[prev];
    }

    /// Returns `true` while a connection test or save operation is in flight.
    #[must_use]
    pub const fn is_busy(&self) -> bool {
        self.saving || matches!(self.test_status, ProfileTestStatus::Testing { .. })
    }

    /// Toggles the active enum selector (`Deployment`, `Auth`, or `TokenSource`).
    pub fn toggle_focused(&mut self) {
        match self.focused {
            AddProfileField::Deployment => {
                self.deployment = match self.deployment {
                    DeploymentMode::Cloud => DeploymentMode::DataCenter,
                    DeploymentMode::DataCenter | DeploymentMode::Auto => DeploymentMode::Cloud,
                };
                if !self.auth_touched {
                    self.auth = match self.deployment {
                        DeploymentMode::Cloud => AuthMode::Basic,
                        DeploymentMode::DataCenter | DeploymentMode::Auto => AuthMode::Bearer,
                    };
                }
                self.field_errors.remove(&AddProfileField::Email);
                self.reset_test_status();
            }
            AddProfileField::Auth => {
                self.auth = match self.auth {
                    AuthMode::Basic => AuthMode::Bearer,
                    AuthMode::Bearer | AuthMode::Auto => AuthMode::Basic,
                };
                self.auth_touched = true;
                self.field_errors.remove(&AddProfileField::Email);
                self.reset_test_status();
            }
            AddProfileField::TokenSource => {
                self.token_source = self.token_source.toggle();
                self.field_errors.remove(&AddProfileField::TokenValue);
                self.reset_test_status();
            }
            _ => {}
        }
    }

    fn reset_test_status(&mut self) {
        if !matches!(self.test_status, ProfileTestStatus::Idle) {
            self.test_status = ProfileTestStatus::Idle;
        }
    }

    fn active_text_input_mut(&mut self) -> Option<&mut TextInput> {
        match self.focused {
            AddProfileField::Name => Some(&mut self.name),
            AddProfileField::BaseUrl => Some(&mut self.base_url),
            AddProfileField::Email => Some(&mut self.email),
            AddProfileField::TokenValue => match self.token_source {
                TokenSourceKind::EnvVar => Some(&mut self.token_env),
                TokenSourceKind::Command => Some(&mut self.token_command),
            },
            AddProfileField::DefaultProject => Some(&mut self.default_project),
            AddProfileField::BoardId => Some(&mut self.board_id),
            AddProfileField::Deployment
            | AddProfileField::Auth
            | AddProfileField::TokenSource
            | AddProfileField::TestButton
            | AddProfileField::SaveButton => None,
        }
    }

    /// Handles a normalized terminal [`KeyEvent`] inside the "Add profile" form.
    pub fn handle_key(&mut self, key: KeyEvent) -> AddProfileKeyOutcome {
        if self.saving {
            if key.code == KeyCode::Esc {
                self.saving = false;
                return AddProfileKeyOutcome::Cancel;
            }
            return AddProfileKeyOutcome::Consumed;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !has_non_text_modifier(key.modifiers);

        match key.code {
            KeyCode::Esc => AddProfileKeyOutcome::Cancel,
            KeyCode::Char('s' | 'S') if ctrl => AddProfileKeyOutcome::Save,
            KeyCode::Char('t' | 'T') if ctrl => AddProfileKeyOutcome::TestConnection,
            KeyCode::Tab | KeyCode::Down => {
                self.focus_next();
                AddProfileKeyOutcome::Consumed
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.focus_prev();
                AddProfileKeyOutcome::Consumed
            }
            KeyCode::Char('j' | 'J' | 'n' | 'N') if ctrl => {
                self.focus_next();
                AddProfileKeyOutcome::Consumed
            }
            KeyCode::Char('k' | 'K' | 'p' | 'P') if ctrl => {
                self.focus_prev();
                AddProfileKeyOutcome::Consumed
            }
            KeyCode::Enter => match self.focused {
                AddProfileField::TestButton => AddProfileKeyOutcome::TestConnection,
                AddProfileField::SaveButton => AddProfileKeyOutcome::Save,
                AddProfileField::Deployment
                | AddProfileField::Auth
                | AddProfileField::TokenSource => {
                    self.toggle_focused();
                    AddProfileKeyOutcome::Consumed
                }
                _ => {
                    self.focus_next();
                    AddProfileKeyOutcome::Consumed
                }
            },
            KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right
                if plain
                    && matches!(
                        self.focused,
                        AddProfileField::Deployment
                            | AddProfileField::Auth
                            | AddProfileField::TokenSource
                    ) =>
            {
                self.toggle_focused();
                AddProfileKeyOutcome::Consumed
            }
            KeyCode::Left | KeyCode::Right
                if plain
                    && matches!(
                        self.focused,
                        AddProfileField::TestButton | AddProfileField::SaveButton
                    ) =>
            {
                self.focused = if self.focused == AddProfileField::TestButton {
                    AddProfileField::SaveButton
                } else {
                    AddProfileField::TestButton
                };
                AddProfileKeyOutcome::Consumed
            }
            _ => {
                let focused = self.focused;
                if let Some(input) = self.active_text_input_mut()
                    && input.handle_key(key).changed()
                {
                    self.field_errors.remove(&focused);
                    self.general_error = None;
                    if !matches!(focused, AddProfileField::Name) {
                        self.reset_test_status();
                    }
                }
                AddProfileKeyOutcome::Consumed
            }
        }
    }

    /// Pastes text into the focused single-line input field.
    pub fn handle_paste(&mut self, text: &str) -> bool {
        if self.saving {
            return false;
        }
        let focused = self.focused;
        if let Some(input) = self.active_text_input_mut()
            && input.paste(text)
        {
            self.field_errors.remove(&focused);
            self.general_error = None;
            if !matches!(focused, AddProfileField::Name) {
                self.reset_test_status();
            }
            true
        } else {
            false
        }
    }

    /// Validates connection-related fields and constructs a [`ProfileConfig`] for "Test connection".
    ///
    /// Returns `None` and populates `self.field_errors` when validation fails.
    pub fn validate_for_connection_test(&mut self) -> Option<ProfileConfig> {
        self.field_errors.clear();
        self.general_error = None;
        self.build_profile_inner(None).map(|(_, p)| p)
    }

    /// Validates all fields (including unique profile name) and constructs `(name, ProfileConfig)`.
    ///
    /// Returns `None` and populates `self.field_errors` when validation fails.
    pub fn validate_and_build(
        &mut self,
        existing: &BTreeMap<String, ProfileConfig>,
    ) -> Option<(String, ProfileConfig)> {
        self.field_errors.clear();
        self.general_error = None;
        self.build_profile_inner(Some(existing))
    }

    fn build_profile_inner(
        &mut self,
        existing: Option<&BTreeMap<String, ProfileConfig>>,
    ) -> Option<(String, ProfileConfig)> {
        let mut ok = true;

        let name = if let Some(existing_map) = existing {
            match validate_profile_name(self.name.as_str(), existing_map) {
                Ok(n) => n,
                Err(msg) => {
                    self.field_errors.insert(AddProfileField::Name, msg);
                    ok = false;
                    String::new()
                }
            }
        } else {
            self.name.trim().to_string()
        };

        let base_url = match validate_profile_base_url(self.base_url.as_str()) {
            Ok(url) => url,
            Err(msg) => {
                self.field_errors.insert(AddProfileField::BaseUrl, msg);
                ok = false;
                String::new()
            }
        };

        let email_raw = self.email.trim();
        let (email, username) = if matches!(self.deployment, DeploymentMode::Cloud) {
            if matches!(self.auth, AuthMode::Basic) {
                if email_raw.is_empty() || !email_raw.contains('@') {
                    self.field_errors.insert(
                        AddProfileField::Email,
                        "Account email is required for Jira Cloud Basic auth.".to_string(),
                    );
                    ok = false;
                }
                (Some(email_raw.to_string()), None)
            } else {
                ((!email_raw.is_empty()).then(|| email_raw.to_string()), None)
            }
        } else if matches!(self.auth, AuthMode::Basic) {
            if email_raw.is_empty() {
                self.field_errors.insert(
                    AddProfileField::Email,
                    "Username or email is required for Basic auth.".to_string(),
                );
                ok = false;
            }
            (None, Some(email_raw.to_string()))
        } else {
            (None, None)
        };

        let (token_env, token_command) = match self.token_source {
            TokenSourceKind::EnvVar => match validate_env_var_name(self.token_env.as_str()) {
                Ok(var) => (Some(var), None),
                Err(msg) => {
                    self.field_errors.insert(AddProfileField::TokenValue, msg);
                    ok = false;
                    (None, None)
                }
            },
            TokenSourceKind::Command => {
                let cmd = self.token_command.trim();
                if cmd.is_empty() {
                    self.field_errors.insert(
                        AddProfileField::TokenValue,
                        "Token command is required.".to_string(),
                    );
                    ok = false;
                    (None, None)
                } else {
                    (None, Some(cmd.to_string()))
                }
            }
        };

        let default_project = {
            let proj = self.default_project.trim();
            if proj.is_empty() {
                None
            } else {
                let mut chars = proj.chars();
                let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
                    && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
                if !valid {
                    self.field_errors.insert(
                        AddProfileField::DefaultProject,
                        "Project key must start with a letter and use [A-Z0-9_].".to_string(),
                    );
                    ok = false;
                    None
                } else {
                    Some(proj.to_ascii_uppercase())
                }
            }
        };

        let board_id = {
            let raw = self.board_id.trim();
            if raw.is_empty() {
                None
            } else {
                match raw.parse::<u64>() {
                    Ok(id) if id > 0 => Some(id),
                    _ => {
                        self.field_errors.insert(
                            AddProfileField::BoardId,
                            "Board ID must be a positive integer.".to_string(),
                        );
                        ok = false;
                        None
                    }
                }
            }
        };

        if !ok {
            // Focus the first invalid field so the user can fix it immediately.
            if let Some(first_invalid) = self
                .visible_fields()
                .into_iter()
                .find(|f| self.field_errors.contains_key(f))
            {
                self.focused = first_invalid;
            }
            return None;
        }

        let filters = starter_filters(default_project.as_deref());
        let profile = ProfileConfig {
            base_url,
            email,
            username,
            auth: self.auth,
            token_env,
            token_command,
            default_project,
            board_id,
            deployment: self.deployment,
            filters,
            templates: Vec::new(),
        };
        Some((name, profile))
    }
}

/// Active modal step for profile management (`P` / `:profile`).
#[derive(Debug, Clone)]
pub enum ProfileOverlay {
    /// Fuzzy-filterable list of configured profiles + `"＋ Add profile…"`.
    Picker(ProfilePickerState),
    /// In-app form to add a new profile to `config.toml`.
    AddForm(Box<AddProfileFormState>),
}

/// Returns indices into `items` matching `raw_query` ordered by fuzzy relevance.
#[must_use]
pub fn match_profile_items(items: &[ProfileListItem], raw_query: &str) -> Vec<usize> {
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
            let proj = item.default_project.as_deref().unwrap_or_default();
            let haystack = format!(
                "{} {} {} {}",
                item.name,
                item.host,
                item.deployment_badge(),
                proj
            );
            let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
            Some((score, idx))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, idx)| idx).collect()
}

/// Resolves a `:profile <query>` argument against `profiles` (exact, unique prefix, or unique fuzzy).
#[must_use]
pub fn resolve_profile_name_match(
    profiles: &BTreeMap<String, ProfileConfig>,
    query: &str,
) -> Option<String> {
    let needle = query.trim();
    if needle.is_empty() || profiles.is_empty() {
        return None;
    }
    if let Some(exact) = profiles.keys().find(|k| k.eq_ignore_ascii_case(needle)) {
        return Some(exact.clone());
    }
    let lower = needle.to_ascii_lowercase();
    let prefix_matches: Vec<&String> = profiles
        .keys()
        .filter(|k| k.to_ascii_lowercase().starts_with(&lower))
        .collect();
    if prefix_matches.len() == 1 {
        return Some(prefix_matches[0].clone());
    }
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(needle, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, &String)> = profiles
        .keys()
        .filter_map(|name| {
            let score = pattern.score(Utf32Str::new(name, &mut buf), &mut matcher)?;
            Some((score, name))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    if scored.len() == 1 {
        return Some(scored[0].1.clone());
    }
    // Accept the clear top fuzzy winner if its score strictly beats the runner-up.
    if scored.len() >= 2 && scored[0].0 > scored[1].0 {
        return Some(scored[0].1.clone());
    }
    None
}

/// Formats a helpful missing-token message without ever exposing secret values.
#[must_use]
pub fn format_token_resolution_error(profile: &ProfileConfig, raw_err: &str) -> String {
    if let Some(env_var) = profile
        .token_env
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && raw_err.contains("not set")
    {
        return format!(
            "Environment variable `{env_var}` is not set. Run `export {env_var}=\"<your-token>\"` in your shell before connecting."
        );
    }
    raw_err.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_config() -> Config {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "work".to_string(),
            ProfileConfig {
                base_url: "https://work.atlassian.net".to_string(),
                email: Some("alice@example.com".to_string()),
                auth: AuthMode::Basic,
                token_env: Some("WORK_TOKEN".to_string()),
                default_project: Some("PROJ".to_string()),
                deployment: DeploymentMode::Cloud,
                ..ProfileConfig::default()
            },
        );
        profiles.insert(
            "dc_ops".to_string(),
            ProfileConfig {
                base_url: "https://jira.example.internal".to_string(),
                auth: AuthMode::Bearer,
                token_env: Some("DC_PAT".to_string()),
                default_project: Some("OPS".to_string()),
                deployment: DeploymentMode::DataCenter,
                ..ProfileConfig::default()
            },
        );
        profiles.insert(
            "staging".to_string(),
            ProfileConfig {
                base_url: "https://staging.atlassian.net".to_string(),
                email: Some("bob@example.com".to_string()),
                auth: AuthMode::Basic,
                token_env: Some("STAGING_TOKEN".to_string()),
                default_project: Some("STG".to_string()),
                deployment: DeploymentMode::Cloud,
                ..ProfileConfig::default()
            },
        );
        Config {
            default_profile: Some("work".to_string()),
            profiles,
            ..Config::default()
        }
    }

    #[test]
    fn picker_lists_profiles_filters_and_navigates_including_add_row() {
        let cfg = sample_config();
        let mut picker = ProfilePickerState::from_config(&cfg, "work", DeploymentType::Cloud);
        assert_eq!(picker.items.len(), 3);
        assert_eq!(picker.total_rows(), 4);
        assert_eq!(
            picker.selected_item().map(|i| i.name.as_str()),
            Some("work")
        );
        assert!(picker.selected_item().unwrap().is_active);
        assert!(picker.selected_item().unwrap().is_default);

        // `k` moves up to staging (BTreeMap order: dc_ops, staging, work).
        assert_eq!(
            picker.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)),
            ProfilePickerKeyOutcome::Consumed
        );
        assert_eq!(
            picker.selected_item().map(|i| i.name.as_str()),
            Some("staging")
        );

        // `d` marks highlighted profile as default.
        assert_eq!(
            picker.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)),
            ProfilePickerKeyOutcome::SetDefault("staging".to_string())
        );

        // `j` twice moves from staging -> work -> "＋ Add profile…".
        picker.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        picker.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert!(picker.is_add_row_selected());
        assert_eq!(
            picker.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            ProfilePickerKeyOutcome::OpenAddForm
        );

        // Type-to-filter: typing 'o' activates filtering and narrows to dc_ops.
        picker.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        picker.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        picker.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert!(picker.filtering);
        assert_eq!(picker.query.as_str(), "ops");
        assert_eq!(picker.filtered_indices.len(), 1);
        assert_eq!(
            picker.selected_item().map(|i| i.name.as_str()),
            Some("dc_ops")
        );

        // Esc clears filter first, second Esc closes picker.
        assert_eq!(
            picker.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            ProfilePickerKeyOutcome::Consumed
        );
        assert!(picker.query.is_empty());
        assert!(!picker.filtering);
        assert_eq!(
            picker.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            ProfilePickerKeyOutcome::Close
        );
    }

    #[test]
    fn add_profile_form_validates_cloud_and_datacenter_fields() {
        let cfg = sample_config();
        let mut form = AddProfileFormState::new();

        // Empty submission flags required fields.
        assert!(form.validate_and_build(&cfg.profiles).is_none());
        assert!(form.field_errors.contains_key(&AddProfileField::Name));
        assert!(form.field_errors.contains_key(&AddProfileField::BaseUrl));
        assert!(form.field_errors.contains_key(&AddProfileField::Email));

        // Duplicate name rejected.
        form.name.set_text("work");
        form.base_url.set_text("https://new-site.atlassian.net");
        form.email.set_text("carol@example.com");
        assert!(form.validate_and_build(&cfg.profiles).is_none());
        assert!(
            form.field_errors
                .get(&AddProfileField::Name)
                .is_some_and(|e| e.contains("already exists"))
        );

        // Invalid non-https remote URL rejected.
        form.name.set_text("client_b");
        form.base_url.set_text("http://client-b.atlassian.net");
        assert!(form.validate_and_build(&cfg.profiles).is_none());
        assert!(form.field_errors.contains_key(&AddProfileField::BaseUrl));

        // Valid Cloud profile builds cleanly with two starter filters.
        form.base_url.set_text("https://client-b.atlassian.net/");
        form.default_project.set_text("cli");
        form.board_id.set_text("99");
        let (name, built) = form
            .validate_and_build(&cfg.profiles)
            .expect("valid Cloud profile builds");
        assert_eq!(name, "client_b");
        assert_eq!(built.base_url, "https://client-b.atlassian.net");
        assert_eq!(built.deployment, DeploymentMode::Cloud);
        assert_eq!(built.auth, AuthMode::Basic);
        assert_eq!(built.email.as_deref(), Some("carol@example.com"));
        assert_eq!(built.token_env.as_deref(), Some("JIRA_API_TOKEN"));
        assert_eq!(built.default_project.as_deref(), Some("CLI"));
        assert_eq!(built.board_id, Some(99));
        assert_eq!(built.filters.len(), 2);

        // Toggling deployment to Data Center auto-switches auth to Bearer and hides email.
        let mut dc_form = AddProfileFormState::new();
        dc_form.focused = AddProfileField::Deployment;
        dc_form.toggle_focused();
        assert_eq!(dc_form.deployment, DeploymentMode::DataCenter);
        assert_eq!(dc_form.auth, AuthMode::Bearer);
        assert!(!dc_form.shows_email());
        dc_form.name.set_text("dc_two");
        dc_form.base_url.set_text("https://dc-two.example.internal");
        dc_form.token_source = TokenSourceKind::Command;
        dc_form
            .token_command
            .set_text("security find-generic-password -s jtui-dc -w");
        let (dc_name, dc_built) = dc_form
            .validate_and_build(&cfg.profiles)
            .expect("valid DC profile builds without email");
        assert_eq!(dc_name, "dc_two");
        assert_eq!(dc_built.email, None);
        assert_eq!(dc_built.auth, AuthMode::Bearer);
        assert_eq!(dc_built.token_env, None);
        assert!(dc_built.token_command.is_some());
    }

    #[test]
    fn resolves_profile_names_by_exact_prefix_and_fuzzy() {
        let cfg = sample_config();
        assert_eq!(
            resolve_profile_name_match(&cfg.profiles, "WORK"),
            Some("work".to_string())
        );
        assert_eq!(
            resolve_profile_name_match(&cfg.profiles, "stg"),
            Some("staging".to_string())
        );
        assert_eq!(
            resolve_profile_name_match(&cfg.profiles, "dc"),
            Some("dc_ops".to_string())
        );
        assert_eq!(resolve_profile_name_match(&cfg.profiles, "zzz"), None);
    }
}
