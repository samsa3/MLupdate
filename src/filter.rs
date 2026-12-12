//! Cheap pre-model filtering: an AI-relevance keyword gate and the cap on
//! how many candidates go to the scorer. Pure Rust, no model involved.

use crate::store::StoredItem;

/// Hard cap on how many candidates go to the scorer. Scoring is per-item
/// (one model call each, ~10-20 s on a modest CPU), so the cap keeps the
/// scoring stage bounded (~20 calls ≈ 4-7 min).
pub const MAX_SCORER_CANDIDATES: usize = 20;

/// Keywords marking an item as AI-related. Keywords made only of alphanumerics
/// match on word boundaries (so `ai` does not match inside "training");
/// keywords containing other characters (spaces, hyphens, dots) match as
/// substrings (`fine-tun`, `a.i.`, `text-to`).
const KEYWORDS: &[&str] = &[
    // single words — boundary-matched
    "ai",
    "ml",
    "llm",
    "lm",
    "gpt",
    "openai",
    "anthropic",
    "deepmind",
    "mistral",
    "llama",
    "gemini",
    "claude",
    "deepseek",
    "qwen",
    "transformer",
    "diffusion",
    "agent",
    "agents",
    "neural",
    "inference",
    "rag",
    "prompt",
    "embedding",
    "benchmark",
    "reasoning",
    "multimodal",
    "alignment",
    "rlhf",
    "quantization",
    "robot",
    "robotics",
    "chatbot",
    "assistant",
    "copilot",
    "gpu",
    "speech",
    "autonomous",
    "dataset",
    // non-alphanumeric — substring-matched
    "a.i.",
    "fine-tun",
    "text-to",
    "machine learning",
    "deep learning",
    "open weights",
    "open-source model",
    "open source model",
    "model release",
    "model card",
    "training run",
    "computer vision",
];

fn contains_keyword(text_lower: &str, kw: &str) -> bool {
    if !kw.chars().all(|c| c.is_ascii_alphanumeric()) {
        return text_lower.contains(kw);
    }
    // ASCII needles can only start/end on char boundaries in UTF-8 text.
    let mut start = 0;
    while let Some(rel) = text_lower[start..].find(kw) {
        let s = start + rel;
        let e = s + kw.len();
        let before_ok = s == 0
            || !text_lower[..s]
                .chars()
                .next_back()
                .unwrap()
                .is_alphanumeric();
        let after_ok =
            e >= text_lower.len() || !text_lower[e..].chars().next().unwrap().is_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = s + 1;
    }
    false
}

/// True when the title or summary mentions any AI keyword.
pub fn is_ai_relevant(item: &StoredItem) -> bool {
    let mut text = item.title.clone();
    if let Some(summary) = &item.summary {
        text.push(' ');
        text.push_str(summary);
    }
    let lower = text.to_lowercase();
    KEYWORDS.iter().any(|kw| contains_keyword(&lower, kw))
}

/// Relevant candidates, capped at `max` (input order preserved — candidates
/// arrive newest-first from the store).
pub fn shortlist(items: &[StoredItem], max: usize) -> Vec<StoredItem> {
    items
        .iter()
        .filter(|item| is_ai_relevant(item))
        .take(max)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::store::StoredItem;
    use crate::types::Kind;

    fn item(title: &str, summary: Option<&str>) -> StoredItem {
        StoredItem {
            url: "https://x/1".into(),
            title: title.into(),
            source: "test".into(),
            kind: Kind::News,
            published_at: None,
            fetched_at: String::new(),
            summary: summary.map(String::from),
        }
    }

    #[test]
    fn test_is_ai_relevant_matches_title_and_summary() {
        assert!(crate::filter::is_ai_relevant(&item(
            "New LLM benchmark results",
            None
        )));
        assert!(crate::filter::is_ai_relevant(&item(
            "AI raises funding",
            None
        )));
        assert!(!crate::filter::is_ai_relevant(&item(
            "Garden club meeting",
            Some("discusses pruning")
        )));
        assert!(crate::filter::is_ai_relevant(&item(
            "Garden club",
            Some("AI-powered irrigation demo")
        )));
    }

    #[test]
    fn test_ai_keyword_matches_as_word_not_inside_words() {
        // "training" and "explain" contain the letters "ai" but are not AI items
        assert!(!crate::filter::is_ai_relevant(&item(
            "Training tips for dogs",
            None
        )));
        assert!(!crate::filter::is_ai_relevant(&item(
            "How to explain taxes",
            None
        )));
    }

    #[test]
    fn test_shortlist_filters_and_caps() {
        let items = vec![
            item("LLM release", None),
            item("Garden club", Some("flowers")),
            item("New transformer paper", None),
            item("City council", None),
            item("Robotics breakthrough", None),
        ];
        let out = crate::filter::shortlist(&items, 2);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "LLM release");
        assert_eq!(out[1].title, "New transformer paper");
    }

    #[test]
    fn test_shortlist_empty_input() {
        assert!(crate::filter::shortlist(&[], 40).is_empty());
    }
}
