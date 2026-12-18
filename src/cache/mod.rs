//! Offline-first SQLite cache per profile storing issues, filter searches, comments, and last-seen state.

pub mod changes;
pub mod migrations;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use directories::ProjectDirs;
use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

pub use crate::cache::changes::{
    DetailChangeHighlight, LastSeenRecord, detect_detail_changes, is_issue_changed_since_seen,
    is_status_changed, is_timestamp_newer,
};
pub use crate::cache::migrations::{
    SCHEMA_VERSION, current_schema_version, run_migrations, run_migrations_up_to,
};
use crate::config::{MAX_PANEL_SPLIT, MIN_PANEL_SPLIT, SavedFilter};
use crate::domain::{Comment, DeploymentType, Issue, User};
use crate::media::site_hash;

/// Maximum number of cached full issues preloaded into memory during startup hydration.
const STARTUP_FULL_ISSUE_LIMIT: usize = 500;

/// Metadata keys stored in `profile_meta`.
const META_DEPLOYMENT_TYPE: &str = "deployment_type";
const META_CURRENT_USER: &str = "current_user";
const META_LAST_SYNCED_AT: &str = "last_synced_at";

/// Errors returned by SQLite cache operations.
#[derive(Debug, Error)]
pub enum CacheError {
    /// Underlying SQLite database error.
    #[error("SQLite cache error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// Filesystem error creating the cache directory.
    #[error("cache directory I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON serialization or deserialization error for cached payloads.
    #[error("cache JSON serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// Database schema version is newer than this binary supports.
    #[error("cache database schema version {found} is newer than supported version {supported}")]
    UnsupportedSchemaVersion {
        /// Version found in `PRAGMA user_version`.
        found: u32,
        /// Highest schema version supported by this binary.
        supported: u32,
    },

    /// Internal cache connection mutex was poisoned.
    #[error("cache connection lock poisoned")]
    LockPoisoned,
}

/// Cached issue row retrieved from SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedIssue {
    /// Deserialized domain issue.
    pub issue: Issue,
    /// `true` when loaded from a full `issue(key)` response rather than a list summary.
    pub is_full: bool,
    /// Raw Jira `updated` timestamp stored alongside the JSON payload.
    pub updated: Option<String>,
    /// Unix timestamp (seconds) when this row was cached.
    pub cached_at: i64,
}

/// Cached search result set for a saved filter or JQL query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedSearchResult {
    /// Optional saved filter label associated with this query.
    pub filter_name: Option<String>,
    /// Original JQL query string.
    pub jql: String,
    /// Hydrated issues in the cached result order.
    pub issues: Vec<Issue>,
    /// Optional total issue count reported by Jira.
    pub total: Option<u32>,
    /// Whether the cached search reached the final page.
    pub is_last: bool,
    /// Unix timestamp (seconds) when this search was cached.
    pub cached_at: i64,
}

/// Cached comment list for an issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedComments {
    /// Ordered cached comments.
    pub comments: Vec<Comment>,
    /// Optional total comment count reported by Jira.
    pub total: Option<u32>,
    /// Unix timestamp (seconds) when these comments were cached.
    pub cached_at: i64,
}

/// Persisted per-profile panel split ratios and visibility overrides stored in SQLite (`panel_layout`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PersistedPanelLayout {
    /// Persisted List left-panel percentage (`30..=85`), or `None` to use `[ui].list_split`.
    pub list_split: Option<u16>,
    /// Persisted Detail Overview left-panel percentage (`30..=85`), or `None` to use `[ui].detail_split`.
    pub detail_split: Option<u16>,
    /// Persisted List preview visibility override (`None` = auto, `Some(true)` = shown, `Some(false)` = hidden).
    pub list_visible: Option<bool>,
    /// Persisted Detail Overview right-sidebar visibility override (`None` = auto, `Some(true)` = shown, `Some(false)` = hidden).
    pub detail_visible: Option<bool>,
}

/// Bundle of cached profile data hydrated synchronously on startup for instant UI rendering.
#[derive(Debug, Clone, Default)]
pub struct CacheHydration {
    /// Last detected Jira deployment type (`Cloud`, `DataCenter`, or `Server`).
    pub deployment_type: Option<DeploymentType>,
    /// Last known authenticated Jira user.
    pub current_user: Option<User>,
    /// Unix timestamp (seconds) of the last successful sync with Jira.
    pub last_synced_at: Option<i64>,
    /// Cached search result for the initially active JQL query, if present.
    pub active_search: Option<CachedSearchResult>,
    /// Cached search results for configured saved filters keyed by [`normalize_jql_key`].
    pub filter_searches: HashMap<String, CachedSearchResult>,
    /// Cached full issues preloaded for instant responsive preview and offline detail opening.
    pub full_issues: HashMap<String, Issue>,
    /// Cached comment lists keyed by issue key.
    pub comments_by_issue: HashMap<String, CachedComments>,
    /// Per-issue last-seen records for change-since-last-seen dots and highlights.
    pub last_seen: HashMap<String, LastSeenRecord>,
    /// Persisted panel split ratios and right-panel visibility overrides, if previously saved.
    pub panel_layout: Option<PersistedPanelLayout>,
}

