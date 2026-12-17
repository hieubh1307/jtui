//! Backend-neutral Jira domain types (`Issue`, `User`, `Comment`, `Attachment`, `Doc`, `SearchPage`).

pub mod doc;

use serde::{Deserialize, Serialize};

pub use doc::{BlockNode, Doc, Inline, ListItem, PanelKind, TableCell, TableRow, TextMarks};

/// Jira deployment flavour detected from `/rest/api/2/serverInfo` or configured explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeploymentType {
    /// Atlassian Jira Cloud (REST API v3 + ADF).
    Cloud,
    /// Jira Data Center (REST API v2 + wiki markup).
    DataCenter,
    /// Self-hosted Jira Server (REST API v2 + wiki markup).
    Server,
}

impl DeploymentType {
    /// Returns `true` when the deployment speaks REST API v3 / ADF.
    #[must_use]
    pub const fn is_cloud(self) -> bool {
        matches!(self, Self::Cloud)
    }

    /// Parses the `deploymentType` string returned by `/rest/api/2/serverInfo`.
    #[must_use]
    pub fn from_server_info(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cloud" => Self::Cloud,
            "datacenter" | "data center" | "data_center" => Self::DataCenter,
            _ => Self::Server,
        }
    }
}

/// Basic instance metadata from `/rest/api/2/serverInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerInfo {
    /// Canonical instance base URL reported by Jira.
    pub base_url: String,
    /// Jira version string (e.g. `"1001.0.0"` or `"9.12.4"`).
    pub version: String,
    /// Detected deployment kind.
    pub deployment_type: Option<DeploymentType>,
    /// Site title reported by Jira.
    pub server_title: String,
}

/// Backend-neutral representation of a Jira user.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct User {
    /// Backend identifier (`accountId` on Cloud, `name`/`key` on Data Center).
    pub id: String,
    /// Human-readable display name.
    pub display_name: String,
    /// Optional short `@handle` derived from username or email prefix.
    pub handle: Option<String>,
    /// Optional email address when exposed by the server.
    pub email: Option<String>,
    /// Whether the account is active.
    pub active: bool,
}

impl User {
    /// Returns a compact handle suitable for table cells and headers (without leading `@`).
    #[must_use]
    pub fn short_handle(&self) -> &str {
        if let Some(handle) = self.handle.as_deref()
            && !handle.is_empty()
        {
            return handle;
        }
        if let Some(email) = self.email.as_deref()
            && let Some((prefix, _)) = email.split_once('@')
            && !prefix.is_empty()
        {
            return prefix;
        }
        if !self.display_name.is_empty() {
            return &self.display_name;
        }
        &self.id
    }
}

/// Semantic workflow status bucket used for status badge styling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StatusCategory {
    /// Not started (To Do / New / Open / Backlog).
    ToDo,
    /// Actively worked on (In Progress / Development).
    InProgress,
    /// Waiting for review, QA, or staging verification.
    Review,
    /// Completed (Done / Closed / Resolved).
    Done,
    /// Fallback when neither category nor name matches a known bucket.
    #[default]
    Unknown,
}

impl StatusCategory {
    /// Derives a semantic status category from Jira's `statusCategory.key` and status name.
    #[must_use]
    pub fn from_jira(category_key: Option<&str>, status_name: &str) -> Self {
        let lower_name = status_name.to_ascii_lowercase();
        let is_review_like = lower_name.contains("review")
            || lower_name.contains("staging")
            || lower_name.contains("qa")
            || lower_name.contains("verify")
            || lower_name.contains("verification")
            || lower_name.contains("testing");

        match category_key.map(str::to_ascii_lowercase).as_deref() {
            Some("done") => Self::Done,
            Some("new") => {
                if is_review_like {
                    Self::Review
                } else {
                    Self::ToDo
                }
            }
            Some("indeterminate") => {
                if is_review_like {
                    Self::Review
                } else {
                    Self::InProgress
                }
            }
            _ => {
                if lower_name.contains("done")
                    || lower_name.contains("closed")
                    || lower_name.contains("resolved")
                {
                    Self::Done
                } else if is_review_like {
                    Self::Review
                } else if lower_name.contains("progress") || lower_name.contains("active") {
                    Self::InProgress
                } else if lower_name.contains("to do")
                    || lower_name.contains("todo")
                    || lower_name.contains("new")
                    || lower_name.contains("open")
                    || lower_name.contains("backlog")
                {
                    Self::ToDo
                } else {
                    Self::Unknown
                }
            }
        }
    }

