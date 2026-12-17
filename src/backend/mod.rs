//! Jira backend trait, auto-detection, shared tolerant DTOs, and typed backend errors.

pub mod agile;
pub mod cloud;
pub mod dc;
pub mod http;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use thiserror::Error;

use crate::backend::cloud::CloudBackend;
use crate::backend::dc::DcBackend;
use crate::backend::http::{AuthScheme, HttpClient, HttpClientConfig};
use crate::config::{DeploymentMode, ProfileConfig, SecretString};
use crate::doc::{adf, compose, wiki};
use crate::domain::{
    AllowedValue, Attachment, BoardConfig, BoardPage, Comment, CommentPage, ComposedBody,
    DeploymentType, Doc, FieldMeta, Issue, IssueLink, IssueStub, IssueTypeMeta, PageCursor,
    SearchPage, ServerInfo, Sprint, StatusCategory, Transition, User, WorkflowStatus,
    deduplicate_and_sort_statuses,
};

/// Default Jira fields requested when loading the issue list screen.
pub const DEFAULT_LIST_FIELDS: &[&str] = &[
    "summary",
    "issuetype",
    "status",
    "priority",
    "assignee",
    "reporter",
    "updated",
    "created",
    "labels",
    "components",
    "parent",
    "comment",
    "attachment",
];

/// Default Jira fields requested when loading a single issue detail view.
pub const DEFAULT_DETAIL_FIELDS: &[&str] = &[
    "summary",
    "description",
    "issuetype",
    "status",
    "priority",
    "assignee",
    "reporter",
    "updated",
    "created",
    "labels",
    "components",
    "parent",
    "subtasks",
    "issuelinks",
    "comment",
    "attachment",
];

/// Default page size for issue search requests.
pub const DEFAULT_PAGE_SIZE: u32 = 50;

/// Default page size for issue comment pagination requests.
pub const DEFAULT_COMMENTS_PAGE_SIZE: u32 = 50;

