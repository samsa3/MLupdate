# ai-briefing

A fully local daily briefing on AI news, papers, and repos — scraped,
distilled by a small local model (Ollama), and explained from scratch in
plain language. Read it in a minimalist terminal UI.

**Status:** planning. See [Plan.md](Plan.md) for the design and milestones.

## Requirements (planned)

- Rust toolchain
- [Ollama](https://ollama.com) with a small instruct model, e.g.
  `ollama pull qwen2.5:3b-instruct`

## Usage (planned)

```
ai-briefing build   # scrape, rank, explain, compile today's briefing
ai-briefing         # read it
```
