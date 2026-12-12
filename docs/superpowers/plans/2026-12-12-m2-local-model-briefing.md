# M2 — Local-Model Intelligence & Markdown Briefing — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn stored items into a daily markdown briefing: cheap Rust filtering first, then a local Ollama model as scorer + explainer, with deterministic fallbacks so the briefing always builds — fully local apart from scraping.

**Architecture:** Pipeline over the existing SQLite store: `collect` (fetch+store, already built) → SQL candidate query (fresh + unbriefed) → Rust keyword shortlist → batched scorer prompt (strict JSON, one retry, recency fallback) → per-item explainer prompt (strict JSON, one retry, summary fallback) → markdown compile to `data/briefings/YYYY-MM-DD.md` → mark briefed. The model is reached through a `Model` trait so every stage is testable without Ollama and degrades to fallbacks when Ollama is absent.

**Tech Stack:** Rust edition 2024 (rustc 1.99.1); existing deps only — reqwest 0.13 (json), serde/serde_json, chrono 0.4, anyhow, rusqlite 0.44, clap 4.6, tokio 1.54, async-trait. No new crates (Cargo.lock must stay unchanged).

**Spec:** `Plan.md` (architecture, pipeline stages 3–6, freshness policy, small-model rules, CLI) + user constraint 2026-12-12: *"this app should work and run locally, apart from the scraping of data"* — no cloud LLM anything; Ollama is localhost; `build` must succeed with Ollama down.

## Global Constraints

- No new dependencies; Cargo.lock unchanged by this branch.
- Local-only: the only network access in `build` is the existing scraping (collect). The model client talks exclusively to `cfg.model.ollama_url` (default `http://localhost:11434`).
- Small-model rules from Plan.md: per-item context caps (scoring snippet ≤ 200 chars; explaining ≤ 500 words), strict JSON output with validation + exactly one retry, deterministic fallbacks when model output is unusable.
- `build` never fails because the model is unavailable or misbehaves — it writes a briefing from fallbacks and says so in the report.
- Freshness: candidates = items published within `cfg.pipeline.recency_window_hours` (default 24) and not yet briefed on any day; undated items are excluded.
- Briefings are plain markdown at `{data_dir}/briefings/YYYY-MM-DD.md`; `data/` stays gitignored.
- TDD per task: failing test first, watch it fail, minimal implementation, full `cargo test` green, commit per task. Author `hermes-agent <hermes-agent@local>`.
- `cargo fmt` before each commit; zero build warnings tolerated.

## Review Focus

Failure modes the spec implies that no single task's happy path exercises — each is pinned by a named test in the owning task:

1. **Ollama down / slow** (the user's local-only constraint): `build` still writes a briefing → Task 7 `test_build_without_model_still_writes_briefing`; availability probe → Task 3 `test_available_false_when_server_unreachable`.
2. **Small model returns prose or fenced JSON instead of bare JSON**: fences stripped, validated, one retry, then fallback → Task 4 `test_parse_scores_strips_code_fences`, `test_score_candidates_retries_then_falls_back`; Task 5 `test_parse_explanation_strips_code_fences`, `test_explain_item_falls_back_on_garbage`.
3. **Items without a publish date** (some feeds omit dates): excluded from candidates → Task 1 `test_candidates_skip_undated_items`.
4. **A day with zero fresh items**: empty briefing file written, no crash → Task 7 `test_build_with_no_candidates_writes_empty_briefing`.
5. **Huge summaries blowing the prompt context**: scoring snippets capped at 200 chars, explanations at 500 words → Task 4 `test_score_prompt_caps_summaries`, Task 5 `test_explain_prompt_caps_summary_at_500_words`.
6. **Same-day re-run must not duplicate items into the briefing; `--force` must re-include them** → Task 7 `test_second_build_skips_briefed_items`, `test_force_reincludes_briefed_items_for_that_date`.
7. **Invalid `--date` argument**: clear error, no briefing written → Task 8 `test_resolve_date_rejects_invalid`.

---

### Task 1: Store — candidates, summaries, briefed marking

**Files:**
- Modify: `src/store.rs` (extend `StoredItem`, add three functions)
- Test: `src/store.rs` (existing `mod tests`)

**Interfaces:**
- Consumes: existing `StoredItem`, `open`, `init_schema`, `upsert_item`, SCHEMA (`score`, `briefed_on` columns already exist).
- Produces:
  - `StoredItem` gains field `pub summary: Option<String>` (all existing constructors/tests updated).
  - `pub fn list_candidates(conn: &Connection, hours: i64) -> Result<Vec<StoredItem>>` — rows with `published_at IS NOT NULL AND published_at >= cutoff AND briefed_on IS NULL`, `ORDER BY published_at DESC`; returns url, title, source, kind, published_at, fetched_at, summary.
  - `pub fn mark_briefed(conn: &Connection, urls: &[String], date: &str) -> Result<usize>` — `UPDATE items SET briefed_on = ? WHERE url IN (...)`, returns affected row count.
  - `pub fn clear_briefed(conn: &Connection, date: &str) -> Result<usize>` — `UPDATE items SET briefed_on = NULL WHERE briefed_on = ?`, returns affected row count.

- [x] **Step 1: Write the failing tests**

```rust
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
fn test_mark_and_clear_briefed() {
    let conn = mem_db();
    let now = Utc::now();
    upsert_summary(&conn, "https://a/1", Some(now), None);
    upsert_summary(&conn, "https://a/2", Some(now), None);
    assert_eq!(mark_briefed(&conn, &["https://a/1".to_string()], "2026-12-12").unwrap(), 1);
    assert_eq!(list_candidates(&conn, 48).unwrap().len(), 1); // only /2 left
    assert_eq!(clear_briefed(&conn, "2026-12-12").unwrap(), 1);
    assert_eq!(list_candidates(&conn, 48).unwrap().len(), 2);
}
```

(helper `upsert_summary` builds a `RawItem` with a summary; add it to the test module.)

- [x] **Step 2: Run tests to verify they fail** — Run: `cargo test store` — Expected: compile error, functions/field do not exist.
- [x] **Step 3: Implement** — add `summary` to `StoredItem` and to every SELECT/row mapping (including `list_recent`, updated to select summary too); implement the three functions with `rusqlite::params`. `mark_briefed` builds the `IN (…)` clause from `urls.len()` placeholders (empty slice → early return `Ok(0)`).
- [x] **Step 4: Run tests to verify they pass** — `cargo test` — all green, including pre-existing store tests.
- [x] **Step 5: Commit** — `git add src/store.rs && git commit -m "feat(m2): store candidates, summaries, briefed marking"`

### Task 2: filter.rs — keyword relevance shortlist

**Files:**
- Create: `src/filter.rs`
- Modify: `src/main.rs` (add `mod filter;`)

**Interfaces:**
- Consumes: `StoredItem` (Task 1).
- Produces:
  - `pub const MAX_SCORER_CANDIDATES: usize = 40;`
  - `pub const AI_KEYWORDS: &[&str]` — ~55 lowercase terms: single words ("ai", "llm", "gpt", "openai", "anthropic", "deepmind", "mistral", "llama", "gemini", "claude", "deepseek", "qwen", "transformer", "diffusion", "agent", "inference", "benchmark", "rag", "embedding", "multimodal", "reasoning", "chatbot", "speech", "computer vision"→substring group below, "robot", "autonomous", "gpu", "dataset", …) plus non-alphanumeric terms ("a.i.", "fine-tun", "text-to", "machine learning", "deep learning", "open weights", "model release", "training run", …).
  - `pub fn is_ai_relevant(item: &StoredItem) -> bool` — case-insensitive: alphanumeric keywords match on word boundaries (so "ai" never matches inside "training"/"explain"); keywords containing spaces/hyphens/dots match as substrings. Checks `title` + `summary` (None summary = title only).
  - `pub fn shortlist(candidates: &[StoredItem], limit: usize) -> Vec<StoredItem>` — keeps relevant items in input order (candidates arrive newest-first), caps at `limit`.

- [x] **Step 1: Write the failing tests**

```rust
#[test] fn test_is_ai_relevant_matches_title_and_summary() {
    // title "New LLM benchmark results" -> true
    // title "Garden club meeting" + summary "discusses pruning" -> false
    // title "Garden club" + summary "AI-powered irrigation demo" -> true
}
#[test] fn test_shortlist_filters_and_caps() {
    // 3 relevant + 2 irrelevant, limit 2 -> 2 items, relevant ones only, input order kept
}
#[test] fn test_shortlist_empty_input() { /* empty in -> empty out */ }
```

- [x] **Step 2: Run to verify fail** — `cargo test filter` — module missing.
- [x] **Step 3: Implement** — `is_ai_relevant`: lowercase `title + " " + summary`, then per keyword: alphanumeric keywords use a word-boundary scan (neighbour chars non-alphanumeric), keywords with non-alphanumeric chars use `contains`. No regex dependency. `shortlist`: filter + `.take(limit)`.
- [x] **Step 4: Run to verify pass** — `cargo test` green.
- [x] **Step 5: Commit** — `feat(m2): keyword relevance shortlist`

### Task 3: ollama.rs — local model client behind a trait

**Files:**
- Create: `src/ollama.rs`
- Modify: `src/main.rs` (add `mod ollama;`)

**Interfaces:**
- Consumes: reqwest (json), anyhow, async-trait, serde_json.
- Produces:
  - `#[async_trait] pub trait Model: Send + Sync { async fn complete(&self, prompt: &str) -> Result<String>; async fn available(&self) -> bool; }`
  - `pub struct OllamaClient { base_url: String, model: String, http: reqwest::Client }`
  - `impl OllamaClient { pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self }` — reqwest client with `.timeout(Duration::from_secs(120))`.
  - `#[async_trait] impl Model for OllamaClient` — POST `{base_url}/api/generate`, JSON body `{"model": …, "prompt": …, "stream": false, "format": "json", "options": {"temperature": 0.2}}`; returns the `response` string field; non-2xx or missing field → `anyhow::bail!` with status/body snippet.
  - `available()` impl — GET `{base_url}/api/version` with a 5 s per-request timeout; true only on 2xx.

- [x] **Step 1: Write the failing tests** — a mock HTTP server on `std::net::TcpListener::bind("127.0.0.1:0")` in a thread; the thread reads one request, sends it back over an `mpsc` channel, and writes a canned HTTP response with correct `Content-Length`:

```rust
#[test] fn test_complete_returns_response_field() {
    // mock returns {"response":"{\"ok\":true}"}; assert complete() == that string
}
#[test] fn test_complete_sends_model_prompt_and_json_format() {
    // received request must contain: "model":"test-model", the prompt text,
    // "format":"json", "stream":false, and a POST to /api/generate
}
#[test] fn test_available_true_when_server_up() { /* mock 200 {"version":"0.1"} -> true */ }
#[test] fn test_available_false_when_server_unreachable() {
    // bind a listener, drop it, point the client at that port -> false
}
#[test] fn test_complete_errors_on_http_500() { /* mock returns 500 -> Err */ }
```

- [x] **Step 2: Run to verify fail** — `cargo test ollama` — module missing.
- [x] **Step 3: Implement** — client as specified; response parsing via `serde_json::Value`; error messages include HTTP status.
- [x] **Step 4: Run to verify pass** — `cargo test` green.
- [x] **Step 5: Commit** — `feat(m2): local Ollama client behind Model trait`

### Task 4: scorer.rs — batch scoring prompt, strict-JSON parse, retry, fallback

**Files:**
- Create: `src/scorer.rs`
- Modify: `src/main.rs` (add `mod scorer;`)

**Interfaces:**
- Consumes: `Model` trait (Task 3), `StoredItem` (Task 1), `MAX_SCORER_CANDIDATES` (Task 2).
- Produces:
  - `#[derive(...)] pub enum Category { News, Paper, Repo, Release }` with `as_str()` / `FromStr` and `fn from_kind(k: &Kind) -> Category` (Paper→Paper, Repo→Repo, News→News).
  - `pub struct ScoredItem { pub item: StoredItem, pub score: u8, pub category: Category }`
  - `pub struct ScoreOutcome { pub items: Vec<ScoredItem>, pub used_model: bool }`
  - `pub fn score_prompt(candidates: &[StoredItem]) -> String` — header line ranking by *new-today relevance*, then one line per candidate: `[n] (published_at, source, kind) title — summary` with summary truncated to 200 chars (whole prompt stays small); closing instruction: reply with ONLY a JSON array `[{"id":n,"score":0-10,"category":"news|paper|repo|release"}]`, one entry per id, no prose.
  - `pub fn parse_scores(text: &str, candidates: &[StoredItem]) -> Result<Vec<ScoredItem>>` — strip optional ```/```json fences and surrounding whitespace first; parse `Vec<Value>`; per entry: `id` in `1..=len`, `score` integer `0..=10` (out-of-range → entry skipped), `category` valid else derived from the candidate's kind; require ≥ 1 valid entry else `Err`; sort by score DESC then published_at DESC.
  - `pub fn fallback_scores(candidates: &[StoredItem]) -> Vec<ScoredItem>` — deterministic: input order (newest-first) → `score = 10.saturating_sub(idx)`, category from kind.
  - `pub async fn score_candidates(model: &dyn Model, candidates: &[StoredItem]) -> ScoreOutcome` — attempt 1: `model.complete(score_prompt)` → `parse_scores`; on Err/empty: retry once with an added stricter line ("Remember: output ONLY the JSON array, nothing else."); on failure: `fallback_scores`, `used_model: false`. Never returns Err while candidates is non-empty.

- [x] **Step 1: Write the failing tests** — a `ScriptedModel` test double (`#[cfg(test)]`, `Mutex<usize>` call counter + `Vec<Result<String,String>>` of canned responses):

```rust
#[test] fn test_parse_scores_valid() {
    // 3 candidates; text = [{"id":2,"score":9,"category":"news"},{"id":1,"score":5,"category":"paper"}]
    // -> 2 ScoredItems, first is candidate 2 with score 9
}
#[test] fn test_parse_scores_strips_code_fences() {
    // same payload wrapped in ```json ... ``` -> parses identically
}
#[test] fn test_parse_scores_skips_bad_entries_and_requires_one_valid() {
    // [{"id":99,...},{"score":"high"},...] -> Err when nothing valid; valid ones survive junk entries
}
#[test] fn test_score_prompt_caps_summaries() {
    // candidate with 5000-char summary -> prompt line contains ≤ 200 chars of it + "…"
}
#[test] fn test_fallback_scores_orders_by_input() {
    // scores descending from 10, categories match kinds
}
#[tokio::test] async fn test_score_candidates_uses_model_first() { /* ScriptedModel returns valid JSON -> used_model true, model scores */ }
#[tokio::test] async fn test_score_candidates_retries_then_falls_back() {
    // ScriptedModel: first "I think the best is…", second "still prose" -> fallback order, used_model false, 2 calls
}
#[tokio::test] async fn test_score_candidates_model_error_falls_back() { /* Err response -> fallback, 1 call */ }
```

- [x] **Step 2: Run to verify fail** — `cargo test scorer` — module missing.
- [x] **Step 3: Implement** — as specified; fence stripping = trim, strip leading ```` ```json ````/```` ``` ```` and trailing ```` ``` ````; use `serde_json::Value` field access with tolerant types.
- [x] **Step 4: Run to verify pass** — `cargo test` green.
- [x] **Step 5: Commit** — `feat(m2): batch scorer with retry and deterministic fallback`

### Task 5: explain.rs — per-item plain-language explainer

**Files:**
- Create: `src/explain.rs`
- Modify: `src/main.rs` (add `mod explain;`)

**Interfaces:**
- Consumes: `Model` (Task 3), `StoredItem` (Task 1).
- Produces:
  - `pub struct ExplainOutcome { pub text: String, pub used_model: bool }`
  - `pub fn explain_prompt(item: &StoredItem) -> String` — instruction: 2–4 plain sentences, no jargon, what it is and why it matters; then Title / Date / Source / Summary blocks; summary capped at 500 words (whitespace-counted, truncate at word boundary + "…"); closing: reply with ONLY JSON `{"text": "…"}`.
  - `pub fn parse_explanation(text: &str) -> Result<String>` — strip fences, parse object, require non-empty trimmed `text` string, cap at 800 chars (truncate at last whitespace + "…").
  - `pub fn fallback_explanation(item: &StoredItem) -> String` — summary truncated to 300 chars at a word boundary; if no summary: `format!("{} — from {}.", item.title, item.source)`.
  - `pub async fn explain_item(model: &dyn Model, item: &StoredItem) -> ExplainOutcome` — attempt, one retry with stricter line, then fallback; never Err.

- [x] **Step 1: Write the failing tests** — same `ScriptedModel` pattern:

```rust
#[test] fn test_parse_explanation_valid() { /* {"text":" A thing. "} -> "A thing." */ }
#[test] fn test_parse_explanation_strips_code_fences() { /* wrapped payload parses */ }
#[test] fn test_parse_explanation_rejects_missing_text() { /* {} and {"text":""} -> Err */ }
#[test] fn test_explain_prompt_caps_summary_at_500_words() { /* 5000-word summary -> ≤ 500 words in prompt */ }
#[test] fn test_fallback_explanation_from_summary_and_title() { /* summary path truncates ~300 chars; None summary -> "Title — from source." */ }
#[tokio::test] async fn test_explain_item_uses_model() { /* used_model true */ }
#[tokio::test] async fn test_explain_item_falls_back_on_garbage() { /* 2 garbage responses -> fallback text, used_model false, 2 calls */ }
```

- [x] **Step 2–5:** same RED → GREEN → full-suite → commit cycle; commit `feat(m2): plain-language explainer with fallback`.

### Task 6: compile.rs — markdown briefing writer

**Files:**
- Create: `src/compile.rs`
- Modify: `src/main.rs` (add `mod compile;`)

**Interfaces:**
- Consumes: `ScoredItem` (Task 4), `StoredItem`.
- Produces:
  - `pub struct BriefingItem { pub scored: ScoredItem, pub explanation: String }`
  - `pub fn render_briefing(date: &str, items: &[BriefingItem]) -> String` — exactly:
    - `# AI Briefing — {date}`
    - blank line; if items non-empty: `> **Top story:** {title of highest-scored item}` then blank line and its explanation, then blank line.
    - sections in order `## Papers`, `## Repos`, `## News` — only non-empty ones; inside a section items sorted score DESC; each item: `### {title}`, blank line, explanation, blank line, `*{source} · {url}*`, blank line.
    - items empty: body line `_Nothing fresh today._`
  - `pub fn briefing_path(data_dir: &str, date: &str) -> PathBuf` — `{data_dir}/briefings/{date}.md`.
  - `pub fn write_briefing(data_dir: &str, date: &str, md: &str) -> Result<PathBuf>` — create dirs, write file, return path.

- [x] **Step 1: Write the failing tests**

```rust
#[test] fn test_render_briefing_sections_and_top_story() {
    // 2 papers (scores 9, 5) + 1 repo (score 7): header, top story = score-9 paper,
    // sections "## Papers" then "## Repos", no "## News", item order within Papers by score
}
#[test] fn test_render_briefing_empty() { /* contains "_Nothing fresh today._" */ }
#[test] fn test_item_block_format() { /* "### Title", explanation line, "*source · url*" present */ }
#[test] fn test_write_briefing_creates_file() { /* temp data_dir -> file exists at briefing_path with content */ }
```

- [x] **Step 2–5:** RED → GREEN → full suite → commit `feat(m2): markdown briefing compiler`.

### Task 7: build.rs — pipeline orchestration (the local-only guarantee)

**Files:**
- Create: `src/build.rs`
- Modify: `src/main.rs` (add `mod build;`)

**Interfaces:**
- Consumes: everything above; `collect::collect_with`, `CollectReport`, `build_sources`.
- Produces:
  - `pub struct BuildReport { pub date: String, pub collected: CollectReport, pub candidates: usize, pub shortlisted: usize, pub kept: usize, pub scoring_used_model: bool, pub explained_with_model: usize, pub briefing_path: String }`
  - `pub fn render_build_report(report: &BuildReport) -> String` — plain text lines mirroring `collect::render_report`, plus `model scoring: yes/no`, `explanations: k/N via model`, `briefing: {path}`.
  - `pub async fn build_with(sources: Vec<Box<dyn Source>>, model: &dyn Model, cfg: &Config, date: &str, force: bool) -> Result<BuildReport>` — the exact flow:
    1. `collect_with(sources, cfg)` (per-source failures tolerated, as in M1);
    2. open DB at `{data_dir}/ai-briefing.db`; if `force` → `clear_briefed(conn, date)`;
    3. `list_candidates(conn, recency_window_hours as i64)`;
    4. `filter::shortlist(&candidates, MAX_SCORER_CANDIDATES)`;
    5. empty → `render_briefing(date, &[])`, write, return report (kept 0, scoring_used_model false);
    6. `model_available = model.available().await`; if true → `scorer::score_candidates(model, &short)`, else `ScoreOutcome { items: scorer::fallback_scores(&short), used_model: false }` (no model calls at all when Ollama is down); take `cfg.pipeline.items_per_day`;
    7. sequentially per kept item: if `model_available` → `explain::explain_item(model, &item)`, else `ExplainOutcome { text: explain::fallback_explanation(&item), used_model: false }` (sequential on purpose: one small CPU model at a time);
    8. `compile::render_briefing` + `write_briefing`;
    9. `mark_briefed(conn, kept_urls, date)`.
  - `pub fn resolve_date(input: Option<&str>) -> Result<String>` — `None` → today UTC `%Y-%m-%d`; `Some(s)` → must parse as `%Y-%m-%d` (chrono `NaiveDate`), returned canonically; else `Err` naming the bad value.
  - `pub async fn build(cfg: &Config, date: Option<&str>, force: bool) -> Result<BuildReport>` — convenience: `build_sources(cfg)` + `OllamaClient::new(cfg.model.ollama_url.clone(), cfg.model.name.clone())` + `resolve_date`.

- [x] **Step 1: Write the failing tests** — test doubles: `MockSource` (same shape as collect.rs tests) and `ScriptedModel`/`DeadModel` implementing `Model` (ScriptedModel: `available() -> true` + canned responses; DeadModel: `available() -> false`, `complete() -> Err`); temp `data_dir` per test; dates fixed via `resolve_date(Some("2026-12-12"))`:

```rust
#[tokio::test] async fn test_build_without_model_still_writes_briefing() {
    // DeadModel + 2 fresh relevant items -> Ok; briefing file exists;
    // explanations are fallbacks (contain item titles/summaries); report.scoring_used_model == false
}
#[tokio::test] async fn test_build_with_scripted_model_scores_and_explains() {
    // ScriptedModel returns valid score JSON + {"text":...} -> kept items ordered by model score,
    // explanations from model, briefing contains them, items marked briefed
}
#[tokio::test] async fn test_second_build_skips_briefed_items() {
    // build twice without force -> second run candidates 0, empty briefing, first briefing untouched
}
#[tokio::test] async fn test_force_reincludes_briefed_items_for_that_date() {
    // build, then build same date with force=true -> kept == same items again
}
#[tokio::test] async fn test_build_with_no_candidates_writes_empty_briefing() {
    // no sources/items -> file contains "_Nothing fresh today._", Ok
}
#[test] fn test_resolve_date_rejects_invalid() {
    // "2026-13-45" and "yesterday" -> Err; "2026-12-12" -> Ok("2026-12-12"); None -> today
}
```

- [x] **Step 2: Run to verify fail** — `cargo test build` — module missing.
- [x] **Step 3: Implement** — flow exactly as listed; explanations counted for `explained_with_model`.
- [x] **Step 4: Run to verify pass** — `cargo test` — whole suite green (expect ~65+ tests).
- [x] **Step 5: Commit** — `feat(m2): build pipeline with local-only guarantees`

### Task 8: CLI wiring + live verification

**Files:**
- Modify: `src/main.rs` — `command: Option<Command>`; new variants:

```rust
/// Build today's briefing (fetch + filter + score + explain + compile)
Build { #[arg(long)] date: Option<String>, #[arg(long)] force: bool },
/// Print a briefing (default: today)
Read { #[arg(long)] date: Option<String> },
```

- `None` → same as `Read { date: None }`. `Read` prints the markdown file to stdout; missing file → `anyhow::bail!("no briefing for {date} at {} — run `ai-briefing build` first", path)`. `Build` → `resolve_date` then `build::build(&cfg, date.as_deref(), force)`, prints `render_build_report`.
- Test: `src/build.rs` keeps `test_resolve_date_rejects_invalid` (Task 7); CLI itself is verified by live runs below.

- [x] **Step 1:** `cargo fmt && cargo build && cargo test` — green, zero warnings.
- [x] **Step 2 (live, no Ollama):** `./target/debug/ai-briefing build` in the repo → report shows fetch counts + `model scoring: no`; `data/briefings/<today>.md` exists with fallback explanations. `./target/debug/ai-briefing read` prints it. This is the user's "works locally" guarantee, exercised for real.
- [x] **Step 3 (live, with Ollama — if installed in this environment):** `ollama serve` (background) + `ollama pull qwen2.5:1.5b-instruct`; `./target/debug/ai-briefing build --force` → report shows `model scoring: yes`; inspect the briefing markdown for real model explanations; re-run `read`.
- [x] **Step 4:** commit `feat(m2): build/read CLI commands` (plus any live-run fixes, each with its own test first if behavior changed).

## Deferred (not in M2)

- TUI reader (`ratatui`) and interactive sources menu — M3.
- Cron/systemd automation + README install guide — M4.
- `sha2` title-hash dedup (URL dedup + briefed_on already cover the spec's dedup needs).
## Post-review revisions (applied after live evidence)
1. **Scorer: batches -> per-item.** Live traces showed the 1.5B model degenerating on multi-item prompts (category groups, id-only arrays, keyed maps). One prompt per item is the reliable shape (3/3 manual probe, matches the explainer's success rate). Template: single item + `{"score": N, "category": "..."}` reply.
2. **MAX_SCORER_CANDIDATES 40 -> 20** — per-item scoring is one call each; 20 keeps the stage bounded (~4-7 min on modest CPU).
3. **Client timeout 120 s -> 240 s** — measured 97 s under contention, 31 s idle; transport errors skip the retry by design, so the timeout needs margin.
4. **Report honesty**: `model scoring: N/M items` (count of model-scored items) instead of yes/no.
5. **AI_BRIEFING_DEBUG=1**: every scorer fallback traced to stderr with a 300-char reply preview.
6. Parser robustness lessons (kept for the explainer's future tuning): accept the shapes small models actually emit, not only the requested one; require full coverage; never drop candidates — always fall back per item.
