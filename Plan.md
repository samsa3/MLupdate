# ai-briefing — daily AI briefing, explained from scratch

A fully local app that scrapes the internet for the latest AI developments
(news, papers, repos), distills them with a small local model, and serves a
minimalist, news-like daily briefing you can read in the terminal.

## Intent & why

The firehose of AI news is noisy: press releases, benchmark theater, paper
aftermath, and hype. The goal is a once-a-day briefing that answers, for each
item: **what happened, what it actually means, and why I should care** — in
plain language, explained from scratch, with no assumed jargon and no
cloud dependencies.

## Goals

- Daily digest of AI news, papers, and repositories from curated sources.
- Every item explained from scratch: what it is, why it matters, in plain words.
- Runs entirely locally: scraping, ranking, and writing use a lightweight
  local model (Ollama), no external LLM APIs.
- Written as much as possible in Rust: one binary, no runtime dependencies
  beyond Ollama.
- Minimalist, news-like reading experience (terminal UI).
- Transparent storage: every briefing is a plain markdown file; every item is
  stored in a local database with its source URL.

## Non-goals (v1)

- No web server, browser UI, or desktop GUI — terminal app only.
- No email/Signal delivery (the briefing is read locally; delivery can be
  added later).
- No user accounts, no multi-user features.
- No real-time streaming — one build per day, read on demand.
- No fine-tuning or custom models — off-the-shelf small instruct models.

## Constraints

- Local model only, small enough to run on lesser devices (target: ≤ ~1 GB
  per model; 0.5B-class minimum option included).
- Sources must work without paid API keys (RSS + free public APIs; optional
  free GitHub PAT for higher rate limits).
- Rust for backend and UI; Ollama is the only external process, accessed over
  its local HTTP API.

## Approaches considered

1. **Terminal app (TUI) — chosen.** One Rust binary, zero serving layer,
   matches "local app" and minimalist intent. ratatui gives a clean
   news-like layout with full control over typography and spacing.
2. Local web app on localhost — rejected: user explicitly wanted a local app,
   not a web page; adds a server process for no benefit here.
3. Desktop GUI (Tauri/egui) — rejected: heavier, more moving parts, slower to
   build and iterate than a TUI for a text-reading experience.

Other decisions:

- **Storage:** SQLite (via `rusqlite`, bundled) for items/metadata + one
  markdown file per day for the rendered briefing. Markdown keeps briefings
  portable and diffable; SQLite makes dedup and history queries cheap.
- **Model:** the model does no knowledge work — all facts come from the
  scraped data — so a tiny instruct model suffices. It has two jobs via two
  prompts: *scorer* (filters/ranks candidates, the "decision model") and
  *explainer* (writes the from-scratch blurb). Default: `qwen2.5:1.5b-instruct`
  (~1 GB); ultra-light option: `qwen2.5:0.5b-instruct` (~0.4 GB); any Ollama
  model is swappable in config for stronger machines. Small-model design
  rules: short prompts, per-item context capped (~500 words), strict JSON
  output with validation + one retry, and deterministic fallbacks when the
  model output is unusable. (LFM2 was considered: Ollama only ships the
  24B-A2B MoE — too heavy on disk for the "lesser devices" goal.)
- **Deterministic first:** URL/hash dedup, recency window, and keyword
  filtering happen in Rust *before* any model call, so the model only sees a
  shortlist. This keeps the lightweight model viable.

## Architecture

```
sources (RSS / APIs)
   │  fetch (reqwest, tokio)
   ▼
normalize ──► dedup (url + title hash) ──► cheap filter (recency, keywords)
   │                                        Rust-only, no model
   ▼
shortlist ──► scorer prompt (local model: relevance 0-10, category)
   │
   ▼
top N ──► explainer prompt (local model: plain-language "what & why")
   │
   ▼
compile ──► data/briefings/YYYY-MM-DD.md  +  SQLite (items, scores, status)
   │
   ▼
read:  ratatui TUI  (news layout: date header, sections, item list)
```

### Sources (v1, all keyless — all URLs verified 2026-12-11)

- **arXiv** — RSS for cs.AI, cs.LG, cs.CL (new papers)
- **Hacker News** — hnrss frontpage (community signal)
- **GitHub** — search API: recently pushed, high-star repos matching AI
  topics (works unauthenticated; free PAT optional for rate limits)
- **TensorFeed** (`tensorfeed.ai/api/news`) — keyless AI-news aggregator
  (from public-apis repo; verified returning JSON)
- **News RSS** — curated list: Hugging Face blog (`huggingface.co/blog/feed.xml`),
  Simon Willison, The Verge AI, TechCrunch AI, MIT Tech Review AI (editable in config)

Source research note: the public-apis repo's Machine Learning and News
sections were reviewed. Most news APIs (NewsAPI, GNews, Mediastack,
Currents…) require keys; keyless candidates tested: TensorFeed (works),
DataCube AI and Noozra (endpoints not cleanly documented — skipped for v1).
Hugging Face inference APIs need free-tier keys and are model-hub focused,
not news — not used as sources.

### Optional sources (bring-your-own key, configured in-app)

A source registry with two tiers:

- **Keyless tier** (above) — always on, zero setup.
- **Optional tier** — enabled by the user *inside the app*, never via
  config editing. v1 candidates, all endpoint-verified 2026-12-11 (each
  returns a structured JSON auth error without a key, confirming it is live):
  - **NewsAPI** (`newsapi.org/v2/…`) — broad headlines, free dev key
  - **GNews** (`gnews.io/api/v4/…`) — news search, free tier
  - **The Guardian** (`content.guardianapis.com/…`) — quality long-form, free key

**In-app flow:** `ai-briefing sources` (or `s` from the reader) opens a menu
listing every provider with status (enabled · keyless · needs key · failed).
Selecting an optional provider prompts for a key (masked input), then the app
makes a live test call: on success the key is saved to `data/keys.toml`
(gitignored) and the source is enabled immediately — next `build` includes it;
on failure the error is shown and the source stays disabled. `config.toml`
only carries provider metadata (which providers exist, default queries/tags)
and is never required for key entry. Non-interactive escape hatch:
`ai-briefing sources --add <provider> --key ***` for scripting.

Failed sources degrade gracefully: the briefing builds from whatever works,
with failures noted in the output.

### Freshness policy (this is a *daily* briefing)

- **Recency window:** only items published within the last 24h (default;
  configurable up to 48h) enter the pipeline. GitHub repos are filtered by
  `pushed:>` within the window.
- **Novelty scoring:** the scorer prompt explicitly ranks by "new today",
  not by general importance — a boring-but-new item beats a great-but-old one.
- **Cross-day dedup:** items already present in previous briefings (SQLite)
  are skipped, so follow-up coverage of the same story is not repeated.
- **Source cadence matches daily use:** arXiv RSS updates daily, HN and
  TensorFeed are near-real-time, news feeds publish intraday.
- **Build cadence:** one `build` per day (cron/systemd); `read` is offline
  over stored briefings, so a missed build never blanks the app.

### Pipeline stages (each a Rust module)

1. `fetch` — pull all sources in parallel, tolerant of failures.
2. `store` — upsert items into SQLite; skip known URLs/titles.
3. `filter` — recency window (last 24h, max 48h), cross-day dedup against
   SQLite history, AI-relevance keyword pass.
4. `score` — batch to local model; keep top ~15-25 items, tag categories
   (news / paper / repo / release).
5. `explain` — for each kept item, generate a 2-4 sentence from-scratch
   explanation grounded in the item's title/abstract/snippet.
6. `compile` — write the day's markdown briefing + mark items processed.
7. `view` — ratatui reader over the compiled briefing + history.

### CLI

```
ai-briefing build [--date YYYY-MM-DD] [--force]   # run the pipeline
ai-briefing                                         # read today's briefing (TUI)
ai-briefing read <date>                             # read a past briefing
ai-briefing sources                                 # interactive source menu (add keys in-app)
ai-briefing sources --list                          # plain status output
ai-briefing sources --add <provider> --key ***  # non-interactive escape hatch
```

### TUI (news-like, minimalist)

- Header: date + one-line "top story" summary.
- Sections: Top stories · Papers · Repos · News.
- Item rows: headline, 2-3 line plain explanation, source + link.
- Keys: `j/k` move, `Enter` open in browser, `/` filter, `d` prev day,
  `f` next day, `s` source menu, `q` quit.
- Source menu (`s`): provider list with status; `Enter` on an optional
  provider → masked key prompt → live validation → enabled or error shown.

### Config

`config.toml` (example committed): feed list, model name, ollama URL, items
per day, recency window, data dir.

## Repo layout

```
ai-briefing/
├── Plan.md
├── README.md
├── Cargo.toml
├── config.toml.example
├── src/
│   ├── main.rs        # CLI dispatch (clap)
│   ├── config.rs
│   ├── fetch/         # one module per source family
│   ├── store.rs       # SQLite
│   ├── filter.rs      # keyword relevance shortlist (pre-model)
│   ├── ollama.rs      # local model client (Model trait)
│   ├── scorer.rs      # batch scoring prompt, JSON parse, fallback
│   ├── explain.rs     # plain-language explainer prompt, fallback
│   ├── compile.rs     # markdown briefing writer
│   ├── build.rs       # pipeline orchestration (build command)
│   └── tui.rs         # ratatui reader
└── data/              # gitignored: briefings/, ai-briefing.db, keys.toml
```

## Milestones

- **M0 — Scaffold:** Cargo project, config, CLI skeleton, SQLite schema. *(done at start)*
- **M1 — Fetch & store:** arXiv + HN + GitHub + TensorFeed fetchers, dedup, storage.
- **M2 — Intelligence:** Ollama client, scorer, explainer, compile to markdown.
- **M3 — Read:** TUI viewer with sections and history navigation, plus the
  interactive sources menu (key entry + live validation).
- **M4 — Automate & polish:** cron/systemd example, error resilience, README
  install instructions (Ollama + model pull), first real daily run.

## Open questions

- ~~Confirm target hardware~~ → decided: optimize for lesser devices
  (≤1 GB models, 0.5B floor).
- ~~Feed list~~ → reviewed public-apis repo; TensorFeed added; see source
  research note above.
- Optional: free GitHub PAT for repo trending accuracy.
- Later (post-v1): delivery channels, embedding-based dedup, weekly recap.
