//! Jira Cloud backend (REST v3 + ADF).

use std::path::Path;

use async_trait::async_trait;
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

use crate::backend::agile;
use crate::backend::http::HttpClient;
use crate::backend::{
    BackendError, DEFAULT_DETAIL_FIELDS, DEFAULT_LIST_FIELDS, DEFAULT_PAGE_SIZE, JiraBackend,
    RawComment, RawCommentsResponse, RawCreatedIssue, RawEditMetaResponse, RawIssue,
    RawTransitionsResponse, RawUser, build_comment_payload, build_create_payload,
    build_edit_payload, build_transition_payload, comment_page_params, detect,
    fetch_createmeta_fields, fetch_createmeta_issue_types, fetch_issue_fields, fetch_statuses,
    upload_attachment_file,
};
use crate::domain::{
    Attachment, BoardConfig, BoardPage, Comment, CommentPage, ComposedBody, DeploymentType,
    FieldMeta, Issue, IssueTypeMeta, PageCursor, SearchPage, ServerInfo, Sprint, Transition, User,
    WorkflowStatus,
};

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

    async fn issue(&self, key: &str) -> Result<Issue, BackendError> {
        let fields_csv = DEFAULT_DETAIL_FIELDS.join(",");
        let path = format!("/rest/api/3/issue/{key}");
        let raw: RawIssue = self
            .http
            .send_json(Method::GET, &path, &[("fields", fields_csv)], None)
            .await?;
        Ok(raw.into_domain(true))
    }

    async fn issue_fields(
        &self,
        key: &str,
        fields: &[&str],
    ) -> Result<serde_json::Map<String, serde_json::Value>, BackendError> {
        fetch_issue_fields(&self.http, "/rest/api/3", key, fields).await
    }

    async fn comment(&self, key: &str, comment_id: &str) -> Result<Comment, BackendError> {
        let path = format!("/rest/api/3/issue/{key}/comment/{comment_id}");
        let raw: RawComment = self.http.send_json(Method::GET, &path, &[], None).await?;
        Ok(raw.into_domain(true))
    }

    async fn comments(
        &self,
        key: &str,
        page: Option<&PageCursor>,
    ) -> Result<CommentPage, BackendError> {
        let (start_at, max_results) = comment_page_params(page);
        let start_str = start_at.to_string();
        let max_str = max_results.to_string();
        let path = format!("/rest/api/3/issue/{key}/comment");
        let resp: RawCommentsResponse = self
            .http
            .send_json(
                Method::GET,
                &path,
                &[("startAt", start_str), ("maxResults", max_str)],
                None,
            )
            .await?;
        Ok(resp.into_domain(true, max_results))
    }

    async fn add_comment(&self, key: &str, body: &ComposedBody) -> Result<Comment, BackendError> {
        let path = format!("/rest/api/3/issue/{key}/comment");
        let payload = build_comment_payload(body, true)?;
        let raw: RawComment = self
            .http
            .send_json(Method::POST, &path, &[], Some(&payload))
            .await?;
        Ok(raw.into_domain(true))
    }

    async fn update_comment(
        &self,
        key: &str,
        comment_id: &str,
        body: &ComposedBody,
    ) -> Result<Comment, BackendError> {
        let path = format!("/rest/api/3/issue/{key}/comment/{comment_id}");
        let payload = build_comment_payload(body, true)?;
        let raw: RawComment = self
            .http
            .send_json(Method::PUT, &path, &[], Some(&payload))
            .await?;
        Ok(raw.into_domain(true))
    }

    async fn delete_comment(&self, key: &str, comment_id: &str) -> Result<(), BackendError> {
        let path = format!("/rest/api/3/issue/{key}/comment/{comment_id}");
        self.http.send_empty(Method::DELETE, &path, &[], None).await
    }

    async fn attachment_bytes(&self, attachment: &Attachment) -> Result<Vec<u8>, BackendError> {
        let url = attachment.content_url.trim();
        if url.is_empty() {
            return Err(BackendError::InvalidConfig(format!(
                "attachment `{}` ({}) has no content URL",
                attachment.filename, attachment.id
            )));
        }
        self.http.get_bytes(url).await
    }

    async fn upload(&self, key: &str, file_path: &Path) -> Result<Attachment, BackendError> {
        upload_attachment_file(&self.http, "/rest/api/3", key, file_path, true).await
    }

    async fn transitions(&self, key: &str) -> Result<Vec<Transition>, BackendError> {
        let path = format!("/rest/api/3/issue/{key}/transitions");
        let resp: RawTransitionsResponse = self
            .http
            .send_json(
                Method::GET,
                &path,
                &[("expand", "transitions.fields".to_string())],
                None,
            )
            .await?;
        Ok(resp.into_domain())
    }

    async fn statuses(
        &self,
        project_key: Option<&str>,
    ) -> Result<Vec<WorkflowStatus>, BackendError> {
        fetch_statuses(&self.http, "/rest/api/3", project_key).await
    }

    async fn transition(
        &self,
        key: &str,
        transition_id: &str,
        fields: &serde_json::Value,
        comment: Option<&ComposedBody>,
    ) -> Result<(), BackendError> {
        let path = format!("/rest/api/3/issue/{key}/transitions");
        let payload = build_transition_payload(transition_id, fields, comment, true);
        self.http
            .send_empty(Method::POST, &path, &[], Some(&payload))
            .await
    }

    async fn edit_meta(&self, key: &str) -> Result<Vec<FieldMeta>, BackendError> {
        let path = format!("/rest/api/3/issue/{key}/editmeta");
        let resp: RawEditMetaResponse = self.http.send_json(Method::GET, &path, &[], None).await?;
        Ok(resp.into_domain())
    }

    async fn edit(&self, key: &str, fields: &serde_json::Value) -> Result<(), BackendError> {
        let path = format!("/rest/api/3/issue/{key}");
        let payload = build_edit_payload(fields)?;
        self.http
            .send_empty(Method::PUT, &path, &[], Some(&payload))
            .await
    }

    async fn create_issue_types(&self, project: &str) -> Result<Vec<IssueTypeMeta>, BackendError> {
        fetch_createmeta_issue_types(&self.http, "/rest/api/3", project).await
    }

    async fn create_meta(
        &self,
        project: &str,
        issue_type: &str,
    ) -> Result<Vec<FieldMeta>, BackendError> {
        fetch_createmeta_fields(&self.http, "/rest/api/3", project, issue_type).await
    }

    async fn create(&self, fields: &serde_json::Value) -> Result<Issue, BackendError> {
        let payload = build_create_payload(fields)?;
        let raw: RawCreatedIssue = self
            .http
            .send_json(Method::POST, "/rest/api/3/issue", &[], Some(&payload))
            .await?;
        Ok(raw.into_domain(true))
    }

    async fn assignable_users(&self, key: &str, query: &str) -> Result<Vec<User>, BackendError> {
        let scope_param = if key.contains('-') {
            ("issueKey", key.to_string())
        } else {
            ("project", key.to_string())
        };
        let raw: Vec<RawUser> = self
            .http
            .send_json(
                Method::GET,
                "/rest/api/3/user/assignable/search",
                &[scope_param, ("query", query.to_string())],
                None,
            )
            .await?;
        Ok(raw.into_iter().map(|u| u.into_domain(true)).collect())
    }

    async fn boards(
        &self,
        project_key: Option<&str>,
        page: Option<&PageCursor>,
    ) -> Result<BoardPage, BackendError> {
        agile::list_boards(&self.http, project_key, page).await
    }

    async fn board_configuration(&self, board_id: u64) -> Result<BoardConfig, BackendError> {
        agile::fetch_board_configuration(&self.http, board_id).await
    }

    async fn board_active_sprint(&self, board_id: u64) -> Result<Option<Sprint>, BackendError> {
        agile::fetch_active_sprint(&self.http, board_id).await
    }

    async fn board_issues(
        &self,
        board_id: u64,
        fields: &[&str],
        page: Option<&PageCursor>,
    ) -> Result<SearchPage, BackendError> {
        agile::fetch_board_issues(&self.http, board_id, fields, page, true).await
    }

    async fn sprint_issues(
        &self,
        sprint_id: u64,
        fields: &[&str],
        page: Option<&PageCursor>,
    ) -> Result<SearchPage, BackendError> {
        agile::fetch_sprint_issues(&self.http, sprint_id, fields, page, true).await
    }
}
