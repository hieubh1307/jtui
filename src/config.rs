//! Configuration loading, profile resolution, token lookup, and first-run interactive setup.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use color_eyre::eyre::{Context, Result, bail};
use directories::{BaseDirs, ProjectDirs};
use serde::{Deserialize, Serialize};

/// Secret string wrapper that always redacts its value in `Debug` output.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    /// Wraps a raw secret value.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Exposes the underlying secret string for HTTP header construction only.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Returns `true` if the secret is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Top-level `config.toml` configuration model.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Default profile name activated when `--profile` is omitted.
    pub default_profile: Option<String>,
    /// Named Jira connection profiles.
    pub profiles: BTreeMap<String, ProfileConfig>,
    /// UI appearance and layout preferences.
    pub ui: UiConfig,
    /// Optional keybinding overrides mapping key chords (e.g. `"ctrl+p"`) to action names.
    pub keys: BTreeMap<String, String>,
}

/// Authentication strategy for a Jira profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    /// Automatically choose Basic (when email/username is configured) or Bearer PAT.
    #[default]
    Auto,
    /// HTTP Basic auth (`email:token` on Cloud, `username:password` on Data Center).
    Basic,
    /// HTTP Bearer Personal Access Token (`Authorization: Bearer <pat>`).
    Bearer,
}

/// Target Jira deployment mode for a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeploymentMode {
    /// Detect Cloud vs Data Center via `GET /rest/api/2/serverInfo`.
    #[default]
    Auto,
    /// Force Jira Cloud (REST v3 + ADF).
    Cloud,
    /// Force Jira Data Center / Server (REST v2 + wiki markup).
    #[serde(alias = "dc", alias = "server")]
    DataCenter,
}

/// Named JQL saved filter displayed in the list screen filter bar.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedFilter {
    /// Short display label shown in the filter pill.
    pub name: String,
    /// JQL query string executed when this filter is active.
    pub jql: String,
}

/// Optional issue creation template configured under `[[profiles.<name>.templates]]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueTemplate {
    /// Template display name (e.g. `"Bug report"`, `"Tech debt"`).
    pub name: String,
    /// Target Jira issue type name or ID (e.g. `"Bug"`, `"Task"`, `"Sub-task"`).
    #[serde(alias = "issue_type")]
    pub issuetype: String,
    /// Optional prefix pre-filled into the summary field (e.g. `"[Bug] "`).
    #[serde(alias = "summary")]
    pub summary_prefix: Option<String>,
    /// Optional Markdown pre-filled into the description field.
    pub description: Option<String>,
}

/// Connection and filter settings for a single Jira profile.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileConfig {
    /// Instance base URL (e.g. `https://your-site.atlassian.net`).
    pub base_url: String,
    /// Account email address (Jira Cloud Basic auth).
    pub email: Option<String>,
    /// Optional username (Jira Data Center Basic auth fallback).
    pub username: Option<String>,
    /// Authentication mode (`auto`, `basic`, or `bearer`).
    pub auth: AuthMode,
    /// Environment variable name holding the API token or PAT.
    pub token_env: Option<String>,
    /// Shell command whose stdout supplies the API token or PAT.
    pub token_command: Option<String>,
    /// Optional default project key used for breadcrumbs and default filters.
    pub default_project: Option<String>,
    /// Optional default Jira Agile board ID used when opening the Kanban board (`B` / `:board`).
    pub board_id: Option<u64>,
    /// Deployment override (`auto`, `cloud`, or `datacenter`).
    pub deployment: DeploymentMode,
    /// Saved JQL filters shown on the issue list screen.
    pub filters: Vec<SavedFilter>,
    /// Optional issue creation templates shown in the new issue / sub-task picker.
    pub templates: Vec<IssueTemplate>,
}

/// Default disk cache limit for downloaded attachments in megabytes.
pub const DEFAULT_IMAGE_CACHE_MAX_MB: u64 = 500;

/// Default left-panel width percentage for the List | Preview split.
pub const DEFAULT_LIST_SPLIT: u16 = 58;

/// Default left-panel width percentage for the Detail Overview split.
pub const DEFAULT_DETAIL_SPLIT: u16 = 65;

/// Minimum allowed left-panel split percentage (`30%`).
pub const MIN_PANEL_SPLIT: u16 = 30;

/// Maximum allowed left-panel split percentage (`85%`).
pub const MAX_PANEL_SPLIT: u16 = 85;