/// Thread-safe per-profile SQLite cache backed by `rusqlite` (bundled SQLite).
#[derive(Debug)]
pub struct CacheStore {
    conn: Mutex<Connection>,
    path: Option<PathBuf>,
}

impl CacheStore {
    /// Opens or creates a SQLite cache database at `path` and runs forward migrations.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, CacheError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut conn = Connection::open(&path)?;
        configure_connection(&conn)?;
        run_migrations(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path: Some(path),
        })
    }

    /// Opens or creates the default SQLite cache file for a named profile and Jira site URL.
    pub fn open_for_profile(profile_name: &str, base_url: &str) -> Result<Self, CacheError> {
        let path = default_profile_cache_path(profile_name, base_url);
        Self::open(path)
    }

    /// Opens or creates a per-profile SQLite cache file inside an explicit cache root directory.
    pub fn open_for_profile_in(
        cache_root: &Path,
        profile_name: &str,
        base_url: &str,
    ) -> Result<Self, CacheError> {
        let path = profile_cache_path_in(cache_root, profile_name, base_url);
        Self::open(path)
    }

    /// Opens an ephemeral in-memory SQLite cache database and runs migrations (for tests).
    pub fn open_in_memory() -> Result<Self, CacheError> {
        let mut conn = Connection::open_in_memory()?;
        configure_connection(&conn)?;
        run_migrations(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path: None,
        })
    }

    /// Returns the on-disk database path when backed by a file (`None` for in-memory stores).
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Returns the active SQLite schema version (`PRAGMA user_version`).
    pub fn schema_version(&self) -> Result<u32, CacheError> {
        let conn = self.lock_conn()?;
        current_schema_version(&conn)
    }

    /// Persists the detected Jira [`DeploymentType`] for offline startup fallback.
    pub fn save_deployment_type(
        &self,
        deployment: DeploymentType,
        now_unix_secs: i64,
    ) -> Result<(), CacheError> {
        let serialized = serde_json::to_string(&deployment)?;
        self.set_meta(META_DEPLOYMENT_TYPE, &serialized, now_unix_secs)
    }

    /// Loads the cached Jira [`DeploymentType`], if previously stored.
    pub fn get_deployment_type(&self) -> Result<Option<DeploymentType>, CacheError> {
        let Some(raw) = self.get_meta(META_DEPLOYMENT_TYPE)? else {
            return Ok(None);
        };
        Ok(serde_json::from_str(&raw).ok())
    }

    /// Persists the authenticated [`User`] profile metadata.
    pub fn save_current_user(&self, user: &User, now_unix_secs: i64) -> Result<(), CacheError> {
        let serialized = serde_json::to_string(user)?;
        self.set_meta(META_CURRENT_USER, &serialized, now_unix_secs)
    }

    /// Loads the cached authenticated [`User`], if previously stored.
    pub fn get_current_user(&self) -> Result<Option<User>, CacheError> {
        let Some(raw) = self.get_meta(META_CURRENT_USER)? else {
            return Ok(None);
        };
        Ok(serde_json::from_str(&raw).ok())
    }

    /// Persists the Unix timestamp (seconds) of the last successful Jira network sync.
    pub fn save_last_synced_at(&self, now_unix_secs: i64) -> Result<(), CacheError> {
        self.set_meta(
            META_LAST_SYNCED_AT,
            &now_unix_secs.to_string(),
            now_unix_secs,
        )
    }

    /// Loads the Unix timestamp (seconds) of the last successful Jira network sync.
    pub fn get_last_synced_at(&self) -> Result<Option<i64>, CacheError> {
        let Some(raw) = self.get_meta(META_LAST_SYNCED_AT)? else {
            return Ok(None);
        };
        Ok(raw.parse::<i64>().ok())
    }

    /// Upserts a fully loaded issue (`is_full = 1`) and syncs its embedded comments if present.
    pub fn upsert_issue_full(&self, issue: &Issue, now_unix_secs: i64) -> Result<(), CacheError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        upsert_issue_full_tx(&tx, issue, now_unix_secs)?;
        set_meta_tx(
            &tx,
            META_LAST_SYNCED_AT,
            &now_unix_secs.to_string(),
            now_unix_secs,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Upserts a summary issue from search results without destroying previously cached full details.
    pub fn upsert_issue_summary(
        &self,
        issue: &Issue,
        now_unix_secs: i64,
    ) -> Result<(), CacheError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        upsert_issue_summary_tx(&tx, issue, now_unix_secs)?;
        tx.commit()?;
        Ok(())
    }

    /// Retrieves a cached issue by key.
    pub fn get_issue(&self, issue_key: &str) -> Result<Option<CachedIssue>, CacheError> {
        let conn = self.lock_conn()?;
        get_issue_conn(&conn, issue_key)
    }

    /// Lists up to `limit` most recently cached full issues (`is_full = 1`).
    pub fn list_full_issues(&self, limit: usize) -> Result<Vec<Issue>, CacheError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT issue_json FROM issues WHERE is_full = 1 ORDER BY cached_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let raw = row?;
            if let Ok(issue) = serde_json::from_str::<Issue>(&raw) {
                out.push(issue);
            }
        }
        Ok(out)
    }

    /// Saves page 1 of a JQL/filter search result and upserts all returned summary issues.
    pub fn save_search_results(
        &self,
        filter_name: Option<&str>,
        jql: &str,
        issues: &[Issue],
        total: Option<u32>,
        is_last: bool,
        now_unix_secs: i64,
    ) -> Result<(), CacheError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;

        let mut keys = Vec::with_capacity(issues.len());
        let mut seen = HashSet::with_capacity(issues.len());
        for issue in issues {
            upsert_issue_summary_tx(&tx, issue, now_unix_secs)?;
            if !issue.key.is_empty() && seen.insert(issue.key.clone()) {
                keys.push(issue.key.clone());
            }
        }

        let filter_key = normalize_jql_key(jql);
        let keys_json = serde_json::to_string(&keys)?;
        tx.execute(
            r#"
            INSERT INTO search_results (
                filter_key, filter_name, jql, issue_keys_json, total, is_last, cached_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(filter_key) DO UPDATE SET
                filter_name = COALESCE(excluded.filter_name, search_results.filter_name),
                jql = excluded.jql,
                issue_keys_json = excluded.issue_keys_json,
                total = excluded.total,
                is_last = excluded.is_last,
                cached_at = excluded.cached_at
            "#,
            params![
                filter_key,
                filter_name,
                jql,
                keys_json,
                total.map(i64::from),
                i64::from(is_last),
                now_unix_secs,
            ],
        )?;
        set_meta_tx(
            &tx,
            META_LAST_SYNCED_AT,
            &now_unix_secs.to_string(),
            now_unix_secs,
        )?;

        tx.commit()?;
        Ok(())
    }

    /// Appends subsequent paginated search results to an existing cached filter query.
    pub fn append_search_results(
        &self,
        jql: &str,
        new_issues: &[Issue],
        total: Option<u32>,
        is_last: bool,
        now_unix_secs: i64,
    ) -> Result<(), CacheError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;

        let filter_key = normalize_jql_key(jql);
        let existing_keys_raw: Option<String> = tx
            .query_row(
                "SELECT issue_keys_json FROM search_results WHERE filter_key = ?1",
                params![&filter_key],
                |row| row.get(0),
            )
            .optional()?;

        let mut keys: Vec<String> = existing_keys_raw
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        let mut seen: HashSet<String> = keys.iter().cloned().collect();

        for issue in new_issues {
            upsert_issue_summary_tx(&tx, issue, now_unix_secs)?;
            if !issue.key.is_empty() && seen.insert(issue.key.clone()) {
                keys.push(issue.key.clone());
            }
        }

        let keys_json = serde_json::to_string(&keys)?;
        tx.execute(
            r#"
            INSERT INTO search_results (
                filter_key, filter_name, jql, issue_keys_json, total, is_last, cached_at
            ) VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(filter_key) DO UPDATE SET
                issue_keys_json = excluded.issue_keys_json,
                total = COALESCE(excluded.total, search_results.total),
                is_last = excluded.is_last,
                cached_at = excluded.cached_at
            "#,
            params![
                filter_key,
                jql,
                keys_json,
                total.map(i64::from),
                i64::from(is_last),
                now_unix_secs,
            ],
        )?;
        set_meta_tx(
            &tx,
            META_LAST_SYNCED_AT,
            &now_unix_secs.to_string(),
            now_unix_secs,
        )?;

        tx.commit()?;
        Ok(())
    }

    /// Loads cached search results for `jql`, hydrating each issue from the `issues` table.
    pub fn get_search_results(&self, jql: &str) -> Result<Option<CachedSearchResult>, CacheError> {
        let conn = self.lock_conn()?;
        get_search_results_conn(&conn, jql)
    }

    /// Replaces cached comments for `issue_key` with `comments` (page 1 refresh).
    pub fn save_comments(
        &self,
        issue_key: &str,
        comments: &[Comment],
        total: Option<u32>,
        now_unix_secs: i64,
    ) -> Result<(), CacheError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        replace_comments_tx(&tx, issue_key, comments, total, now_unix_secs)?;
        set_meta_tx(
            &tx,
            META_LAST_SYNCED_AT,
            &now_unix_secs.to_string(),
            now_unix_secs,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Appends paginated comments for `issue_key`, preserving order without duplicating IDs.
    pub fn append_comments(
        &self,
        issue_key: &str,
        comments: &[Comment],
        total: Option<u32>,
        now_unix_secs: i64,
    ) -> Result<(), CacheError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;

        let mut existing = get_comments_conn(&tx, issue_key)?
            .map(|c| c.comments)
            .unwrap_or_default();
        let mut by_id: HashMap<String, usize> = existing
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.id.is_empty())
            .map(|(idx, c)| (c.id.clone(), idx))
            .collect();

        for comment in comments {
            if !comment.id.is_empty()
                && let Some(&idx) = by_id.get(&comment.id)
            {
                existing[idx] = comment.clone();
            } else {
                let idx = existing.len();
                if !comment.id.is_empty() {
                    by_id.insert(comment.id.clone(), idx);
                }
                existing.push(comment.clone());
            }
        }

        let effective_total = total.or(Some(existing.len() as u32));
        replace_comments_tx(&tx, issue_key, &existing, effective_total, now_unix_secs)?;
        set_meta_tx(
            &tx,
            META_LAST_SYNCED_AT,
            &now_unix_secs.to_string(),
            now_unix_secs,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Loads cached comments for `issue_key` in display order.
    pub fn get_comments(&self, issue_key: &str) -> Result<Option<CachedComments>, CacheError> {
        let conn = self.lock_conn()?;
        get_comments_conn(&conn, issue_key)
    }

    /// Inserts or updates the [`LastSeenRecord`] for an issue.
    pub fn upsert_last_seen(&self, record: &LastSeenRecord) -> Result<(), CacheError> {
        let conn = self.lock_conn()?;
        let ids_json = serde_json::to_string(&record.seen_comment_ids)?;
        conn.execute(
            r#"
            INSERT INTO last_seen (
                issue_key, seen_at, last_updated, last_status, last_comment_count, seen_comment_ids_json
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(issue_key) DO UPDATE SET
                seen_at = excluded.seen_at,
                last_updated = excluded.last_updated,
                last_status = excluded.last_status,
                last_comment_count = excluded.last_comment_count,
                seen_comment_ids_json = excluded.seen_comment_ids_json
            "#,
            params![
                record.issue_key,
                record.seen_at,
                record.last_updated,
                record.last_status,
                record.last_comment_count as i64,
                ids_json,
            ],
        )?;
        Ok(())
    }

    /// Loads the [`LastSeenRecord`] for a single issue key, if previously viewed.
    pub fn get_last_seen(&self, issue_key: &str) -> Result<Option<LastSeenRecord>, CacheError> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                r#"
                SELECT issue_key, seen_at, last_updated, last_status, last_comment_count, seen_comment_ids_json
                FROM last_seen
                WHERE issue_key = ?1
                "#,
                params![issue_key],
                row_to_last_seen,
            )
            .optional()?;
        Ok(row)
    }

    /// Loads all [`LastSeenRecord`] entries for this profile.
    pub fn list_all_last_seen(&self) -> Result<HashMap<String, LastSeenRecord>, CacheError> {
        let conn = self.lock_conn()?;
        list_all_last_seen_conn(&conn)
    }

    /// Persists panel split ratios and visibility overrides for this profile.
    pub fn save_panel_layout(
        &self,
        layout: &PersistedPanelLayout,
        now_unix_secs: i64,
    ) -> Result<(), CacheError> {
        let conn = self.lock_conn()?;
        conn.execute(
            r#"
            INSERT INTO panel_layout (
                id, list_split, detail_split, list_visible, detail_visible, updated_at
            ) VALUES (1, ?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(id) DO UPDATE SET
                list_split = excluded.list_split,
                detail_split = excluded.detail_split,
                list_visible = excluded.list_visible,
                detail_visible = excluded.detail_visible,
                updated_at = excluded.updated_at
            "#,
            params![
                layout
                    .list_split
                    .map(|v| i64::from(v.clamp(MIN_PANEL_SPLIT, MAX_PANEL_SPLIT))),
                layout
                    .detail_split
                    .map(|v| i64::from(v.clamp(MIN_PANEL_SPLIT, MAX_PANEL_SPLIT))),
                layout.list_visible.map(i64::from),
                layout.detail_visible.map(i64::from),
                now_unix_secs,
            ],
        )?;
        Ok(())
    }

    /// Loads previously persisted panel split ratios and visibility overrides, if any.
    pub fn load_panel_layout(&self) -> Result<Option<PersistedPanelLayout>, CacheError> {
        let conn = self.lock_conn()?;
        load_panel_layout_conn(&conn)
    }

    /// Loads all startup hydration data for `filters` and `active_jql` in a single pass.
    pub fn load_hydration(
        &self,
        filters: &[SavedFilter],
        active_jql: &str,
    ) -> Result<CacheHydration, CacheError> {
        let conn = self.lock_conn()?;

        let deployment_type = get_meta_conn(&conn, META_DEPLOYMENT_TYPE)?
            .and_then(|raw| serde_json::from_str::<DeploymentType>(&raw).ok());
        let current_user = get_meta_conn(&conn, META_CURRENT_USER)?
            .and_then(|raw| serde_json::from_str::<User>(&raw).ok());
        let last_synced_at =
            get_meta_conn(&conn, META_LAST_SYNCED_AT)?.and_then(|raw| raw.parse::<i64>().ok());
        let last_seen = list_all_last_seen_conn(&conn)?;
        let panel_layout = load_panel_layout_conn(&conn)?;

        let mut filter_searches = HashMap::new();
        for filter in filters {
            if let Some(res) = get_search_results_conn(&conn, &filter.jql)? {
                filter_searches.insert(normalize_jql_key(&filter.jql), res);
            }
        }

        let active_key = normalize_jql_key(active_jql);
        let active_search = if let Some(existing) = filter_searches.get(&active_key) {
            Some(existing.clone())
        } else {
            let loaded = get_search_results_conn(&conn, active_jql)?;
            if let Some(res) = &loaded {
                filter_searches.insert(active_key, res.clone());
            }
            loaded
        };

        let mut full_issues = HashMap::new();
        {
            let mut stmt = conn.prepare(
                "SELECT issue_json FROM issues WHERE is_full = 1 ORDER BY cached_at DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![STARTUP_FULL_ISSUE_LIMIT as i64], |row| {
                row.get::<_, String>(0)
            })?;
            for row in rows {
                let raw = row?;
                if let Ok(issue) = serde_json::from_str::<Issue>(&raw)
                    && !issue.key.is_empty()
                {
                    full_issues.insert(issue.key.clone(), issue);
                }
            }
        }

        // Preload cached comments for issues present in hydrated searches or full issues.
        let mut comment_keys: HashSet<String> = full_issues.keys().cloned().collect();
        for search in filter_searches.values() {
            for issue in &search.issues {
                if !issue.key.is_empty() {
                    comment_keys.insert(issue.key.clone());
                }
            }
        }
        let mut comments_by_issue = HashMap::new();
        for key in comment_keys {
            if let Some(cached) = get_comments_conn(&conn, &key)? {
                comments_by_issue.insert(key, cached);
            }
        }

        Ok(CacheHydration {
            deployment_type,
            current_user,
            last_synced_at,
            active_search,
            filter_searches,
            full_issues,
            comments_by_issue,
            last_seen,
            panel_layout,
        })
    }

    fn set_meta(&self, key: &str, value: &str, now_unix_secs: i64) -> Result<(), CacheError> {
        let conn = self.lock_conn()?;
        set_meta_tx(&conn, key, value, now_unix_secs)
    }

    fn get_meta(&self, key: &str) -> Result<Option<String>, CacheError> {
        let conn = self.lock_conn()?;
        get_meta_conn(&conn, key)
    }

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, CacheError> {
        self.conn.lock().map_err(|_| CacheError::LockPoisoned)
    }
}