    /// Returns a deterministic workflow ordering rank (`ToDo` -> `InProgress` -> `Review` -> `Done` -> `Unknown`).
    #[must_use]
    pub const fn sort_rank(self) -> u8 {
        match self {
            Self::ToDo => 0,
            Self::InProgress => 1,
            Self::Review => 2,
            Self::Done => 3,
            Self::Unknown => 4,
        }
    }

    /// Returns a human-readable category label for grouping and badges.
    #[must_use]
    pub const fn group_label(self) -> &'static str {
        match self {
            Self::ToDo => "To Do",
            Self::InProgress => "In Progress",
            Self::Review => "Review",
            Self::Done => "Done",
            Self::Unknown => "Other",
        }
    }
}

/// Workflow status option returned by Jira (`/status` or `/project/{key}/statuses`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkflowStatus {
    /// Optional Jira status ID (stringified).
    pub id: Option<String>,
    /// Status display name (e.g. `"In Progress"`, `"Ready for staging"`).
    pub name: String,
    /// Semantic workflow category used for grouping and badge colour.
    pub category: StatusCategory,
}

/// Deduplicates workflow statuses by name (case-insensitively) and orders them by category then name.
#[must_use]
pub fn deduplicate_and_sort_statuses(
    statuses: impl IntoIterator<Item = WorkflowStatus>,
) -> Vec<WorkflowStatus> {
    let mut deduped: Vec<WorkflowStatus> = Vec::new();
    let mut by_lower: std::collections::HashMap<String, usize> = std::collections::HashMap::new();

    for mut status in statuses {
        let trimmed = status.name.trim();
        if trimmed.is_empty() {
            continue;
        }
        status.name = trimmed.to_string();
        let lower = status.name.to_ascii_lowercase();
        if let Some(&idx) = by_lower.get(&lower) {
            if deduped[idx].id.is_none() && status.id.is_some() {
                deduped[idx].id = status.id;
            }
            if deduped[idx].category == StatusCategory::Unknown
                && status.category != StatusCategory::Unknown
            {
                deduped[idx].category = status.category;
            }
        } else {
            let idx = deduped.len();
            by_lower.insert(lower, idx);
            deduped.push(status);
        }
    }

    deduped.sort_by(|a, b| {
        a.category
            .sort_rank()
            .cmp(&b.category.sort_rank())
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    deduped
}

/// Compact reference to a related or subtask issue.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueStub {
    /// Issue key (e.g. `PROJ-1043`).
    pub key: String,
    /// Issue summary text.
    pub summary: String,
    /// Issue type name.
    pub issue_type: String,
    /// Current workflow status name.
    pub status: String,
    /// Semantic status bucket.
    pub status_category: StatusCategory,
}

/// Directed link between two issues.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueLink {
    /// Human-readable relation label (e.g. `"Blocks"`, `"Is blocked by"`).
    pub relation: String,
    /// Linked issue summary stub.
    pub target: IssueStub,
}

/// File attachment metadata on an issue.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Attachment {
    /// Jira attachment ID.
    pub id: String,
    /// Original filename.
    pub filename: String,
    /// MIME type reported by Jira.
    pub mime_type: String,
    /// Size in bytes.
    pub size_bytes: u64,
    /// Download URL from Jira (`content`).
    pub content_url: String,
    /// Optional uploader details.
    pub author: Option<User>,
    /// ISO-8601 creation timestamp.
    pub created: Option<String>,
}

