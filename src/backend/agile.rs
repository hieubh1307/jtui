//! Jira Agile REST API (`/rest/agile/1.0`) shared across Cloud and Data Center.
//!
//! Endpoints:
//! - `GET /rest/agile/1.0/board` (boards list, paginated)
//! - `GET /rest/agile/1.0/board/{boardId}/configuration` (columns -> statuses, WIP limits)
//! - `GET /rest/agile/1.0/board/{boardId}/sprint?state=active` (active sprint for Scrum boards)
//! - `GET /rest/agile/1.0/sprint/{sprintId}/issue` (sprint issues, paginated)
//! - `GET /rest/agile/1.0/board/{boardId}/issue` (board issues, paginated — Kanban or sprintless Scrum)

use reqwest::Method;
use serde::Deserialize;
use serde_json::Value;

use crate::backend::http::HttpClient;
use crate::backend::{BackendError, DEFAULT_LIST_FIELDS, DEFAULT_PAGE_SIZE, RawIssue};
use crate::domain::{
    Board, BoardColumn, BoardConfig, BoardPage, BoardStatus, PageCursor, SearchPage, Sprint,
};

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawBoardLocation {
    project_key: Option<String>,
    project_name: Option<String>,
    display_name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawBoard {
    id: u64,
    name: String,
    #[serde(rename = "type")]
    board_type: String,
    location: Option<RawBoardLocation>,
}

impl RawBoard {
    fn into_domain(self) -> Board {
        let project_key = self
            .location
            .as_ref()
            .and_then(|l| l.project_key.clone())
            .filter(|s| !s.trim().is_empty());
        let project_name = self
            .location
            .as_ref()
            .and_then(|l| l.project_name.clone().or_else(|| l.display_name.clone()))
            .filter(|s| !s.trim().is_empty());
        Board {
            id: self.id,
            name: self.name,
            board_type: self.board_type,
            project_key,
            project_name,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawBoardsResponse {
    start_at: u32,
    max_results: u32,
    total: Option<u32>,
    is_last: Option<bool>,
    values: Vec<RawBoard>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawBoardStatus {
    id: Option<Value>,
    name: Option<String>,
}

impl RawBoardStatus {
    fn into_domain(self) -> Option<BoardStatus> {
        let id = match self.id {
            Some(Value::String(s)) => s.trim().to_string(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        let name = self
            .name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if id.is_empty() && name.is_none() {
            return None;
        }
        Some(BoardStatus { id, name })
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawBoardColumn {
    name: String,
    statuses: Vec<RawBoardStatus>,
    min: Option<u32>,
    max: Option<u32>,
}

impl RawBoardColumn {
    fn into_domain(self) -> BoardColumn {
        BoardColumn {
            name: self.name,
            statuses: self
                .statuses
                .into_iter()
                .filter_map(RawBoardStatus::into_domain)
                .collect(),
            min: self.min,
            max: self.max,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawColumnConfig {
    columns: Vec<RawBoardColumn>,
    constraint_type: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawBoardConfiguration {
    id: u64,
    name: String,
    #[serde(rename = "type")]
    board_type: String,
    column_config: RawColumnConfig,
}

impl RawBoardConfiguration {
    fn into_domain(self, requested_board_id: u64) -> BoardConfig {
        BoardConfig {
            id: if self.id == 0 {
                requested_board_id
            } else {
                self.id
            },
            name: self.name,
            board_type: self.board_type,
            columns: self
                .column_config
                .columns
                .into_iter()
                .map(RawBoardColumn::into_domain)
                .collect(),
            constraint_type: self
                .column_config
                .constraint_type
                .filter(|s| !s.trim().is_empty()),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawSprint {
    id: u64,
    name: String,
    state: String,
    start_date: Option<String>,
    end_date: Option<String>,
    goal: Option<String>,
}

impl RawSprint {
    fn into_domain(self) -> Sprint {
        Sprint {
            id: self.id,
            name: self.name,
            state: self.state,
            start_date: self.start_date.filter(|s| !s.trim().is_empty()),
            end_date: self.end_date.filter(|s| !s.trim().is_empty()),
            goal: self.goal.filter(|s| !s.trim().is_empty()),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawSprintsResponse {
    values: Vec<RawSprint>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawAgileIssuesResponse {
    start_at: u32,
    max_results: u32,
    total: u32,
    issues: Vec<RawIssue>,
}

/// Lists Jira Agile boards (`GET /rest/agile/1.0/board`), optionally scoped to `project_key`.
pub async fn list_boards(
    http: &HttpClient,
    project_key: Option<&str>,
    page: Option<&PageCursor>,
) -> Result<BoardPage, BackendError> {
    let (start_at, max_results) = offset_params(page);
    let mut query: Vec<(&str, String)> = vec![
        ("startAt", start_at.to_string()),
        ("maxResults", max_results.to_string()),
    ];
    if let Some(proj) = project_key.map(str::trim).filter(|s| !s.is_empty()) {
        query.push(("projectKeyOrId", proj.to_string()));
    }

    let resp: RawBoardsResponse = http
        .send_json(Method::GET, "/rest/agile/1.0/board", &query, None)
        .await?;

    let boards: Vec<Board> = resp.values.into_iter().map(RawBoard::into_domain).collect();
    let next_start = resp.start_at.saturating_add(boards.len() as u32);
    let page_size = if resp.max_results > 0 {
        resp.max_results
    } else {
        max_results
    };
    let is_last = resp.is_last.unwrap_or_else(|| {
        boards.is_empty() || resp.total.is_some_and(|total| next_start >= total)
    });
    let next = if is_last || boards.is_empty() {
        None
    } else {
        Some(PageCursor::Offset {
            start_at: next_start,
            max_results: page_size,
        })
    };

    Ok(BoardPage {
        boards,
        next,
        total: resp.total,
        is_last,
    })
}

/// Fetches board column configuration (`GET /rest/agile/1.0/board/{board_id}/configuration`).
pub async fn fetch_board_configuration(
    http: &HttpClient,
    board_id: u64,
) -> Result<BoardConfig, BackendError> {
    let path = format!("/rest/agile/1.0/board/{board_id}/configuration");
    let raw: RawBoardConfiguration = http.send_json(Method::GET, &path, &[], None).await?;
    Ok(raw.into_domain(board_id))
}

/// Fetches the active sprint for a Scrum board (`GET /rest/agile/1.0/board/{board_id}/sprint?state=active`).
///
/// Kanban boards reject `/sprint` with HTTP 400 (`"does not support sprints"`), which is treated
/// cleanly as `Ok(None)` so callers can fall back to board issues seamlessly.
pub async fn fetch_active_sprint(
    http: &HttpClient,
    board_id: u64,
) -> Result<Option<Sprint>, BackendError> {
    let path = format!("/rest/agile/1.0/board/{board_id}/sprint");
    let query = [("state", "active".to_string())];
    match http
        .send_json::<RawSprintsResponse>(Method::GET, &path, &query, None)
        .await
    {
        Ok(resp) => {
            let sprints: Vec<Sprint> = resp
                .values
                .into_iter()
                .map(RawSprint::into_domain)
                .collect();
            let chosen = sprints
                .iter()
                .find(|s| s.state.eq_ignore_ascii_case("active"))
                .cloned()
                .or_else(|| sprints.into_iter().next());
            Ok(chosen)
        }
        Err(BackendError::JiraValidation { status: 400, .. })
        | Err(BackendError::HttpStatus { status: 400, .. }) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Fetches a page of issues on a board (`GET /rest/agile/1.0/board/{board_id}/issue`).
pub async fn fetch_board_issues(
    http: &HttpClient,
    board_id: u64,
    fields: &[&str],
    page: Option<&PageCursor>,
    cloud: bool,
) -> Result<SearchPage, BackendError> {
    let path = format!("/rest/agile/1.0/board/{board_id}/issue");
    fetch_agile_issues(http, &path, fields, page, cloud).await
}

/// Fetches a page of issues in an active sprint (`GET /rest/agile/1.0/sprint/{sprint_id}/issue`).
pub async fn fetch_sprint_issues(
    http: &HttpClient,
    sprint_id: u64,
    fields: &[&str],
    page: Option<&PageCursor>,
    cloud: bool,
) -> Result<SearchPage, BackendError> {
    let path = format!("/rest/agile/1.0/sprint/{sprint_id}/issue");
    fetch_agile_issues(http, &path, fields, page, cloud).await
}

async fn fetch_agile_issues(
    http: &HttpClient,
    path: &str,
    fields: &[&str],
    page: Option<&PageCursor>,
    cloud: bool,
) -> Result<SearchPage, BackendError> {
    let (start_at, max_results) = offset_params(page);
    let fields_csv = if fields.is_empty() {
        DEFAULT_LIST_FIELDS.join(",")
    } else {
        fields.join(",")
    };
    let query = [
        ("startAt", start_at.to_string()),
        ("maxResults", max_results.to_string()),
        ("fields", fields_csv),
    ];

    let resp: RawAgileIssuesResponse = http.send_json(Method::GET, path, &query, None).await?;
    let issues: Vec<_> = resp
        .issues
        .into_iter()
        .map(|raw| raw.into_domain(cloud))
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

fn offset_params(page: Option<&PageCursor>) -> (u32, u32) {
    match page {
        Some(PageCursor::Offset {
            start_at,
            max_results,
        }) => (*start_at, (*max_results).max(1)),
        _ => (0, DEFAULT_PAGE_SIZE),
    }
}
