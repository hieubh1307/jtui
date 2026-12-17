//! Shared HTTP client with authentication, header redaction, retry/backoff, and concurrency limits.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::header::HeaderMap;
use reqwest::{Client, Method, RequestBuilder, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::sync::Semaphore;

use crate::backend::BackendError;
use crate::config::{AuthMode, ProfileConfig, SecretString};

/// Default maximum number of concurrent in-flight Jira HTTP requests.
pub const DEFAULT_MAX_CONCURRENCY: usize = 4;

/// Default maximum retry attempts for 429 / 503 responses.
pub const DEFAULT_MAX_RETRIES: usize = 4;

/// Default initial backoff duration when `Retry-After` is absent.
pub const DEFAULT_INITIAL_BACKOFF: Duration = Duration::from_millis(500);

/// Default per-request HTTP timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Authentication credentials applied to outgoing Jira requests.
#[derive(Clone)]
pub enum AuthScheme {
    /// HTTP Basic authentication (`email:token` on Cloud, `username:password` on DC).
    Basic {
        /// Account email or username.
        username: String,
        /// API token or password (always redacted in logs/Debug).
        secret: SecretString,
    },
    /// HTTP Bearer Personal Access Token (`Authorization: Bearer <pat>`).
    Bearer {
        /// Personal access token (always redacted in logs/Debug).
        token: SecretString,
    },
}

impl AuthScheme {
    /// Resolves an [`AuthScheme`] from a profile's `auth` mode, identity fields, and token.
    pub fn from_profile(
        profile: &ProfileConfig,
        token: SecretString,
    ) -> Result<Self, BackendError> {
        match profile.auth {
            AuthMode::Basic => {
                let username = profile
                    .basic_identity()
                    .ok_or_else(|| {
                        BackendError::InvalidConfig(
                            "auth = \"basic\" requires `email` or `username` in profile"
                                .to_string(),
                        )
                    })?
                    .to_string();
                Ok(Self::Basic {
                    username,
                    secret: token,
                })
            }
            AuthMode::Bearer => Ok(Self::Bearer { token }),
            AuthMode::Auto => {
                if let Some(identity) = profile.basic_identity() {
                    Ok(Self::Basic {
                        username: identity.to_string(),
                        secret: token,
                    })
                } else {
                    Ok(Self::Bearer { token })
                }
            }
        }
    }

    /// Applies the authentication header to a reqwest [`RequestBuilder`].
    fn apply(&self, builder: RequestBuilder) -> RequestBuilder {
        match self {
            Self::Basic { username, secret } => builder.basic_auth(username, Some(secret.expose())),
            Self::Bearer { token } => builder.bearer_auth(token.expose()),
        }
    }
}

impl fmt::Debug for AuthScheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Basic { username, .. } => f
                .debug_struct("Basic")
                .field("username", username)
                .field("secret", &"<redacted>")
                .finish(),
            Self::Bearer { .. } => f
                .debug_struct("Bearer")
                .field("token", &"<redacted>")
                .finish(),
        }
    }
}

/// Configuration for [`HttpClient`].
#[derive(Debug, Clone)]
pub struct HttpClientConfig {
    /// Instance base URL without trailing slash.
    pub base_url: String,
    /// Authentication scheme for requests.
    pub auth: AuthScheme,
    /// Concurrency semaphore permit limit (defaults to 4).
    pub max_concurrency: usize,
    /// Maximum number of retries on HTTP 429 or 503.
    pub max_retries: usize,
    /// Base delay for exponential backoff when `Retry-After` is not provided.
    pub initial_backoff: Duration,
    /// Maximum cap on computed backoff delay.
    pub max_backoff: Duration,
    /// Per-request network timeout.
    pub timeout: Duration,
}

