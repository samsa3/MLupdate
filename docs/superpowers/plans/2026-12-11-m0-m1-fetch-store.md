# ai-briefing M0+M1 (Scaffold + Fetch & Store) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Rust binary `ai-briefing` that fetches AI news/papers/repos from all keyless sources, dedupes, and stores them in SQLite, with a `sources --list` status command.

**Architecture:** Single binary. `collect` runs every enabled keyless source in parallel via a common `Source` trait, normalizes results to `RawItem`, dedupes by URL (in-run and against SQLite), and stores. All parsing is pure functions over strings, unit-tested on fixtures — no network in tests.

**Tech Stack:** Rust (rustc 1.99.1, edition 2024), tokio 1.54, reqwest 0.13 (rustls), rusqlite 0.44 (bundled), quick-xml 0.42, serde 1, serde_json 1, toml 1.2, chrono 0.4, sha2 0.11, clap 4.6, anyhow 1.

**Spec:** `Plan.md` (repo root) — milestones M0/M1, Sources, Freshness policy, Optional sources sections.

## Global Constraints

- Rust edition 2024; crates pinned at the versions above (verified on crates.io 2026-12-11).
- Unit tests must not touch the network — parsers take `&str` fixtures; only `fetch` methods do I/O.
- Every source failure degrades gracefully: one bad source never aborts `collect`.
- Commits are authored by the repo's configured identity (`hermes-agent`).
- Data lives in `data/` (gitignored): `data/ai-briefing.db`, `data/keys.toml`.
- Config file is `config.toml` (gitignored); `config.toml.example` is committed and must stay parseable by `Config::load`.
- No interactive/TUI code in this plan (M3); CLI output is plain text.

## Review Focus

- Malformed or HTML-instead-of-XML feed bodies → parser must return `Err`, never panic (Task 3).
- GitHub 403 rate-limit / partial responses → clear error, other sources still collected (Tasks 4, 6).
- Same story from two sources (duplicate URLs, near-duplicate titles) → URL dedup in-run and across runs (Tasks 2, 6).
- Missing or partially-filled `config.toml` → built-in defaults apply; file only overrides what it sets (Task 1).
- Items with missing/odd `published_at` (old feeds, missing dates) → stored with `None`, never dropped (Tasks 3–5).

---

### Task 1: Scaffold — Cargo project, config, CLI skeleton, shared types

**Files:**
- Create: `Cargo.toml`, `src/main.rs`, `src/config.rs`, `src/types.rs`
- Test: inline `#[cfg(test)]` in `src/config.rs` and `src/types.rs`

**Interfaces:**
- Produces (used by every later task):
  - `types.rs`: `enum Kind { Paper, News, Repo }` (with `as_str()`/`FromStr` for `"paper"|"news"|"repo"`),
    `struct RawItem { url: String, title: String, source: String, kind: Kind, published_at: Option<DateTime<Utc>>, summary: Option<String> }`,
    `trait Source { fn name(&self) -> String; async fn fetch(&self) -> Result<Vec<RawItem>>; }` — async via `#[async_trait]` (add `async-trait` crate)
  - `config.rs`: `struct Config { model: ModelCfg, pipeline: PipelineCfg, github: GithubCfg, rss: Vec<RssFeed>, github_trending: GithubTrendingCfg, tensorfeed: TensorFeedCfg, optional: OptionalCfg }`
    with `ModelCfg { name: String, ollama_url: String }`, `PipelineCfg { items_per_day: usize, recency_window_hours: u32, data_dir: String }`,
    `GithubCfg { token: String }`, `RssFeed { name: String, url: String, kind: Kind }`,
    `GithubTrendingCfg { enabled: bool, queries: Vec<String>, min_stars: u32 }`,
    `TensorFeedCfg { enabled: bool, url: String, limit: u32 }`,
    `OptionalCfg { newsapi: ProviderCfg, gnews: ProviderCfg, guardian: ProviderCfg }`,
    `ProviderCfg { enabled: bool, queries: Vec<String>, tags: Vec<String> }` — all fields `#[serde(default)]`-able so partial files parse.
    `pub fn load(path: Option<&Path>) -> Result<Config>` — built-in defaults (matching `config.toml.example`), TOML file overrides when present; missing file is OK.
  - `main.rs`: clap derive CLI: `Commands::Collect`, `Commands::Sources { #[arg(long)] list: bool }`. `collect` and `sources` bodies are `todo!()`-free stubs printing "not implemented" for now (replaced in Tasks 6–7).

