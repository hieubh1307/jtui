//! Wiremock integration tests for Jira Cloud and Data Center backends.

use std::time::Duration;

use jtui::backend::http::{AuthScheme, HttpClientConfig};
use jtui::backend::{BackendError, DEFAULT_LIST_FIELDS, connect_with_http_config};
use jtui::config::{DeploymentMode, SecretString};
use jtui::domain::{DeploymentType, PageCursor, StatusCategory};
use pretty_assertions::assert_eq;
use serde_json::json;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CLOUD_SERVER_INFO: &str = include_str!("fixtures/cloud/server_info.json");
const CLOUD_MYSELF: &str = include_str!("fixtures/cloud/myself.json");
const CLOUD_PAGE1: &str = include_str!("fixtures/cloud/search_page1.json");
const CLOUD_PAGE2: &str = include_str!("fixtures/cloud/search_page2.json");

const DC_SERVER_INFO: &str = include_str!("fixtures/dc/server_info.json");
const DC_MYSELF: &str = include_str!("fixtures/dc/myself.json");
const DC_PAGE1: &str = include_str!("fixtures/dc/search_page1.json");
const DC_PAGE2: &str = include_str!("fixtures/dc/search_page2.json");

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

    // M2+ methods return BackendError::NotYet cleanly without panicking.
    let err = backend.issue("PROJ-1042").await.unwrap_err();
    assert!(matches!(err, BackendError::NotYet("issue")));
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
