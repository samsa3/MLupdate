//! Per-item scorer: one small prompt per candidate — the shape small local
//! models handle reliably (multi-item batch prompts were observed to
//! degenerate live: category groups, id-only arrays, collapsed objects).
//! Strict-JSON parse with a single retry; deterministic per-item fallback so
//! the pipeline never stalls.

use anyhow::Result;
use serde_json::Value;

use crate::ollama::Model;
use crate::store::StoredItem;
use crate::textutil::{strip_fences, truncate_chars};

/// Categories a briefing item can carry. `Release` can only come from the
/// model (no `Kind` maps to it); the compiler renders it under News.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    News,
    Paper,
    Repo,
    Release,
}

impl Category {
    pub fn as_str(&self) -> &'static str {
        match self {
            Category::News => "news",
            Category::Paper => "paper",
            Category::Repo => "repo",
            Category::Release => "release",
        }
    }

    /// Map a fetched item's kind to a category.
    pub fn from_kind(kind: &crate::types::Kind) -> Category {
        match kind {
            crate::types::Kind::Paper => Category::Paper,
            crate::types::Kind::News => Category::News,
            crate::types::Kind::Repo => Category::Repo,
        }
    }
}

impl std::fmt::Display for Category {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Category {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "news" => Ok(Category::News),
            "paper" => Ok(Category::Paper),
            "repo" => Ok(Category::Repo),
            "release" => Ok(Category::Release),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScoredItem {
    pub item: StoredItem,
    pub score: u8,
    pub category: Category,
}

#[derive(Debug)]
pub struct ScoreOutcome {
    pub items: Vec<ScoredItem>,
    /// How many items the model actually scored; the rest carry fallback
    /// scores. `items.len() == candidates.len()` always.
    pub model_scored: usize,
}

/// Summary context cap inside the scorer prompt (chars), so the whole prompt
/// stays small enough for a 0.5B model.
const SUMMARY_CHAR_CAP: usize = 200;

/// One-item scoring prompt — the exact shape verified live against
/// qwen2.5:1.5b-instruct (3/3 clean JSON replies on real candidates).
pub fn score_prompt(item: &StoredItem) -> String {
    let summary = match item.summary.as_deref() {
        Some(s) => truncate_chars(s, SUMMARY_CHAR_CAP),
        None => String::new(),
    };
    let published = item.published_at.as_deref().unwrap_or("unknown date");
    format!(
        "You are scoring one news item for a daily AI briefing. \
Judge how NEW TODAY and relevant to AI practitioners it is \
(0-10; recency matters more than general importance).\n\n\
Item ({published}, {}, {}) {} — {}\n\n\
Reply with ONLY this JSON, nothing else: {{\"score\": 7, \"category\": \"news\"}} \
where category is one of news, paper, repo, release. \
Score the item above, not the example.\n",
        item.source,
        item.kind.as_str(),
        item.title,
        summary
    )
}

/// Parse the model's one-item JSON reply. `None` on anything malformed or
/// out of range — the caller retries once, then falls back. An invalid or
/// missing category derives from the item's kind.
pub fn parse_score(text: &str, item: &StoredItem) -> Option<ScoredItem> {
    let value: Value = serde_json::from_str(&strip_fences(text)).ok()?;
    let score = value.get("score").and_then(Value::as_i64)?;
    if !(0..=10).contains(&score) {
        return None;
    }
    let category = value
        .get("category")
        .and_then(Value::as_str)
        .and_then(|c| c.parse::<Category>().ok())
        .unwrap_or_else(|| Category::from_kind(&item.kind));
    Some(ScoredItem {
        item: item.clone(),
        score: score as u8,
        category,
    })
}

/// Deterministic scoring when the model is unavailable: input order
/// (newest-first) kept, scores descending from 10, categories from kind.
pub fn fallback_scores(candidates: &[StoredItem]) -> Vec<ScoredItem> {
    candidates
        .iter()
        .enumerate()
        .map(|(idx, item)| ScoredItem {
            item: item.clone(),
            score: if idx < 10 { (10 - idx) as u8 } else { 0 },
            category: Category::from_kind(&item.kind),
        })
        .collect()
}

/// Fallback score for a single item at position `idx` (recency decay from
/// 10) — used when the model cannot score that item.
fn fallback_score_for(idx: usize, item: &StoredItem) -> ScoredItem {
    ScoredItem {
        item: item.clone(),
        score: if idx < 10 { (10 - idx) as u8 } else { 0 },
        category: Category::from_kind(&item.kind),
    }
}

/// Score one item via the model: one stricter retry on malformed output,
/// no retry on transport errors (the server is down — a second call would
/// hang the pipeline). `None` → the caller uses the fallback score.
/// Every failure is traced to stderr when `AI_BRIEFING_DEBUG` is set.
pub async fn score_item(model: &dyn Model, item: &StoredItem) -> Option<ScoredItem> {
    let prompt = score_prompt(item);
    let raw = match model.complete(&prompt).await {
        Ok(raw) => raw,
        Err(e) => {
            debug_trace(&format!("{}: transport error, no retry: {e:#}", item.title));
            return None;
        }
    };
    match parse_score(&raw, item) {
        Some(scored) => {
            debug_trace(&format!("{}: ok (score {})", item.title, scored.score));
            Some(scored)
        }
        None => {
            debug_trace(&format!(
                "{}: parse failed — retrying; raw: {}",
                item.title,
                preview(&raw)
            ));
            let stricter = format!("{prompt}\nRemember: reply with ONLY the JSON object.");
            let raw2 = model.complete(&stricter).await.ok()?;
            match parse_score(&raw2, item) {
                Some(scored) => {
                    debug_trace(&format!(
                        "{}: retry ok (score {})",
                        item.title, scored.score
                    ));
                    Some(scored)
                }
                None => {
                    debug_trace(&format!(
                        "{}: retry failed; raw: {}",
                        item.title,
                        preview(&raw2)
                    ));
                    None
                }
            }
        }
    }
}

/// Score every candidate with its own model call, sequentially (the local
/// Ollama serves one generation at a time). Items the model cannot score
/// get the deterministic fallback score, so candidates are never dropped.
/// Result is sorted by score DESC, then published_at DESC. Never returns
/// `Err`.
pub async fn score_candidates(model: &dyn Model, candidates: &[StoredItem]) -> ScoreOutcome {
    let mut items = Vec::with_capacity(candidates.len());
    let mut model_scored = 0;
    for (idx, item) in candidates.iter().enumerate() {
        match score_item(model, item).await {
            Some(scored) => {
                items.push(scored);
                model_scored += 1;
            }
            None => items.push(fallback_score_for(idx, item)),
        }
    }
    items.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.item.published_at.cmp(&a.item.published_at))
    });
    ScoreOutcome {
        items,
        model_scored,
    }
}

