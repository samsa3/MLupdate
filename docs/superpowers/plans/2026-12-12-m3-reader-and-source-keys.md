# M3 — Reader TUI & In-App Source Keys — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make the app readable and self-service: a ratatui news-style reader over the stored briefings (sections, navigation, filtering, day history), and an interactive `sources` menu where optional providers (NewsAPI, GNews, Guardian) are enabled by entering a key in-app — validated live, stored in gitignored `data/keys.toml`, and picked up by the next `build` with no config.toml editing.

**Architecture:** Two ratatui apps over the existing data: (1) the **reader** parses `data/briefings/YYYY-MM-DD.md` (our fixed markdown format) into sections/entries and renders header + sections + selectable entries; (2) the **sources menu** lists every provider with status; selecting an optional provider opens a masked key prompt, validates the key with a live minimal API call, and on success saves it to `data/keys.toml`. Optional fetchers (one module per provider) are wired into `collect::build_sources` whenever a key exists. Non-TTY invocations fall back to plain markdown output so piping still works.

**Tech Stack:** Rust edition 2024 (rustc 1.99.1); **one new dependency: ratatui 0.29** (pulls crossterm 0.28 — Cargo.lock changes; see Publishing note). Everything else unchanged (reqwest, serde_json, toml, anyhow, chrono).

**Spec:** `Plan.md` (M3 milestone: "TUI viewer with sections and history navigation, plus the interactive sources menu (key entry + live validation)") + user constraint: *"I don't want the user to have to go in to the config.toml. It should be a menu in the app with a list of all the possible providers… then get asked for a key, and if they provide it, it should just work."* Keys live in `data/keys.toml` (gitignored), never in `config.toml`, never committed.

## Global Constraints