/// UI presentation and terminal behaviour settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Terminal image protocol override (`auto`, `kitty`, `iterm2`, `sixel`, `halfblocks`, `off`).
    pub image_protocol: String,
    /// Maximum disk cache size for attachments in megabytes (default 500 MB).
    pub image_cache_max_mb: u64,
    /// Minimum terminal column width before splitting the list with a preview pane.
    pub preview_min_width: u16,
    /// Theme name (`dark` or `light`).
    pub theme: String,
    /// Default left-panel width percentage for List | Preview (`30..=85`, default `58`).
    #[serde(deserialize_with = "deserialize_split_pct")]
    pub list_split: u16,
    /// Default left-panel width percentage for Detail Overview (`30..=85`, default `65`).
    #[serde(deserialize_with = "deserialize_split_pct")]
    pub detail_split: u16,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            image_protocol: "auto".to_string(),
            image_cache_max_mb: DEFAULT_IMAGE_CACHE_MAX_MB,
            preview_min_width: 160,
            theme: "dark".to_string(),
            list_split: DEFAULT_LIST_SPLIT,
            detail_split: DEFAULT_DETAIL_SPLIT,
        }
    }
}

impl UiConfig {
    /// Validates and clamps [`Self::list_split`] and [`Self::detail_split`] to `30..=85`,
    /// returning `(list_split, detail_split, warnings)`.
    #[must_use]
    pub fn resolved_panel_splits(&self) -> (u16, u16, Vec<String>) {
        let mut warnings = Vec::new();
        let list_split = clamp_config_split("list_split", self.list_split, &mut warnings);
        let detail_split = clamp_config_split("detail_split", self.detail_split, &mut warnings);
        (list_split, detail_split, warnings)
    }
}

fn clamp_config_split(field: &str, raw: u16, warnings: &mut Vec<String>) -> u16 {
    let clamped = raw.clamp(MIN_PANEL_SPLIT, MAX_PANEL_SPLIT);
    if clamped != raw {
        warnings.push(format!(
            "{field} = {raw} is out of range ({MIN_PANEL_SPLIT}..={MAX_PANEL_SPLIT}); clamped to {clamped}"
        ));
    }
    clamped
}

fn deserialize_split_pct<'de, D>(deserializer: D) -> std::result::Result<u16, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = i64::deserialize(deserializer)?;
    if raw <= 0 {
        Ok(0)
    } else if raw >= i64::from(u16::MAX) {
        Ok(u16::MAX)
    } else {
        Ok(raw as u16)
    }
}

impl Config {
    /// Parses a TOML configuration string into a [`Config`].
    pub fn from_toml_str(input: &str) -> Result<Self> {
        let cfg: Self = toml::from_str(input).context("failed to parse config TOML")?;
        Ok(cfg)
    }

    /// Loads configuration from disk at `path`.
    pub fn load_from_path(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read config file {}", path.display()))?;
        Self::from_toml_str(&raw).with_context(|| format!("invalid config file {}", path.display()))
    }

    /// Serializes and writes this configuration to `path`, creating parent directories as needed.
    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create config directory {}", parent.display())
            })?;
        }
        let body = toml::to_string_pretty(self).context("failed to serialize config to TOML")?;
        fs::write(path, body)
            .with_context(|| format!("failed to write config file {}", path.display()))?;
        Ok(())
    }

    /// Resolves the active profile by CLI override, `default_profile`, or sole configured profile.
    pub fn resolve_profile(&self, override_name: Option<&str>) -> Result<(&str, &ProfileConfig)> {
        if let Some(name) = override_name {
            let (key, profile) = self
                .profiles
                .get_key_value(name)
                .ok_or_else(|| color_eyre::eyre::eyre!("profile `{name}` not found in config"))?;
            return Ok((key.as_str(), profile));
        }

        if let Some(default_name) = self.default_profile.as_deref() {
            let (key, profile) = self.profiles.get_key_value(default_name).ok_or_else(|| {
                color_eyre::eyre::eyre!("default_profile `{default_name}` not found in config")
            })?;
            return Ok((key.as_str(), profile));
        }

        if self.profiles.len() == 1
            && let Some((name, profile)) = self.profiles.iter().next()
        {
            return Ok((name.as_str(), profile));
        }

        bail!(
            "no active profile specified; set `default_profile` in config.toml or pass --profile"
        );
    }
}

impl ProfileConfig {
    /// Returns the profile's saved filters, falling back to sensible defaults when none are configured.
    #[must_use]
    pub fn effective_filters(&self) -> Vec<SavedFilter> {
        if !self.filters.is_empty() {
            return self.filters.clone();
        }
        default_filters(self.default_project.as_deref())
    }

