//! Wiremock integration tests for Jira Cloud and Data Center backends.

use std::time::Duration;

use jtui::backend::http::{AuthScheme, HttpClientConfig};
use jtui::backend::{
    BackendError, DEFAULT_LIST_FIELDS, connect_with_http_config, connect_with_http_config_and_cache,
};
use jtui::config::{DeploymentMode, SecretString};
use jtui::doc::compose::compose_body;
use jtui::domain::{ComposedBody, DeploymentType, PageCursor, StatusCategory};
use pretty_assertions::assert_eq;
use serde_json::json;
use wiremock::matchers::{body_partial_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CLOUD_SERVER_INFO: &str = include_str!("fixtures/cloud/server_info.json");
const CLOUD_MYSELF: &str = include_str!("fixtures/cloud/myself.json");
const CLOUD_PAGE1: &str = include_str!("fixtures/cloud/search_page1.json");
const CLOUD_PAGE2: &str = include_str!("fixtures/cloud/search_page2.json");
const CLOUD_ISSUE_DETAIL: &str = include_str!("fixtures/cloud/issue_detail.json");
const CLOUD_COMMENTS_PAGE1: &str = include_str!("fixtures/cloud/comments_page1.json");
const CLOUD_COMMENTS_PAGE2: &str = include_str!("fixtures/cloud/comments_page2.json");
const CLOUD_TRANSITIONS: &str = include_str!("fixtures/cloud/transitions.json");
const CLOUD_ASSIGNABLE_USERS: &str = include_str!("fixtures/cloud/assignable_users.json");
const CLOUD_COMMENT_CREATED: &str = include_str!("fixtures/cloud/comment_created.json");
const CLOUD_EDITMETA: &str = include_str!("fixtures/cloud/editmeta.json");
const CLOUD_CREATEMETA_TYPES: &str = include_str!("fixtures/cloud/createmeta_issuetypes.json");
const CLOUD_CREATEMETA_BUG: &str = include_str!("fixtures/cloud/createmeta_fields_bug.json");
const CLOUD_CREATEMETA_SUBTASK: &str =
    include_str!("fixtures/cloud/createmeta_fields_subtask.json");
const CLOUD_ISSUE_CREATED: &str = include_str!("fixtures/cloud/issue_created.json");
const CLOUD_ATTACHMENT_UPLOADED: &str = include_str!("fixtures/cloud/attachment_uploaded.json");
const CLOUD_AGILE_BOARDS: &str = include_str!("fixtures/cloud/agile_boards.json");
const CLOUD_AGILE_BOARD_CONFIG: &str = include_str!("fixtures/cloud/agile_board_config.json");
const CLOUD_AGILE_ACTIVE_SPRINT: &str = include_str!("fixtures/cloud/agile_active_sprint.json");
const CLOUD_AGILE_SPRINT_ISSUES_P1: &str =
    include_str!("fixtures/cloud/agile_sprint_issues_page1.json");
const CLOUD_AGILE_SPRINT_ISSUES_P2: &str =
    include_str!("fixtures/cloud/agile_sprint_issues_page2.json");

const DC_SERVER_INFO: &str = include_str!("fixtures/dc/server_info.json");
const DC_MYSELF: &str = include_str!("fixtures/dc/myself.json");
const DC_PAGE1: &str = include_str!("fixtures/dc/search_page1.json");
const DC_PAGE2: &str = include_str!("fixtures/dc/search_page2.json");
const DC_ISSUE_DETAIL: &str = include_str!("fixtures/dc/issue_detail.json");
const DC_COMMENTS_PAGE1: &str = include_str!("fixtures/dc/comments_page1.json");
const DC_COMMENTS_PAGE2: &str = include_str!("fixtures/dc/comments_page2.json");
const DC_TRANSITIONS: &str = include_str!("fixtures/dc/transitions.json");
const DC_ASSIGNABLE_USERS: &str = include_str!("fixtures/dc/assignable_users.json");
const DC_COMMENT_CREATED: &str = include_str!("fixtures/dc/comment_created.json");
const DC_EDITMETA: &str = include_str!("fixtures/dc/editmeta.json");
const DC_CREATEMETA_TYPES: &str = include_str!("fixtures/dc/createmeta_issuetypes.json");
const DC_CREATEMETA_BUG: &str = include_str!("fixtures/dc/createmeta_fields_bug.json");
const DC_ISSUE_CREATED: &str = include_str!("fixtures/dc/issue_created.json");
const DC_ATTACHMENT_UPLOADED: &str = include_str!("fixtures/dc/attachment_uploaded.json");
const DC_AGILE_BOARDS: &str = include_str!("fixtures/dc/agile_boards.json");
const DC_AGILE_BOARD_CONFIG: &str = include_str!("fixtures/dc/agile_board_config.json");
const DC_AGILE_BOARD_ISSUES: &str = include_str!("fixtures/dc/agile_board_issues.json");

fn fast_http_config(base_url: String, auth: AuthScheme) -> HttpClientConfig {
    let mut cfg = HttpClientConfig::new(base_url, auth);
    cfg.initial_backoff = Duration::from_millis(5);
    cfg.max_backoff = Duration::from_millis(50);
    cfg.max_retries = 3;
    cfg
}

#[tokio::test]
async fn cloud_detect_myself_and_token_pagination() {
    let server = MockServer::start().await;

    // Basic base64("minh@example.com:fake-cloud-token") == "bWluaEBleGFtcGxlLmNvbTpmYWtlLWNsb3VkLXRva2Vu"
    let expected_auth = "Basic bWluaEBleGFtcGxlLmNvbTpmYWtlLWNsb3VkLXRva2Vu";

    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_SERVER_INFO, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/myself"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_raw(CLOUD_MYSELF, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/3/search/jql"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "jql": "project = PROJ ORDER BY updated DESC"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_raw(CLOUD_PAGE1, "application/json"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/3/search/jql"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "jql": "project = PROJ ORDER BY updated DESC",
            "nextPageToken": "cloud-cursor-page-2"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_raw(CLOUD_PAGE2, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Basic {
            username: "minh@example.com".to_string(),
            secret: SecretString::new("fake-cloud-token"),
        },
    );

    let backend = connect_with_http_config(cfg, DeploymentMode::Auto)
        .await
        .expect("cloud auto-detect should succeed");
    assert_eq!(backend.deployment_type(), DeploymentType::Cloud);

    let me = backend.myself().await.expect("myself should succeed");
    assert_eq!(me.id, "5b10ac8d82e05b22cc7d4ef5");
    assert_eq!(me.display_name, "Minh Pham");
    assert_eq!(me.short_handle(), "minh");

    let page1 = backend
        .search(
            "project = PROJ ORDER BY updated DESC",
            DEFAULT_LIST_FIELDS,
            None,
        )
        .await
        .expect("page 1 should succeed");
    assert_eq!(page1.issues.len(), 2);
    assert!(!page1.is_last);
    assert_eq!(
        page1.next,
        Some(PageCursor::Token("cloud-cursor-page-2".to_string()))
    );
    assert_eq!(page1.issues[0].key, "PROJ-1042");
    assert_eq!(page1.issues[0].image_count, 2);
    assert_eq!(page1.issues[0].comment_count, 3);
    assert_eq!(page1.issues[0].status_category, StatusCategory::InProgress);
    assert_eq!(page1.issues[0].epic_key.as_deref(), Some("PROJ-980"));
    assert_eq!(page1.issues[1].status_category, StatusCategory::ToDo);

    let page2 = backend
        .search(
            "project = PROJ ORDER BY updated DESC",
            DEFAULT_LIST_FIELDS,
            page1.next.as_ref(),
        )
        .await
        .expect("page 2 should succeed");
    assert_eq!(page2.issues.len(), 2);
    assert!(page2.is_last);
    assert_eq!(page2.next, None);
    assert_eq!(page2.issues[0].key, "PROJ-1045");
    assert_eq!(page2.issues[0].status_category, StatusCategory::Review);
    assert_eq!(page2.issues[1].key, "PROJ-1033");
    assert_eq!(page2.issues[1].status_category, StatusCategory::Done);
}

#[tokio::test]
async fn cloud_issue_detail_and_paginated_comments() {
    let server = MockServer::start().await;
    let expected_auth = "Basic bWluaEBleGFtcGxlLmNvbTpmYWtlLWNsb3VkLXRva2Vu";

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_ISSUE_DETAIL, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/comment"))
        .and(query_param("startAt", "0"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_COMMENTS_PAGE1, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/comment"))
        .and(query_param("startAt", "2"))
        .and(query_param("maxResults", "2"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_COMMENTS_PAGE2, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Basic {
            username: "minh@example.com".to_string(),
            secret: SecretString::new("fake-cloud-token"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::Cloud)
        .await
        .expect("cloud backend should connect");

    let issue = backend
        .issue("PROJ-1042")
        .await
        .expect("cloud issue detail should succeed");
    assert_eq!(issue.key, "PROJ-1042");
    assert_eq!(issue.sprint.as_deref(), Some("Sprint 24"));
    assert_eq!(
        issue.parent.as_ref().map(|p| p.key.as_str()),
        Some("PROJ-980")
    );
    assert_eq!(issue.subtasks.len(), 2);
    assert_eq!(issue.links.len(), 1);
    assert_eq!(issue.links[0].relation, "Blocks");
    assert_eq!(issue.links[0].target.key, "PROJ-1045");
    assert_eq!(issue.attachments.len(), 3);
    assert_eq!(issue.image_count, 2);
    assert!(!issue.description.is_empty());
    assert_eq!(issue.comments.len(), 3);

    let c_page1 = backend
        .comments("PROJ-1042", None)
        .await
        .expect("cloud comments page 1 should succeed");
    assert_eq!(c_page1.comments.len(), 2);
    assert_eq!(c_page1.total, Some(3));
    assert_eq!(
        c_page1.next,
        Some(PageCursor::Offset {
            start_at: 2,
            max_results: 2
        })
    );

    let c_page2 = backend
        .comments("PROJ-1042", c_page1.next.as_ref())
        .await
        .expect("cloud comments page 2 should succeed");
    assert_eq!(c_page2.comments.len(), 1);
    assert_eq!(c_page2.next, None);
    assert!(
        c_page2.comments[0]
            .body
            .plain_text()
            .contains("Fix PR #418")
    );
}

#[tokio::test]
async fn dc_issue_detail_and_paginated_comments() {
    let server = MockServer::start().await;
    let expected_auth = "Bearer fake-dc-pat-value";

    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/PROJ-1039"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_raw(DC_ISSUE_DETAIL, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/PROJ-1039/comment"))
        .and(query_param("startAt", "0"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(DC_COMMENTS_PAGE1, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/PROJ-1039/comment"))
        .and(query_param("startAt", "1"))
        .and(query_param("maxResults", "1"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(DC_COMMENTS_PAGE2, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-dc-pat-value"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::DataCenter)
        .await
        .expect("dc backend should connect");

    let issue = backend
        .issue("PROJ-1039")
        .await
        .expect("dc issue detail should succeed");
    assert_eq!(issue.key, "PROJ-1039");
    assert_eq!(
        issue.parent.as_ref().map(|p| p.key.as_str()),
        Some("PROJ-990")
    );
    assert_eq!(issue.subtasks.len(), 1);
    assert_eq!(issue.links.len(), 1);
    assert_eq!(issue.links[0].target.key, "PROJ-1049");
    assert_eq!(issue.attachments.len(), 1);
    assert!(!issue.description.is_empty());
    assert!(issue.description.plain_text().contains("SKIP LOCKED"));
    assert_eq!(issue.comments.len(), 2);

    let c_page1 = backend
        .comments("PROJ-1039", None)
        .await
        .expect("dc comments page 1 should succeed");
    assert_eq!(c_page1.comments.len(), 1);
    assert_eq!(c_page1.total, Some(2));
    assert_eq!(
        c_page1.next,
        Some(PageCursor::Offset {
            start_at: 1,
            max_results: 1
        })
    );

    let c_page2 = backend
        .comments("PROJ-1039", c_page1.next.as_ref())
        .await
        .expect("dc comments page 2 should succeed");
    assert_eq!(c_page2.comments.len(), 1);
    assert_eq!(c_page2.next, None);
    assert!(c_page2.comments[0].body.plain_text().contains("500 req/s"));
}

#[tokio::test]
async fn dc_detect_myself_and_offset_pagination() {
    let server = MockServer::start().await;
    let expected_auth = "Bearer fake-dc-pat-value";

    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_raw(DC_SERVER_INFO, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/myself"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_raw(DC_MYSELF, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/2/search"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "jql": "project = PROJ ORDER BY updated DESC",
            "startAt": 0
        })))
        .respond_with(ResponseTemplate::new(200).set_body_raw(DC_PAGE1, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/2/search"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "jql": "project = PROJ ORDER BY updated DESC",
            "startAt": 2,
            "maxResults": 2
        })))
        .respond_with(ResponseTemplate::new(200).set_body_raw(DC_PAGE2, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-dc-pat-value"),
        },
    );

    let backend = connect_with_http_config(cfg, DeploymentMode::Auto)
        .await
        .expect("dc auto-detect should succeed");
    assert_eq!(backend.deployment_type(), DeploymentType::Server);

    let me = backend.myself().await.expect("dc myself should succeed");
    assert_eq!(me.id, "alice");
    assert_eq!(me.display_name, "Alice Nguyen");
    assert_eq!(me.short_handle(), "alice");

    let page1 = backend
        .search(
            "project = PROJ ORDER BY updated DESC",
            DEFAULT_LIST_FIELDS,
            None,
        )
        .await
        .expect("dc page 1 should succeed");
    assert_eq!(page1.issues.len(), 2);
    assert_eq!(page1.total, Some(3));
    assert!(!page1.is_last);
    assert_eq!(
        page1.next,
        Some(PageCursor::Offset {
            start_at: 2,
            max_results: 2,
        })
    );
    assert_eq!(page1.issues[0].key, "PROJ-1039");
    assert_eq!(page1.issues[0].image_count, 1);
    assert_eq!(page1.issues[1].status_category, StatusCategory::Review);

    let page2 = backend
        .search(
            "project = PROJ ORDER BY updated DESC",
            DEFAULT_LIST_FIELDS,
            page1.next.as_ref(),
        )
        .await
        .expect("dc page 2 should succeed");
    assert_eq!(page2.issues.len(), 1);
    assert_eq!(page2.total, Some(3));
    assert!(page2.is_last);
    assert_eq!(page2.next, None);
    assert_eq!(page2.issues[0].key, "PROJ-1051");
    assert_eq!(page2.issues[0].status_category, StatusCategory::Done);
}

#[tokio::test]
async fn retries_429_with_retry_after_and_503_before_succeeding() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .respond_with(ResponseTemplate::new(503).set_body_string("temporarily unavailable"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_SERVER_INFO, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("retry-test-token"),
        },
    );

    let backend = connect_with_http_config(cfg, DeploymentMode::Auto)
        .await
        .expect("should succeed after 429 and 503 retries");
    assert_eq!(backend.deployment_type(), DeploymentType::Cloud);
}

#[tokio::test]
async fn returns_rate_limited_when_429_exhausts_retries() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
        .expect(3)
        .mount(&server)
        .await;

    let mut cfg = fast_http_config(
        server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("retry-exhaust-token"),
        },
    );
    cfg.max_retries = 2;

    let err = match connect_with_http_config(cfg, DeploymentMode::Auto).await {
        Ok(_) => panic!("expected RateLimited error"),
        Err(err) => err,
    };
    assert!(matches!(err, BackendError::RateLimited { .. }));
}

#[tokio::test]
async fn dc_supports_basic_auth_fallback() {
    let server = MockServer::start().await;
    // base64("alice:dc-pass") == "YWxpY2U6ZGMtcGFzcw=="
    let expected_auth = "Basic YWxpY2U6ZGMtcGFzcw==";

    Mock::given(method("GET"))
        .and(path("/rest/api/2/myself"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_raw(DC_MYSELF, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Basic {
            username: "alice".to_string(),
            secret: SecretString::new("dc-pass"),
        },
    );

    let backend = connect_with_http_config(cfg, DeploymentMode::DataCenter)
        .await
        .expect("dc basic auth should connect");
    assert_eq!(backend.deployment_type(), DeploymentType::DataCenter);
    let me = backend.myself().await.expect("myself should succeed");
    assert_eq!(me.id, "alice");
}

#[tokio::test]
async fn cloud_and_dc_download_attachment_following_redirects() {
    let probe_bytes = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/probe.png"),
    )
    .expect("probe.png fixture should exist");

    // Cloud backend: /rest/api/3/attachment/content/att-101 -> 302 -> 307 -> 200 image/png
    let cloud_server = MockServer::start().await;
    let hop1_url = format!("{}/media/hop1/att-101", cloud_server.uri());
    let final_url = format!("{}/media/signed/screenshot.png", cloud_server.uri());

    Mock::given(method("GET"))
        .and(path("/rest/api/3/attachment/content/att-101"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", hop1_url.as_str()))
        .expect(1)
        .mount(&cloud_server)
        .await;

    Mock::given(method("GET"))
        .and(path("/media/hop1/att-101"))
        .respond_with(ResponseTemplate::new(307).insert_header("location", final_url.as_str()))
        .expect(1)
        .mount(&cloud_server)
        .await;

    Mock::given(method("GET"))
        .and(path("/media/signed/screenshot.png"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(probe_bytes.clone(), "image/png"))
        .expect(1)
        .mount(&cloud_server)
        .await;

    let cloud_cfg = fast_http_config(
        cloud_server.uri(),
        AuthScheme::Basic {
            username: "alice@example.com".to_string(),
            secret: SecretString::new("cloud-att-token"),
        },
    );
    let cloud = connect_with_http_config(cloud_cfg, DeploymentMode::Cloud)
        .await
        .expect("cloud connects");

    let cloud_att = jtui::domain::Attachment {
        id: "att-101".to_string(),
        filename: "screenshot.png".to_string(),
        mime_type: "image/png".to_string(),
        size_bytes: probe_bytes.len() as u64,
        content_url: format!(
            "{}/rest/api/3/attachment/content/att-101",
            cloud_server.uri()
        ),
        author: None,
        created: None,
    };
    let downloaded = cloud
        .attachment_bytes(&cloud_att)
        .await
        .expect("cloud attachment download should follow redirects");
    assert_eq!(downloaded, probe_bytes);

    // DC backend: /secure/attachment/dc-att-1/queue-timeline.png -> 302 -> 200
    let dc_server = MockServer::start().await;
    let dc_target = format!("{}/cdn/dc-att-1.png", dc_server.uri());
    Mock::given(method("GET"))
        .and(path("/secure/attachment/dc-att-1/queue-timeline.png"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", dc_target.as_str()))
        .expect(1)
        .mount(&dc_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cdn/dc-att-1.png"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(probe_bytes.clone(), "image/png"))
        .expect(1)
        .mount(&dc_server)
        .await;

    let dc_cfg = fast_http_config(
        dc_server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("dc-att-pat"),
        },
    );
    let dc = connect_with_http_config(dc_cfg, DeploymentMode::DataCenter)
        .await
        .expect("dc connects");

    let dc_att = jtui::domain::Attachment {
        id: "dc-att-1".to_string(),
        filename: "queue-timeline.png".to_string(),
        mime_type: "image/png".to_string(),
        size_bytes: probe_bytes.len() as u64,
        content_url: "/secure/attachment/dc-att-1/queue-timeline.png".to_string(),
        author: None,
        created: None,
    };
    let dc_downloaded = dc
        .attachment_bytes(&dc_att)
        .await
        .expect("dc attachment download should follow redirects");
    assert_eq!(dc_downloaded, probe_bytes);

    // Missing content_url fails cleanly without making a network request.
    let broken_att = jtui::domain::Attachment {
        id: "broken-1".to_string(),
        filename: "missing.png".to_string(),
        ..jtui::domain::Attachment::default()
    };
    assert!(matches!(
        cloud.attachment_bytes(&broken_att).await,
        Err(BackendError::InvalidConfig(_))
    ));
}

#[tokio::test]
async fn cloud_transitions_required_fields_submit_validation_and_assignable_users() {
    let server = MockServer::start().await;
    let expected_auth = "Basic bWluaEBleGFtcGxlLmNvbTpmYWtlLWNsb3VkLXRva2Vu";

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1048/transitions"))
        .and(query_param("expand", "transitions.fields"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_TRANSITIONS, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/3/issue/PROJ-1048/transitions"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "transition": { "id": "31" },
            "fields": {
                "components": [{ "id": "10100" }, { "id": "10101" }],
                "fixVersions": { "id": "10200" }
            },
            "update": {
                "comment": [{
                    "add": {
                        "body": {
                            "type": "doc",
                            "version": 1,
                            "content": [{
                                "type": "paragraph",
                                "content": [{
                                    "type": "text",
                                    "text": "Rounding tests green on staging."
                                }]
                            }]
                        }
                    }
                }]
            }
        })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    // Simulate Jira HTTP 400 validation failure with per-field `errors` + `errorMessages`.
    Mock::given(method("POST"))
        .and(path("/rest/api/3/issue/PROJ-1048/transitions"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "transition": { "id": "31" }
        })))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "errorMessages": ["Transition validator failed"],
            "errors": {
                "components": "Component/s is required.",
                "fixVersions": "Fix Version/s is required."
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/user/assignable/search"))
        .and(query_param("issueKey", "PROJ-1048"))
        .and(query_param("query", "lan"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_ASSIGNABLE_USERS, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Basic {
            username: "minh@example.com".to_string(),
            secret: SecretString::new("fake-cloud-token"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::Cloud)
        .await
        .expect("cloud connects");

    let transitions = backend
        .transitions("PROJ-1048")
        .await
        .expect("cloud transitions should succeed");
    assert_eq!(transitions.len(), 3);
    assert_eq!(transitions[0].id, "11");
    assert!(transitions[0].fields.is_empty());

    let staging = &transitions[1];
    assert_eq!(staging.id, "31");
    assert_eq!(staging.to_status, "Ready for staging");
    assert_eq!(staging.to_category, StatusCategory::Review);
    assert_eq!(staging.fields.len(), 2);
    assert_eq!(staging.fields[0].key, "components");
    assert!(staging.fields[0].required);
    assert_eq!(staging.fields[0].schema_type, "array");
    assert_eq!(staging.fields[0].schema_items.as_deref(), Some("component"));
    assert_eq!(staging.fields[0].allowed_values.len(), 5);
    assert_eq!(staging.fields[1].key, "fixVersions");
    assert!(staging.fields[1].required);
    assert_eq!(staging.fields[1].schema_type, "version");
    assert_eq!(staging.fields[1].allowed_values.len(), 3);

    // Valid transition requiring Components (multi) + Fix version (single) + ADF comment.
    let fields = json!({
        "components": [{ "id": "10100" }, { "id": "10101" }],
        "fixVersions": { "id": "10200" }
    });
    let comment =
        ComposedBody::from_plain_text("Rounding tests green on staging.", DeploymentType::Cloud);
    backend
        .transition("PROJ-1048", "31", &fields, comment.as_ref())
        .await
        .expect("cloud transition submit should succeed with 204");

    // Server-side 400 validation returns structured JiraValidation error.
    let err = backend
        .transition("PROJ-1048", "31", &json!({}), None)
        .await
        .unwrap_err();
    match err {
        BackendError::JiraValidation {
            status,
            error_messages,
            field_errors,
            ..
        } => {
            assert_eq!(status, 400);
            assert_eq!(error_messages, vec!["Transition validator failed"]);
            assert_eq!(
                field_errors.get("components").map(String::as_str),
                Some("Component/s is required.")
            );
            assert_eq!(
                field_errors.get("fixVersions").map(String::as_str),
                Some("Fix Version/s is required.")
            );
        }
        other => panic!("expected JiraValidation error, got {other:?}"),
    }

    // Cloud assignable user search uses `query=` and maps `accountId`.
    let users = backend
        .assignable_users("PROJ-1048", "lan")
        .await
        .expect("cloud assignable users should succeed");
    assert_eq!(users.len(), 2);
    assert_eq!(users[0].id, "5b10ac8d82e05b22cc7d4ef7");
    assert_eq!(users[0].display_name, "Lan Tran");
    assert_eq!(users[0].short_handle(), "lan");
}

#[tokio::test]
async fn dc_transitions_required_fields_submit_validation_and_assignable_users() {
    let server = MockServer::start().await;
    let expected_auth = "Bearer fake-dc-pat-value";

    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/PROJ-1039/transitions"))
        .and(query_param("expand", "transitions.fields"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_raw(DC_TRANSITIONS, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/2/issue/PROJ-1039/transitions"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "transition": { "id": "31" },
            "fields": {
                "components": [{ "id": "20100" }, { "id": "20101" }],
                "fixVersions": { "id": "20200" }
            },
            "update": {
                "comment": [{
                    "add": {
                        "body": "Verified webhook retry worker on staging."
                    }
                }]
            }
        })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/2/issue/PROJ-1039/transitions"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "transition": { "id": "31" }
        })))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "errorMessages": [],
            "errors": {
                "fixVersions": "Fix Version/s is required."
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/user/assignable/search"))
        .and(query_param("issueKey", "PROJ-1039"))
        .and(query_param("username", "lan"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(DC_ASSIGNABLE_USERS, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-dc-pat-value"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::DataCenter)
        .await
        .expect("dc connects");

    let transitions = backend
        .transitions("PROJ-1039")
        .await
        .expect("dc transitions should succeed");
    assert_eq!(transitions.len(), 2);
    assert!(transitions[0].fields.is_empty());

    let staging = &transitions[1];
    assert_eq!(staging.id, "31");
    assert_eq!(staging.fields.len(), 2);
    assert_eq!(staging.fields[0].key, "components");
    assert_eq!(staging.fields[1].key, "fixVersions");

    let fields = json!({
        "components": [{ "id": "20100" }, { "id": "20101" }],
        "fixVersions": { "id": "20200" }
    });
    let comment = ComposedBody::from_plain_text(
        "Verified webhook retry worker on staging.",
        DeploymentType::DataCenter,
    );
    backend
        .transition("PROJ-1039", "31", &fields, comment.as_ref())
        .await
        .expect("dc transition submit should succeed with 204");

    let err = backend
        .transition("PROJ-1039", "31", &json!({}), None)
        .await
        .unwrap_err();
    match err {
        BackendError::JiraValidation {
            status,
            field_errors,
            ..
        } => {
            assert_eq!(status, 400);
            assert_eq!(
                field_errors.get("fixVersions").map(String::as_str),
                Some("Fix Version/s is required.")
            );
        }
        other => panic!("expected JiraValidation error, got {other:?}"),
    }

    // DC assignable user search uses `username=` and maps `name`.
    let users = backend
        .assignable_users("PROJ-1039", "lan")
        .await
        .expect("dc assignable users should succeed");
    assert_eq!(users.len(), 2);
    assert_eq!(users[0].id, "lan");
    assert_eq!(users[0].display_name, "Lan Tran");
}

#[tokio::test]
async fn cloud_add_update_and_delete_comment() {
    let server = MockServer::start().await;
    let expected_auth = "Basic bWluaEBleGFtcGxlLmNvbTpmYWtlLWNsb3VkLXRva2Vu";

    let md = "### Staging Verification\n\nVerified fix with @[Lan Tran](5b10ac8d82e05b22cc7d4ef7).";
    let body = compose_body(md, DeploymentType::Cloud).expect("non-empty composed Cloud body");

    Mock::given(method("POST"))
        .and(path("/rest/api/3/issue/PROJ-1042/comment"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "body": {
                "type": "doc",
                "version": 1,
                "content": [
                    {
                        "type": "heading",
                        "attrs": { "level": 3 },
                        "content": [{ "type": "text", "text": "Staging Verification" }]
                    },
                    {
                        "type": "paragraph",
                        "content": [
                            { "type": "text", "text": "Verified fix with " },
                            {
                                "type": "mention",
                                "attrs": {
                                    "id": "5b10ac8d82e05b22cc7d4ef7",
                                    "text": "@Lan Tran"
                                }
                            },
                            { "type": "text", "text": "." }
                        ]
                    }
                ]
            }
        })))
        .respond_with(
            ResponseTemplate::new(201).set_body_raw(CLOUD_COMMENT_CREATED, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/rest/api/3/issue/PROJ-1042/comment/c-201"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "body": {
                "type": "doc",
                "version": 1
            }
        })))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_COMMENT_CREATED, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/rest/api/3/issue/PROJ-1042/comment/c-201"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Basic {
            username: "minh@example.com".to_string(),
            secret: SecretString::new("fake-cloud-token"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::Cloud)
        .await
        .expect("cloud connects");

    let created = backend
        .add_comment("PROJ-1042", &body)
        .await
        .expect("cloud add_comment should succeed");
    assert_eq!(created.id, "c-201");
    assert_eq!(
        created.author.as_ref().map(|u| u.display_name.as_str()),
        Some("Minh Pham")
    );
    assert!(created.body.plain_text().contains("@Lan Tran"));

    let updated = backend
        .update_comment("PROJ-1042", "c-201", &body)
        .await
        .expect("cloud update_comment should succeed");
    assert_eq!(updated.id, "c-201");

    backend
        .delete_comment("PROJ-1042", "c-201")
        .await
        .expect("cloud delete_comment should succeed with 204");
}

#[tokio::test]
async fn dc_add_update_and_delete_comment() {
    let server = MockServer::start().await;
    let expected_auth = "Bearer fake-dc-pat-value";

    let md = "### Staging Verification\n\nVerified fix with @[Lan Tran](lan).";
    let body = compose_body(md, DeploymentType::DataCenter).expect("non-empty composed DC body");

    Mock::given(method("POST"))
        .and(path("/rest/api/2/issue/PROJ-1039/comment"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "body": "h3. Staging Verification\n\nVerified fix with [~lan]."
        })))
        .respond_with(
            ResponseTemplate::new(201).set_body_raw(DC_COMMENT_CREATED, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/rest/api/2/issue/PROJ-1039/comment/dc-c-201"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "body": "h3. Staging Verification\n\nVerified fix with [~lan]."
        })))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(DC_COMMENT_CREATED, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("DELETE"))
        .and(path("/rest/api/2/issue/PROJ-1039/comment/dc-c-201"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-dc-pat-value"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::DataCenter)
        .await
        .expect("dc connects");

    let created = backend
        .add_comment("PROJ-1039", &body)
        .await
        .expect("dc add_comment should succeed");
    assert_eq!(created.id, "dc-c-201");
    assert_eq!(created.author.as_ref().map(|u| u.id.as_str()), Some("minh"));
    assert!(created.body.plain_text().contains("@lan"));

    let updated = backend
        .update_comment("PROJ-1039", "dc-c-201", &body)
        .await
        .expect("dc update_comment should succeed");
    assert_eq!(updated.id, "dc-c-201");

    backend
        .delete_comment("PROJ-1039", "dc-c-201")
        .await
        .expect("dc delete_comment should succeed with 204");
}

#[tokio::test]
async fn cloud_edit_meta_and_put_edit_fields() {
    let server = MockServer::start().await;
    let expected_auth = "Basic bWluaEBleGFtcGxlLmNvbTpmYWtlLWNsb3VkLXRva2Vu";

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/PROJ-1042/editmeta"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_raw(CLOUD_EDITMETA, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "fields": {
                "priority": { "id": "1" },
                "labels": ["vi-i18n", "hotfix"],
                "assignee": { "accountId": "5b10ac8d82e05b22cc7d4ef7" }
            }
        })))
        .respond_with(ResponseTemplate::new(204))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;

    // Verify HTTP 400 validation errors parse into structured BackendError::JiraValidation.
    Mock::given(method("PUT"))
        .and(path("/rest/api/3/issue/PROJ-1042"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "fields": {
                "summary": ""
            }
        })))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "errorMessages": ["Issue update failed validation."],
            "errors": {
                "summary": "You must specify a summary of the issue."
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Basic {
            username: "minh@example.com".to_string(),
            secret: SecretString::new("fake-cloud-token"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::Cloud)
        .await
        .expect("cloud connects");

    let fields = backend
        .edit_meta("PROJ-1042")
        .await
        .expect("cloud edit_meta should succeed");
    assert_eq!(fields.len(), 8);
    // Deterministic alphabetical order by field name.
    assert_eq!(fields[0].key, "assignee");
    let priority = fields
        .iter()
        .find(|f| f.key == "priority")
        .expect("priority field");
    assert_eq!(priority.allowed_values.len(), 4);
    assert_eq!(priority.allowed_values[0].name, "Highest");
    let labels = fields
        .iter()
        .find(|f| f.key == "labels")
        .expect("labels field");
    assert_eq!(labels.schema_type, "array");
    assert_eq!(labels.schema_items.as_deref(), Some("string"));

    backend
        .edit(
            "PROJ-1042",
            &json!({
                "priority": { "id": "1" },
                "labels": ["vi-i18n", "hotfix"],
                "assignee": { "accountId": "5b10ac8d82e05b22cc7d4ef7" }
            }),
        )
        .await
        .expect("cloud PUT edit should succeed with 204");

    let err = backend
        .edit("PROJ-1042", &json!({ "summary": "" }))
        .await
        .unwrap_err();
    match err {
        BackendError::JiraValidation {
            status,
            error_messages,
            field_errors,
            ..
        } => {
            assert_eq!(status, 400);
            assert_eq!(error_messages, vec!["Issue update failed validation."]);
            assert_eq!(
                field_errors.get("summary").map(String::as_str),
                Some("You must specify a summary of the issue.")
            );
        }
        other => panic!("expected JiraValidation, got {other:?}"),
    }

    // Empty fields object is rejected client-side before sending HTTP.
    let empty_err = backend.edit("PROJ-1042", &json!({})).await.unwrap_err();
    assert!(matches!(empty_err, BackendError::InvalidConfig(_)));
}

#[tokio::test]
async fn dc_edit_meta_and_put_edit_fields() {
    let server = MockServer::start().await;
    let expected_auth = "Bearer fake-dc-pat-value";

    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/PROJ-1039/editmeta"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_raw(DC_EDITMETA, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/rest/api/2/issue/PROJ-1039"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "fields": {
                "priority": { "id": "2" },
                "labels": ["backend", "perf"],
                "assignee": { "name": "lan" }
            }
        })))
        .respond_with(ResponseTemplate::new(204))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;

    // Verify unassigning / clearing labels sends explicit null & empty array.
    Mock::given(method("PUT"))
        .and(path("/rest/api/2/issue/PROJ-1039"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "fields": {
                "assignee": null,
                "labels": []
            }
        })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-dc-pat-value"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::DataCenter)
        .await
        .expect("dc connects");

    let fields = backend
        .edit_meta("PROJ-1039")
        .await
        .expect("dc edit_meta should succeed");
    assert_eq!(fields.len(), 8);
    assert!(
        fields
            .iter()
            .any(|f| f.key == "customfield_10010" && f.name == "Story Points")
    );
    let components = fields
        .iter()
        .find(|f| f.key == "components")
        .expect("components field");
    assert_eq!(components.allowed_values.len(), 3);

    backend
        .edit(
            "PROJ-1039",
            &json!({
                "priority": { "id": "2" },
                "labels": ["backend", "perf"],
                "assignee": { "name": "lan" }
            }),
        )
        .await
        .expect("dc PUT edit should succeed with 204");

    backend
        .edit(
            "PROJ-1039",
            &json!({
                "assignee": null,
                "labels": []
            }),
        )
        .await
        .expect("dc PUT clear assignee/labels should succeed with 204");
}