- [ ] **Step 1: Init project and add dependencies**

Run: `cargo init --name ai-briefing` then
`cargo add tokio --features macros,rt-multi-thread` `cargo add reqwest --features rustls-tls,json` `cargo add rusqlite --features bundled` `cargo add quick-xml` `cargo add serde --features derive` `cargo add serde_json` `cargo add toml` `cargo add chrono --features serde` `cargo add sha2` `cargo add clap --features derive` `cargo add anyhow` `cargo add async-trait`
Set `edition = "2024"` in Cargo.toml. Add `[[bin]] name = "ai-briefing"`.
Expected: `cargo build` succeeds.

- [ ] **Step 2: Write failing tests for config**

In `src/config.rs`: `#[cfg(test)] mod tests` with:
- `test_default_config_has_keyless_feeds`: `load(None)` → `rss.len() >= 8`, `tensorfeed.enabled == true`, `pipeline.recency_window_hours == 24`, `optional.newsapi.enabled == false`.
- `test_toml_overrides_defaults`: write a temp TOML with `[pipeline] recency_window_hours = 48` only → those values override, everything else default.
- `test_example_config_parses`: parse `config.toml.example` from repo root → no error, HF feed URL == `https://huggingface.co/blog/feed.xml`.

Run: `cargo test` → expected: compile error / FAIL (functions missing).

- [ ] **Step 3: Implement `Config::load` with built-in defaults**

Defaults mirror `config.toml.example` exactly (same feed URLs, queries, limits). Use `toml::from_str` into the struct with `#[serde(default)]` on every field/container so partial files parse; merge semantics: file values replace defaults wholesale per section.

- [ ] **Step 4: Implement `types.rs`**

`Kind` with `as_str()` and `FromStr` (error on unknown), `RawItem` as specified, `Source` trait as specified.

- [ ] **Step 5: Implement CLI skeleton in `main.rs`**

clap derive with `Collect` and `Sources { list: bool }`; both dispatch to stubs printing a one-line "not implemented yet" and exit code 0. `tokio::main`.

- [ ] **Step 6: Run tests, verify build**

Run: `cargo test && cargo build && ./target/debug/ai-briefing sources --list`
Expected: all tests PASS; stub prints message.

- [ ] **Step 7: Commit**

```bash
git add -A && git commit -m "feat: scaffold — config, types, CLI skeleton (M0)"
```

---

### Task 2: SQLite store

**Files:**
- Create: `src/store.rs`
- Modify: `src/main.rs` (no wiring yet — module only)
- Test: inline `#[cfg(test)]` in `src/store.rs`

**Interfaces:**
- Consumes: `RawItem`, `Kind` from Task 1.
- Produces:
  - `pub fn open(path: &Path) -> Result<Connection>` — opens/creates DB, runs schema migration (`CREATE TABLE IF NOT EXISTS`).
  - `pub fn upsert_item(conn: &Connection, item: &RawItem) -> Result<bool>` — `INSERT OR IGNORE` on `url` uniqueness; returns `true` if inserted, `false` if duplicate.
  - `pub fn is_known(conn: &Connection, url: &str) -> Result<bool>`
  - `pub fn list_recent(conn: &Connection, hours: i64) -> Result<Vec<StoredItem>>` — items with `published_at` within window (for M2 cross-day dedup and debugging).
  - `pub fn count(conn: &Connection) -> Result<i64>`
  - `struct StoredItem { url, title, source, kind, published_at: Option<String>, fetched_at: String }`

Schema:
```sql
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
```

- [ ] **Step 1: Write failing tests**

In-memory DB (`Connection::open_in_memory()`):
- `test_upsert_inserts_then_dedupes`: same URL twice → `true` then `false`; `count == 1`.
- `test_different_urls_both_stored`: two items → `count == 2`.
- `test_is_known`: known URL → true; random → false.
- `test_list_recent_filters_by_window`: one item published now, one 5 days ago, window 48h → only recent returned.
- `test_missing_published_at_stored`: `published_at: None` → stored, `list_recent` skips it without error.

