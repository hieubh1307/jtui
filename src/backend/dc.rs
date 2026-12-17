//! Jira Data Center / Server backend (REST v2 + wiki markup).

use async_trait::async_trait;
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

use crate::backend::http::HttpClient;
use crate::backend::{
    BackendError, DEFAULT_LIST_FIELDS, DEFAULT_PAGE_SIZE, JiraBackend, RawIssue, RawUser, detect,
};
use crate::domain::{DeploymentType, PageCursor, SearchPage, ServerInfo, User};

/// Jira Data Center / Server backend speaking REST API v2 (`/rest/api/2`).
#[derive(Debug, Clone)]
pub struct DcBackend {
    http: HttpClient,
    deployment: DeploymentType,
}

impl DcBackend {
    /// Creates a new Jira Data Center / Server backend backed by `http`.
    #[must_use]
    pub fn new(http: HttpClient, deployment: DeploymentType) -> Self {
        Self { http, deployment }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct DcSearchResponse {
    start_at: u32,
    max_results: u32,
    total: u32,
    issues: Vec<RawIssue>,
}

#[async_trait]
impl JiraBackend for DcBackend {
    fn deployment_type(&self) -> DeploymentType {
        self.deployment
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
            .send_json(Method::GET, "/rest/api/2/myself", &[], None)
            .await?;
        Ok(raw.into_domain(false))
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

        let (start_at, max_results) = match page {
            Some(PageCursor::Offset {
                start_at,
                max_results,
            }) => (*start_at, (*max_results).max(1)),
            _ => (0, DEFAULT_PAGE_SIZE),
        };

        let payload = json!({
            "jql": jql,
            "fields": effective_fields,
            "startAt": start_at,
            "maxResults": max_results,
        });

        let resp: DcSearchResponse = self
            .http
            .send_json(Method::POST, "/rest/api/2/search", &[], Some(&payload))
            .await?;

        let issues: Vec<_> = resp
            .issues
            .into_iter()
            .map(|raw| raw.into_domain(false))
            .collect();

        let next_start = resp.start_at.saturating_add(issues.len() as u32);
        let page_size = if resp.max_results > 0 {
            resp.max_results
        } else {
            max_results
        };

        let is_last = issues.is_empty() || next_start >= resp.total;
        let next = if is_last {
            None
        } else {
            Some(PageCursor::Offset {
                start_at: next_start,
                max_results: page_size,
            })
        };

        Ok(SearchPage {
            issues,
            next,
            total: Some(resp.total),
            is_last,
        })
    }
}