#[tokio::test]
async fn cloud_createmeta_issue_types_fields_create_subtask_and_project_users() {
    let server = MockServer::start().await;
    let expected_auth = "Basic bWluaEBleGFtcGxlLmNvbTpmYWtlLWNsb3VkLXRva2Vu";

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/createmeta/PROJ/issuetypes"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_CREATEMETA_TYPES, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/createmeta/PROJ/issuetypes/10004"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_CREATEMETA_BUG, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/issue/createmeta/PROJ/issuetypes/10003"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_CREATEMETA_SUBTASK, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/3/user/assignable/search"))
        .and(query_param("project", "PROJ"))
        .and(query_param("query", "lan"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_ASSIGNABLE_USERS, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let adf_desc = jtui::doc::compose::markdown_to_adf(
        "## Steps\nPing @[Lan Tran](5b10ac8d82e05b22cc7d4ef7) on staging.",
    );

    Mock::given(method("POST"))
        .and(path("/rest/api/3/issue"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "fields": {
                "project": { "key": "PROJ" },
                "issuetype": { "id": "10004" },
                "summary": "[Bug] Long Vietnamese title overflows table",
                "description": adf_desc,
                "components": [{ "id": "10100" }],
                "priority": { "id": "2" }
            }
        })))
        .respond_with(
            ResponseTemplate::new(201).set_body_raw(CLOUD_ISSUE_CREATED, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/3/issue"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "fields": {
                "project": { "key": "PROJ" },
                "issuetype": { "id": "10003" },
                "parent": { "key": "PROJ-1042" },
                "summary": "Add unit test for table clipping"
            }
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": "10100",
            "key": "PROJ-1100",
            "self": "https://example-site.atlassian.net/rest/api/3/issue/10100"
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/3/issue"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "fields": {
                "project": { "key": "PROJ" },
                "issuetype": { "id": "10004" }
            }
        })))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "errorMessages": ["Create validation failed"],
            "errors": {
                "summary": "You must specify a summary of the issue.",
                "components": "Component/s is required."
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Basic {
            username: "minh@example.com".to_string(),
            secret: SecretString::new("fake-cloud-token"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::Cloud)
        .await
        .expect("cloud connects");

    let types = backend
        .create_issue_types("PROJ")
        .await
        .expect("cloud create_issue_types should succeed");
    assert_eq!(types.len(), 4);
    assert_eq!(types[0].id, "10004");
    assert_eq!(types[0].name, "Bug");
    assert!(!types[0].subtask);
    assert!(types.iter().any(|t| t.id == "10003" && t.subtask));

    let bug_fields = backend
        .create_meta("PROJ", "10004")
        .await
        .expect("cloud create_meta for Bug should succeed");
    assert_eq!(bug_fields.len(), 9);
    let components = bug_fields
        .iter()
        .find(|f| f.key == "components")
        .expect("components field");
    assert!(components.required);
    assert_eq!(components.allowed_values.len(), 3);

    let sub_fields = backend
        .create_meta("PROJ", "10003")
        .await
        .expect("cloud create_meta for Sub-task should succeed");
    assert!(sub_fields.iter().any(|f| f.key == "parent" && f.required));

    // Project-scoped assignable user search works during issue creation (no issueKey yet).
    let users = backend
        .assignable_users("PROJ", "lan")
        .await
        .expect("project-scoped cloud assignable_users should succeed");
    assert_eq!(users.len(), 2);

    let created = backend
        .create(&json!({
            "project": { "key": "PROJ" },
            "issuetype": { "id": "10004" },
            "summary": "[Bug] Long Vietnamese title overflows table",
            "description": adf_desc,
            "components": [{ "id": "10100" }],
            "priority": { "id": "2" }
        }))
        .await
        .expect("cloud issue create should succeed");
    assert_eq!(created.key, "PROJ-1099");
    assert_eq!(created.id, "10099");

    let created_sub = backend
        .create(&json!({
            "project": { "key": "PROJ" },
            "issuetype": { "id": "10003" },
            "parent": { "key": "PROJ-1042" },
            "summary": "Add unit test for table clipping"
        }))
        .await
        .expect("cloud sub-task create should succeed");
    assert_eq!(created_sub.key, "PROJ-1100");

    // HTTP 400 returns structured per-field JiraValidation error.
    let err = backend
        .create(&json!({
            "project": { "key": "PROJ" },
            "issuetype": { "id": "10004" }
        }))
        .await
        .unwrap_err();
    match err {
        BackendError::JiraValidation {
            status,
            error_messages,
            field_errors,
            ..
        } => {
            assert_eq!(status, 400);
            assert_eq!(error_messages, vec!["Create validation failed"]);
            assert_eq!(
                field_errors.get("summary").map(String::as_str),
                Some("You must specify a summary of the issue.")
            );
            assert_eq!(
                field_errors.get("components").map(String::as_str),
                Some("Component/s is required.")
            );
        }
        other => panic!("expected JiraValidation error, got {other:?}"),
    }
}

#[tokio::test]
async fn dc_createmeta_issue_types_fields_create_subtask_and_pagination() {
    let server = MockServer::start().await;
    let expected_auth = "Bearer fake-dc-pat-value";

    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/createmeta/PROJ/issuetypes"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(DC_CREATEMETA_TYPES, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/createmeta/PROJ/issuetypes/1"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(DC_CREATEMETA_BUG, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    // Multi-page pagination check on a second project `OPS`.
    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/createmeta/OPS/issuetypes"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "startAt": 0,
            "maxResults": 1,
            "total": 2,
            "isLast": false,
            "values": [
                { "id": "1", "name": "Incident", "subtask": false }
            ]
        })))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/issue/createmeta/OPS/issuetypes"))
        .and(query_param("startAt", "1"))
        .and(query_param("maxResults", "1"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "startAt": 1,
            "maxResults": 1,
            "total": 2,
            "isLast": true,
            "values": [
                { "id": "5", "name": "Sub-task", "subtask": true }
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/2/user/assignable/search"))
        .and(query_param("project", "PROJ"))
        .and(query_param("username", "lan"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(DC_ASSIGNABLE_USERS, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let wiki_desc =
        jtui::doc::compose::markdown_to_wiki("Investigate **deadlock** with @[Lan Tran](lan).");

    Mock::given(method("POST"))
        .and(path("/rest/api/2/issue"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "fields": {
                "project": { "key": "PROJ" },
                "issuetype": { "id": "1" },
                "summary": "Worker pool lock contention",
                "description": wiki_desc,
                "components": [{ "id": "20100" }],
                "assignee": { "name": "lan" }
            }
        })))
        .respond_with(ResponseTemplate::new(201).set_body_raw(DC_ISSUE_CREATED, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/2/issue"))
        .and(header("authorization", expected_auth))
        .and(body_partial_json(json!({
            "fields": {
                "project": { "key": "PROJ" },
                "issuetype": { "id": "5" },
                "parent": { "key": "PROJ-1039" },
                "summary": "Capture pg_locks snapshot"
            }
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": "20089",
            "key": "PROJ-1089"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-dc-pat-value"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::DataCenter)
        .await
        .expect("dc connects");

    let types = backend
        .create_issue_types("PROJ")
        .await
        .expect("dc create_issue_types should succeed");
    assert_eq!(types.len(), 3);
    assert_eq!(types[0].id, "1");
    assert!(types[2].subtask);

    let paged_types = backend
        .create_issue_types("OPS")
        .await
        .expect("paginated dc create_issue_types should succeed");
    assert_eq!(paged_types.len(), 2);
    assert_eq!(paged_types[0].name, "Incident");
    assert!(paged_types[1].subtask);

    let bug_fields = backend
        .create_meta("PROJ", "1")
        .await
        .expect("dc create_meta for Bug should succeed");
    assert_eq!(bug_fields.len(), 8);
    assert!(
        bug_fields
            .iter()
            .any(|f| f.key == "components" && f.required)
    );

    let users = backend
        .assignable_users("PROJ", "lan")
        .await
        .expect("dc project-scoped assignable_users should succeed");
    assert_eq!(users.len(), 2);

    let created = backend
        .create(&json!({
            "project": { "key": "PROJ" },
            "issuetype": { "id": "1" },
            "summary": "Worker pool lock contention",
            "description": wiki_desc,
            "components": [{ "id": "20100" }],
            "assignee": { "name": "lan" }
        }))
        .await
        .expect("dc issue create should succeed");
    assert_eq!(created.key, "PROJ-1088");
    assert_eq!(created.id, "20088");

    let created_sub = backend
        .create(&json!({
            "project": { "key": "PROJ" },
            "issuetype": { "id": "5" },
            "parent": { "key": "PROJ-1039" },
            "summary": "Capture pg_locks snapshot"
        }))
        .await
        .expect("dc sub-task create should succeed");
    assert_eq!(created_sub.key, "PROJ-1089");
}

#[tokio::test]
async fn cloud_multipart_upload_attachment_sends_atlassian_token_and_bytes() {
    let server = MockServer::start().await;
    let expected_auth = "Basic bWluaEBleGFtcGxlLmNvbTpmYWtlLWNsb3VkLXRva2Vu";
    let probe_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/probe.png");
    let probe_bytes = std::fs::read(&probe_path).expect("probe.png should exist");

    Mock::given(method("POST"))
        .and(path("/rest/api/3/issue/PROJ-1042/attachments"))
        .and(header("authorization", expected_auth))
        .and(header("x-atlassian-token", "no-check"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_ATTACHMENT_UPLOADED, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/3/issue/PROJ-403/attachments"))
        .and(header("authorization", expected_auth))
        .and(header("x-atlassian-token", "no-check"))
        .respond_with(ResponseTemplate::new(403).set_body_string("attachments disabled"))
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Basic {
            username: "minh@example.com".to_string(),
            secret: SecretString::new("fake-cloud-token"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::Cloud)
        .await
        .expect("cloud connects");

    let uploaded = backend
        .upload("PROJ-1042", &probe_path)
        .await
        .expect("cloud multipart upload should succeed");
    assert_eq!(uploaded.id, "att-204");
    assert_eq!(uploaded.filename, "probe.png");
    assert_eq!(uploaded.mime_type, "image/png");
    assert!(uploaded.is_image());
    assert_eq!(
        uploaded.author.as_ref().map(|u| u.display_name.as_str()),
        Some("Minh Pham")
    );

    // Inspect the actual multipart HTTP request captured by wiremock.
    let requests = server
        .received_requests()
        .await
        .expect("received requests should be recorded");
    assert_eq!(requests.len(), 1);
    let req = &requests[0];
    let content_type = req
        .headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .expect("content-type header");
    let boundary = content_type
        .strip_prefix("multipart/form-data; boundary=")
        .expect("multipart/form-data boundary");
    let body_str = String::from_utf8_lossy(&req.body);
    assert!(body_str.starts_with(&format!("--{boundary}\r\n")));
    assert!(
        body_str
            .contains("Content-Disposition: form-data; name=\"file\"; filename=\"probe.png\"\r\n")
    );
    assert!(body_str.contains("Content-Type: image/png\r\n\r\n"));
    assert!(body_str.ends_with(&format!("\r\n--{boundary}--\r\n")));
    assert!(
        req.body
            .windows(probe_bytes.len())
            .any(|w| w == probe_bytes.as_slice()),
        "multipart body must carry exact PNG payload bytes"
    );

    // HTTP 403 maps to BackendError::Auth.
    let auth_err = backend
        .upload("PROJ-403", &probe_path)
        .await
        .expect_err("403 should return auth error");
    assert!(matches!(auth_err, BackendError::Auth { status: 403, .. }));

    // Missing file and directories fail locally with BackendError::Io without hitting Jira.
    let missing_err = backend
        .upload("PROJ-1042", std::path::Path::new("/no/such/file.png"))
        .await
        .expect_err("missing file should fail locally");
    assert!(matches!(missing_err, BackendError::Io(_)));

    let dir_err = backend
        .upload(
            "PROJ-1042",
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .await
        .expect_err("directory should fail locally");
    assert!(matches!(dir_err, BackendError::Io(_)));
}

#[tokio::test]
async fn dc_multipart_upload_attachment_sends_bearer_pat_and_retries_503() {
    let server = MockServer::start().await;
    let expected_auth = "Bearer fake-dc-pat-value";
    let probe_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/probe.png");
    let probe_bytes = std::fs::read(&probe_path).expect("probe.png should exist");

    Mock::given(method("POST"))
        .and(path("/rest/api/2/issue/PROJ-1039/attachments"))
        .and(header("authorization", expected_auth))
        .and(header("x-atlassian-token", "no-check"))
        .respond_with(ResponseTemplate::new(503).set_body_string("temporarily busy"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/api/2/issue/PROJ-1039/attachments"))
        .and(header("authorization", expected_auth))
        .and(header("x-atlassian-token", "no-check"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(DC_ATTACHMENT_UPLOADED, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-dc-pat-value"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::DataCenter)
        .await
        .expect("dc connects");

    let uploaded = backend
        .upload("PROJ-1039", &probe_path)
        .await
        .expect("dc multipart upload should succeed after 503 retry");
    assert_eq!(uploaded.id, "dc-att-205");
    assert_eq!(uploaded.filename, "probe.png");
    assert_eq!(
        uploaded.author.as_ref().map(|u| u.id.as_str()),
        Some("alice")
    );

    let requests = server
        .received_requests()
        .await
        .expect("received requests should be recorded");
    assert_eq!(requests.len(), 2);
    for req in &requests {
        assert!(
            req.body
                .windows(probe_bytes.len())
                .any(|w| w == probe_bytes.as_slice()),
            "retried multipart upload must preserve full file bytes"
        );
    }
}

#[tokio::test]
async fn cloud_agile_boards_config_active_sprint_and_paginated_sprint_issues() {
    let server = MockServer::start().await;
    let expected_auth = "Basic bWluaEBleGFtcGxlLmNvbTpmYWtlLWNsb3VkLXRva2Vu";

    Mock::given(method("GET"))
        .and(path("/rest/agile/1.0/board"))
        .and(header("authorization", expected_auth))
        .and(query_param("projectKeyOrId", "PROJ"))
        .and(query_param("startAt", "0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_AGILE_BOARDS, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/agile/1.0/board/42/configuration"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_AGILE_BOARD_CONFIG, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/agile/1.0/board/42/sprint"))
        .and(header("authorization", expected_auth))
        .and(query_param("state", "active"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(CLOUD_AGILE_ACTIVE_SPRINT, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/agile/1.0/sprint/240/issue"))
        .and(header("authorization", expected_auth))
        .and(query_param("startAt", "0"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(CLOUD_AGILE_SPRINT_ISSUES_P1, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/agile/1.0/sprint/240/issue"))
        .and(header("authorization", expected_auth))
        .and(query_param("startAt", "4"))
        .and(query_param("maxResults", "4"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(CLOUD_AGILE_SPRINT_ISSUES_P2, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Basic {
            username: "minh@example.com".to_string(),
            secret: SecretString::new("fake-cloud-token"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::Cloud)
        .await
        .expect("cloud connects");

    let boards = backend
        .boards(Some("PROJ"), None)
        .await
        .expect("boards list should succeed");
    assert_eq!(boards.boards.len(), 2);
    assert_eq!(boards.boards[0].id, 42);
    assert_eq!(boards.boards[0].name, "PROJ Sprint Board");
    assert_eq!(boards.boards[0].board_type, "scrum");
    assert_eq!(boards.boards[0].project_key.as_deref(), Some("PROJ"));
    assert!(boards.is_last);

    let config = backend
        .board_configuration(42)
        .await
        .expect("board config should succeed");
    assert_eq!(config.id, 42);
    assert_eq!(config.columns.len(), 4);
    assert_eq!(config.columns[0].statuses[0].id, "10000");
    assert_eq!(config.columns[1].name, "In Progress");
    assert_eq!(config.columns[1].min, Some(1));
    assert_eq!(config.columns[1].max, Some(5));
    assert_eq!(config.columns[2].statuses[0].id, "10001");
    assert_eq!(config.columns[3].statuses[0].id, "10002");

    let sprint = backend
        .board_active_sprint(42)
        .await
        .expect("active sprint should succeed")
        .expect("scrum board has an active sprint");
    assert_eq!(sprint.id, 240);
    assert_eq!(sprint.name, "Sprint 24");
    assert_eq!(sprint.state, "active");

    let page1 = backend
        .sprint_issues(240, DEFAULT_LIST_FIELDS, None)
        .await
        .expect("sprint issues page 1 should succeed");
    assert_eq!(page1.issues.len(), 4);
    assert_eq!(page1.total, Some(6));
    assert!(!page1.is_last);
    assert_eq!(page1.issues[0].key, "PROJ-1048");
    assert_eq!(page1.issues[0].status_id.as_deref(), Some("10000"));
    assert_eq!(page1.issues[1].key, "PROJ-1042");
    assert_eq!(page1.issues[1].status_id.as_deref(), Some("3"));
    assert_eq!(
        page1.next,
        Some(PageCursor::Offset {
            start_at: 4,
            max_results: 4
        })
    );

    let page2 = backend
        .sprint_issues(240, DEFAULT_LIST_FIELDS, page1.next.as_ref())
        .await
        .expect("sprint issues page 2 should succeed");
    assert_eq!(page2.issues.len(), 2);
    assert!(page2.is_last);
    assert!(page2.next.is_none());
    assert_eq!(page2.issues[0].key, "PROJ-1039");
    assert_eq!(page2.issues[1].key, "PROJ-1051");
}

#[tokio::test]
async fn dc_agile_kanban_board_handles_400_sprint_and_fetches_board_issues() {
    let server = MockServer::start().await;
    let expected_auth = "Bearer fake-dc-pat-value";

    Mock::given(method("GET"))
        .and(path("/rest/agile/1.0/board"))
        .and(header("authorization", expected_auth))
        .respond_with(ResponseTemplate::new(200).set_body_raw(DC_AGILE_BOARDS, "application/json"))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/agile/1.0/board/55/configuration"))
        .and(header("authorization", expected_auth))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(DC_AGILE_BOARD_CONFIG, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/agile/1.0/board/55/sprint"))
        .and(header("authorization", expected_auth))
        .and(query_param("state", "active"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "errorMessages": ["The board does not support sprints"],
            "errors": {}
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/agile/1.0/board/55/issue"))
        .and(header("authorization", expected_auth))
        .and(query_param("startAt", "0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(DC_AGILE_BOARD_ISSUES, "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let cfg = fast_http_config(
        server.uri(),
        AuthScheme::Bearer {
            token: SecretString::new("fake-dc-pat-value"),
        },
    );
    let backend = connect_with_http_config(cfg, DeploymentMode::DataCenter)
        .await
        .expect("dc connects");

    let boards = backend
        .boards(None, None)
        .await
        .expect("dc boards should succeed");
    assert_eq!(boards.boards.len(), 1);
    assert_eq!(boards.boards[0].id, 55);
    assert_eq!(boards.boards[0].board_type, "kanban");

    let config = backend
        .board_configuration(55)
        .await
        .expect("dc board config should succeed");
    assert_eq!(config.columns.len(), 3);
    assert_eq!(config.columns[1].max, Some(4));

    // Kanban boards return HTTP 400 on /sprint; agile client treats it cleanly as Ok(None).
    let sprint = backend
        .board_active_sprint(55)
        .await
        .expect("kanban board 400 on /sprint should map to Ok(None)");
    assert!(sprint.is_none());

    let issues = backend
        .board_issues(55, DEFAULT_LIST_FIELDS, None)
        .await
        .expect("dc board issues should succeed");
    assert_eq!(issues.issues.len(), 2);
    assert!(issues.is_last);
    assert_eq!(issues.issues[0].key, "PROJ-2001");
    assert_eq!(issues.issues[0].status_id.as_deref(), Some("1"));
    assert_eq!(issues.issues[1].key, "PROJ-2002");
    assert_eq!(issues.issues[1].status_id.as_deref(), Some("3"));
}

#[tokio::test]
async fn auto_detect_falls_back_to_cached_deployment_when_network_fails() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/2/serverInfo"))
        .respond_with(ResponseTemplate::new(503).set_body_string("service unavailable"))
        .mount(&server)
        .await;

    let mut cfg = fast_http_config(
        server.uri(),
        AuthScheme::Basic {
            username: "minh@example.com".to_string(),
            secret: SecretString::new("fake-cloud-token"),
        },
    );
    cfg.max_retries = 0;

    // Without a cached deployment, auto-detect returns a network error.
    let err = connect_with_http_config_and_cache(cfg.clone(), DeploymentMode::Auto, None)
        .await
        .err()
        .expect("503 without cache should error");
    assert!(err.is_network_error());

    // With a cached deployment, startup succeeds in offline mode using the cached backend type.
    let (backend, offline_reason) =
        connect_with_http_config_and_cache(cfg, DeploymentMode::Auto, Some(DeploymentType::Cloud))
            .await
            .expect("cached deployment allows offline startup");
    assert_eq!(backend.deployment_type(), DeploymentType::Cloud);
    assert!(offline_reason.as_deref().is_some_and(|r| r.contains("503")));
}