impl HttpClientConfig {
    /// Creates a new configuration with sensible production defaults.
    #[must_use]
    pub fn new(base_url: impl Into<String>, auth: AuthScheme) -> Self {
        Self {
            base_url: base_url.into(),
            auth,
            max_concurrency: DEFAULT_MAX_CONCURRENCY,
            max_retries: DEFAULT_MAX_RETRIES,
            initial_backoff: DEFAULT_INITIAL_BACKOFF,
            max_backoff: Duration::from_secs(30),
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

/// Shared asynchronous HTTP client for Jira Cloud and Data Center REST calls.
#[derive(Clone)]
pub struct HttpClient {
    client: Client,
    base_url: String,
    auth: AuthScheme,
    semaphore: Arc<Semaphore>,
    max_retries: usize,
    initial_backoff: Duration,
    max_backoff: Duration,
}

impl fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClient")
            .field("base_url", &self.base_url)
            .field("auth", &self.auth)
            .field("max_retries", &self.max_retries)
            .finish_non_exhaustive()
    }
}

impl HttpClient {
    /// Builds a new [`HttpClient`] with rustls TLS, gzip compression, redirects, and concurrency cap.
    pub fn new(config: HttpClientConfig) -> Result<Self, BackendError> {
        let base_url = config.base_url.trim().trim_end_matches('/').to_string();
        if base_url.is_empty()
            || (!base_url.starts_with("http://") && !base_url.starts_with("https://"))
        {
            return Err(BackendError::InvalidConfig(format!(
                "invalid Jira base_url `{}`",
                config.base_url
            )));
        }

        let permits = config.max_concurrency.max(1);
        let client = Client::builder()
            .timeout(config.timeout)
            .redirect(reqwest::redirect::Policy::limited(10))
            .user_agent(concat!("jtui/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(BackendError::Http)?;

        Ok(Self {
            client,
            base_url,
            auth: config.auth,
            semaphore: Arc::new(Semaphore::new(permits)),
            max_retries: config.max_retries,
            initial_backoff: config.initial_backoff,
            max_backoff: config.max_backoff,
        })
    }

    /// Returns the normalized Jira instance base URL.
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Resolves a relative API path against `base_url`.
    #[must_use]
    pub fn url_for(&self, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            return path.to_string();
        }
        if path.starts_with('/') {
            format!("{}{}", self.base_url, path)
        } else {
            format!("{}/{}", self.base_url, path)
        }
    }

    /// Sends a JSON request and deserializes the JSON response, retrying on 429 and 503.
    pub async fn send_json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&serde_json::Value>,
    ) -> Result<T, BackendError> {
        let url = self.url_for(path);
        let payload = match body {
            Some(v) => RequestPayload::Json(v),
            None => RequestPayload::None,
        };
        let bytes = self
            .execute_with_retry(&method, &url, query, payload, "application/json")
            .await?;
        serde_json::from_slice(&bytes).map_err(|source| BackendError::Deserialization {
            path: path.to_string(),
            source,
        })
    }

    /// Sends a JSON request whose success response has an empty or ignored body (e.g. HTTP 204).
    pub async fn send_empty(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&serde_json::Value>,
    ) -> Result<(), BackendError> {
        let url = self.url_for(path);
        let payload = match body {
            Some(v) => RequestPayload::Json(v),
            None => RequestPayload::None,
        };
        let _ = self
            .execute_with_retry(&method, &url, query, payload, "application/json")
            .await?;
        Ok(())
    }

    /// Sends a `multipart/form-data` POST upload with header `X-Atlassian-Token: no-check`
    /// and deserializes the JSON response, retrying on HTTP 429 and 503.
    pub async fn post_multipart_file<T: DeserializeOwned>(
        &self,
        path: &str,
        field_name: &str,
        filename: &str,
        content_type: &str,
        file_bytes: &[u8],
    ) -> Result<T, BackendError> {
        let url = self.url_for(path);
        let (boundary, body) =
            build_multipart_file_body(field_name, filename, content_type, file_bytes);
        let content_type_header = format!("multipart/form-data; boundary={boundary}");
        let extra_headers = [("X-Atlassian-Token", "no-check")];
        let payload = RequestPayload::Raw {
            content_type: &content_type_header,
            extra_headers: &extra_headers,
            body: &body,
        };
        let bytes = self
            .execute_with_retry(&Method::POST, &url, &[], payload, "application/json")
            .await?;
        serde_json::from_slice(&bytes).map_err(|source| BackendError::Deserialization {
            path: path.to_string(),
            source,
        })
    }

