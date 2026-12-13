# ai-briefing

A fully local daily briefing on AI news, papers, and repos — scraped,
distilled by a small local model (Ollama), and explained from scratch in
plain language. Read it in a minimalist terminal UI.

**Status:** M0–M3 implemented (fetch → store → local-model distil → reader
TUI → in-app source keys). See [Plan.md](Plan.md) for the design and
milestones.

## Requirements

- Rust toolchain
- [Ollama](https://ollama.com) with a small instruct model, e.g.
  `ollama pull qwen2.5:1.5b-instruct`

## Usage

```
ai-briefing build   # scrape, rank, explain, compile today's briefing
ai-briefing         # read it (TUI on a terminal; plain markdown when piped)
```

`build` works fully offline: with Ollama down (or a model that misbehaves)
it still produces a complete briefing using deterministic fallbacks —
recency-first ordering, no explanations.

## Reading

The reader (`ai-briefing` or `ai-briefing read [--date YYYY-MM-DD]`) is a
news-style TUI over the stored briefings:

| Key | Action |
| --- | --- |
| `j` / `k` / arrows | move between entries |
| `Enter` | open the selected entry in your browser |
| `/` | filter (case-insensitive over titles + explanations; `Esc` clears) |
| `d` / `f` | older / newer day (history is clamped at both ends) |
| `s` | open the sources menu |
| `q` | quit |

Piping still works — when stdout is not a terminal the briefing markdown is
printed verbatim (`ai-briefing read | head`).

## Sources & optional API keys

Most sources need no setup: 9 RSS feeds, GitHub trending, and TensorFeed are
keyless and always on. Three optional news providers — **NewsAPI**, **GNews**,
and **Guardian** — are enabled by entering your own key, in-app:

```
ai-briefing sources          # interactive menu (TTY): pick a provider,
                             # paste the key (masked), validated live, stored
ai-briefing sources --list   # plain status list
ai-briefing sources --add newsapi --key ***       # non-interactive
ai-briefing sources --remove newsapi
```

Keys are validated against the provider's API before they are stored, and
stored in `data/keys.toml` (gitignored, `0600`) — never in `config.toml`,
never committed. The next `build` picks up every stored key automatically;
a provider whose fetch fails is reported and skipped without breaking the
briefing.

## Development

```
cargo test          # full suite (mock servers for HTTP, scripted Ollama)
cargo build         # zero-warning gate
scripts/pty_smoke.py  # headless TUI smoke test (reader + sources menu)
```