Run: `cargo test` → FAIL (missing).

- [ ] **Step 2: Implement `store.rs`**

rusqlite with prepared statements; `fetched_at` = `Utc::now().to_rfc3339()`; `published_at` serialized RFC3339 or NULL.

- [ ] **Step 3: Run tests, verify pass**

Run: `cargo test store` → PASS.

- [ ] **Step 4: Commit**

```bash
git add src/store.rs && git commit -m "feat: SQLite item store with URL dedup (M1)"
```

---

### Task 3: RSS/Atom parser + fetcher (arXiv, HN, news feeds)

**Files:**
- Create: `src/fetch/mod.rs`, `src/fetch/rss.rs`
- Test: inline `#[cfg(test)]` in `src/fetch/rss.rs`

**Interfaces:**
- Consumes: `RawItem`, `Kind`, `Source`, `RssFeed` from Task 1.
- Produces:
  - `pub fn parse_feed(xml: &str, source_name: &str, kind: Kind) -> Result<Vec<RawItem>>` — handles RSS 2.0 (`<item>`) and Atom (`<entry>`) with quick-xml; extracts title, link, published/updated (RFC3339 or RFC2822 → `DateTime<Utc>`, unparseable → `None`), description/summary (HTML tags stripped to plain text, truncated to 1000 chars).
  - `pub struct RssSource { feed: RssFeed, client: reqwest::Client }` implementing `Source` — GETs `feed.url`, passes body to `parse_feed`; non-2xx → `Err` with status; User-Agent `ai-briefing/0.1`; timeout 20s.
  - `pub fn strip_html(s: &str) -> String` (public helper, reused by Tasks 4–5).

- [ ] **Step 1: Write failing tests**

Fixtures as `const &str` in the test module:
- `test_parse_rss2`: minimal RSS 2.0 with 2 items (title/link/pubDate/description) → 2 `RawItem`s, correct fields, `published_at` parsed.
- `test_parse_atom`: minimal Atom feed with 2 entries → parsed.
- `test_parse_arxiv_style`: arXiv RSS shape (`<dc:creator>`, description with abstract) → title/link extracted, creator ignored, no panic.
- `test_html_body_is_error`: `parse_feed("<!DOCTYPE html>...", ...)` → `Err` (not panic).
- `test_bad_date_is_none`: item with `pubDate` = "not a date" → stored with `published_at: None`.
- `test_html_stripping`: `<p>Hello <b>world</b></p>` → `"Hello world"`.

Run: `cargo test rss` → FAIL.

- [ ] **Step 2: Implement parser**

quick-xml event reader over both shapes; one struct per feed family; tolerate unknown elements.

- [ ] **Step 3: Implement `RssSource`**

reqwest GET → `text()` → `parse_feed`. Map errors to `anyhow` with feed name in the message.

- [ ] **Step 4: Run tests, verify pass**

Run: `cargo test fetch` → PASS.

- [ ] **Step 5: Commit**

```bash
git add src/fetch/ && git commit -m "feat: RSS/Atom fetcher for arXiv, HN, news feeds (M1)"
```

---

### Task 4: GitHub trending fetcher

**Files:**
- Create: `src/fetch/github.rs`
- Modify: `src/fetch/mod.rs` (register module)
- Test: inline `#[cfg(test)]`

**Interfaces:**
- Consumes: `RawItem`, `Kind`, `Source`, `GithubTrendingCfg`, `GithubCfg` from Task 1.
- Produces:
  - `pub fn build_query(topic: &str, window_hours: u32, min_stars: u32) -> String` — e.g. `llm pushed:>2026-12-10 stars:>=50` (date = now − window, UTC, `YYYY-MM-DD`).
  - `pub fn parse_search(json: &str, topic: &str) -> Result<Vec<RawItem>>` — from `items[]`: `full_name` → title, `html_url` → url, `description` → summary, `pushed_at` → published_at, stars appended to summary as `"⭐ N — <desc>"`; `kind: Repo`.
  - `pub struct GithubSource { cfg: GithubTrendingCfg, github: GithubCfg, window_hours: u32, client: reqwest::Client }` implementing `Source` — one request per query (max 3), `per_page=30`, `sort=stars&order=desc`; honors `GithubCfg.token` as `Authorization: Bearer` when non-empty; 403 → `Err` mentioning rate limit.