impl Attachment {
    /// Returns `true` if this attachment is a raster image supported by the viewer.
    #[must_use]
    pub fn is_image(&self) -> bool {
        if self.mime_type.to_ascii_lowercase().starts_with("image/") {
            return true;
        }
        let lower = self.filename.to_ascii_lowercase();
        lower.ends_with(".png")
            || lower.ends_with(".jpg")
            || lower.ends_with(".jpeg")
            || lower.ends_with(".gif")
            || lower.ends_with(".webp")
    }
}

/// Issue comment entry.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Comment {
    /// Jira comment ID.
    pub id: String,
    /// Author of the comment.
    pub author: Option<User>,
    /// Parsed rich-text body.
    pub body: Doc,
    /// Raw JSON body returned by Jira (ADF object on Cloud, wiki string on DC) for lossless editing.
    pub raw_body: Option<serde_json::Value>,
    /// ISO-8601 creation timestamp.
    pub created: Option<String>,
    /// ISO-8601 last-updated timestamp.
    pub updated: Option<String>,
}

/// Composed rich-text body ready for submission to a backend.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ComposedBody {
    /// Original markdown source authored by the user.
    pub markdown: String,
    /// Backend-ready payload (ADF JSON value for Cloud, JSON string for DC wiki markup).
    pub payload: serde_json::Value,
}

impl ComposedBody {
    /// Builds a backend-ready plain-text comment body (minimal ADF on Cloud, plain string on DC).
    #[must_use]
    pub fn from_plain_text(text: &str, deployment: DeploymentType) -> Option<Self> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let payload = if deployment.is_cloud() {
            plain_text_to_adf(trimmed)
        } else {
            serde_json::Value::String(trimmed.to_string())
        };
        Some(Self {
            markdown: trimmed.to_string(),
            payload,
        })
    }
}

/// Wraps plain text paragraphs into a minimal valid Atlassian Document Format (ADF) document.
#[must_use]
pub fn plain_text_to_adf(text: &str) -> serde_json::Value {
    let paragraphs: Vec<serde_json::Value> = text
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                serde_json::json!({
                    "type": "paragraph",
                    "content": []
                })
            } else {
                serde_json::json!({
                    "type": "paragraph",
                    "content": [
                        {
                            "type": "text",
                            "text": line
                        }
                    ]
                })
            }
        })
        .collect();

    serde_json::json!({
        "type": "doc",
        "version": 1,
        "content": paragraphs
    })
}

/// Workflow transition metadata returned by Jira.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Transition {
    /// Transition identifier passed back to Jira.
    pub id: String,
    /// Transition display name.
    pub name: String,
    /// Target status name.
    pub to_status: String,
    /// Optional target status ID reported by Jira (used for Agile column matching).
    pub to_status_id: Option<String>,
    /// Target semantic status category.
    pub to_category: StatusCategory,
    /// Whether Jira reports a transition screen attached to this workflow step.
    pub has_screen: bool,
    /// Field metadata required or editable on the transition screen.
    pub fields: Vec<FieldMeta>,
}

/// Issue type metadata returned by Jira `createmeta/{project}/issuetypes`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueTypeMeta {
    /// Jira issue type ID (e.g. `"10004"`).
    pub id: String,
    /// Human-readable issue type name (e.g. `"Bug"`, `"Story"`, `"Task"`, `"Sub-task"`).
    pub name: String,
    /// Optional description of the issue type.
    pub description: Option<String>,
    /// Whether this issue type represents a sub-task (`subtask: true`).
    pub subtask: bool,
}

/// Allowed option for select/multi-select Jira fields.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AllowedValue {
    /// Option ID (stringified).
    pub id: String,
    /// Human-readable option name.
    pub name: String,
    /// Optional description text.
    pub description: Option<String>,
}

