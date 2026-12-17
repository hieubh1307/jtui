//! Jira Cloud backend (REST v3 + ADF).

use async_trait::async_trait;
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

use crate::backend::http::HttpClient;
use crate::backend::{
    BackendError, DEFAULT_LIST_FIELDS, DEFAULT_PAGE_SIZE, JiraBackend, RawIssue, RawUser, detect,
};
use crate::domain::{DeploymentType, PageCursor, SearchPage, ServerInfo, User};

/// Jira Cloud backend speaking REST API v3 (`/rest/api/3`).
#[derive(Debug, Clone)]
pub struct CloudBackend {
    http: HttpClient,
}

impl CloudBackend {
    /// Creates a new Jira Cloud backend backed by `http`.
    #[must_use]
    pub fn new(http: HttpClient) -> Self {
        Self { http }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CloudSearchResponse {
    issues: Vec<RawIssue>,
    next_page_token: Option<String>,
    is_last: Option<bool>,
    total: Option<u32>,
}

#[async_trait]
impl JiraBackend for CloudBackend {
    fn deployment_type(&self) -> DeploymentType {
        DeploymentType::Cloud
    }

    fn base_url(&self) -> &str {
        self.http.base_url()
    }

    async fn server_info(&self) -> Result<ServerInfo, BackendError> {
        detect(&self.http).await
    }

    async fn myself(&self) -> Result<User, BackendError> {
        let raw: RawUser = self
            .http
            .send_json(Method::GET, "/rest/api/3/myself", &[], None)
            .await?;
        Ok(raw.into_domain(true))
    }

    async fn search(
        &self,
        jql: &str,
        fields: &[&str],
        page: Option<&PageCursor>,
    ) -> Result<SearchPage, BackendError> {
        let effective_fields: Vec<&str> = if fields.is_empty() {
            DEFAULT_LIST_FIELDS.to_vec()
        } else {
            fields.to_vec()
        };

        let mut payload = json!({
            "jql": jql,
            "fields": effective_fields,
            "maxResults": DEFAULT_PAGE_SIZE,
        });

        if let Some(PageCursor::Token(token)) = page
            && !token.is_empty()
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("nextPageToken".to_string(), json!(token));
        }

        let resp: CloudSearchResponse = self
            .http
            .send_json(Method::POST, "/rest/api/3/search/jql", &[], Some(&payload))
            .await?;

        let issues = resp
            .issues
            .into_iter()
            .map(|raw| raw.into_domain(true))
            .collect();

        let next_token = resp.next_page_token.filter(|t| !t.is_empty());
        let is_last = resp.is_last.unwrap_or(next_token.is_none());
        let next = if is_last {
            None
        } else {
            next_token.map(PageCursor::Token)
        };

        Ok(SearchPage {
            issues,
            next,
            total: resp.total,
            is_last,
        })
    }
}