- [ ] **Step 1: Write failing tests**

- `test_query_contains_pushed_window`: `build_query("llm", 24, 50)` contains `pushed:>` + yesterday's date and `stars:>=50`.
- `test_parse_search_fixture`: fixture JSON with 2 repos → correct RawItems, stars in summary, `kind == Repo`.
- `test_parse_bad_json_is_error`: `"not json"` → `Err`.
- `test_missing_description`: repo without description → summary still has stars, no panic.

Run: `cargo test github` → FAIL.

- [ ] **Step 2: Implement**

serde_json parsing into a minimal struct (`full_name`, `html_url`, `description: Option<String>`, `pushed_at: Option<String>`, `stargazers_count`). Unauthenticated when token empty.

- [ ] **Step 3: Run tests, verify pass**

Run: `cargo test github` → PASS.

- [ ] **Step 4: Commit**

```bash
git add src/fetch/github.rs src/fetch/mod.rs && git commit -m "feat: GitHub trending fetcher via search API (M1)"
```

---

### Task 5: TensorFeed fetcher

**Files:**
- Create: `src/fetch/tensorfeed.rs`
- Modify: `src/fetch/mod.rs`
- Test: inline `#[cfg(test)]`

**Interfaces:**
- Consumes: `RawItem`, `Kind`, `Source`, `TensorFeedCfg` from Task 1; `strip_html` from Task 3.
- Produces:
  - `pub fn parse_tensorfeed(json: &str) -> Result<Vec<RawItem>>` — from `articles[]`: `title`, `url`, `source` → RawItem.source, `snippet` → summary (HTML-stripped), `publishedAt` → published_at; `kind: News`. Missing `articles` or non-object → `Err`.
  - `pub struct TensorFeedSource { cfg: TensorFeedCfg, client: reqwest::Client }` implementing `Source` — GET `{url}?limit={cfg.limit}`, 20s timeout, User-Agent `ai-briefing/0.1`.

- [ ] **Step 1: Write failing tests**

- `test_parse_fixture`: fixture matching the live shape (`{"ok":true,"articles":[{title,url,source,snippet,publishedAt}...]}`) → correct items.
- `test_html_snippet_stripped`: snippet with `<a href>` tags → plain text.
- `test_bad_json_is_error`, `test_missing_articles_is_error`.

Run: `cargo test tensorfeed` → FAIL.

- [ ] **Step 2: Implement**, **Step 3: Run tests → PASS**, **Step 4: Commit**

```bash
git add src/fetch/tensorfeed.rs src/fetch/mod.rs && git commit -m "feat: TensorFeed fetcher (M1)"
```

---

### Task 6: `collect` command — parallel fetch, dedup, store

**Files:**
- Create: `src/collect.rs`
- Modify: `src/main.rs` (wire `Collect` command)
- Test: inline `#[cfg(test)]` in `src/collect.rs`

**Interfaces:**
- Consumes: `Source`, `RawItem` (Task 1); `store` (Task 2); `RssSource` (Task 3), `GithubSource` (Task 4), `TensorFeedSource` (Task 5); `Config` (Task 1).
- Produces:
  - `pub fn build_sources(cfg: &Config) -> Vec<Box<dyn Source>>` — enabled RSS feeds + GitHub trending (if enabled) + TensorFeed (if enabled); optional-tier providers excluded (no keys yet — M3).
  - `pub async fn collect(cfg: &Config) -> Result<CollectReport>` — builds sources, fetches all concurrently (`tokio::task::JoinSet`), per-source results: `Ok(items)` or `Err(msg)`; in-run dedup by URL (first wins); store each via `upsert_item`; returns report.
  - `pub struct CollectReport { per_source: Vec<(String, Result<usize, String>)>, stored: usize, duplicates: usize }`
  - `fn render_report(report: &CollectReport) -> String` — plain text, one line per source (`arxiv-cs.ai: 42 items` / `github: FAILED: rate limit`), then `stored N, skipped M duplicates`.