    /// Sends a GET request for raw bytes (e.g. attachments), following redirects.
    pub async fn get_bytes(&self, url_or_path: &str) -> Result<Vec<u8>, BackendError> {
        let url = self.url_for(url_or_path);
        self.execute_with_retry(&Method::GET, &url, &[], RequestPayload::None, "*/*")
            .await
    }

    async fn execute_with_retry(
        &self,
        method: &Method,
        url: &str,
        query: &[(&str, String)],
        payload: RequestPayload<'_>,
        accept: &'static str,
    ) -> Result<Vec<u8>, BackendError> {
        let mut attempt = 0_usize;

        loop {
            let started = Instant::now();

            let response = {
                let _permit = Arc::clone(&self.semaphore)
                    .acquire_owned()
                    .await
                    .map_err(|_| BackendError::InvalidConfig("HTTP semaphore closed".into()))?;

                let mut req = self
                    .client
                    .request(method.clone(), url)
                    .header(reqwest::header::ACCEPT, accept);
                req = self.auth.apply(req);
                if !query.is_empty() {
                    req = req.query(query);
                }
                match payload {
                    RequestPayload::None => {}
                    RequestPayload::Json(json_body) => {
                        req = req.json(json_body);
                    }
                    RequestPayload::Raw {
                        content_type,
                        extra_headers,
                        body,
                    } => {
                        req = req.header(reqwest::header::CONTENT_TYPE, content_type);
                        for (name, value) in extra_headers {
                            req = req.header(*name, *value);
                        }
                        req = req.body(body.to_vec());
                    }
                }

                tracing::debug!(
                    method = %method,
                    url = %url,
                    attempt = attempt,
                    "sending Jira HTTP request"
                );

                req.send().await.map_err(BackendError::Http)?
            };

            let status = response.status();
            let headers = response.headers().clone();
            let elapsed_ms = started.elapsed().as_millis();
            let safe_headers = redact_headers(&headers);

            tracing::debug!(
                method = %method,
                url = %url,
                status = status.as_u16(),
                elapsed_ms = elapsed_ms,
                headers = ?safe_headers,
                "received Jira HTTP response"
            );

            if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::SERVICE_UNAVAILABLE
            {
                let retry_after = parse_retry_after(&headers);
                if attempt < self.max_retries {
                    let delay = retry_after.unwrap_or_else(|| self.backoff_delay(attempt));
                    tracing::warn!(
                        method = %method,
                        url = %url,
                        status = status.as_u16(),
                        attempt = attempt + 1,
                        delay_ms = delay.as_millis(),
                        "retrying transient Jira response"
                    );
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                    continue;
                }

                if status == StatusCode::TOO_MANY_REQUESTS {
                    return Err(BackendError::RateLimited { retry_after });
                }
                let text = response.text().await.unwrap_or_default();
                return Err(BackendError::HttpStatus {
                    status: status.as_u16(),
                    message: truncate_error_body(&text),
                });
            }

            if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                let text = response.text().await.unwrap_or_default();
                return Err(BackendError::Auth {
                    status: status.as_u16(),
                    message: truncate_error_body(&text),
                });
            }

            if !status.is_success() {
                let text = response.text().await.unwrap_or_default();
                if let Some((error_messages, field_errors)) = parse_jira_error_body(&text) {
                    let summary = format_jira_error_summary(&error_messages, &field_errors);
                    return Err(BackendError::JiraValidation {
                        status: status.as_u16(),
                        error_messages,
                        field_errors,
                        summary,
                    });
                }
                return Err(BackendError::HttpStatus {
                    status: status.as_u16(),
                    message: truncate_error_body(&text),
                });
            }

            let bytes = response.bytes().await.map_err(BackendError::Http)?;
            return Ok(bytes.to_vec());
        }
    }