    /// Returns the basic-auth identity (`email` or `username`) if configured.
    #[must_use]
    pub fn basic_identity(&self) -> Option<&str> {
        self.email
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.username.as_deref().filter(|s| !s.trim().is_empty()))
    }

    /// Resolves the API token / PAT from `token_env` or `token_command`.
    pub fn resolve_token(&self) -> Result<SecretString> {
        self.resolve_token_with(|var| std::env::var(var).ok(), run_token_command)
    }

    /// Resolves the API token / PAT using injected env and command resolvers (for unit tests).
    pub fn resolve_token_with<FEnv, FCmd>(
        &self,
        env_lookup: FEnv,
        cmd_runner: FCmd,
    ) -> Result<SecretString>
    where
        FEnv: Fn(&str) -> Option<String>,
        FCmd: Fn(&str) -> Result<String>,
    {
        if let Some(env_name) = self.token_env.as_deref().filter(|s| !s.trim().is_empty()) {
            if let Some(value) = env_lookup(env_name) {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    return Ok(SecretString::new(trimmed.to_string()));
                }
            }
            if self
                .token_command
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .is_none()
            {
                bail!("environment variable `{env_name}` is not set or empty");
            }
        }

        if let Some(command) = self
            .token_command
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            let output = cmd_runner(command)?;
            let trimmed = output.trim();
            if trimmed.is_empty() {
                bail!("token_command produced empty output");
            }
            return Ok(SecretString::new(trimmed.to_string()));
        }

        bail!("profile must configure `token_env` or `token_command`");
    }
}

/// Builds the JQL query for issues assigned to the current user across every status.
#[must_use]
pub fn mine_all_statuses_jql(default_project: Option<&str>) -> String {
    let project_prefix = default_project
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| format!("project = {p} AND "))
        .unwrap_or_default();

    format!("{project_prefix}assignee = currentUser() ORDER BY updated DESC")
}

/// Builds default saved filters when a profile defines none.
#[must_use]
pub fn default_filters(default_project: Option<&str>) -> Vec<SavedFilter> {
    let project_prefix = default_project
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| format!("project = {p} AND "))
        .unwrap_or_default();

    vec![
        SavedFilter {
            name: "My issues".to_string(),
            jql: format!(
                "{project_prefix}assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"
            ),
        },
        SavedFilter {
            name: "In progress".to_string(),
            jql: format!("{project_prefix}statusCategory = \"In Progress\" ORDER BY updated DESC"),
        },
        SavedFilter {
            name: "Recently updated".to_string(),
            jql: if project_prefix.is_empty() {
                "ORDER BY updated DESC".to_string()
            } else {
                format!(
                    "project = {} ORDER BY updated DESC",
                    default_project.unwrap_or_default().trim()
                )
            },
        },
        SavedFilter {
            name: "All my issues".to_string(),
            jql: mine_all_statuses_jql(default_project),
        },
    ]
}

/// Resolves the default `config.toml` path (`$XDG_CONFIG_HOME/jtui/config.toml` or `~/.config/jtui/config.toml`).
#[must_use]
pub fn default_config_path() -> PathBuf {
    default_config_path_with(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        BaseDirs::new().map(|d| d.home_dir().to_path_buf()),
    )
}

/// Testable helper for resolving the default configuration path.
#[must_use]
pub fn default_config_path_with(
    xdg_config_home: Option<PathBuf>,
    home_dir: Option<PathBuf>,
) -> PathBuf {
    if let Some(xdg) = xdg_config_home
        && !xdg.as_os_str().is_empty()
    {
        return xdg.join("jtui").join("config.toml");
    }
    if let Some(home) = home_dir {
        return home.join(".config").join("jtui").join("config.toml");
    }
    if let Some(proj) = ProjectDirs::from("", "", "jtui") {
        return proj.config_dir().join("config.toml");
    }
    PathBuf::from("jtui.toml")
}

/// Resolves the platform state/cache directory for `jtui` log files.
#[must_use]
pub fn default_log_dir() -> PathBuf {
    if let Some(proj) = ProjectDirs::from("", "", "jtui") {
        if let Some(state_dir) = proj.state_dir() {
            return state_dir.to_path_buf();
        }
        return proj.cache_dir().to_path_buf();
    }
    std::env::temp_dir().join("jtui")
}