/// Field metadata from transition/edit/create metadata endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FieldMeta {
    /// Jira field key (e.g. `"components"`, `"fixVersions"`).
    pub key: String,
    /// Human-readable field label.
    pub name: String,
    /// Whether the field must be provided.
    pub required: bool,
    /// Jira schema type (`"string"`, `"array"`, `"user"`, `"version"`, `"number"`, `"date"`, etc.).
    pub schema_type: String,
    /// Element schema type when `schema_type == "array"` (e.g. `"component"`, `"version"`, `"string"`).
    pub schema_items: Option<String>,
    /// System field identifier when provided by Jira (e.g. `"components"`, `"fixVersions"`, `"labels"`).
    pub schema_system: Option<String>,
    /// Custom field type URN when provided by Jira (e.g. `"...:textarea"`).
    pub schema_custom: Option<String>,
    /// Supported Jira operations (`"set"`, `"add"`, `"remove"`).
    pub operations: Vec<String>,
    /// Allowed values when the field is constrained to a list.
    pub allowed_values: Vec<AllowedValue>,
    /// Whether Jira supplied a default value for this field.
    pub has_default_value: bool,
    /// Optional raw default value reported by Jira.
    pub default_value: Option<serde_json::Value>,
}

/// Backend-neutral Jira issue model.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Issue {
    /// Issue key (e.g. `PROJ-1042`).
    pub key: String,
    /// Numeric/string Jira issue ID.
    pub id: String,
    /// Issue summary title.
    pub summary: String,
    /// Issue type display name (e.g. `Bug`, `Story`, `Task`).
    pub issue_type: String,
    /// Current status display name.
    pub status: String,
    /// Optional Jira status ID (used for Agile board column mapping).
    pub status_id: Option<String>,
    /// Semantic workflow bucket for colour badges.
    pub status_category: StatusCategory,
    /// Optional priority display name (e.g. `High`, `Medium`, `Low`).
    pub priority: Option<String>,
    /// Assigned user if any.
    pub assignee: Option<User>,
    /// Reporter user if any.
    pub reporter: Option<User>,
    /// ISO-8601 timestamp when the issue was last updated.
    pub updated: Option<String>,
    /// ISO-8601 timestamp when the issue was created.
    pub created: Option<String>,
    /// Issue labels.
    pub labels: Vec<String>,
    /// Component names.
    pub components: Vec<String>,
    /// Optional parent/epic issue key.
    pub epic_key: Option<String>,
    /// Optional parent/epic summary.
    pub epic_summary: Option<String>,
    /// Optional full parent issue stub (for navigation on the Links tab).
    pub parent: Option<IssueStub>,
    /// Optional active sprint name.
    pub sprint: Option<String>,
    /// Total comment count reported by Jira.
    pub comment_count: usize,
    /// Number of image attachments on the issue.
    pub image_count: usize,
    /// Total attachment count.
    pub attachment_count: usize,
    /// Parsed rich-text description (empty in M1 list queries; populated in M2).
    pub description: Doc,
    /// Raw JSON description returned by Jira (ADF object on Cloud, wiki string on DC) for lossless editing.
    pub raw_description: Option<serde_json::Value>,
    /// Loaded comments (populated in M2).
    pub comments: Vec<Comment>,
    /// Loaded attachments.
    pub attachments: Vec<Attachment>,
    /// Subtask stubs.
    pub subtasks: Vec<IssueStub>,
    /// Linked issues.
    pub links: Vec<IssueLink>,
}

/// Pagination cursor abstracting Jira Cloud token pagination and Data Center offset pagination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageCursor {
    /// Cloud `/rest/api/3/search/jql` opaque `nextPageToken`.
    Token(String),
    /// Data Center `/rest/api/2/search` numeric offset cursor.
    Offset {
        /// Zero-based index of the next page.
        start_at: u32,
        /// Maximum items requested per page.
        max_results: u32,
    },
}

/// Paginated issue search result returned by both Cloud and Data Center backends.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchPage {
    /// Issues contained in this page.
    pub issues: Vec<Issue>,
    /// Cursor to fetch the following page, or `None` when no more pages remain.
    pub next: Option<PageCursor>,
    /// Optional total matching issue count (always present on DC; optional on Cloud JQL search).
    pub total: Option<u32>,
    /// Whether this is the final page.
    pub is_last: bool,
}

