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
    AllowedValue, Attachment, Comment, CommentPage, ComposedBody, DeploymentType, Doc, FieldMeta,
    Issue, IssueLink, IssueStub, PageCursor, SearchPage, ServerInfo, StatusCategory, Transition,
    User,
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

/// Builds and connects a [`JiraBackend`] from an explicit [`HttpClientConfig`] and [`DeploymentMode`].
pub async fn connect_with_http_config(
    http_cfg: HttpClientConfig,
    deployment_mode: DeploymentMode,
) -> Result<Arc<dyn JiraBackend>, BackendError> {
    let http = HttpClient::new(http_cfg)?;
    let deployment = match deployment_mode {
        DeploymentMode::Cloud => DeploymentType::Cloud,
        DeploymentMode::DataCenter => DeploymentType::DataCenter,
        DeploymentMode::Auto => {
            let info = detect(&http).await?;
            info.deployment_type.unwrap_or(DeploymentType::Server)
        }
    };

    if deployment.is_cloud() {
        Ok(Arc::new(CloudBackend::new(http)))
    } else {
        Ok(Arc::new(DcBackend::new(http, deployment)))
    }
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
    pub name: String,
    pub status_category: Option<RawStatusCategory>,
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
        Comment {
            id: self.id,
            author: self.author.map(|u| u.into_domain(cloud)),
            body: parse_rich_text(&self.body, cloud),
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
            .map(|a| Attachment {
                id: a.id,
                filename: a.filename,
                mime_type: a.mime_type,
                size_bytes: a.size,
                content_url: a.content,
                author: a.author.map(|u| u.into_domain(cloud)),
                created: a.created,
            })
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
                    Value::String(s.trim().to_string())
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
