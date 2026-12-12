use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

use crate::types::RawItem;

#[derive(Debug, Clone)]
// M2 surface: used by the scoring/compile pipeline and its tests, not yet
// by the binary — allowed until M2 lands (same convention as types.rs).
#[allow(dead_code)]
pub struct StoredItem {
    pub url: String,
    pub title: String,
    pub source: String,
    pub kind: crate::types::Kind,
    pub published_at: Option<String>,
    pub fetched_at: String,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS items (
  id INTEGER PRIMARY KEY,
  url TEXT NOT NULL UNIQUE,
  title TEXT NOT NULL,
  source TEXT NOT NULL,
  kind TEXT NOT NULL,
  published_at TEXT,
  summary TEXT,
  fetched_at TEXT NOT NULL,
  score INTEGER,
  briefed_on TEXT
);
CREATE INDEX IF NOT EXISTS idx_items_published ON items(published_at);
";

/// Create/open the database file and ensure the schema exists.
pub fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating data dir {}", parent.display()))?;
    }
    let conn =
        Connection::open(path).with_context(|| format!("opening database {}", path.display()))?;
    // A second process (impatient re-run, overlapping cron) waits instead of
    // failing the whole collect with an immediate SQLITE_BUSY.
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .context("setting busy_timeout")?;
    init_schema(&conn)?;
    Ok(conn)
}

/// Run the schema migration on an existing connection (used by tests too).
pub fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA).context("creating schema")?;
    Ok(())
}

/// Insert an item unless its URL is already stored. Returns `true` when a
/// new row was inserted, `false` when the URL was a duplicate.
pub fn upsert_item(conn: &Connection, item: &RawItem) -> Result<bool> {
    let changed = conn.execute(
        "INSERT OR IGNORE INTO items (url, title, source, kind, published_at, summary, fetched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            item.url,
            item.title,
            item.source,
            item.kind.as_str(),
            item.published_at.map(|t| t.to_rfc3339()),
            item.summary,
            chrono::Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(changed > 0)
}

#[allow(dead_code)] // M2 surface
pub fn is_known(conn: &Connection, url: &str) -> Result<bool> {
    let mut stmt = conn.prepare("SELECT 1 FROM items WHERE url = ?1")?;
    let mut rows = stmt.query(params![url])?;
    Ok(rows.next()?.is_some())
}

/// Items published within the last `hours` hours (items without a
/// publish date are never returned).
#[allow(dead_code)] // M2 surface
pub fn list_recent(conn: &Connection, hours: i64) -> Result<Vec<StoredItem>> {
    let cutoff = (chrono::Utc::now() - chrono::Duration::hours(hours)).to_rfc3339();
    let mut stmt = conn.prepare(
        "SELECT url, title, source, kind, published_at, fetched_at
         FROM items
         WHERE published_at IS NOT NULL AND published_at >= ?1
         ORDER BY published_at DESC",
    )?;
    let rows = stmt.query_map(params![cutoff], |row| {
        Ok(StoredItem {
            url: row.get(0)?,
            title: row.get(1)?,
            source: row.get(2)?,
            kind: row
                .get::<_, String>(3)?
                .parse()
                .unwrap_or(crate::types::Kind::News),
            published_at: row.get(4)?,
            fetched_at: row.get(5)?,
        })
    })?;
    Ok(rows.filter_map(Result::ok).collect())
}

#[allow(dead_code)] // M2 surface
pub fn count(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0))?)
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, TimeZone, Utc};
    use rusqlite::Connection;

    #[test]
    fn test_busy_timeout_is_set() {
        let dir = std::env::temp_dir().join("ai-briefing-test-busytimeout");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.db");
        std::fs::remove_file(&path).ok();
        let conn = crate::store::open(&path).unwrap();
        let timeout: i64 = conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(timeout, 5000, "busy_timeout should be 5s, got {timeout}");
        std::fs::remove_dir_all(&dir).ok();
    }

    use crate::store::{count, init_schema, is_known, list_recent, upsert_item};
    use crate::types::{Kind, RawItem};

    fn item(url: &str, published_at: Option<chrono::DateTime<Utc>>) -> RawItem {
        RawItem {
            url: url.into(),
            title: format!("title {url}"),
            source: "test".into(),
            kind: Kind::News,
            published_at,
            summary: None,
        }
    }

    fn mem_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        conn
    }

    #[test]
    fn test_upsert_inserts_then_dedupes() {
        let conn = mem_db();
        let now = Utc.with_ymd_and_hms(2026, 12, 11, 10, 0, 0).unwrap();
        assert!(upsert_item(&conn, &item("https://a/1", Some(now))).unwrap());
        assert!(!upsert_item(&conn, &item("https://a/1", Some(now))).unwrap());
        assert_eq!(count(&conn).unwrap(), 1);
    }

    #[test]
    fn test_different_urls_both_stored() {
        let conn = mem_db();
        let now = Utc.with_ymd_and_hms(2026, 12, 11, 10, 0, 0).unwrap();
        assert!(upsert_item(&conn, &item("https://a/1", Some(now))).unwrap());
        assert!(upsert_item(&conn, &item("https://a/2", Some(now))).unwrap());
        assert_eq!(count(&conn).unwrap(), 2);
    }

    #[test]
    fn test_is_known() {
        let conn = mem_db();
        let now = Utc.with_ymd_and_hms(2026, 12, 11, 10, 0, 0).unwrap();
        upsert_item(&conn, &item("https://a/1", Some(now))).unwrap();
        assert!(is_known(&conn, "https://a/1").unwrap());
        assert!(!is_known(&conn, "https://a/2").unwrap());
    }

    #[test]
    fn test_list_recent_filters_by_window() {
        let conn = mem_db();
        let now = Utc::now();
        let old = now - Duration::days(5);
        upsert_item(&conn, &item("https://a/new", Some(now))).unwrap();
        upsert_item(&conn, &item("https://a/old", Some(old))).unwrap();
        let recent = list_recent(&conn, 48).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].url, "https://a/new");
    }

    #[test]
    fn test_missing_published_at_stored() {
        let conn = mem_db();
        assert!(upsert_item(&conn, &item("https://a/nodate", None)).unwrap());
        assert_eq!(count(&conn).unwrap(), 1);
        assert!(list_recent(&conn, 48).unwrap().is_empty());
    }
}