/// Executes a configured `token_command` via the system shell and returns its stdout.
fn run_token_command(command: &str) -> Result<String> {
    #[cfg(windows)]
    let output = Command::new("cmd")
        .args(["/C", command])
        .output()
        .context("failed to execute token_command")?;

    #[cfg(not(windows))]
    let output = Command::new("sh")
        .args(["-c", command])
        .output()
        .context("failed to execute token_command")?;

    if !output.status.success() {
        bail!("token_command exited with status {}", output.status);
    }
    String::from_utf8(output.stdout).context("token_command output was not valid UTF-8")
}

/// Runs the plain-stdin first-run interactive setup wizard and writes `config.toml` to `path`.
pub fn run_first_run_setup<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    path: &Path,
) -> Result<Config> {
    writeln!(writer, "Welcome to jtui — first-run configuration setup.")?;
    writeln!(writer, "Config file will be written to: {}", path.display())?;
    writeln!(
        writer,
        "Note: jtui never stores API tokens in config.toml; only the env var name is saved.\n"
    )?;

    let profile_name = prompt_line(reader, writer, "Profile name", Some("work"))?;
    let base_url = loop {
        let url = prompt_line(
            reader,
            writer,
            "Jira base URL (e.g. https://your-site.atlassian.net)",
            None,
        )?;
        if url.starts_with("http://") || url.starts_with("https://") {
            break url.trim_end_matches('/').to_string();
        }
        writeln!(writer, "Please enter a valid http:// or https:// URL.")?;
    };

    let deployment_raw = prompt_line(
        reader,
        writer,
        "Deployment [auto|cloud|datacenter]",
        Some("auto"),
    )?;
    let deployment = match deployment_raw.to_ascii_lowercase().as_str() {
        "cloud" => DeploymentMode::Cloud,
        "datacenter" | "dc" | "server" => DeploymentMode::DataCenter,
        _ => DeploymentMode::Auto,
    };

    let auth_raw = prompt_line(
        reader,
        writer,
        "Auth mode [auto|basic|bearer]",
        Some("auto"),
    )?;
    let auth = match auth_raw.to_ascii_lowercase().as_str() {
        "basic" => AuthMode::Basic,
        "bearer" => AuthMode::Bearer,
        _ => AuthMode::Auto,
    };

    let email_raw = prompt_line(
        reader,
        writer,
        "Account email / username (leave empty for Bearer PAT)",
        Some(""),
    )?;
    let email = (!email_raw.is_empty()).then_some(email_raw);

    let token_env = prompt_line(
        reader,
        writer,
        "Environment variable holding API token / PAT",
        Some("JIRA_API_TOKEN"),
    )?;

    let default_project_raw = prompt_line(
        reader,
        writer,
        "Default project key (optional, e.g. PROJ)",
        Some(""),
    )?;
    let default_project = (!default_project_raw.is_empty()).then_some(default_project_raw);

    let filters = default_filters(default_project.as_deref());
    let profile = ProfileConfig {
        base_url,
        email,
        username: None,
        auth,
        token_env: Some(token_env),
        token_command: None,
        default_project,
        board_id: None,
        deployment,
        filters,
        templates: Vec::new(),
    };

    let mut profiles = BTreeMap::new();
    profiles.insert(profile_name.clone(), profile);

    let config = Config {
        default_profile: Some(profile_name),
        profiles,
        ui: UiConfig::default(),
        keys: BTreeMap::new(),
    };
    config.save_to_path(path)?;
    writeln!(writer, "\nSaved configuration to {}.", path.display())?;
    Ok(config)
}