/// Computes the default per-profile SQLite path `<cache_dir>/jtui/cache/<profile>-<site-hash>.sqlite`.
#[must_use]
pub fn default_profile_cache_path(profile_name: &str, base_url: &str) -> PathBuf {
    let base = ProjectDirs::from("", "", "jtui")
        .map(|proj| proj.cache_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("jtui"));
    profile_cache_path_in(&base, profile_name, base_url)
}

/// Computes the per-profile SQLite cache path under an explicit `cache_root` directory.
#[must_use]
pub fn profile_cache_path_in(cache_root: &Path, profile_name: &str, base_url: &str) -> PathBuf {
    let safe_profile = sanitize_profile_name(profile_name);
    let hash = site_hash(base_url);
    cache_root
        .join("cache")
        .join(format!("{safe_profile}-{hash}.sqlite"))
}

/// Normalizes a JQL query string into a canonical lookup key for cached search results.
#[must_use]
pub fn normalize_jql_key(jql: &str) -> String {
    jql.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Merges fresh summary fields from a search result into an existing full cached issue
/// without losing previously loaded rich description, comments, attachments, subtasks, or links.
#[must_use]
pub fn merge_summary_into_full(existing: &Issue, summary: &Issue) -> Issue {
    let mut merged = summary.clone();
    if merged.description.is_empty() && !existing.description.is_empty() {
        merged.description = existing.description.clone();
    }
    if merged.raw_description.is_none() && existing.raw_description.is_some() {
        merged.raw_description = existing.raw_description.clone();
    }
    if merged.comments.is_empty() && !existing.comments.is_empty() {
        merged.comments = existing.comments.clone();
    }
    if merged.attachments.is_empty() && !existing.attachments.is_empty() {
        merged.attachments = existing.attachments.clone();
    }
    if merged.subtasks.is_empty() && !existing.subtasks.is_empty() {
        merged.subtasks = existing.subtasks.clone();
    }
    if merged.links.is_empty() && !existing.links.is_empty() {
        merged.links = existing.links.clone();
    }
    if merged.parent.is_none() && existing.parent.is_some() {
        merged.parent = existing.parent.clone();
    }
    if merged.sprint.is_none() && existing.sprint.is_some() {
        merged.sprint = existing.sprint.clone();
    }
    merged.comment_count = merged.comment_count.max(merged.comments.len());
    merged.attachment_count = merged.attachment_count.max(merged.attachments.len());
    if merged.image_count == 0 && !merged.attachments.is_empty() {
        merged.image_count = merged.attachments.iter().filter(|a| a.is_image()).count();
    }
    merged
}

fn sanitize_profile_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

fn configure_connection(conn: &Connection) -> Result<(), CacheError> {
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;",
    )?;
    Ok(())
}