/// Paginated comment list result.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CommentPage {
    /// Comments contained in this page.
    pub comments: Vec<Comment>,
    /// Cursor to fetch the next page, if any.
    pub next: Option<PageCursor>,
    /// Optional total comment count.
    pub total: Option<u32>,
}

/// Jira Agile board summary returned by `/rest/agile/1.0/board`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Board {
    /// Numeric Jira Agile board ID.
    pub id: u64,
    /// Human-readable board name (e.g. `"PROJ Sprint Board"`).
    pub name: String,
    /// Board type reported by Jira (`"kanban"`, `"scrum"`, `"simple"`).
    pub board_type: String,
    /// Optional project key owning the board (`location.projectKey`).
    pub project_key: Option<String>,
    /// Optional project display name owning the board (`location.projectName`).
    pub project_name: Option<String>,
}

/// Paginated list of Jira Agile boards.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BoardPage {
    /// Boards contained in this page.
    pub boards: Vec<Board>,
    /// Cursor to fetch the next page, or `None` when on the final page.
    pub next: Option<PageCursor>,
    /// Optional total board count reported by Jira.
    pub total: Option<u32>,
    /// Whether this is the final page.
    pub is_last: bool,
}

/// Workflow status entry mapped to a Jira Agile board column.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BoardStatus {
    /// Jira workflow status ID (e.g. `"10001"`).
    pub id: String,
    /// Optional status display name when supplied by the server or fixture.
    pub name: Option<String>,
}

/// Single Kanban/Scrum board column from `/rest/agile/1.0/board/{id}/configuration`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BoardColumn {
    /// Column heading displayed in the board UI (e.g. `"In Progress"`).
    pub name: String,
    /// Workflow statuses mapped into this column.
    pub statuses: Vec<BoardStatus>,
    /// Optional minimum WIP constraint.
    pub min: Option<u32>,
    /// Optional maximum WIP constraint.
    pub max: Option<u32>,
}

impl BoardColumn {
    /// Returns `true` when an issue with `status_id` / `status_name` belongs to this column.
    #[must_use]
    pub fn matches_status(&self, status_id: Option<&str>, status_name: &str) -> bool {
        if let Some(id) = status_id.map(str::trim).filter(|s| !s.is_empty())
            && self.statuses.iter().any(|s| s.id == id)
        {
            return true;
        }
        let clean_name = status_name.trim();
        if clean_name.is_empty() {
            return false;
        }
        if self.statuses.iter().any(|s| {
            s.name
                .as_deref()
                .is_some_and(|n| n.trim().eq_ignore_ascii_case(clean_name))
        }) {
            return true;
        }
        // Fallback for synthetic or ID-less issues when column status entries lack names.
        if self.statuses.is_empty()
            || (status_id.is_none_or(|s| s.trim().is_empty())
                && self.statuses.iter().all(|s| s.name.is_none()))
        {
            return column_name_matches_status(&self.name, clean_name);
        }
        false
    }

    /// Infers a semantic [`StatusCategory`] for styling the column header dot.
    #[must_use]
    pub fn inferred_category(&self) -> StatusCategory {
        for st in &self.statuses {
            if let Some(name) = st.name.as_deref() {
                let cat = StatusCategory::from_jira(None, name);
                if cat != StatusCategory::Unknown {
                    return cat;
                }
            }
        }
        StatusCategory::from_jira(None, &self.name)
    }
}

/// Checks if a column title (optionally slash-delimited like `"New / To Do"`) matches `status_name`.
#[must_use]
pub fn column_name_matches_status(column_name: &str, status_name: &str) -> bool {
    let target = status_name.trim();
    if target.is_empty() {
        return false;
    }
    if column_name.trim().eq_ignore_ascii_case(target) {
        return true;
    }
    column_name
        .split('/')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .any(|part| part.eq_ignore_ascii_case(target))
}