fn prompt_line<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    label: &str,
    default: Option<&str>,
) -> Result<String> {
    match default {
        Some(def) if !def.is_empty() => write!(writer, "{label} [{def}]: ")?,
        _ => write!(writer, "{label}: ")?,
    }
    writer.flush()?;

    let mut line = String::new();
    let bytes = reader.read_line(&mut line)?;
    if bytes == 0 {
        return Ok(default.unwrap_or_default().to_string());
    }
    let trimmed = line.trim();
    if trimmed.is_empty() {
        Ok(default.unwrap_or_default().to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const SAMPLE_CONFIG: &str = r###"
default_profile = "work"

[profiles.work]
base_url = "https://example-site.atlassian.net"
email = "alice@example.com"
auth = "auto"
token_env = "EXAMPLE_TOKEN_VAR"
default_project = "PROJ"
board_id = 42
deployment = "auto"
unknown_extra_field = "ignored gracefully"

[[profiles.work.filters]]
name = "My issues"
jql = "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"

[[profiles.work.filters]]
name = "Current sprint"
jql = "project = PROJ AND sprint in openSprints() ORDER BY updated DESC"

[[profiles.work.templates]]
name = "Bug report"
issuetype = "Bug"
summary_prefix = "[Bug] "
description = "## Steps to reproduce\n1. \n\n## Expected\n\n## Actual\n"

[ui]
image_protocol = "kitty"
preview_min_width = 180
theme = "dark"

[keys]
"ctrl+p" = "palette"
"###;

    #[test]
    fn parses_full_toml_and_tolerates_extra_fields() {
        let cfg = Config::from_toml_str(SAMPLE_CONFIG).expect("config should parse");
        assert_eq!(cfg.default_profile.as_deref(), Some("work"));
        assert_eq!(cfg.ui.image_protocol, "kitty");
        assert_eq!(cfg.ui.preview_min_width, 180);
        assert_eq!(cfg.ui.theme, "dark");
        assert_eq!(cfg.keys.get("ctrl+p").map(String::as_str), Some("palette"));

        let (name, profile) = cfg.resolve_profile(None).expect("default profile resolves");
        assert_eq!(name, "work");
        assert_eq!(profile.base_url, "https://example-site.atlassian.net");
        assert_eq!(profile.email.as_deref(), Some("alice@example.com"));
        assert_eq!(profile.auth, AuthMode::Auto);
        assert_eq!(profile.board_id, Some(42));
        assert_eq!(profile.deployment, DeploymentMode::Auto);
        assert_eq!(profile.filters.len(), 2);
        assert_eq!(profile.filters[1].name, "Current sprint");
        assert_eq!(profile.templates.len(), 1);
        assert_eq!(profile.templates[0].name, "Bug report");
        assert_eq!(profile.templates[0].issuetype, "Bug");
        assert_eq!(
            profile.templates[0].summary_prefix.as_deref(),
            Some("[Bug] ")
        );
        assert!(
            profile.templates[0]
                .description
                .as_deref()
                .is_some_and(|d| d.contains("Steps to reproduce"))
        );
    }

    #[test]
    fn applies_defaults_for_minimal_profile() {
        let minimal = r#"
[profiles.dc]
base_url = "https://jira.example.internal"
token_env = "TEST_PAT_VAR"
"#;
        let cfg = Config::from_toml_str(minimal).expect("minimal config should parse");
        assert_eq!(cfg.ui, UiConfig::default());

        let (name, profile) = cfg.resolve_profile(None).expect("sole profile resolves");
        assert_eq!(name, "dc");
        assert_eq!(profile.auth, AuthMode::Auto);
        assert_eq!(profile.board_id, None);
        assert_eq!(profile.deployment, DeploymentMode::Auto);
        let filters = profile.effective_filters();
        assert_eq!(filters.len(), 4);
        assert_eq!(filters[0].name, "My issues");
        assert_eq!(filters[1].name, "In progress");
        assert_eq!(filters[2].name, "Recently updated");
        assert_eq!(filters[3].name, "All my issues");
        assert_eq!(
            filters[3].jql,
            "assignee = currentUser() ORDER BY updated DESC"
        );
    }

    #[test]
    fn builds_mine_all_statuses_jql_and_default_filters_with_and_without_project() {
        assert_eq!(
            mine_all_statuses_jql(None),
            "assignee = currentUser() ORDER BY updated DESC"
        );
        assert_eq!(
            mine_all_statuses_jql(Some("   ")),
            "assignee = currentUser() ORDER BY updated DESC"
        );
        assert_eq!(
            mine_all_statuses_jql(Some("PROJ")),
            "project = PROJ AND assignee = currentUser() ORDER BY updated DESC"
        );
        assert_eq!(
            mine_all_statuses_jql(Some("  PROJ  ")),
            "project = PROJ AND assignee = currentUser() ORDER BY updated DESC"
        );

        let with_proj = default_filters(Some("PROJ"));
        assert_eq!(with_proj.len(), 4);
        assert_eq!(with_proj[0].name, "My issues");
        assert_eq!(with_proj[1].name, "In progress");
        assert_eq!(with_proj[2].name, "Recently updated");
        assert_eq!(with_proj[3].name, "All my issues");
        assert_eq!(
            with_proj[3].jql,
            "project = PROJ AND assignee = currentUser() ORDER BY updated DESC"
        );
        let lower = with_proj[3].jql.to_ascii_lowercase();
        assert!(!lower.contains("resolution"));
        assert!(!lower.contains("status"));
    }

    #[test]
    fn resolves_token_from_env_or_command_and_redacts_debug() {
        let profile = ProfileConfig {
            token_env: Some("FAKE_ENV_VAR".to_string()),
            token_command: Some("fake-cmd".to_string()),
            ..ProfileConfig::default()
        };

        let secret = profile
            .resolve_token_with(
                |k| (k == "FAKE_ENV_VAR").then(|| "  super-secret-value \n".to_string()),
                |_| panic!("command should not be called when env is present"),
            )
            .expect("env token resolves");
        assert_eq!(secret.expose(), "super-secret-value");
        assert_eq!(format!("{secret:?}"), "<redacted>");

        let fallback = profile
            .resolve_token_with(|_| None, |_| Ok("from-command\n".to_string()))
            .expect("token_command fallback resolves");
        assert_eq!(fallback.expose(), "from-command");
    }

    #[test]
    fn resolves_xdg_config_path_before_home_dot_config() {
        let with_xdg = default_config_path_with(
            Some(PathBuf::from("/tmp/xdg-cfg")),
            Some(PathBuf::from("/Users/alice")),
        );
        assert_eq!(with_xdg, PathBuf::from("/tmp/xdg-cfg/jtui/config.toml"));

        let without_xdg = default_config_path_with(None, Some(PathBuf::from("/Users/alice")));
        assert_eq!(
            without_xdg,
            PathBuf::from("/Users/alice/.config/jtui/config.toml")
        );
    }

    #[test]
    fn interactive_first_run_setup_writes_valid_toml() {
        let temp_dir = std::env::temp_dir().join(format!(
            "jtui-setup-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let cfg_path = temp_dir.join("config.toml");

        let input = "\
demo
https://demo.example.net/
cloud
basic
alice@example.com
DEMO_JIRA_TOKEN
PROJ
";
        let mut reader = Cursor::new(input.as_bytes());
        let mut writer = Vec::new();

        let cfg =
            run_first_run_setup(&mut reader, &mut writer, &cfg_path).expect("setup should succeed");
        assert_eq!(cfg.default_profile.as_deref(), Some("demo"));

        let reloaded = Config::load_from_path(&cfg_path).expect("written config should reload");
        assert_eq!(cfg, reloaded);
        let (_, profile) = reloaded.resolve_profile(None).expect("profile exists");
        assert_eq!(profile.base_url, "https://demo.example.net");
        assert_eq!(profile.deployment, DeploymentMode::Cloud);
        assert_eq!(profile.auth, AuthMode::Basic);
        assert_eq!(profile.email.as_deref(), Some("alice@example.com"));
        assert_eq!(profile.token_env.as_deref(), Some("DEMO_JIRA_TOKEN"));
        assert_eq!(profile.default_project.as_deref(), Some("PROJ"));

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn parses_and_clamps_ui_panel_splits_with_warnings_for_bad_values() {
        let valid = r#"
[profiles.work]
base_url = "https://example-site.atlassian.net"
token_env = "EXAMPLE_TOKEN_VAR"

[ui]
list_split = 62
detail_split = 70
"#;
        let cfg = Config::from_toml_str(valid).expect("valid splits parse");
        let (list, detail, warnings) = cfg.ui.resolved_panel_splits();
        assert_eq!((list, detail), (62, 70));
        assert!(warnings.is_empty());

        let out_of_range = r#"
[profiles.work]
base_url = "https://example-site.atlassian.net"
token_env = "EXAMPLE_TOKEN_VAR"

[ui]
list_split = 15
detail_split = 95
"#;
        let bad = Config::from_toml_str(out_of_range).expect("out-of-range splits parse");
        let (list, detail, warnings) = bad.ui.resolved_panel_splits();
        assert_eq!((list, detail), (MIN_PANEL_SPLIT, MAX_PANEL_SPLIT));
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].contains("list_split"));
        assert!(warnings[1].contains("detail_split"));

        let negative = r#"
[profiles.work]
base_url = "https://example-site.atlassian.net"
token_env = "EXAMPLE_TOKEN_VAR"

[ui]
list_split = -10
detail_split = 999999
"#;
        let neg = Config::from_toml_str(negative).expect("negative/huge splits parse");
        let (list, detail, warnings) = neg.ui.resolved_panel_splits();
        assert_eq!((list, detail), (MIN_PANEL_SPLIT, MAX_PANEL_SPLIT));
        assert_eq!(warnings.len(), 2);
    }
}