fn set_meta_tx(
    conn: &Connection,
    key: &str,
    value: &str,
    now_unix_secs: i64,
) -> Result<(), CacheError> {
    conn.execute(
        r#"
        INSERT INTO profile_meta (key, value, updated_at)
        VALUES (?1, ?2, ?3)
        ON CONFLICT(key) DO UPDATE SET
            value = excluded.value,
            updated_at = excluded.updated_at
        "#,
        params![key, value, now_unix_secs],
    )?;
    Ok(())
}

fn get_meta_conn(conn: &Connection, key: &str) -> Result<Option<String>, CacheError> {
    let value = conn
        .query_row(
            "SELECT value FROM profile_meta WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value)
}

fn upsert_issue_full_tx(
    conn: &Connection,
    issue: &Issue,
    now_unix_secs: i64,
) -> Result<(), CacheError> {
    if issue.key.is_empty() {
        return Ok(());
    }
    let json = serde_json::to_string(issue)?;
    conn.execute(
        r#"
        INSERT INTO issues (issue_key, issue_json, updated, is_full, cached_at)
        VALUES (?1, ?2, ?3, 1, ?4)
        ON CONFLICT(issue_key) DO UPDATE SET
            issue_json = excluded.issue_json,
            updated = excluded.updated,
            is_full = 1,
            cached_at = excluded.cached_at
        "#,
        params![issue.key, json, issue.updated, now_unix_secs],
    )?;

    if !issue.comments.is_empty() || issue.comment_count == 0 {
        let total = Some(issue.comment_count.max(issue.comments.len()) as u32);
        replace_comments_tx(conn, &issue.key, &issue.comments, total, now_unix_secs)?;
    }
    Ok(())
}

fn upsert_issue_summary_tx(
    conn: &Connection,
    summary: &Issue,
    now_unix_secs: i64,
) -> Result<(), CacheError> {
    if summary.key.is_empty() {
        return Ok(());
    }
    let existing = get_issue_conn(conn, &summary.key)?;
    let (to_store, is_full) = match existing {
        Some(prev) if prev.is_full => {
            let same_version =
                !is_timestamp_newer(summary.updated.as_deref(), prev.updated.as_deref())
                    && !is_status_changed(&summary.status, Some(&prev.issue.status));
            let merged = merge_summary_into_full(&prev.issue, summary);
            (merged, same_version)
        }
        _ => (summary.clone(), false),
    };

    let json = serde_json::to_string(&to_store)?;
    conn.execute(
        r#"
        INSERT INTO issues (issue_key, issue_json, updated, is_full, cached_at)
        VALUES (?1, ?2, ?3, ?4, ?5)
        ON CONFLICT(issue_key) DO UPDATE SET
            issue_json = excluded.issue_json,
            updated = excluded.updated,
            is_full = excluded.is_full,
            cached_at = excluded.cached_at
        "#,
        params![
            to_store.key,
            json,
            to_store.updated,
            i64::from(is_full),
            now_unix_secs,
        ],
    )?;
    Ok(())
}

fn get_issue_conn(conn: &Connection, issue_key: &str) -> Result<Option<CachedIssue>, CacheError> {
    let row = conn
        .query_row(
            "SELECT issue_json, updated, is_full, cached_at FROM issues WHERE issue_key = ?1",
            params![issue_key],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;

    let Some((json, updated, is_full, cached_at)) = row else {
        return Ok(None);
    };
    let issue: Issue = serde_json::from_str(&json)?;
    Ok(Some(CachedIssue {
        issue,
        is_full: is_full != 0,
        updated,
        cached_at,
    }))
}

fn get_search_results_conn(
    conn: &Connection,
    jql: &str,
) -> Result<Option<CachedSearchResult>, CacheError> {
    let filter_key = normalize_jql_key(jql);
    let row = conn
        .query_row(
            r#"
            SELECT filter_name, jql, issue_keys_json, total, is_last, cached_at
            FROM search_results
            WHERE filter_key = ?1
            "#,
            params![filter_key],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()?;

    let Some((filter_name, stored_jql, keys_json, total, is_last, cached_at)) = row else {
        return Ok(None);
    };

    let keys: Vec<String> = serde_json::from_str(&keys_json)?;
    let mut issues = Vec::with_capacity(keys.len());
    for key in keys {
        if let Some(cached) = get_issue_conn(conn, &key)? {
            issues.push(cached.issue);
        }
    }

    Ok(Some(CachedSearchResult {
        filter_name,
        jql: stored_jql,
        issues,
        total: total.and_then(|t| u32::try_from(t).ok()),
        is_last: is_last != 0,
        cached_at,
    }))
}

fn replace_comments_tx(
    conn: &Connection,
    issue_key: &str,
    comments: &[Comment],
    total: Option<u32>,
    now_unix_secs: i64,
) -> Result<(), CacheError> {
    conn.execute(
        "DELETE FROM comments WHERE issue_key = ?1",
        params![issue_key],
    )?;
    {
        let mut stmt = conn.prepare(
            r#"
            INSERT INTO comments (
                issue_key, comment_id, position, comment_json, created, updated, cached_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(issue_key, comment_id) DO UPDATE SET
                position = excluded.position,
                comment_json = excluded.comment_json,
                created = excluded.created,
                updated = excluded.updated,
                cached_at = excluded.cached_at
            "#,
        )?;
        for (idx, comment) in comments.iter().enumerate() {
            let comment_id = if comment.id.is_empty() {
                format!("pos-{idx}")
            } else {
                comment.id.clone()
            };
            let json = serde_json::to_string(comment)?;
            stmt.execute(params![
                issue_key,
                comment_id,
                idx as i64,
                json,
                comment.created,
                comment.updated,
                now_unix_secs,
            ])?;
        }
    }

    let effective_total = total.or(Some(comments.len() as u32));
    conn.execute(
        r#"
        INSERT INTO comment_meta (issue_key, total, cached_at)
        VALUES (?1, ?2, ?3)
        ON CONFLICT(issue_key) DO UPDATE SET
            total = excluded.total,
            cached_at = excluded.cached_at
        "#,
        params![issue_key, effective_total.map(i64::from), now_unix_secs],
    )?;
    Ok(())
}

fn get_comments_conn(
    conn: &Connection,
    issue_key: &str,
) -> Result<Option<CachedComments>, CacheError> {
    let meta = conn
        .query_row(
            "SELECT total, cached_at FROM comment_meta WHERE issue_key = ?1",
            params![issue_key],
            |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?;

    let mut stmt = conn.prepare(
        "SELECT comment_json, cached_at FROM comments WHERE issue_key = ?1 ORDER BY position ASC",
    )?;
    let rows = stmt.query_map(params![issue_key], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;

    let mut comments = Vec::new();
    let mut latest_cached_at: Option<i64> = None;
    for row in rows {
        let (json, cached_at) = row?;
        latest_cached_at = Some(latest_cached_at.map_or(cached_at, |cur| cur.max(cached_at)));
        if let Ok(comment) = serde_json::from_str::<Comment>(&json) {
            comments.push(comment);
        }
    }

    if comments.is_empty() && meta.is_none() {
        return Ok(None);
    }

    let (total, cached_at) = match meta {
        Some((tot, ts)) => (tot.and_then(|t| u32::try_from(t).ok()), ts),
        None => (
            Some(comments.len() as u32),
            latest_cached_at.unwrap_or_default(),
        ),
    };

    Ok(Some(CachedComments {
        comments,
        total,
        cached_at,
    }))
}

fn load_panel_layout_conn(conn: &Connection) -> Result<Option<PersistedPanelLayout>, CacheError> {
    let row = conn
        .query_row(
            r#"
            SELECT list_split, detail_split, list_visible, detail_visible
            FROM panel_layout
            WHERE id = 1
            "#,
            [],
            |row| {
                Ok((
                    row.get::<_, Option<i64>>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            },
        )
        .optional()?;

    let Some((list_split, detail_split, list_visible, detail_visible)) = row else {
        return Ok(None);
    };

    let clamp_opt_split = |raw: Option<i64>| -> Option<u16> {
        raw.map(|v| {
            let clamped = v.clamp(i64::from(MIN_PANEL_SPLIT), i64::from(MAX_PANEL_SPLIT));
            clamped as u16
        })
    };

    Ok(Some(PersistedPanelLayout {
        list_split: clamp_opt_split(list_split),
        detail_split: clamp_opt_split(detail_split),
        list_visible: list_visible.map(|v| v != 0),
        detail_visible: detail_visible.map(|v| v != 0),
    }))
}

fn list_all_last_seen_conn(
    conn: &Connection,
) -> Result<HashMap<String, LastSeenRecord>, CacheError> {
    let mut stmt = conn.prepare(
        r#"
        SELECT issue_key, seen_at, last_updated, last_status, last_comment_count, seen_comment_ids_json
        FROM last_seen
        "#,
    )?;
    let rows = stmt.query_map([], row_to_last_seen)?;
    let mut map = HashMap::new();
    for row in rows {
        let rec = row?;
        map.insert(rec.issue_key.clone(), rec);
    }
    Ok(map)
}

fn row_to_last_seen(row: &rusqlite::Row<'_>) -> Result<LastSeenRecord, rusqlite::Error> {
    let ids_raw: String = row.get(5)?;
    let seen_comment_ids: Vec<String> = serde_json::from_str(&ids_raw).unwrap_or_default();
    let count_raw: i64 = row.get(4)?;
    Ok(LastSeenRecord {
        issue_key: row.get(0)?,
        seen_at: row.get(1)?,
        last_updated: row.get(2)?,
        last_status: row.get(3)?,
        last_comment_count: usize::try_from(count_raw).unwrap_or(0),
        seen_comment_ids,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{BlockNode, Doc, Inline, StatusCategory};

    fn sample_issue(key: &str, status: &str, updated: &str, with_desc: bool) -> Issue {
        Issue {
            key: key.to_string(),
            id: format!("id-{key}"),
            summary: format!("Summary for {key}"),
            issue_type: "Bug".to_string(),
            status: status.to_string(),
            status_category: StatusCategory::from_jira(None, status),
            updated: Some(updated.to_string()),
            description: if with_desc {
                Doc::new(vec![BlockNode::Paragraph(vec![Inline::plain(
                    "Detailed description",
                )])])
            } else {
                Doc::default()
            },
            ..Issue::default()
        }
    }

    #[test]
    fn profile_cache_path_sanitizes_profile_and_isolates_profiles() {
        let work = default_profile_cache_path("Work / Prod", "https://site-a.example.net/");
        let personal = default_profile_cache_path("personal", "https://site-a.example.net");
        assert_ne!(work, personal);
        let file = work.file_name().and_then(|s| s.to_str()).expect("filename");
        assert!(file.starts_with("work___prod-"));
        assert!(file.ends_with(".sqlite"));
    }

    #[test]
    fn summary_upsert_preserves_cached_full_description() {
        let store = CacheStore::open_in_memory().expect("in-memory store");
        let full = sample_issue("PROJ-10", "In Progress", "2026-12-17T08:00:00Z", true);
        store
            .upsert_issue_full(&full, 1_700_000_000)
            .expect("upsert full");

        // Same timestamp summary keeps is_full = true and preserves description.
        let summary_same = sample_issue("PROJ-10", "In Progress", "2026-12-17T08:00:00Z", false);
        store
            .upsert_issue_summary(&summary_same, 1_700_000_100)
            .expect("upsert summary same");
        let cached = store
            .get_issue("PROJ-10")
            .expect("get")
            .expect("issue exists");
        assert!(cached.is_full);
        assert_eq!(
            cached.issue.description.plain_text(),
            "Detailed description"
        );

        // Newer timestamp summary keeps description for offline viewing but marks is_full = false.
        let summary_newer = sample_issue("PROJ-10", "In Review", "2026-12-17T09:00:00Z", false);
        store
            .upsert_issue_summary(&summary_newer, 1_700_000_200)
            .expect("upsert summary newer");
        let cached = store
            .get_issue("PROJ-10")
            .expect("get")
            .expect("issue exists");
        assert!(!cached.is_full);
        assert_eq!(cached.issue.status, "In Review");
        assert_eq!(
            cached.issue.description.plain_text(),
            "Detailed description"
        );
    }

    #[test]
    fn normalizes_jql_whitespace_for_filter_cache_keys() {
        assert_eq!(
            normalize_jql_key("  project = PROJ   ORDER BY   updated DESC \n"),
            "project = PROJ ORDER BY updated DESC"
        );
    }
}