    fn backoff_delay(&self, attempt: usize) -> Duration {
        let shift = attempt.min(10) as u32;
        let factor = 1_u32.checked_shl(shift).unwrap_or(u32::MAX);
        let base = self
            .initial_backoff
            .saturating_mul(factor)
            .min(self.max_backoff);

        // Add bounded jitter up to 25% of base delay without external RNG dependencies.
        let max_jitter_ms = (base.as_millis() / 4).max(1) as u64;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64)
            .unwrap_or(0);
        let jitter =
            Duration::from_millis((nanos.wrapping_add(attempt as u64 * 37)) % max_jitter_ms);
        (base + jitter).min(self.max_backoff)
    }
}

#[derive(Clone, Copy)]
enum RequestPayload<'a> {
    None,
    Json(&'a serde_json::Value),
    Raw {
        content_type: &'a str,
        extra_headers: &'a [(&'static str, &'static str)],
        body: &'a [u8],
    },
}

/// Builds an RFC 7578 `multipart/form-data` single-file request body with a collision-free boundary.
#[must_use]
pub fn build_multipart_file_body(
    field_name: &str,
    filename: &str,
    content_type: &str,
    file_bytes: &[u8],
) -> (String, Vec<u8>) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();

    let mut counter = 0_u32;
    let boundary = loop {
        let candidate = format!("----jtui-boundary-{pid}-{nanos}-{counter}");
        if !file_bytes
            .windows(candidate.len())
            .any(|window| window == candidate.as_bytes())
        {
            break candidate;
        }
        counter = counter.saturating_add(1);
    };

    let safe_field = sanitize_multipart_header_value(field_name);
    let safe_filename = sanitize_multipart_header_value(filename);
    let safe_mime = content_type
        .chars()
        .filter(|&c| !c.is_control())
        .collect::<String>();
    let safe_mime = if safe_mime.trim().is_empty() {
        "application/octet-stream"
    } else {
        safe_mime.trim()
    };

    let header = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"{safe_field}\"; filename=\"{safe_filename}\"\r\n\
         Content-Type: {safe_mime}\r\n\
         \r\n"
    );
    let footer = format!("\r\n--{boundary}--\r\n");

    let mut body = Vec::with_capacity(header.len() + file_bytes.len() + footer.len());
    body.extend_from_slice(header.as_bytes());
    body.extend_from_slice(file_bytes);
    body.extend_from_slice(footer.as_bytes());
    (boundary, body)
}

fn sanitize_multipart_header_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\r' | '\n' | '\0' => out.push('_'),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

/// Redacts sensitive HTTP header values (such as `Authorization` and `Cookie`) for safe logging.
#[must_use]
pub fn redact_headers(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| {
            let name_str = name.as_str();
            let raw_val = value.to_str().unwrap_or("<binary>");
            (
                name_str.to_string(),
                redact_header_value(name_str, raw_val).to_string(),
            )
        })
        .collect()
}

/// Redacts a single header value when its name carries credentials or session tokens.
#[must_use]
pub fn redact_header_value<'a>(name: &str, value: &'a str) -> &'a str {
    let lower = name.to_ascii_lowercase();
    if lower == "authorization"
        || lower == "proxy-authorization"
        || lower == "cookie"
        || lower == "set-cookie"
        || lower == "x-api-key"
    {
        "<redacted>"
    } else {
        value
    }
}