/// Agile board column configuration from `/rest/agile/1.0/board/{id}/configuration`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BoardConfig {
    /// Numeric Jira Agile board ID.
    pub id: u64,
    /// Board name reported by configuration.
    pub name: String,
    /// Board type (`"kanban"`, `"scrum"`, etc.).
    pub board_type: String,
    /// Ordered board columns mapping workflow statuses.
    pub columns: Vec<BoardColumn>,
    /// Optional column WIP constraint mode (e.g. `"issueCount"`).
    pub constraint_type: Option<String>,
}

/// Active or planned Jira Agile sprint from `/rest/agile/1.0/board/{id}/sprint`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Sprint {
    /// Numeric sprint ID.
    pub id: u64,
    /// Sprint display name (e.g. `"Sprint 24"`).
    pub name: String,
    /// Sprint lifecycle state (`"active"`, `"future"`, `"closed"`).
    pub state: String,
    /// Optional ISO-8601 start date.
    pub start_date: Option<String>,
    /// Optional ISO-8601 end date.
    pub end_date: Option<String>,
    /// Optional sprint goal text.
    pub goal: Option<String>,
}

impl Sprint {
    /// Formats a compact remaining-time badge from `end_date` relative to `now_unix_secs` (e.g. `"5d left"`).
    #[must_use]
    pub fn remaining_label(&self, now_unix_secs: i64) -> Option<String> {
        let end_ts = parse_jira_timestamp_unix(self.end_date.as_deref()?)?;
        let remaining = end_ts - now_unix_secs;
        if remaining <= 0 {
            Some("ended".to_string())
        } else if remaining < 86_400 {
            let hours = (remaining + 3_599) / 3_600;
            Some(format!("{hours}h left"))
        } else {
            let days = (remaining + 43_200) / 86_400;
            Some(format!("{days}d left"))
        }
    }
}

/// Parses a Jira ISO-8601 timestamp (e.g. `2026-12-17T03:08:00.000+0000` or `...Z`) to Unix seconds.
#[must_use]
pub fn parse_jira_timestamp_unix(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() < 19 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || (bytes[10] != b'T' && bytes[10] != b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }

    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    let minute: i64 = s.get(14..16)?.parse().ok()?;
    let second: i64 = s.get(17..19)?.parse().ok()?;

    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }

    let mut rest = &s[19..];
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        rest = &after_dot[digits..];
    }

    let tz_offset_secs: i64 = if rest.is_empty() || rest == "Z" || rest == "z" {
        0
    } else {
        let sign = match rest.as_bytes().first()? {
            b'+' => 1_i64,
            b'-' => -1_i64,
            _ => return None,
        };
        let tz = &rest[1..];
        let (tz_h, tz_m) = if let Some((h, m)) = tz.split_once(':') {
            (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)
        } else if tz.len() == 4 {
            (
                tz.get(0..2)?.parse::<i64>().ok()?,
                tz.get(2..4)?.parse::<i64>().ok()?,
            )
        } else {
            return None;
        };
        sign * (tz_h * 3600 + tz_m * 60)
    };

    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - tz_offset_secs)
}

/// Howard Hinnant's civil-from-days inverse: days since 1970-01-01.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Formats an optional Jira timestamp as a compact relative age (e.g. `"12m"`, `"2h"`, `"3d"`).
#[must_use]
pub fn format_relative_time(raw: Option<&str>, now_unix_secs: i64) -> String {
    let Some(raw) = raw else {
        return "-".to_string();
    };
    let Some(ts) = parse_jira_timestamp_unix(raw) else {
        return raw.chars().take(10).collect();
    };
    let diff = now_unix_secs.saturating_sub(ts);
    if diff < 60 {
        "now".to_string()
    } else if diff < 3_600 {
        format!("{}m", diff / 60)
    } else if diff < 86_400 {
        format!("{}h", diff / 3_600)
    } else if diff < 86_400 * 30 {
        format!("{}d", diff / 86_400)
    } else if diff < 86_400 * 365 {
        format!("{}mo", diff / (86_400 * 30))
    } else {
        format!("{}y", diff / (86_400 * 365))
    }
}

