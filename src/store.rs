use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

use crate::types::RawItem;

#[derive(Debug, Clone)]
pub struct StoredItem {
    pub url: String,
    pub title: String,
    pub source: String,
    pub kind: crate::types::Kind,
    pub published_at: Option<String>,
    /// When the item was fetched — stored metadata, not consumed by the
    /// pipeline yet.
    #[allow(dead_code)]
    pub fetched_at: String,
    pub summary: Option<String>,
}

/// Column list shared by every SELECT that produces a `StoredItem`.
const ITEM_COLUMNS: &str = "url, title, source, kind, published_at, fetched_at, summary";

fn row_to_stored(row: &rusqlite::Row) -> rusqlite::Result<StoredItem> {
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
        summary: row.get(6)?,
    })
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

/// Store utility (URL existence check); exercised by tests, not yet by the
/// binary.
#[allow(dead_code)]
pub fn is_known(conn: &Connection, url: &str) -> Result<bool> {
    let mut stmt = conn.prepare("SELECT 1 FROM items WHERE url = ?1")?;
    let mut rows = stmt.query(params![url])?;
    Ok(rows.next()?.is_some())
}

/// Pipeline candidates: fresh (published within `hours`) and not yet part of
/// any briefing (`briefed_on IS NULL`). Newest first. Undated items are
/// excluded — a daily briefing cannot vouch for their recency.
pub fn list_candidates(conn: &Connection, hours: i64) -> Result<Vec<StoredItem>> {
    let cutoff = (chrono::Utc::now() - chrono::Duration::hours(hours)).to_rfc3339();
    let mut stmt = conn.prepare(&format!(
        "SELECT {ITEM_COLUMNS} FROM items
         WHERE published_at IS NOT NULL AND published_at >= ?1 AND briefed_on IS NULL
         ORDER BY published_at DESC"
    ))?;
    let rows = stmt.query_map(params![cutoff], row_to_stored)?;
    Ok(rows.filter_map(Result::ok).collect())
}

/// Mark every item with one of `urls` as briefed on `date`. Returns the
/// number of rows updated. Empty `urls` is a no-op.
pub fn mark_briefed(conn: &Connection, urls: &[String], date: &str) -> Result<usize> {
    if urls.is_empty() {
        return Ok(0);
    }
    let placeholders = vec!["?"; urls.len()].join(", ");
    let sql = format!("UPDATE items SET briefed_on = ? WHERE url IN ({placeholders})");
    let mut args: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(urls.len() + 1);
    args.push(&date);
    for url in urls {
        args.push(url);
    }
    let changed = conn
        .execute(&sql, args.as_slice())
        .context("marking briefed")?;
    Ok(changed)
}

/// Undo `mark_briefed` for `date` (used by `build --force`).
pub fn clear_briefed(conn: &Connection, date: &str) -> Result<usize> {
    let changed = conn
        .execute(
            "UPDATE items SET briefed_on = NULL WHERE briefed_on = ?1",
            params![date],
        )
        .context("clearing briefed")?;
    Ok(changed)
}

/// Store utility (total row count); exercised by tests, not yet by the binary.
#[allow(dead_code)]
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

    use crate::store::{
        clear_briefed, count, init_schema, is_known, list_candidates, mark_briefed, upsert_item,
    };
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

    fn upsert_summary(
        conn: &Connection,
        url: &str,
        published_at: Option<chrono::DateTime<Utc>>,
        summary: Option<&str>,
    ) {
        let item = RawItem {
            url: url.into(),
            title: format!("title {url}"),
            source: "test".into(),
            kind: Kind::News,
            published_at,
            summary: summary.map(String::from),
        };
        upsert_item(conn, &item).unwrap();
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
    fn test_missing_published_at_stored() {
        let conn = mem_db();
        assert!(upsert_item(&conn, &item("https://a/nodate", None)).unwrap());
        assert_eq!(count(&conn).unwrap(), 1);
        // undated items are never candidates
        assert!(list_candidates(&conn, 48).unwrap().is_empty());
    }

    #[test]
    fn test_candidates_window_boundary() {
        let conn = mem_db();
        let now = Utc::now();
        // 24h window: an item just inside and one just outside the cutoff
        upsert_summary(
            &conn,
            "https://a/in",
            Some(now - Duration::minutes(23 * 60 + 59)),
            None,
        );
        upsert_summary(
            &conn,
            "https://a/out",
            Some(now - Duration::minutes(24 * 60 + 1)),
            None,
        );
        let got = list_candidates(&conn, 24).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].url, "https://a/in");
    }

    #[test]
    fn test_candidates_skip_undated_and_old_and_briefed() {
        let conn = mem_db();
        let now = Utc::now();
        upsert_summary(&conn, "https://a/fresh", Some(now), Some("summary text"));
        upsert_summary(&conn, "https://a/old", Some(now - Duration::days(3)), None);
        upsert_summary(&conn, "https://a/nodate", None, None);
        let got = list_candidates(&conn, 48).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].url, "https://a/fresh");
        assert_eq!(got[0].summary.as_deref(), Some("summary text"));
    }

    #[test]
    fn test_candidates_exclude_items_briefed_on_any_day() {
        let conn = mem_db();
        let now = Utc::now();
        upsert_summary(&conn, "https://a/briefed", Some(now), None);
        upsert_summary(&conn, "https://a/unbriefed", Some(now), None);
        assert_eq!(
            mark_briefed(&conn, &["https://a/briefed".to_string()], "2026-12-10").unwrap(),
            1
        );
        let got = list_candidates(&conn, 48).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].url, "https://a/unbriefed");
    }

    #[test]
    fn test_mark_and_clear_briefed() {
        let conn = mem_db();
        let now = Utc::now();
        upsert_summary(&conn, "https://a/1", Some(now), None);
        upsert_summary(&conn, "https://a/2", Some(now), None);
        assert_eq!(
            mark_briefed(&conn, &["https://a/1".to_string()], "2026-12-12").unwrap(),
            1
        );
        assert_eq!(list_candidates(&conn, 48).unwrap().len(), 1);
        assert_eq!(clear_briefed(&conn, "2026-12-12").unwrap(), 1);
        assert_eq!(list_candidates(&conn, 48).unwrap().len(), 2);
    }

    #[test]
    fn test_mark_briefed_empty_urls_is_noop() {
        let conn = mem_db();
        assert_eq!(mark_briefed(&conn, &[], "2026-12-12").unwrap(), 0);
    }
}
