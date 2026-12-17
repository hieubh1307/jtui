//! Versioned SQLite schema migrations for the per-profile local cache.

use rusqlite::Connection;

use crate::cache::CacheError;

/// Latest supported SQLite cache schema version stored in `PRAGMA user_version`.
pub const SCHEMA_VERSION: u32 = 3;

/// Reads the current SQLite schema version from `PRAGMA user_version`.
pub fn current_schema_version(conn: &Connection) -> Result<u32, CacheError> {
    let version: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    Ok(version)
}

/// Migrates `conn` forward to [`SCHEMA_VERSION`], returning the resulting schema version.
pub fn run_migrations(conn: &mut Connection) -> Result<u32, CacheError> {
    run_migrations_up_to(conn, SCHEMA_VERSION)
}

/// Migrates `conn` forward up to `target_version` (bounded by [`SCHEMA_VERSION`]).
pub fn run_migrations_up_to(conn: &mut Connection, target_version: u32) -> Result<u32, CacheError> {
    let current = current_schema_version(conn)?;
    if current > SCHEMA_VERSION {
        return Err(CacheError::UnsupportedSchemaVersion {
            found: current,
            supported: SCHEMA_VERSION,
        });
    }

    let capped_target = target_version.min(SCHEMA_VERSION);
    let mut version = current;

    if version < 1 && capped_target >= 1 {
        migrate_v0_to_v1(conn)?;
        version = 1;
    }

    if version < 2 && capped_target >= 2 {
        migrate_v1_to_v2(conn)?;
        version = 2;
    }

    if version < 3 && capped_target >= 3 {
        migrate_v2_to_v3(conn)?;
        version = 3;
    }

    Ok(version)
}

fn migrate_v0_to_v1(conn: &mut Connection) -> Result<(), CacheError> {
    let tx = conn.transaction()?;
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS profile_meta (
            key        TEXT PRIMARY KEY,
            value      TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS issues (
            issue_key  TEXT PRIMARY KEY,
            issue_json TEXT NOT NULL,
            updated    TEXT,
            is_full    INTEGER NOT NULL DEFAULT 0,
            cached_at  INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS search_results (
            filter_key      TEXT PRIMARY KEY,
            filter_name     TEXT,
            jql             TEXT NOT NULL,
            issue_keys_json TEXT NOT NULL,
            total           INTEGER,
            is_last         INTEGER NOT NULL DEFAULT 1,
            cached_at       INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS comments (
            issue_key    TEXT NOT NULL,
            comment_id   TEXT NOT NULL,
            position     INTEGER NOT NULL,
            comment_json TEXT NOT NULL,
            created      TEXT,
            updated      TEXT,
            cached_at    INTEGER NOT NULL,
            PRIMARY KEY (issue_key, comment_id)
        );

        CREATE INDEX IF NOT EXISTS idx_comments_issue_pos
            ON comments (issue_key, position);

        CREATE TABLE IF NOT EXISTS last_seen (
            issue_key          TEXT PRIMARY KEY,
            seen_at            INTEGER NOT NULL,
            last_updated       TEXT,
            last_status        TEXT,
            last_comment_count INTEGER NOT NULL DEFAULT 0
        );

        PRAGMA user_version = 1;
        "#,
    )?;
    tx.commit()?;
    Ok(())
}

fn migrate_v1_to_v2(conn: &mut Connection) -> Result<(), CacheError> {
    let tx = conn.transaction()?;

    // Guard against partially-migrated databases that already have `seen_comment_ids_json`.
    let has_seen_comment_ids = table_has_column(&tx, "last_seen", "seen_comment_ids_json")?;
    if !has_seen_comment_ids {
        tx.execute(
            "ALTER TABLE last_seen ADD COLUMN seen_comment_ids_json TEXT NOT NULL DEFAULT '[]'",
            [],
        )?;
    }

    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS comment_meta (
            issue_key TEXT PRIMARY KEY,
            total     INTEGER,
            cached_at INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_issues_updated
            ON issues (updated);

        CREATE INDEX IF NOT EXISTS idx_issues_full_cached
            ON issues (is_full, cached_at DESC);

        PRAGMA user_version = 2;
        "#,
    )?;
    tx.commit()?;
    Ok(())
}

fn migrate_v2_to_v3(conn: &mut Connection) -> Result<(), CacheError> {
    let tx = conn.transaction()?;
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS panel_layout (
            id             INTEGER PRIMARY KEY CHECK (id = 1),
            list_split     INTEGER,
            detail_split   INTEGER,
            list_visible   INTEGER,
            detail_visible INTEGER,
            updated_at     INTEGER NOT NULL
        );

        PRAGMA user_version = 3;
        "#,
    )?;
    tx.commit()?;
    Ok(())
}

fn table_has_column(
    conn: &Connection,
    table_name: &str,
    column_name: &str,
) -> Result<bool, rusqlite::Error> {
    let sql = format!("PRAGMA table_info({table_name})");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column_name {
            return Ok(true);
        }
    }
    Ok(false)
}
