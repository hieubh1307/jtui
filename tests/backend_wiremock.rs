//! Wiremock integration tests for Jira Cloud and Data Center backends.

use std::time::Duration;

use jtui::backend::http::{AuthScheme, HttpClientConfig};
use jtui::backend::{BackendError, DEFAULT_LIST_FIELDS, connect_with_http_config};
use jtui::config::{DeploymentMode, SecretString};
use jtui::domain::{DeploymentType, PageCursor, StatusCategory};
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

const DC_SERVER_INFO: &str = include_str!("fixtures/dc/server_info.json");
const DC_MYSELF: &str = include_str!("fixtures/dc/myself.json");
const DC_PAGE1: &str = include_str!("fixtures/dc/search_page1.json");
const DC_PAGE2: &str = include_str!("fixtures/dc/search_page2.json");
const DC_ISSUE_DETAIL: &str = include_str!("fixtures/dc/issue_detail.json");
const DC_COMMENTS_PAGE1: &str = include_str!("fixtures/dc/comments_page1.json");
const DC_COMMENTS_PAGE2: &str = include_str!("fixtures/dc/comments_page2.json");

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

    // M4+ methods return BackendError::NotYet cleanly without panicking.
    let err = backend.transitions("PROJ-1042").await.unwrap_err();
    assert!(matches!(err, BackendError::NotYet("transitions")));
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
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/design/probe.png"),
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