/// Env-gated debug trace (`AI_BRIEFING_DEBUG=1`): explains every scorer
/// fallback on stderr. Off in normal runs.
fn debug_trace(msg: &str) {
    if std::env::var_os("AI_BRIEFING_DEBUG").is_some() {
        eprintln!("[scorer] {msg}");
    }
}

/// First 300 chars of a model reply, newlines collapsed, for tracing.
fn preview(text: &str) -> String {
    text.chars()
        .take(300)
        .collect::<String>()
        .replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{ScriptedModel, test_item};
    use crate::types::Kind;

    fn candidates(n: usize) -> Vec<StoredItem> {
        (1..=n).map(|i| test_item(&format!("item {i}"))).collect()
    }

    #[test]
    fn test_parse_score_valid() {
        let item = test_item("some item");
        let scored = parse_score(r#"{"score":7,"category":"news"}"#, &item).unwrap();
        assert_eq!(scored.score, 7);
        assert_eq!(scored.category, Category::News);
        assert_eq!(scored.item.title, "some item");
    }

    #[test]
    fn test_parse_score_strips_code_fences() {
        let item = test_item("x");
        let scored =
            parse_score("```json\n{\"score\":3,\"category\":\"repo\"}\n```", &item).unwrap();
        assert_eq!(scored.score, 3);
        assert_eq!(scored.category, Category::Repo);
    }

    #[test]
    fn test_parse_score_invalid_category_derives_from_kind() {
        let mut item = test_item("x");
        item.kind = Kind::Paper;
        let scored = parse_score(r#"{"score":4,"category":"banana"}"#, &item).unwrap();
        assert_eq!(scored.category, Category::Paper);
        // missing category also derives
        let scored2 = parse_score(r#"{"score":4}"#, &item).unwrap();
        assert_eq!(scored2.category, Category::Paper);
    }

    #[test]
    fn test_parse_score_rejects_malformed() {
        let item = test_item("x");
        assert!(parse_score("I think it's fine", &item).is_none());
        assert!(parse_score(r#"{"score":11}"#, &item).is_none());
        assert!(parse_score(r#"{"score":-1}"#, &item).is_none());
        assert!(parse_score(r#"{"score":"high"}"#, &item).is_none());
        assert!(parse_score(r#"{"category":"news"}"#, &item).is_none());
    }

    #[tokio::test]
    async fn test_score_item_uses_model() {
        let model = ScriptedModel::ok(vec![r#"{"score":5,"category":"news"}"#]);
        let scored = score_item(&model, &test_item("x")).await.unwrap();
        assert_eq!(scored.score, 5);
        assert_eq!(model.call_count(), 1);
    }

    #[tokio::test]
    async fn test_score_item_retries_on_parse_failure() {
        let model = ScriptedModel::ok(vec!["prose", r#"{"score":3,"category":"news"}"#]);
        let scored = score_item(&model, &test_item("x")).await.unwrap();
        assert_eq!(scored.score, 3);
        assert_eq!(model.call_count(), 2);
    }

    #[tokio::test]
    async fn test_score_item_transport_error_no_retry() {
        let model = ScriptedModel::new(vec![Err("connection refused".to_string())]);
        assert!(score_item(&model, &test_item("x")).await.is_none());
        assert_eq!(model.call_count(), 1); // transport error: no retry
    }

    #[tokio::test]
    async fn test_score_candidates_per_item_with_fallback() {
        // 3 items: item 1 scored, item 2 fails twice (fallback), item 3 scored
        let model = ScriptedModel::new(vec![
            Ok(r#"{"score":5,"category":"news"}"#.to_string()), // item 1
            Ok("prose".to_string()),                            // item 2 attempt 1
            Ok("still prose".to_string()),                      // item 2 attempt 2
            Ok(r#"{"score":8,"category":"news"}"#.to_string()), // item 3
        ]);
        let out = score_candidates(&model, &candidates(3)).await;
        assert_eq!(out.model_scored, 2);
        assert_eq!(out.items.len(), 3); // nothing dropped
        assert_eq!(model.call_count(), 4);
        // sorted by score DESC: item 2 (fallback 9 at idx 1), item 3 (8), item 1 (5)
        assert_eq!(out.items[0].item.title, "item 2");
        assert_eq!(out.items[0].score, 9);
        assert_eq!(out.items[1].item.title, "item 3");
        assert_eq!(out.items[1].score, 8);
        assert_eq!(out.items[2].item.title, "item 1");
        assert_eq!(out.items[2].score, 5);
    }

    #[tokio::test]
    async fn test_score_candidates_empty() {
        let model = ScriptedModel::ok(vec![]);
        let out = score_candidates(&model, &[]).await;
        assert_eq!(out.model_scored, 0);
        assert!(out.items.is_empty());
        assert_eq!(model.call_count(), 0);
    }

    #[test]
    fn test_score_prompt_contains_item_and_caps_summary() {
        let mut item = test_item("Big Title");
        item.summary = Some("word ".repeat(5000));
        let prompt = score_prompt(&item);
        assert!(prompt.contains("Big Title"));
        assert!(prompt.contains('…')); // summary truncated
        assert!(prompt.contains("not the example"));
        let line = prompt.lines().find(|l| l.starts_with("Item (")).unwrap();
        assert!(line.chars().count() < 400, "line too long: {}", line.len());
    }

    #[test]
    fn test_fallback_scores_orders_by_input() {
        let cands = candidates(12);
        let scored = fallback_scores(&cands);
        assert_eq!(scored.len(), 12);
        assert_eq!(scored[0].score, 10);
        assert_eq!(scored[1].score, 9);
        assert_eq!(scored[10].score, 0);
        assert_eq!(scored[11].score, 0); // saturating
        assert_eq!(scored[0].item.title, "item 1"); // input order kept
        assert_eq!(scored[0].category, Category::News); // derived from kind
    }
}