- Local-first: no new cloud dependencies beyond the three optional providers the *user* enables with their own key; the reader is fully offline; Ollama untouched.
- Keys: written only by the app (atomic tmp+rename, 0600 on unix), never printed, never included in error messages or logs (transport errors must be sanitized — reqwest's `Error` Display embeds the request URL, which carries the key for newsapi/gnews/guardian).
- `config.toml` keeps provider *metadata* only (queries/tags/limit); the vestigial `enabled` flag on optional providers is removed (key presence is the single gate; serde ignores unknown fields so old config files still parse).
- TTY discipline: `read`/bare invocation render the TUI only when stdin and stdout are terminals (`std::io::IsTerminal`); otherwise print the markdown (existing behavior — piping must not regress).
- TDD per task: failing test first, watch it fail, minimal implementation, full `cargo test` green, commit per task. Author `hermes-agent <hermes-agent@local>`.
- `cargo fmt` before each commit; zero build warnings tolerated; ratatui render tests use `ratatui::backend::TestBackend` (headless).
- Endpoint error shapes verified live 2026-12-12 (no key): newsapi → 401 `{"status":"error","code":"apiKeyInvalid",…}`; gnews → 400 `{"errors":["The API key is malformed…"]}`; guardian → 401 `{"message":"No API key found in request"}`.

## Review Focus

Failure modes no single happy path exercises — each pinned by a named test:

1. **Key leakage**: no error string, report line, or stderr trace may contain the key — transport errors are sanitized (reqwest embeds the URL); pinned by `test_*_error_never_contains_key`.
2. **Invalid key never saved**: `--add` and the menu validate before writing; a failed validation leaves `keys.toml` untouched.
3. **Non-TTY regression**: `read` piped to a file still prints markdown (no TUI, no crash).
4. **Malformed/empty briefing file**: the reader shows a message, never panics; missing file → clear "run build" message.
5. **Filter/day navigation edges**: empty filter = show all; Esc clears; `d`/`f` clamp at the oldest/newest day with a status hint.
6. **Masking**: the key prompt renders bullets, never echoes typed characters (render test asserts the buffer contains no key characters).
7. **Zero-key behavior unchanged**: `build_sources` with no keys produces exactly the M1/M2 keyless source set (existing build tests stay green).
8. **Validation network failure** → clean error, source stays disabled, no panic.

---

### Task 1: keys.toml lifecycle + provider status model

**Files:**
- Modify: `src/sources.rs` (add `save_keys`, `remove_key`, `ProviderStatus`, `provider_statuses`; refactor `render_sources` onto the shared model)
- Modify: `src/config.rs` (remove `enabled` from `ProviderCfg`, add `limit: u32` default 20)
- Modify: `config.toml.example` (drop `enabled` lines, add `limit`)
- Modify: `src/main.rs` (`sources --remove <provider>`)

**Interfaces:**
- `pub fn save_keys(path: &Path, keys: &HashMap<String, String>) -> Result<()>` — serialize as TOML (`provider = "***"`), write atomically (tmp file + rename), chmod 0600 on unix. Creates parent dirs.
- `pub fn remove_key(path: &Path, provider: &str) -> Result<bool>` — loads, removes if present, saves (no-op success when absent); `true` when a key was removed.
- `pub enum ProviderStatus { Keyless, Disabled, NeedsKey, Enabled }` + `pub fn provider_statuses(cfg: &Config, keys: &HashMap<String, String>) -> Vec<(String, String, ProviderStatus)>` — (name, kind, status) for every source: RSS feeds (Keyless), github-trending/tensorfeed (Keyless or Disabled by config), optional providers (Enabled when key present, else NeedsKey).
- `render_sources` rebuilt on `provider_statuses` (output format unchanged — existing tests must stay green).
- `ProviderCfg { queries, tags, limit }` — `enabled` removed; `limit` default 20. `config.toml.example` updated; old files with `enabled = …` still parse (serde ignores unknown fields).

**Tests (write first):**
- `test_save_keys_roundtrip_and_permissions` — save → load_keys equal; file mode 0600 (unix); parent dir created.
- `test_save_keys_is_atomic_leaves_no_tmp` — after save, no `*.tmp` files beside the target.
- `test_remove_key_removes_and_reports` — remove existing → true + gone; remove absent → false.
- `test_provider_statuses_keyless_and_optional` — statuses for default cfg + keys: RSS Keyless; newsapi NeedsKey → Enabled with key.
- `test_optional_enabled_flag_removed_from_example` — `config.toml.example` parses; `[optional.newsapi]` has no `enabled` (assert via `cfg.optional.newsapi.limit == 20` and no panic on the example file).
- Update M1 test `test_default_config_has_keyless_feeds` (asserts `!cfg.optional.newsapi.enabled`) → assert `cfg.optional.newsapi.limit == 20` instead.

**Steps:** RED (tests fail to compile — functions missing) → implement → GREEN full suite → fmt → commit `feat(m3): keys.toml lifecycle and provider status model`.

### Task 2: optional fetchers + live key validation

**Files:**
- Create: `src/fetch/newsapi.rs`, `src/fetch/gnews.rs`, `src/fetch/guardian.rs`
- Modify: `src/fetch/mod.rs` (register modules)
- Modify: `src/collect.rs` (`build_sources(cfg, keys)` — append optional sources with stored keys)
- Modify: `src/build.rs` (pass keys into `build_sources`; load keys from `{data_dir}/keys.toml`)
- Modify: `src/main.rs` (collect/build paths load keys)

**Interfaces (per provider module):**
- `pub struct NewsApiSource { cfg: ProviderCfg, key: String }` implementing `Source` — GET `{base}/v2/top-headlines` (or `/v2/everything` per config queries) with `apiKey`, `q`, `pageSize`; parse `articles[]` → `RawItem` (title, description→summary, url, published_at parsed RFC3339-or-null, kind News, source name).
- `pub async fn validate_key(key: &str) -> Result<(), String>` — minimal live call (`pageSize=1`/`max=1`/`page-size=1`); HTTP 200 + expected success shape → `Ok(())`; non-2xx or bad shape → `Err(sanitized message with status + body snippet)`; **transport errors sanitized** (no URL, no key in the message).
- Base URLs: `https://newsapi.org`, `https://gnews.io/api/v4`, `https://content.guardianapis.com` (guardian uses `api-key` param + `tags` path when set, else `q` from queries).
- `build_sources(cfg: &Config, keys: &HashMap<String, String>) -> Vec<Box<dyn Source>>` — keyless set unchanged, then newsapi/gnews/guardian appended iff their key exists in `keys`.

**Tests (write first, mock HTTP servers like `ollama.rs` does — base URL injectable via a `base` field or constructor arg):**
- `test_newsapi_fetch_maps_articles` — mock server returns newsapi-shaped JSON → RawItems with titles/urls/summary; source name "newsapi".
- `test_gnews_fetch_maps_articles`, `test_guardian_fetch_maps_articles` — same per shape.
- `test_newsapi_validate_key_ok_and_invalid` — mock 200 → Ok; mock 401 `{"status":"error",…}` → Err.
- `test_gnews_validate_key_ok_and_invalid` — mock 200 → Ok; mock 400 `{"errors":[…]}` → Err.
- `test_guardian_validate_key_ok_and_invalid` — mock 200 → Ok; mock 401 → Err.
- `test_validate_error_never_contains_key` — invalid-key Err string does not contain the test key (all three providers).
- `test_transport_error_never_contains_key` — point at a dead port → Err without key/URL (all three).
- `test_build_sources_with_no_keys_unchanged` — keyless set only (count + names equal to current behavior).
- `test_build_sources_includes_keyed_providers` — keys for all three → +3 sources, names correct.

**Steps:** RED → implement → GREEN → fmt → commit `feat(m3): optional provider fetchers with live key validation`.

### Task 3: non-interactive key management (`--add` / `--remove`)

**Files:**
- Modify: `src/main.rs` — `Command::Sources { list, add: Option<String>, key: Option<String>, remove: Option<String> }`; `--add` validates live then saves; `--remove` deletes.
- Modify: `src/sources.rs` — `pub fn add_key(path, provider, key) -> Result<(), String>` orchestration (validate via the provider's `validate_key`, then `save_keys`); unknown provider → Err listing valid names.

**Behavior:**
- `ai-briefing sources --add newsapi --key ***` → validates → "newsapi key stored — next build includes newsapi". Invalid key → error, file untouched, exit non-zero.
- `--add` without `--key` (or vice versa) → clap-level error or clear anyhow error.
- `ai-briefing sources --remove newsapi` → "newsapi key removed" (or "no key stored").

**Tests:**
- `test_add_key_valid_stores` — mock-valid provider path → keys.toml contains it (validate injected: make `add_key` take a validator closure or dispatch on provider name against a mockable `validate` fn — design so tests don't hit the network).
- `test_add_key_invalid_does_not_store` — validator Err → file absent/unchanged, Err message.
- `test_add_key_unknown_provider_lists_valid` — Err mentions newsapi/gnews/guardian.
- `test_remove_key_cli_path` — stored → removed.

**Steps:** RED → implement → GREEN → fmt → commit `feat(m3): sources --add/--remove non-interactive key management`.

### Task 4: interactive sources menu (ratatui)

**Files:**
- Create: `src/tui/mod.rs` (shared: terminal setup/teardown guard), `src/tui/menu.rs`
- Modify: `src/main.rs` — `sources` without `--list/--add/--remove` → interactive menu (TTY required; non-TTY → clear error pointing at `--list`/`--add`).

**Behavior:**
- Full-screen list: every provider, name + kind + status (`enabled (keyless)`, `needs key`, `enabled`, `disabled`); header with hint line; status bar for messages.
- `j/k`/arrows move; `Enter` on an optional provider **without** a key → masked prompt (`Enter key: ●●●…`; typed chars render as bullets, never echoed): `Enter` submits → "validating…" → success saves the key, status flips to enabled, message "newsapi enabled — next build includes it"; failure shows the error, menu stays. `Enter` on keyless providers or already-enabled ones → status message only.
- `Esc`/`q` quits and restores the terminal.
- Terminal guard struct restores raw mode/viewport on every exit path (including `?` errors).

**Tests (TestBackend + pure logic):**
- `test_menu_renders_all_providers_with_status` — render to TestBackend; buffer contains each provider name + "needs key"/"enabled (keyless)".
- `test_menu_selection_moves` — j/k changes the selected row (selection state unit-testable without a terminal).
- `test_masked_prompt_never_echoes_key` — simulate the prompt state with a typed string; rendered buffer contains bullets and NOT the typed characters (pure render fn over prompt state).
- `test_menu_validation_success_flips_status` — state transition unit test: needs key → (validated) → enabled + keys map updated.
- `test_menu_validation_failure_keeps_disabled` — state transition: error message set, status unchanged.

**Steps:** RED → implement → GREEN → fmt → commit `feat(m3): interactive sources menu with masked key entry`.

### Task 5: reader — briefing parser + TUI

**Files:**
- Create: `src/briefing.rs` (markdown parser), `src/tui/reader.rs`
- Modify: `src/main.rs` — `read`/bare invocation: TUI when stdin+stdout are TTYs, else print markdown (current behavior preserved exactly).

**Parser (`src/briefing.rs`):**
- `pub struct Entry { title, explanation, source, url }`, `pub struct Section { name, entries }`, `pub struct Briefing { date, top_story: Option<String>, sections: Vec<Section>, empty_note: Option<String> }`.
- `pub fn parse(date: &str, md: &str) -> Briefing` — tolerant: `# AI Briefing — {date}` header; `> **Top story:** {title}`; `## {Section}` headings; `### {title}` entries; explanation = lines between title and the `*{source} · {url}*` footer (joined with spaces); footer parsed by ` · ` split; malformed files yield best-effort structure, never panic; `_Nothing fresh today._` → `empty_note`.
- `pub fn list_dates(data_dir: &str) -> Vec<String>` — `briefings/*.md` filenames parsed as dates, newest first; non-matching names ignored.

**Reader (`src/tui/reader.rs`):**
- Layout: header (date + top story), body = sections with entries (selected entry highlighted, explanation wrapped), status bar (hints + messages: "opening…", "no newer briefing", filter count).
- Keys: `j/k`/↑↓ move, `Enter` opens the selected entry's URL in a browser (`xdg-open` on Linux, `open` on macOS; failure → status message), `/` filter prompt (case-insensitive substring over title+explanation; `Enter` applies, `Esc` clears; empty filter = all), `d` older day / `f` newer day (clamped, status hint at the ends), `s` sources menu (nested run, returns to reader), `q` quits.
- Filter persists per day view; day change resets selection to top; missing briefing file → centered message "no briefing for {date} — run `ai-briefing build`".

**Tests:**
- Parser: `test_parse_full_briefing` (sections/order/top story/entries with multi-line explanation join), `test_parse_empty_briefing` (`empty_note`), `test_parse_tolerates_malformed` (missing footer/stray lines — no panic, best effort), `test_list_dates_sorted_and_filtered` (only `YYYY-MM-DD.md`, newest first, garbage names ignored).
- Reader logic (no terminal): `test_reader_filter_substring` (title+explanation match, case-insensitive), `test_reader_day_navigation_clamps` (d at oldest / f at newest → status hint, no panic), `test_reader_selection_wraps_or_clamps`.
- TestBackend: `test_reader_renders_sections_and_top_story`, `test_reader_renders_empty_briefing_message`, `test_reader_shows_selected_entry`.

**Steps:** RED → implement parser first (pure, fully testable) → reader render/logic → GREEN → fmt → commit `feat(m3): briefing parser and ratatui reader with history navigation`.

### Task 6: CLI wiring, TTY fallback, live verification

**Files:**
- Modify: `src/main.rs` (final wiring), `README.md` (short "Reading & sources" section: TUI keys, `sources` menu, `--add/--remove`, keys file location).

**Behavior:** `ai-briefing` → reader (TUI on TTY, markdown when piped); `read <date>` same; `sources` menu on TTY / error otherwise; `collect`/`build` unchanged plus optional sources when keys exist.

**Live verification (sandbox):**
1. `cargo test` green (expect ~120+ tests), zero warnings both profiles, `cargo fmt --check` clean.
2. `./target/debug/ai-briefing sources --list` — keyless + needs-key statuses.
3. `./target/debug/ai-briefing sources --add newsapi --key ***` — live validation fails (401), keys.toml NOT created.
4. `./target/debug/ai-briefing sources --add bogus --key ***` — unknown-provider error.
5. `./target/debug/ai-briefing read | head -5` — piped: plain markdown (non-TTY regression guard).
6. TUI smoke via pty (launch reader, send `q`, exit 0) — best effort; TestBackend tests are the primary evidence.
7. `ai-briefing build` with a fake key present → build_sources includes the source; fetch fails gracefully (report shows FAILED line, briefing still builds).

**Steps:** wire → live checks → README → fmt/zero-warning gate → commit `feat(m3): CLI wiring, TTY fallback, docs`.

## Publishing note (Cargo.lock)

Adding ratatui changes Cargo.lock (+39 packages, ~65 KB — measured). Publish route: direct `push_files` + blob-SHA verification; if the SHA mismatches (the M0/M1 corruption mode was 4 checksum lines), fall back to the proven repair pattern from commit `9e359e8` (`scripts/fix-lock.py` + workflow fetching canonical checksums from the crates.io sparse index), then delete the temporary repair files. Never hand-fix lockfile hex by transcription.

## Deferred (not in M3)

- Cron/systemd automation + install README — M4.
- Key rotation/expiry UI, per-provider item limits in the reader, embedding dedup — later.
- GitHub PAT entry via the in-app menu (stays config-based; `GithubCfg.token`).
