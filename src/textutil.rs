//! Small text helpers shared by the scorer and explainer prompts.

/// Truncate to at most `max` chars, cutting at the last whitespace when one
/// exists inside the limit, and appending "…" when anything was cut.
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max).collect();
    match head.rfind(' ') {
        Some(pos) => format!("{}…", head[..pos].trim_end()),
        None => format!("{head}…"),
    }
}

/// Truncate to at most `max` whitespace-separated words (whitespace runs are
/// collapsed), appending "…" when anything was cut.
pub fn truncate_words(s: &str, max: usize) -> String {
    let words: Vec<&str> = s.split_whitespace().collect();
    if words.len() <= max {
        return words.join(" ");
    }
    let mut out = words[..max].join(" ");
    out.push('…');
    out
}

/// Strip optional markdown code fences and surrounding whitespace.
pub fn strip_fences(text: &str) -> String {
    let trimmed = text.trim();
    let trimmed = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .unwrap_or(trimmed);
    let trimmed = trimmed.trim();
    let trimmed = trimmed.strip_suffix("```").unwrap_or(trimmed);
    trimmed.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_truncate_chars_short_unchanged() {
        assert_eq!(truncate_chars("hello world", 20), "hello world");
        assert_eq!(truncate_chars("exact", 5), "exact");
    }

    #[test]
    fn test_truncate_chars_cuts_at_last_space() {
        // head = "aaa bbb " (8 chars), last space at 7 -> keep "aaa bbb" + ellipsis
        assert_eq!(truncate_chars("aaa bbb ccc", 8), "aaa bbb…");
        // "hello world" head(10) = "hello worl", last space at 5 -> "hello…"
        assert_eq!(truncate_chars("hello world", 10), "hello…");
    }

    #[test]
    fn test_truncate_chars_no_space_hard_cut() {
        assert_eq!(truncate_chars("abcdefghij", 5), "abcde…");
    }

    #[test]
    fn test_truncate_words_collapses_and_caps() {
        assert_eq!(truncate_words("a  b   c", 5), "a b c");
        assert_eq!(truncate_words("one two three four", 2), "one two…");
        assert_eq!(truncate_words("short", 10), "short");
    }

    #[test]
    fn test_strip_fences_variants() {
        assert_eq!(strip_fences("```json\n{\"a\":1}\n```"), "{\"a\":1}");
        assert_eq!(strip_fences("```\nplain\n```"), "plain");
        // no fence: just trimmed
        assert_eq!(strip_fences("  {\"a\":1}  "), "{\"a\":1}");
        // opening fence without closing fence: prefix stripped, rest kept
        assert_eq!(strip_fences("```json\n{\"a\":1}"), "{\"a\":1}");
        // uppercase fence: backticks stripped but "JSON" marker remains, so
        // JSON parse fails and the pipeline falls back safely (current behavior)
        assert_eq!(strip_fences("```JSON\n{\"a\":1}```"), "JSON\n{\"a\":1}");
    }
}
