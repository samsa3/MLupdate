//! Per-item plain-language explainer: one small prompt per item, strict-JSON
//! parse with a single retry, deterministic fallback from the stored summary.

use anyhow::{Result, bail};
use serde_json::Value;

use crate::ollama::Model;
use crate::store::StoredItem;
use crate::textutil::{strip_fences, truncate_chars, truncate_words};

/// Summary context cap in the explainer prompt (words).
const SUMMARY_WORD_CAP: usize = 500;
/// Hard cap on the explanation length (chars).
const EXPLANATION_CHAR_CAP: usize = 800;
/// Fallback summary cap (chars).
const FALLBACK_SUMMARY_CHARS: usize = 300;

#[derive(Debug)]
pub struct ExplainOutcome {
    pub text: String,
    pub used_model: bool,
}

/// One prompt per item; the model replies with a JSON object.
pub fn explain_prompt(item: &StoredItem) -> String {
    let summary = item
        .summary
        .as_deref()
        .map(|s| truncate_words(s, SUMMARY_WORD_CAP))
        .unwrap_or_default();
    let published = item.published_at.as_deref().unwrap_or("unknown");
    format!(
        "Explain the following news item in 2-4 plain sentences. \
No jargon. Say what it is and why it matters.\n\n\
Title: {title}\nDate: {published}\nSource: {source}\nSummary: {summary}\n\n\
Reply with ONLY JSON, nothing else, like: {{\"text\": \"<your explanation>\"}}",
        title = item.title,
        published = published,
        source = item.source,
        summary = summary
    )
}

/// Parse the model's JSON object; requires a non-empty trimmed `text`,
/// capped at [`EXPLANATION_CHAR_CAP`] chars (cut at a word boundary).
pub fn parse_explanation(text: &str) -> Result<String> {
    let value: Value = serde_json::from_str(&strip_fences(text))?;
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if text.is_empty() {
        bail!("explanation text is empty");
    }
    Ok(truncate_chars(text, EXPLANATION_CHAR_CAP))
}

/// Deterministic explanation when the model is unavailable or unusable:
/// the stored summary truncated to ~300 chars, else title + source.
pub fn fallback_explanation(item: &StoredItem) -> String {
    match item.summary.as_deref() {
        Some(summary) => truncate_chars(summary, FALLBACK_SUMMARY_CHARS),
        None => format!("{} — from {}.", item.title, item.source),
    }
}

/// Explain one item via the model with one stricter retry on malformed
/// output; falls back deterministically on any failure. Transport errors do
/// not retry. Never returns `Err`.
pub async fn explain_item(model: &dyn Model, item: &StoredItem) -> ExplainOutcome {
    let prompt = explain_prompt(item);
    let outcome = match model.complete(&prompt).await {
        Ok(raw) => parse_explanation(&raw),
        Err(_) => {
            return ExplainOutcome {
                text: fallback_explanation(item),
                used_model: false,
            };
        }
    };
    match outcome {
        Ok(text) => ExplainOutcome {
            text,
            used_model: true,
        },
        Err(_) => {
            // one retry with a stricter instruction line
            let stricter = format!("{prompt}\nRemember: reply with ONLY the JSON object.");
            match model.complete(&stricter).await {
                Ok(raw) => match parse_explanation(&raw) {
                    Ok(text) => ExplainOutcome {
                        text,
                        used_model: true,
                    },
                    Err(_) => ExplainOutcome {
                        text: fallback_explanation(item),
                        used_model: false,
                    },
                },
                Err(_) => ExplainOutcome {
                    text: fallback_explanation(item),
                    used_model: false,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{ScriptedModel, test_item};

    #[test]
    fn test_parse_explanation_valid() {
        assert_eq!(
            parse_explanation(r#"{"text":" A thing. "}"#).unwrap(),
            "A thing."
        );
    }

    #[test]
    fn test_parse_explanation_strips_code_fences() {
        assert_eq!(
            parse_explanation("```json\n{\"text\":\"ok\"}\n```").unwrap(),
            "ok"
        );
    }

    #[test]
    fn test_parse_explanation_rejects_missing_text() {
        assert!(parse_explanation("{}").is_err());
        assert!(parse_explanation(r#"{"text":""}"#).is_err());
        assert!(parse_explanation(r#"{"text":"   "}"#).is_err());
    }

    #[test]
    fn test_parse_explanation_caps_at_800_chars() {
        let long = "word ".repeat(300); // 1800 chars
        let out = parse_explanation(&format!(r#"{{"text":"{}"}}"#, long)).unwrap();
        assert!(out.chars().count() <= EXPLANATION_CHAR_CAP + 1);
        assert!(out.ends_with('…'));
        // cut at a word boundary: the char before the ellipsis is not mid-word
        let without_ellipsis = &out[..out.chars().count() - 1];
        assert!(without_ellipsis.ends_with(|c: char| c.is_alphanumeric() || c == '.'));
    }

    #[test]
    fn test_explain_prompt_caps_summary_at_500_words() {
        let mut item = test_item("Big release");
        item.summary = Some("word ".repeat(5000));
        let prompt = explain_prompt(&item);
        let summary_line = prompt.lines().find(|l| l.starts_with("Summary: ")).unwrap();
        let words: Vec<&str> = summary_line["Summary: ".len()..]
            .split_whitespace()
            .collect();
        assert!(words.len() <= 500, "got {} words", words.len());
        assert!(summary_line.ends_with('…'));
    }

    #[test]
    fn test_fallback_explanation_from_summary_and_title() {
        let mut item = test_item("Big release");
        item.summary = Some("sentence ".repeat(80)); // 800 chars
        let fb = fallback_explanation(&item);
        assert!(fb.chars().count() <= FALLBACK_SUMMARY_CHARS + 1);
        assert!(fb.ends_with('…'));

        let mut no_summary = test_item("Big release");
        no_summary.summary = None;
        assert_eq!(
            fallback_explanation(&no_summary),
            "Big release — from test-source."
        );
    }

    #[tokio::test]
    async fn test_explain_item_uses_model() {
        let model = ScriptedModel::ok(vec![r#"{"text":"A model summary."}"#]);
        let out = explain_item(&model, &test_item("Big release")).await;
        assert!(out.used_model);
        assert_eq!(out.text, "A model summary.");
        assert_eq!(model.call_count(), 1);
    }

    #[tokio::test]
    async fn test_explain_item_falls_back_on_garbage() {
        let model = ScriptedModel::ok(vec!["sure! here you go", "still prose"]);
        let item = test_item("Big release");
        let out = explain_item(&model, &item).await;
        assert!(!out.used_model);
        assert_eq!(model.call_count(), 2);
        assert_eq!(out.text, fallback_explanation(&item));
    }

    #[tokio::test]
    async fn test_explain_item_model_error_falls_back() {
        let model = ScriptedModel::new(vec![Err("connection refused".to_string())]);
        let item = test_item("Big release");
        let out = explain_item(&model, &item).await;
        assert!(!out.used_model);
        assert_eq!(model.call_count(), 1); // transport error: no retry
        assert_eq!(out.text, fallback_explanation(&item));
    }
}