- [ ] **Step 1: Write failing tests**

Mock source: `struct MockSource { name: String, result: Result<Vec<RawItem>, String> }` implementing `Source`.
- `test_collect_stores_and_dedupes`: two mock sources, one item with same URL in both → `stored == 1`, `duplicates == 1`.
- `test_failing_source_does_not_abort`: one mock errors, one succeeds → report has error for failed, items stored for succeeded; `collect` returns `Ok`.
- `test_report_rendering`: report → string contains per-source lines and totals.

Run: `cargo test collect` → FAIL.

- [ ] **Step 2: Implement**

JoinSet over `Box<dyn Source>`; collect results; dedup via `HashSet<String>` of URLs; open DB at `cfg.pipeline.data_dir/ai-briefing.db` (create dir).

- [ ] **Step 3: Wire into `main.rs`**

`Collect` → `Config::load(Some("config.toml"))` (fallback to defaults if file missing) → `collect` → print `render_report`. Exit code 0 even with per-source failures; nonzero only on fatal (DB open failure).

- [ ] **Step 4: Run tests, verify build**

Run: `cargo test && cargo build` → PASS. (Live network run happens at M4 smoke test; optionally run `./target/debug/ai-briefing collect` once manually to confirm real sources work — expected: several hundred items across ~10 sources.)

- [ ] **Step 5: Commit**

```bash
git add src/collect.rs src/main.rs && git commit -m "feat: collect command — parallel fetch, dedup, store (M1)"
```

---

### Task 7: `sources --list` command

**Files:**
- Create: `src/sources.rs`
- Modify: `src/main.rs` (wire `Sources` command)
- Test: inline `#[cfg(test)]` in `src/sources.rs`

**Interfaces:**
- Consumes: `Config` (Task 1); reads `data/keys.toml` if present (`toml::from_str::<HashMap<String, String>>` — provider name → key; missing file = no keys).
- Produces:
  - `pub fn load_keys(path: &Path) -> HashMap<String, String>` — empty map if file missing/malformed (malformed logged as warning to stderr).
  - `pub fn render_sources(cfg: &Config, keys: &HashMap<String, String>) -> String` — lines: `<name>  <kind>  <status>` where status ∈ `enabled (keyless)`, `enabled`, `needs key`, `disabled`. Optional providers: `needs key` when no key in map, `enabled` when key present. Keyless sources: `enabled (keyless)`.

- [ ] **Step 1: Write failing tests**

- `test_keyless_sources_listed`: default config → arXiv/HN/TensorFeed lines show `enabled (keyless)`.
- `test_optional_needs_key_without_keys`: no keys.toml → newsapi/gnews/guardian show `needs key`.
- `test_optional_enabled_with_key`: keys map has `newsapi` → shows `enabled`.
- `test_malformed_keys_file_is_tolerated`: write garbage keys.toml → empty map, no panic.

Run: `cargo test sources` → FAIL.

- [ ] **Step 2: Implement + wire into `main.rs`**

`Sources { list: true }` → load config + keys → print `render_sources`. (`sources` without `--list` stays a stub until M3's interactive menu.)

- [ ] **Step 3: Run tests, verify pass**

Run: `cargo test && ./target/debug/ai-briefing sources --list` → PASS; output lists all sources with statuses.

- [ ] **Step 4: Commit**

```bash
git add src/sources.rs src/main.rs && git commit -m "feat: sources --list status command (M1)"
```

---

## Done criteria for M0+M1

- `cargo test` green, no network in tests.
- `./target/debug/ai-briefing collect` populates `data/ai-briefing.db` from live keyless sources; re-running stores 0 new duplicates for unchanged feeds.
- `./target/debug/ai-briefing sources --list` shows every source with correct status.
- `config.toml.example` still parses (test pins it).

## Next plans (separate documents, after this one ships)

- M2: Ollama client, scorer, explainer, markdown compile (`build` command).
- M3: TUI reader + interactive sources menu (key entry/validation, `data/keys.toml` writes).
- M4: cron/systemd example, README install guide, resilience polish.