/// Parses an HTTP `Retry-After` header expressed in integer or fractional seconds.
#[must_use]
pub fn parse_retry_after(headers: &HeaderMap) -> Option<Duration> {
    let raw = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    let trimmed = raw.trim();
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    if let Ok(secs_f) = trimmed.parse::<f64>()
        && secs_f.is_finite()
        && secs_f >= 0.0
    {
        return Some(Duration::from_secs_f64(secs_f));
    }
    None
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawJiraErrorBody {
    error_messages: Vec<String>,
    errors: BTreeMap<String, String>,
}

fn parse_jira_error_body(body: &str) -> Option<(Vec<String>, BTreeMap<String, String>)> {
    let parsed: RawJiraErrorBody = serde_json::from_str(body).ok()?;
    let error_messages: Vec<String> = parsed
        .error_messages
        .into_iter()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .collect();
    let field_errors: BTreeMap<String, String> = parsed
        .errors
        .into_iter()
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect();
    if error_messages.is_empty() && field_errors.is_empty() {
        None
    } else {
        Some((error_messages, field_errors))
    }
}

fn format_jira_error_summary(
    error_messages: &[String],
    field_errors: &BTreeMap<String, String>,
) -> String {
    let mut parts: Vec<String> = error_messages.to_vec();
    for (field, msg) in field_errors {
        parts.push(format!("{field}: {msg}"));
    }
    truncate_error_body(&parts.join("; "))
}

fn truncate_error_body(body: &str) -> String {
    const MAX_LEN: usize = 300;
    let compact = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.len() <= MAX_LEN {
        compact
    } else {
        let mut out: String = compact.chars().take(MAX_LEN).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue, RETRY_AFTER};

    use super::*;

    #[test]
    fn redacts_authorization_and_cookie_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer secret-pat"));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert("set-cookie", HeaderValue::from_static("JSESSIONID=abc"));

        let redacted = redact_headers(&headers);
        assert!(
            redacted
                .iter()
                .any(|(k, v)| k == "authorization" && v == "<redacted>")
        );
        assert!(
            redacted
                .iter()
                .any(|(k, v)| k == "set-cookie" && v == "<redacted>")
        );
        assert!(
            redacted
                .iter()
                .any(|(k, v)| k == "content-type" && v == "application/json")
        );
    }

    #[test]
    fn auth_scheme_debug_never_exposes_secret() {
        let basic = AuthScheme::Basic {
            username: "alice@example.com".to_string(),
            secret: SecretString::new("never-print-this-token"),
        };
        let rendered = format!("{basic:?}");
        assert!(rendered.contains("alice@example.com"));
        assert!(!rendered.contains("never-print-this-token"));
        assert!(rendered.contains("<redacted>"));

        let bearer = AuthScheme::Bearer {
            token: SecretString::new("never-print-pat"),
        };
        let bearer_dbg = format!("{bearer:?}");
        assert!(!bearer_dbg.contains("never-print-pat"));
        assert!(bearer_dbg.contains("<redacted>"));
    }

    #[test]
    fn parses_retry_after_seconds() {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("2"));
        assert_eq!(parse_retry_after(&headers), Some(Duration::from_secs(2)));

        headers.insert(RETRY_AFTER, HeaderValue::from_static("0"));
        assert_eq!(parse_retry_after(&headers), Some(Duration::from_secs(0)));
    }

    #[test]
    fn auto_auth_picks_basic_when_email_set_and_bearer_otherwise() {
        let cloud_profile = ProfileConfig {
            email: Some("alice@example.com".into()),
            auth: AuthMode::Auto,
            ..ProfileConfig::default()
        };
        let scheme =
            AuthScheme::from_profile(&cloud_profile, SecretString::new("tok")).expect("auto basic");
        assert!(matches!(scheme, AuthScheme::Basic { .. }));

        let dc_profile = ProfileConfig {
            auth: AuthMode::Auto,
            ..ProfileConfig::default()
        };
        let scheme =
            AuthScheme::from_profile(&dc_profile, SecretString::new("pat")).expect("auto bearer");
        assert!(matches!(scheme, AuthScheme::Bearer { .. }));
    }

    #[test]
    fn builds_valid_rfc7578_multipart_file_body() {
        let payload = b"\x89PNG\r\n\x1a\nfake-image-bytes";
        let (boundary, body) =
            build_multipart_file_body("file", "screen \"shot\".png", "image/png", payload);
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with(&format!("--{boundary}\r\n")));
        assert!(text.contains(
            "Content-Disposition: form-data; name=\"file\"; filename=\"screen \\\"shot\\\".png\"\r\n"
        ));
        assert!(text.contains("Content-Type: image/png\r\n\r\n"));
        assert!(text.ends_with(&format!("\r\n--{boundary}--\r\n")));
        assert!(
            body.windows(payload.len())
                .any(|window| window == payload.as_slice())
        );
    }
}