/// Errors produced by Jira backend implementations.
#[derive(Debug, Error)]
pub enum BackendError {
    /// Functionality is not yet implemented for this milestone.
    #[error("backend operation not yet implemented: {0}")]
    NotYet(&'static str),

    /// Invalid backend or profile configuration.
    #[error("invalid backend configuration: {0}")]
    InvalidConfig(String),

    /// Authentication or authorization failure (HTTP 401/403).
    #[error("Jira authentication failed (HTTP {status}): {message}")]
    Auth {
        /// HTTP status code (401 or 403).
        status: u16,
        /// Redacted error snippet from the response body.
        message: String,
    },

    /// Rate limit persisted beyond retry attempts (HTTP 429).
    #[error("Jira rate limited the request (HTTP 429)")]
    RateLimited {
        /// Optional `Retry-After` duration reported by the server.
        retry_after: Option<Duration>,
    },

    /// Structured Jira validation error response (`errors` map and `errorMessages` list).
    #[error("Jira rejected the request (HTTP {status}): {summary}")]
    JiraValidation {
        /// HTTP status code (typically 400).
        status: u16,
        /// Top-level error messages from Jira's `errorMessages` array.
        error_messages: Vec<String>,
        /// Per-field validation errors from Jira's `errors` object (`field_key -> message`).
        field_errors: BTreeMap<String, String>,
        /// Compact human-readable summary for display.
        summary: String,
    },

    /// Non-success HTTP response from Jira.
    #[error("Jira returned HTTP {status}: {message}")]
    HttpStatus {
        /// HTTP status code.
        status: u16,
        /// Compact error snippet from the response body.
        message: String,
    },

    /// Local filesystem error (e.g. reading an attachment file for upload).
    #[error("local file error: {0}")]
    Io(String),

    /// Underlying transport/network error.
    #[error("HTTP request error: {0}")]
    Http(#[from] reqwest::Error),

    /// JSON response deserialization error.
    #[error("failed to parse Jira response for `{path}`: {source}")]
    Deserialization {
        /// API path whose response failed to parse.
        path: String,
        /// Underlying serde JSON error.
        #[source]
        source: serde_json::Error,
    },
}

impl BackendError {
    /// Returns `true` when this error represents a transport/connectivity outage (offline mode).
    #[must_use]
    pub fn is_network_error(&self) -> bool {
        matches!(self, Self::Http(_))
            || matches!(
                self,
                Self::HttpStatus { status, .. } if (502..=504).contains(status)
            )
    }
}

/// Backend abstraction implemented by Jira Cloud (REST v3) and Jira Data Center / Server (REST v2).
#[async_trait]
pub trait JiraBackend: Send + Sync {
    /// Returns the deployment flavour of this backend instance.
    fn deployment_type(&self) -> DeploymentType;

    /// Returns the normalized Jira instance base URL.
    fn base_url(&self) -> &str;

    /// Fetches `/rest/api/2/serverInfo` metadata.
    async fn server_info(&self) -> Result<ServerInfo, BackendError>;

    /// Fetches the currently authenticated Jira user.
    async fn myself(&self) -> Result<User, BackendError>;

    /// Executes a JQL search and returns a single page of issues plus pagination cursor.
    async fn search(
        &self,
        jql: &str,
        fields: &[&str],
        page: Option<&PageCursor>,
    ) -> Result<SearchPage, BackendError>;

    /// Fetches full details for a single issue by key (implemented in M2).
    async fn issue(&self, _key: &str) -> Result<Issue, BackendError> {
        Err(BackendError::NotYet("issue"))
    }

    /// Fetches raw JSON values for specific fields on an issue (`GET .../issue/{key}?fields=...`).
    async fn issue_fields(
        &self,
        _key: &str,
        _fields: &[&str],
    ) -> Result<serde_json::Map<String, serde_json::Value>, BackendError> {
        Err(BackendError::NotYet("issue_fields"))
    }

    /// Fetches a single comment by ID (`GET .../issue/{key}/comment/{comment_id}`).
    async fn comment(&self, _key: &str, _comment_id: &str) -> Result<Comment, BackendError> {
        Err(BackendError::NotYet("comment"))
    }

    /// Fetches a page of comments for an issue (implemented in M2).
    async fn comments(
        &self,
        _key: &str,
        _page: Option<&PageCursor>,
    ) -> Result<CommentPage, BackendError> {
        Err(BackendError::NotYet("comments"))
    }

    /// Adds a new comment to an issue (implemented in M5).
    async fn add_comment(&self, _key: &str, _body: &ComposedBody) -> Result<Comment, BackendError> {
        Err(BackendError::NotYet("add_comment"))
    }

    /// Updates an existing comment on an issue (implemented in M5).
    async fn update_comment(
        &self,
        _key: &str,
        _comment_id: &str,
        _body: &ComposedBody,
    ) -> Result<Comment, BackendError> {
        Err(BackendError::NotYet("update_comment"))
    }

    /// Deletes an existing comment on an issue (implemented in M5).
    async fn delete_comment(&self, _key: &str, _comment_id: &str) -> Result<(), BackendError> {
        Err(BackendError::NotYet("delete_comment"))
    }

    /// Lists available workflow transitions for an issue (implemented in M4).
    async fn transitions(&self, _key: &str) -> Result<Vec<Transition>, BackendError> {
        Err(BackendError::NotYet("transitions"))
    }

    /// Lists deduplicated workflow statuses for `project_key` (`/project/{key}/statuses`) or globally (`/status`).
    async fn statuses(
        &self,
        _project_key: Option<&str>,
    ) -> Result<Vec<WorkflowStatus>, BackendError> {
        Err(BackendError::NotYet("statuses"))
    }

    /// Executes a workflow transition with optional fields and comment (implemented in M4).
    async fn transition(
        &self,
        _key: &str,
        _transition_id: &str,
        _fields: &serde_json::Value,
        _comment: Option<&ComposedBody>,
    ) -> Result<(), BackendError> {
        Err(BackendError::NotYet("transition"))
    }

    /// Retrieves editable field metadata for an issue (implemented in P1a).
    async fn edit_meta(&self, _key: &str) -> Result<Vec<FieldMeta>, BackendError> {
        Err(BackendError::NotYet("edit_meta"))
    }

    /// Applies field edits to an issue (implemented in P1a).
    async fn edit(&self, _key: &str, _fields: &serde_json::Value) -> Result<(), BackendError> {
        Err(BackendError::NotYet("edit"))
    }

    /// Lists creatable issue types for a project (`createmeta/{project}/issuetypes`) (implemented in P1b).
    async fn create_issue_types(&self, _project: &str) -> Result<Vec<IssueTypeMeta>, BackendError> {
        Err(BackendError::NotYet("create_issue_types"))
    }

    /// Retrieves creation metadata for a project and issue type (implemented in P1b).
    async fn create_meta(
        &self,
        _project: &str,
        _issue_type: &str,
    ) -> Result<Vec<FieldMeta>, BackendError> {
        Err(BackendError::NotYet("create_meta"))
    }

    /// Creates a new issue (implemented in P1b).
    async fn create(&self, _fields: &serde_json::Value) -> Result<Issue, BackendError> {
        Err(BackendError::NotYet("create"))
    }

    /// Downloads raw attachment bytes (implemented in M3).
    async fn attachment_bytes(&self, _attachment: &Attachment) -> Result<Vec<u8>, BackendError> {
        Err(BackendError::NotYet("attachment_bytes"))
    }

    /// Uploads a local file attachment to an issue (implemented in P1c).
    async fn upload(&self, _key: &str, _file_path: &Path) -> Result<Attachment, BackendError> {
        Err(BackendError::NotYet("upload"))
    }

    /// Searches assignable users for an issue (implemented in M4/M5).
    async fn assignable_users(&self, _key: &str, _query: &str) -> Result<Vec<User>, BackendError> {
        Err(BackendError::NotYet("assignable_users"))
    }

    /// Lists Jira Agile boards (`GET /rest/agile/1.0/board`) (implemented in P1d).
    async fn boards(
        &self,
        _project_key: Option<&str>,
        _page: Option<&PageCursor>,
    ) -> Result<BoardPage, BackendError> {
        Err(BackendError::NotYet("boards"))
    }

    /// Fetches column configuration for an Agile board (`GET /rest/agile/1.0/board/{id}/configuration`).
    async fn board_configuration(&self, _board_id: u64) -> Result<BoardConfig, BackendError> {
        Err(BackendError::NotYet("board_configuration"))
    }

    /// Fetches the active sprint for a Scrum board, returning `Ok(None)` for Kanban or sprintless boards.
    async fn board_active_sprint(&self, _board_id: u64) -> Result<Option<Sprint>, BackendError> {
        Err(BackendError::NotYet("board_active_sprint"))
    }

    /// Fetches a paginated list of issues on an Agile board (`GET /rest/agile/1.0/board/{id}/issue`).
    async fn board_issues(
        &self,
        _board_id: u64,
        _fields: &[&str],
        _page: Option<&PageCursor>,
    ) -> Result<SearchPage, BackendError> {
        Err(BackendError::NotYet("board_issues"))
    }

    /// Fetches a paginated list of issues in an active sprint (`GET /rest/agile/1.0/sprint/{id}/issue`).
    async fn sprint_issues(
        &self,
        _sprint_id: u64,
        _fields: &[&str],
        _page: Option<&PageCursor>,
    ) -> Result<SearchPage, BackendError> {
        Err(BackendError::NotYet("sprint_issues"))
    }
}

/// Detects the Jira deployment type by calling `GET /rest/api/2/serverInfo`.
pub async fn detect(http: &HttpClient) -> Result<ServerInfo, BackendError> {
    let raw: RawServerInfo = http
        .send_json(Method::GET, "/rest/api/2/serverInfo", &[], None)
        .await?;
    Ok(raw.into_domain())
}

/// Builds and connects a [`JiraBackend`] for a profile, auto-detecting Cloud vs Data Center if configured.
pub async fn connect_profile(
    profile: &ProfileConfig,
    token: SecretString,
) -> Result<Arc<dyn JiraBackend>, BackendError> {
    let auth = AuthScheme::from_profile(profile, token)?;
    let http_cfg = HttpClientConfig::new(profile.base_url.clone(), auth);
    connect_with_http_config(http_cfg, profile.deployment).await
}

/// Builds a [`JiraBackend`] for a profile with offline fallback to a cached [`DeploymentType`].
///
/// Returns `(backend, offline_reason)`. When `profile.deployment == DeploymentMode::Auto` and
/// `/rest/api/2/serverInfo` fails due to a network error while `cached_deployment` is available,
/// falls back to the cached deployment and returns `Some(reason)` so the UI can enter offline mode.
pub async fn connect_profile_with_cache(
    profile: &ProfileConfig,
    token: SecretString,
    cached_deployment: Option<DeploymentType>,
) -> Result<(Arc<dyn JiraBackend>, Option<String>), BackendError> {
    let auth = AuthScheme::from_profile(profile, token)?;
    let http_cfg = HttpClientConfig::new(profile.base_url.clone(), auth);
    connect_with_http_config_and_cache(http_cfg, profile.deployment, cached_deployment).await
}

/// Builds and connects a [`JiraBackend`] from an explicit [`HttpClientConfig`] and [`DeploymentMode`].
pub async fn connect_with_http_config(
    http_cfg: HttpClientConfig,
    deployment_mode: DeploymentMode,
) -> Result<Arc<dyn JiraBackend>, BackendError> {
    let (backend, _) = connect_with_http_config_and_cache(http_cfg, deployment_mode, None).await?;
    Ok(backend)
}

/// Builds a [`JiraBackend`] from an explicit [`HttpClientConfig`], falling back to
/// `cached_deployment` when auto-detection fails due to a network error.
pub async fn connect_with_http_config_and_cache(
    http_cfg: HttpClientConfig,
    deployment_mode: DeploymentMode,
    cached_deployment: Option<DeploymentType>,
) -> Result<(Arc<dyn JiraBackend>, Option<String>), BackendError> {
    let http = HttpClient::new(http_cfg)?;
    let (deployment, offline_reason) = match deployment_mode {
        DeploymentMode::Cloud => (DeploymentType::Cloud, None),
        DeploymentMode::DataCenter => (DeploymentType::DataCenter, None),
        DeploymentMode::Auto => match detect(&http).await {
            Ok(info) => (info.deployment_type.unwrap_or(DeploymentType::Server), None),
            Err(err) if err.is_network_error() => {
                if let Some(dep) = cached_deployment {
                    tracing::warn!(
                        error = %err,
                        cached_deployment = ?dep,
                        "serverInfo unreachable at startup; starting offline with cached deployment"
                    );
                    (dep, Some(err.to_string()))
                } else {
                    return Err(err);
                }
            }
            Err(err) => return Err(err),
        },
    };

    let backend: Arc<dyn JiraBackend> = if deployment.is_cloud() {
        Arc::new(CloudBackend::new(http))
    } else {
        Arc::new(DcBackend::new(http, deployment))
    };
    Ok((backend, offline_reason))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawServerInfo {
    pub base_url: String,
    pub version: String,
    pub deployment_type: String,
    pub server_title: String,
}

impl RawServerInfo {
    pub(crate) fn into_domain(self) -> ServerInfo {
        let deployment_type = if self.deployment_type.trim().is_empty() {
            Some(DeploymentType::Server)
        } else {
            Some(DeploymentType::from_server_info(&self.deployment_type))
        };
        ServerInfo {
            base_url: self.base_url,
            version: self.version,
            deployment_type,
            server_title: self.server_title,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawUser {
    pub account_id: Option<String>,
    pub name: Option<String>,
    pub key: Option<String>,
    pub display_name: String,
    pub email_address: Option<String>,
    pub active: Option<bool>,
}

impl RawUser {
    pub(crate) fn into_domain(self, cloud: bool) -> User {
        let id = if cloud {
            self.account_id
                .or(self.key)
                .or(self.name.clone())
                .unwrap_or_default()
        } else {
            self.name
                .clone()
                .or(self.key)
                .or(self.account_id)
                .unwrap_or_default()
        };

        let handle = self.name.filter(|s| !s.is_empty()).or_else(|| {
            self.email_address
                .as_deref()
                .and_then(|e| e.split_once('@').map(|(prefix, _)| prefix.to_string()))
                .filter(|s| !s.is_empty())
        });

        User {
            id,
            display_name: self.display_name,
            handle,
            email: self.email_address,
            active: self.active.unwrap_or(true),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawNamed {
    pub name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawStatusCategory {
    pub key: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawStatus {
    pub id: Option<Value>,
    pub name: String,
    pub status_category: Option<RawStatusCategory>,
}

impl RawStatus {
    pub(crate) fn status_id(&self) -> Option<String> {
        match &self.id {
            Some(Value::String(s)) => {
                let trimmed = s.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            }
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        }
    }

    pub(crate) fn into_workflow_status(self) -> Option<WorkflowStatus> {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return None;
        }
        let id = self.status_id();
        let cat_key = self.status_category.as_ref().map(|c| c.key.as_str());
        let category = StatusCategory::from_jira(cat_key, &name);
        Some(WorkflowStatus { id, name, category })
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawProjectStatusesGroup {
    statuses: Vec<RawStatus>,
}

/// Fetches deduplicated workflow statuses from `{api_prefix}/project/{key}/statuses` when `project_key`
/// is non-empty, or from `{api_prefix}/status` otherwise.
pub(crate) async fn fetch_statuses(
    http: &HttpClient,
    api_prefix: &str,
    project_key: Option<&str>,
) -> Result<Vec<WorkflowStatus>, BackendError> {
    let clean_project = project_key.map(str::trim).filter(|p| !p.is_empty());
    let raw_statuses: Vec<RawStatus> = if let Some(project) = clean_project {
        let path = format!("{api_prefix}/project/{project}/statuses");
        let groups: Vec<RawProjectStatusesGroup> =
            http.send_json(Method::GET, &path, &[], None).await?;
        groups.into_iter().flat_map(|g| g.statuses).collect()
    } else {
        let path = format!("{api_prefix}/status");
        http.send_json(Method::GET, &path, &[], None).await?
    };

    Ok(deduplicate_and_sort_statuses(
        raw_statuses
            .into_iter()
            .filter_map(RawStatus::into_workflow_status),
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawStubFields {
    pub summary: String,
    pub issuetype: Option<RawNamed>,
    pub status: Option<RawStatus>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawIssueStub {
    pub key: String,
    pub fields: RawStubFields,
}

impl RawIssueStub {
    pub(crate) fn into_domain(self) -> IssueStub {
        let status = self
            .fields
            .status
            .as_ref()
            .map(|s| s.name.clone())
            .unwrap_or_default();
        let cat_key = self
            .fields
            .status
            .as_ref()
            .and_then(|s| s.status_category.as_ref())
            .map(|c| c.key.as_str());
        let status_category = StatusCategory::from_jira(cat_key, &status);

        IssueStub {
            key: self.key,
            summary: self.fields.summary,
            issue_type: self
                .fields
                .issuetype
                .map(|t| t.name)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "Issue".to_string()),
            status,
            status_category,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawIssueLinkType {
    pub name: String,
    pub inward: String,
    pub outward: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawIssueLink {
    #[serde(rename = "type")]
    pub link_type: RawIssueLinkType,
    pub inward_issue: Option<RawIssueStub>,
    pub outward_issue: Option<RawIssueStub>,
}

impl RawIssueLink {
    pub(crate) fn into_domain(self) -> Option<IssueLink> {
        if let Some(outward) = self.outward_issue {
            let relation = if !self.link_type.outward.is_empty() {
                self.link_type.outward
            } else if !self.link_type.name.is_empty() {
                self.link_type.name
            } else {
                "Relates to".to_string()
            };
            return Some(IssueLink {
                relation,
                target: outward.into_domain(),
            });
        }
        if let Some(inward) = self.inward_issue {
            let relation = if !self.link_type.inward.is_empty() {
                self.link_type.inward
            } else if !self.link_type.name.is_empty() {
                self.link_type.name
            } else {
                "Related from".to_string()
            };
            return Some(IssueLink {
                relation,
                target: inward.into_domain(),
            });
        }
        None
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawComment {
    pub id: String,
    pub author: Option<RawUser>,
    pub body: serde_json::Value,
    pub created: Option<String>,
    pub updated: Option<String>,
}

impl RawComment {
    pub(crate) fn into_domain(self, cloud: bool) -> Comment {
        let body = parse_rich_text(&self.body, cloud);
        Comment {
            id: self.id,
            author: self.author.map(|u| u.into_domain(cloud)),
            body,
            raw_body: Some(self.body),
            created: self.created,
            updated: self.updated,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawCommentContainer {
    pub total: usize,
    pub comments: Vec<RawComment>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawCommentsResponse {
    pub start_at: u32,
    pub max_results: u32,
    pub total: u32,
    pub comments: Vec<RawComment>,
}

impl RawCommentsResponse {
    pub(crate) fn into_domain(self, cloud: bool, requested_max: u32) -> CommentPage {
        let comments: Vec<Comment> = self
            .comments
            .into_iter()
            .map(|c| c.into_domain(cloud))
            .collect();
        let next_start = self.start_at.saturating_add(comments.len() as u32);
        let page_size = if self.max_results > 0 {
            self.max_results
        } else {
            requested_max.max(1)
        };
        let next = if comments.is_empty() || next_start >= self.total {
            None
        } else {
            Some(PageCursor::Offset {
                start_at: next_start,
                max_results: page_size,
            })
        };
        CommentPage {
            comments,
            next,
            total: Some(self.total),
        }
    }
}

pub(crate) fn parse_rich_text(value: &serde_json::Value, cloud: bool) -> Doc {
    if value.is_null() {
        return Doc::default();
    }
    if cloud {
        adf::parse_adf(value)
    } else if let Some(raw) = value.as_str() {
        wiki::parse_wiki(raw)
    } else {
        adf::parse_adf(value)
    }
}

pub(crate) fn comment_page_params(page: Option<&PageCursor>) -> (u32, u32) {
    match page {
        Some(PageCursor::Offset {
            start_at,
            max_results,
        }) => (*start_at, (*max_results).max(1)),
        _ => (0, DEFAULT_COMMENTS_PAGE_SIZE),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawAttachment {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    pub size: u64,
    pub content: String,
    pub author: Option<RawUser>,
    pub created: Option<String>,
}

impl RawAttachment {
    pub(crate) fn into_domain(self, cloud: bool) -> Attachment {
        Attachment {
            id: self.id,
            filename: self.filename,
            mime_type: self.mime_type,
            size_bytes: self.size,
            content_url: self.content,
            author: self.author.map(|u| u.into_domain(cloud)),
            created: self.created,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawUploadedAttachments {
    List(Vec<RawAttachment>),
    Single(Box<RawAttachment>),
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawIssueFields {
    pub summary: String,
    pub description: serde_json::Value,
    pub issuetype: Option<RawNamed>,
    pub status: Option<RawStatus>,
    pub priority: Option<RawNamed>,
    pub assignee: Option<RawUser>,
    pub reporter: Option<RawUser>,
    pub updated: Option<String>,
    pub created: Option<String>,
    pub labels: Vec<String>,
    pub components: Vec<RawNamed>,
    pub parent: Option<RawIssueStub>,
    pub subtasks: Vec<RawIssueStub>,
    pub issuelinks: Vec<RawIssueLink>,
    pub comment: Option<RawCommentContainer>,
    pub attachment: Vec<RawAttachment>,
    pub sprint: Option<serde_json::Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawIssue {
    pub id: String,
    pub key: String,
    pub fields: RawIssueFields,
}

impl RawIssue {
    pub(crate) fn into_domain(self, cloud: bool) -> Issue {
        let status_name = self
            .fields
            .status
            .as_ref()
            .map(|s| s.name.clone())
            .unwrap_or_default();
        let status_id = self.fields.status.as_ref().and_then(RawStatus::status_id);
        let status_cat_key = self
            .fields
            .status
            .as_ref()
            .and_then(|s| s.status_category.as_ref())
            .map(|c| c.key.as_str());
        let status_category = StatusCategory::from_jira(status_cat_key, &status_name);

        let attachments: Vec<Attachment> = self
            .fields
            .attachment
            .into_iter()
            .map(|a| a.into_domain(cloud))
            .collect();
        let image_count = attachments.iter().filter(|a| a.is_image()).count();
        let attachment_count = attachments.len();

        let (comment_count, comments) = match self.fields.comment {
            Some(c) => {
                let total = c.total.max(c.comments.len());
                let parsed: Vec<Comment> = c
                    .comments
                    .into_iter()
                    .map(|raw| raw.into_domain(cloud))
                    .collect();
                (total, parsed)
            }
            None => (0, Vec::new()),
        };

        let parent_stub = self
            .fields
            .parent
            .map(RawIssueStub::into_domain)
            .filter(|p| !p.key.is_empty());
        let epic_key = parent_stub.as_ref().map(|p| p.key.clone());
        let epic_summary = parent_stub
            .as_ref()
            .map(|p| p.summary.clone())
            .filter(|s| !s.is_empty());

        let description = parse_rich_text(&self.fields.description, cloud);
        let raw_description = if self.fields.description.is_null() {
            None
        } else {
            Some(self.fields.description)
        };
        let subtasks: Vec<IssueStub> = self
            .fields
            .subtasks
            .into_iter()
            .map(RawIssueStub::into_domain)
            .filter(|s| !s.key.is_empty())
            .collect();
        let links: Vec<IssueLink> = self
            .fields
            .issuelinks
            .into_iter()
            .filter_map(RawIssueLink::into_domain)
            .collect();
        let sprint = self.fields.sprint.as_ref().and_then(extract_sprint_name);

        Issue {
            key: self.key,
            id: self.id,
            summary: self.fields.summary,
            issue_type: self
                .fields
                .issuetype
                .map(|t| t.name)
                .unwrap_or_else(|| "Issue".to_string()),
            status: status_name,
            status_id,
            status_category,
            priority: self
                .fields
                .priority
                .map(|p| p.name)
                .filter(|n| !n.is_empty()),
            assignee: self.fields.assignee.map(|u| u.into_domain(cloud)),
            reporter: self.fields.reporter.map(|u| u.into_domain(cloud)),
            updated: self.fields.updated,
            created: self.fields.created,
            labels: self.fields.labels,
            components: self
                .fields
                .components
                .into_iter()
                .map(|c| c.name)
                .filter(|n| !n.is_empty())
                .collect(),
            epic_key,
            epic_summary,
            parent: parent_stub,
            sprint,
            comment_count,
            image_count,
            attachment_count,
            description,
            raw_description,
            comments,
            attachments,
            subtasks,
            links,
        }
    }
}

fn extract_sprint_name(value: &serde_json::Value) -> Option<String> {
    if let Some(name) = value.as_str() {
        return (!name.trim().is_empty()).then(|| name.trim().to_string());
    }
    if let Some(obj) = value.as_object() {
        return obj
            .get("name")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
    }
    if let Some(arr) = value.as_array() {
        // Prefer an active sprint, falling back to the last sprint entry.
        let active = arr.iter().find(|v| {
            v.get("state")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("active"))
        });
        let chosen = active.or_else(|| arr.last())?;
        return extract_sprint_name(chosen);
    }
    None
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawFieldSchema {
    #[serde(rename = "type")]
    pub field_type: String,
    pub items: Option<String>,
    pub system: Option<String>,
    pub custom: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawAllowedValue {
    pub id: Option<Value>,
    pub name: Option<String>,
    pub value: Option<String>,
    pub label: Option<String>,
    pub description: Option<String>,
}

impl RawAllowedValue {
    fn into_domain(self) -> Option<AllowedValue> {
        let id = match self.id {
            Some(Value::String(s)) => s,
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        let name = self
            .name
            .or(self.value)
            .or(self.label)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| id.clone());
        if id.is_empty() && name.is_empty() {
            return None;
        }
        Some(AllowedValue {
            id,
            name,
            description: self.description.filter(|d| !d.trim().is_empty()),
        })
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawFieldMeta {
    pub required: bool,
    pub schema: RawFieldSchema,
    pub name: String,
    pub key: Option<String>,
    pub field_id: Option<String>,
    pub operations: Vec<String>,
    pub allowed_values: Vec<RawAllowedValue>,
    pub has_default_value: bool,
    pub default_value: Option<Value>,
}

impl RawFieldMeta {
    fn into_domain(self, map_key: String) -> FieldMeta {
        let key = self
            .key
            .or(self.field_id)
            .filter(|k| !k.trim().is_empty())
            .unwrap_or(map_key);
        let name = if self.name.trim().is_empty() {
            key.clone()
        } else {
            self.name
        };
        let allowed_values = self
            .allowed_values
            .into_iter()
            .filter_map(RawAllowedValue::into_domain)
            .collect();
        FieldMeta {
            key,
            name,
            required: self.required,
            schema_type: self.schema.field_type,
            schema_items: self.schema.items.filter(|s| !s.is_empty()),
            schema_system: self.schema.system.filter(|s| !s.is_empty()),
            schema_custom: self.schema.custom.filter(|s| !s.is_empty()),
            operations: self.operations,
            allowed_values,
            has_default_value: self.has_default_value,
            default_value: self.default_value,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawTransition {
    pub id: String,
    pub name: String,
    pub to: Option<RawStatus>,
    pub has_screen: bool,
    pub fields: BTreeMap<String, RawFieldMeta>,
}

impl RawTransition {
    fn into_domain(self) -> Transition {
        let to_status = self
            .to
            .as_ref()
            .map(|s| s.name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.name.clone());
        let to_status_id = self.to.as_ref().and_then(RawStatus::status_id);
        let to_cat_key = self
            .to
            .as_ref()
            .and_then(|s| s.status_category.as_ref())
            .map(|c| c.key.as_str());
        let to_category = StatusCategory::from_jira(to_cat_key, &to_status);

        let mut fields: Vec<FieldMeta> = self
            .fields
            .into_iter()
            .map(|(k, meta)| meta.into_domain(k))
            .collect();
        // Required fields first, then deterministic key order.
        fields.sort_by(|a, b| b.required.cmp(&a.required).then_with(|| a.key.cmp(&b.key)));

        Transition {
            id: self.id,
            name: self.name,
            to_status,
            to_status_id,
            to_category,
            has_screen: self.has_screen,
            fields,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawTransitionsResponse {
    pub transitions: Vec<RawTransition>,
}

impl RawTransitionsResponse {
    pub(crate) fn into_domain(self) -> Vec<Transition> {
        self.transitions
            .into_iter()
            .filter(|t| !t.id.is_empty())
            .map(RawTransition::into_domain)
            .collect()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawEditMetaResponse {
    pub fields: BTreeMap<String, RawFieldMeta>,
}

impl RawEditMetaResponse {
    pub(crate) fn into_domain(self) -> Vec<FieldMeta> {
        let mut fields: Vec<FieldMeta> = self
            .fields
            .into_iter()
            .map(|(k, meta)| meta.into_domain(k))
            .filter(|f| !f.key.trim().is_empty())
            .collect();
        fields.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.key.cmp(&b.key))
        });
        fields
    }
}

/// Fetches raw JSON field values for `fields` from `GET {api_prefix}/issue/{key}?fields=...`.
pub(crate) async fn fetch_issue_fields(
    http: &HttpClient,
    api_prefix: &str,
    key: &str,
    fields: &[&str],
) -> Result<serde_json::Map<String, Value>, BackendError> {
    let clean_key = key.trim();
    if clean_key.is_empty() {
        return Err(BackendError::InvalidConfig(
            "issue key cannot be empty when fetching fields".to_string(),
        ));
    }
    let path = format!("{api_prefix}/issue/{clean_key}");
    let query: Vec<(&str, String)> = if fields.is_empty() {
        Vec::new()
    } else {
        vec![("fields", fields.join(","))]
    };
    let raw: Value = http.send_json(Method::GET, &path, &query, None).await?;
    let Some(fields_obj) = raw.get("fields").and_then(Value::as_object) else {
        return Err(BackendError::InvalidConfig(format!(
            "Jira response for `{path}` did not include a `fields` object"
        )));
    };
    Ok(fields_obj.clone())
}

/// Builds the JSON payload for `PUT /rest/api/{2|3}/issue/{key}`.
pub(crate) fn build_edit_payload(fields: &Value) -> Result<Value, BackendError> {
    let Some(obj) = fields.as_object() else {
        return Err(BackendError::InvalidConfig(
            "edit payload must be a JSON object of field updates".to_string(),
        ));
    };
    if obj.is_empty() {
        return Err(BackendError::InvalidConfig(
            "edit payload must include at least one field to update".to_string(),
        ));
    }
    Ok(json!({ "fields": Value::Object(obj.clone()) }))
}

/// Builds the JSON payload for `POST /rest/api/{2|3}/issue`.
pub(crate) fn build_create_payload(fields: &Value) -> Result<Value, BackendError> {
    let Some(obj) = fields.as_object() else {
        return Err(BackendError::InvalidConfig(
            "create payload must be a JSON object of issue fields".to_string(),
        ));
    };
    if obj.is_empty() {
        return Err(BackendError::InvalidConfig(
            "create payload must include at least one issue field".to_string(),
        ));
    }
    Ok(json!({ "fields": Value::Object(obj.clone()) }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RawIssueTypeMeta {
    pub id: Option<Value>,
    pub name: String,
    pub description: Option<String>,
    pub subtask: bool,
}

impl RawIssueTypeMeta {
    fn into_domain(self) -> Option<IssueTypeMeta> {
        let id = match self.id {
            Some(Value::String(s)) => s,
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        let name = self.name.trim().to_string();
        if id.trim().is_empty() && name.is_empty() {
            return None;
        }
        Some(IssueTypeMeta {
            id: id.trim().to_string(),
            name: if name.is_empty() { id } else { name },
            description: self.description.filter(|d| !d.trim().is_empty()),
            subtask: self.subtask,
        })
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawCreateMetaIssueTypesResponse {
    issue_types: Vec<RawIssueTypeMeta>,
    values: Vec<RawIssueTypeMeta>,
    start_at: u32,
    max_results: u32,
    total: u32,
    is_last: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawFieldCollection {
    List(Vec<RawFieldMeta>),
    Map(BTreeMap<String, RawFieldMeta>),
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawCreateMetaFieldsResponse {
    fields: Option<RawFieldCollection>,
    values: Vec<RawFieldMeta>,
    start_at: u32,
    max_results: u32,
    total: u32,
    is_last: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawCreatedIssue {
    pub id: String,
    pub key: String,
    pub fields: Option<RawIssueFields>,
}

impl RawCreatedIssue {
    pub(crate) fn into_domain(self, cloud: bool) -> Issue {
        if let Some(fields) = self.fields {
            RawIssue {
                id: self.id,
                key: self.key,
                fields,
            }
            .into_domain(cloud)
        } else {
            Issue {
                id: self.id,
                key: self.key,
                ..Issue::default()
            }
        }
    }
}

/// Fetches creatable issue types for `project` from `{api_prefix}/issue/createmeta/{project}/issuetypes`.
pub(crate) async fn fetch_createmeta_issue_types(
    http: &HttpClient,
    api_prefix: &str,
    project: &str,
) -> Result<Vec<IssueTypeMeta>, BackendError> {
    let project = project.trim();
    if project.is_empty() {
        return Err(BackendError::InvalidConfig(
            "project key cannot be empty for create_issue_types".to_string(),
        ));
    }

    let path = format!("{api_prefix}/issue/createmeta/{project}/issuetypes");
    let mut all = Vec::new();
    let mut start_at: u32 = 0;
    let mut page_size: u32 = 50;

    for page_idx in 0..10_u32 {
        let query: Vec<(&str, String)> = if page_idx == 0 {
            Vec::new()
        } else {
            vec![
                ("startAt", start_at.to_string()),
                ("maxResults", page_size.to_string()),
            ]
        };
        let resp: RawCreateMetaIssueTypesResponse =
            http.send_json(Method::GET, &path, &query, None).await?;
        let raw_items = if !resp.issue_types.is_empty() {
            resp.issue_types
        } else {
            resp.values
        };
        let batch_len = raw_items.len() as u32;
        for item in raw_items
            .into_iter()
            .filter_map(RawIssueTypeMeta::into_domain)
        {
            if !all.iter().any(|existing: &IssueTypeMeta| {
                existing.id == item.id && existing.name == item.name
            }) {
                all.push(item);
            }
        }
        let next_start = resp.start_at.saturating_add(batch_len);
        if resp.max_results > 0 {
            page_size = resp.max_results;
        }
        let reached_end = batch_len == 0
            || resp.is_last == Some(true)
            || (resp.total == 0 && resp.is_last.is_none())
            || (resp.total > 0 && next_start >= resp.total);
        if reached_end {
            break;
        }
        start_at = next_start;
    }

    Ok(all)
}

/// Fetches create field metadata for `project` + `issue_type_id` from `{api_prefix}/issue/createmeta/{project}/issuetypes/{issue_type_id}`.
pub(crate) async fn fetch_createmeta_fields(
    http: &HttpClient,
    api_prefix: &str,
    project: &str,
    issue_type_id: &str,
) -> Result<Vec<FieldMeta>, BackendError> {
    let project = project.trim();
    let issue_type_id = issue_type_id.trim();
    if project.is_empty() || issue_type_id.is_empty() {
        return Err(BackendError::InvalidConfig(
            "project and issue_type cannot be empty for create_meta".to_string(),
        ));
    }

    let path = format!("{api_prefix}/issue/createmeta/{project}/issuetypes/{issue_type_id}");
    let mut all = Vec::new();
    let mut start_at: u32 = 0;
    let mut page_size: u32 = 50;

    for page_idx in 0..10_u32 {
        let query: Vec<(&str, String)> = if page_idx == 0 {
            Vec::new()
        } else {
            vec![
                ("startAt", start_at.to_string()),
                ("maxResults", page_size.to_string()),
            ]
        };
        let resp: RawCreateMetaFieldsResponse =
            http.send_json(Method::GET, &path, &query, None).await?;
        let batch: Vec<FieldMeta> = match resp.fields {
            Some(RawFieldCollection::List(list)) => list
                .into_iter()
                .map(|m| m.into_domain(String::new()))
                .filter(|f| !f.key.trim().is_empty())
                .collect(),
            Some(RawFieldCollection::Map(map)) => map
                .into_iter()
                .map(|(k, m)| m.into_domain(k))
                .filter(|f| !f.key.trim().is_empty())
                .collect(),
            None => resp
                .values
                .into_iter()
                .map(|m| m.into_domain(String::new()))
                .filter(|f| !f.key.trim().is_empty())
                .collect(),
        };
        let batch_len = batch.len() as u32;
        for field in batch {
            if !all
                .iter()
                .any(|existing: &FieldMeta| existing.key == field.key)
            {
                all.push(field);
            }
        }
        let next_start = resp.start_at.saturating_add(batch_len);
        if resp.max_results > 0 {
            page_size = resp.max_results;
        }
        let reached_end = batch_len == 0
            || resp.is_last == Some(true)
            || (resp.total == 0 && resp.is_last.is_none())
            || (resp.total > 0 && next_start >= resp.total);
        if reached_end {
            break;
        }
        start_at = next_start;
    }

    all.sort_by(|a, b| b.required.cmp(&a.required).then_with(|| a.key.cmp(&b.key)));
    Ok(all)
}

/// Builds the JSON payload for `POST /rest/api/{2|3}/issue/{key}/transitions`.
pub(crate) fn build_transition_payload(
    transition_id: &str,
    fields: &Value,
    comment: Option<&ComposedBody>,
    cloud: bool,
) -> Value {
    let mut root = serde_json::Map::new();
    root.insert("transition".to_string(), json!({ "id": transition_id }));

    if let Some(obj) = fields.as_object()
        && !obj.is_empty()
    {
        root.insert("fields".to_string(), Value::Object(obj.clone()));
    }

    if let Some(composed) = comment
        && let Some(body_value) = resolve_comment_body(composed, cloud)
    {
        root.insert(
            "update".to_string(),
            json!({
                "comment": [
                    {
                        "add": {
                            "body": body_value
                        }
                    }
                ]
            }),
        );
    }

    Value::Object(root)
}

/// Builds the JSON payload for `POST`/`PUT /rest/api/{2|3}/issue/{key}/comment`.
pub(crate) fn build_comment_payload(
    body: &ComposedBody,
    cloud: bool,
) -> Result<Value, BackendError> {
    let body_value = resolve_comment_body(body, cloud)
        .ok_or_else(|| BackendError::InvalidConfig("comment body cannot be empty".to_string()))?;
    Ok(json!({ "body": body_value }))
}

fn resolve_comment_body(composed: &ComposedBody, cloud: bool) -> Option<Value> {
    if !composed.payload.is_null() {
        if let Some(s) = composed.payload.as_str() {
            if !s.trim().is_empty() {
                return Some(if cloud {
                    compose::markdown_to_adf(s.trim())
                } else {
                    Value::String(s.to_string())
                });
            }
        } else {
            return Some(composed.payload.clone());
        }
    }

    let trimmed = composed.markdown.trim();
    if trimmed.is_empty() {
        return None;
    }

    Some(if cloud {
        compose::markdown_to_adf(trimmed)
    } else {
        Value::String(compose::markdown_to_wiki(trimmed))
    })
}

/// Uploads a local file to `POST {api_prefix}/issue/{key}/attachments` as `multipart/form-data`
/// with header `X-Atlassian-Token: no-check`.
pub(crate) async fn upload_attachment_file(
    http: &HttpClient,
    api_prefix: &str,
    key: &str,
    file_path: &Path,
    cloud: bool,
) -> Result<Attachment, BackendError> {
    let clean_key = key.trim();
    if clean_key.is_empty() {
        return Err(BackendError::InvalidConfig(
            "issue key cannot be empty when uploading an attachment".to_string(),
        ));
    }

    let path_owned = file_path.to_path_buf();
    let (filename, bytes) =
        tokio::task::spawn_blocking(move || -> Result<(String, Vec<u8>), BackendError> {
            let meta = std::fs::metadata(&path_owned).map_err(|err| {
                BackendError::Io(format!("cannot access `{}`: {err}", path_owned.display()))
            })?;
            if !meta.is_file() {
                return Err(BackendError::Io(format!(
                    "`{}` is not a regular file",
                    path_owned.display()
                )));
            }
            let filename = path_owned
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    BackendError::Io(format!(
                        "cannot determine filename for `{}`",
                        path_owned.display()
                    ))
                })?
                .to_string();
            let bytes = std::fs::read(&path_owned).map_err(|err| {
                BackendError::Io(format!("failed to read `{}`: {err}", path_owned.display()))
            })?;
            Ok((filename, bytes))
        })
        .await
        .map_err(|err| BackendError::Io(format!("attachment read task failed: {err}")))??;

    let mime_type = guess_mime_type(&filename);
    let path = format!("{api_prefix}/issue/{clean_key}/attachments");
    let raw: RawUploadedAttachments = http
        .post_multipart_file(&path, "file", &filename, mime_type, &bytes)
        .await?;

    let first = match raw {
        RawUploadedAttachments::List(mut items) => items.drain(..).next(),
        RawUploadedAttachments::Single(item) => Some(*item),
    };

    first.map(|att| att.into_domain(cloud)).ok_or_else(|| {
        BackendError::InvalidConfig(format!(
            "Jira returned an empty attachment list when uploading `{filename}` to {clean_key}"
        ))
    })
}

/// Infers a best-effort MIME type from a filename extension for multipart attachment uploads.
#[must_use]
pub fn guess_mime_type(filename: &str) -> &'static str {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        Some("txt" | "log" | "md" | "markdown") => "text/plain",
        Some("csv") => "text/csv",
        Some("json" | "har") => "application/json",
        Some("xml") => "application/xml",
        Some("zip") => "application/zip",
        Some("gz" | "tgz") => "application/gzip",
        _ => "application/octet-stream",
    }
}
