//! Jira backend trait, auto-detection, shared tolerant DTOs, and typed backend errors.

pub mod agile;
pub mod cloud;
pub mod dc;
pub mod http;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Method;
use serde::Deserialize;
use thiserror::Error;

use crate::backend::cloud::CloudBackend;
use crate::backend::dc::DcBackend;
use crate::backend::http::{AuthScheme, HttpClient, HttpClientConfig};
use crate::config::{DeploymentMode, ProfileConfig, SecretString};
use crate::domain::{
    Attachment, Comment, CommentPage, ComposedBody, DeploymentType, FieldMeta, Issue, PageCursor,
    SearchPage, ServerInfo, StatusCategory, Transition, User,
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

/// Default page size for issue search requests.
pub const DEFAULT_PAGE_SIZE: u32 = 50;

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
pub(crate) struct RawParentFields {
    pub summary: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawParent {
    pub key: String,
    pub fields: RawParentFields,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawCommentContainer {
    pub total: usize,
    pub comments: Vec<serde_json::Value>,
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
    pub issuetype: Option<RawNamed>,
    pub status: Option<RawStatus>,
    pub priority: Option<RawNamed>,
    pub assignee: Option<RawUser>,
    pub reporter: Option<RawUser>,
    pub updated: Option<String>,
    pub created: Option<String>,
    pub labels: Vec<String>,
    pub components: Vec<RawNamed>,
    pub parent: Option<RawParent>,
    pub comment: Option<RawCommentContainer>,
    pub attachment: Vec<RawAttachment>,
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

        let comment_count = self
            .fields
            .comment
            .as_ref()
            .map(|c| c.total.max(c.comments.len()))
            .unwrap_or(0);

        let (epic_key, epic_summary) = match self.fields.parent {
            Some(parent) => (
                (!parent.key.is_empty()).then_some(parent.key),
                (!parent.fields.summary.is_empty()).then_some(parent.fields.summary),
            ),
            None => (None, None),
        };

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
            sprint: None,
            comment_count,
            image_count,
            attachment_count,
            description: Default::default(),
            comments: Vec::new(),
            attachments,
            subtasks: Vec::new(),
            links: Vec::new(),
        }
    }
}