/// Formats a byte count into a compact human-readable string (e.g. `"248 KB"`, `"1.4 MB"`).
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * 1024 * 1024;

    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < MB {
        format!("{} KB", bytes / KB)
    } else if bytes < GB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_category_maps_known_and_review_statuses() {
        assert_eq!(
            StatusCategory::from_jira(Some("new"), "To Do"),
            StatusCategory::ToDo
        );
        assert_eq!(
            StatusCategory::from_jira(Some("indeterminate"), "In Progress"),
            StatusCategory::InProgress
        );
        assert_eq!(
            StatusCategory::from_jira(Some("indeterminate"), "Ready for staging"),
            StatusCategory::Review
        );
        assert_eq!(
            StatusCategory::from_jira(Some("indeterminate"), "Code Review"),
            StatusCategory::Review
        );
        assert_eq!(
            StatusCategory::from_jira(Some("done"), "Done"),
            StatusCategory::Done
        );
        assert_eq!(
            StatusCategory::from_jira(None, "Closed"),
            StatusCategory::Done
        );
    }

    #[test]
    fn parses_jira_timestamps_and_formats_relative_age() {
        let base = parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700")
            .expect("valid Jira +0700 timestamp");
        let utc_equiv =
            parse_jira_timestamp_unix("2026-12-17T03:20:00Z").expect("valid RFC3339 Z timestamp");
        assert_eq!(base, utc_equiv);

        assert_eq!(
            format_relative_time(Some("2026-12-17T10:08:00.000+0700"), base),
            "12m"
        );
        assert_eq!(
            format_relative_time(Some("2026-12-17T08:20:00.000+0700"), base),
            "2h"
        );
        assert_eq!(
            format_relative_time(Some("2026-12-15T10:20:00.000+0700"), base),
            "2d"
        );
        assert_eq!(format_relative_time(None, base), "-");
    }

    #[test]
    fn user_short_handle_prefers_handle_then_email_prefix_then_display_name() {
        let u1 = User {
            id: "acc-1".into(),
            display_name: "Minh Pham".into(),
            handle: Some("minh".into()),
            email: Some("minh.pham@example.com".into()),
            active: true,
        };
        assert_eq!(u1.short_handle(), "minh");

        let u2 = User {
            id: "acc-2".into(),
            display_name: "Alice Nguyen".into(),
            handle: None,
            email: Some("alice@example.com".into()),
            active: true,
        };
        assert_eq!(u2.short_handle(), "alice");
    }

    #[test]
    fn board_column_matches_by_id_name_and_slash_fallback() {
        let col = BoardColumn {
            name: "New / To Do".into(),
            statuses: vec![BoardStatus {
                id: "10000".into(),
                name: Some("Open".into()),
            }],
            min: None,
            max: None,
        };
        assert!(col.matches_status(Some("10000"), "Anything"));
        assert!(col.matches_status(Some("99999"), "open"));
        assert!(!col.matches_status(Some("3"), "In Progress"));

        let col_fallback = BoardColumn {
            name: "New / To Do".into(),
            statuses: Vec::new(),
            min: None,
            max: None,
        };
        assert!(col_fallback.matches_status(None, "New"));
        assert!(col_fallback.matches_status(None, "To Do"));
        assert!(!col_fallback.matches_status(None, "Done"));
    }

    #[test]
    fn sprint_remaining_label_formats_days_hours_and_ended() {
        let now = parse_jira_timestamp_unix("2026-12-17T10:20:00.000+0700").expect("valid now");
        let s_days = Sprint {
            end_date: Some("2026-12-22T10:20:00.000+0700".into()),
            ..Sprint::default()
        };
        assert_eq!(s_days.remaining_label(now).as_deref(), Some("5d left"));

        let s_hours = Sprint {
            end_date: Some("2026-12-17T16:20:00.000+0700".into()),
            ..Sprint::default()
        };
        assert_eq!(s_hours.remaining_label(now).as_deref(), Some("6h left"));

        let s_ended = Sprint {
            end_date: Some("2026-12-16T10:20:00.000+0700".into()),
            ..Sprint::default()
        };
        assert_eq!(s_ended.remaining_label(now).as_deref(), Some("ended"));
    }
}
