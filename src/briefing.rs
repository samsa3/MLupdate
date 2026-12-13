//! Briefing markdown parser: turns the fixed-format briefing files produced
//! by `compile::render_briefing` into structured data for the reader TUI.
//! Tolerant by design — malformed files yield a best-effort structure and
//! never panic.

use std::path::Path;

use chrono::NaiveDate;

/// One briefing entry: title, plain-language explanation, source, url.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    pub explanation: String,
    pub source: String,
    pub url: String,
}

/// A named group of entries (Papers / Repos / News).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub entries: Vec<Entry>,
}

/// A parsed briefing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Briefing {
    pub date: String,
    pub top_story: Option<String>,
    pub sections: Vec<Section>,
    pub empty_note: Option<String>,
}

/// Parse briefing markdown. Recognised lines:
/// - `> **Top story:** {title}`
/// - `## {Section}`
/// - `### {title}` (entry start)
/// - `*{source} · {url}*` (entry footer — completes the entry)
/// - `_Nothing fresh today._` (empty-day note)
///
/// Anything else between an entry title and its footer joins the
/// explanation. Entries without a footer are kept with empty source/url.
pub fn parse(date: &str, md: &str) -> Briefing {
    let mut top_story = None;
    let mut sections: Vec<Section> = Vec::new();
    let mut empty_note = None;
    let mut cur_section: Option<usize> = None;
    // pending entry: title + explanation lines (footer not seen yet)
    let mut cur_title: Option<String> = None;
    let mut cur_lines: Vec<String> = Vec::new();

    // Complete the pending entry (if any) with an optional footer.
    macro_rules! flush {
        ($footer:expr) => {
            if let Some(title) = cur_title.take() {
                let explanation = cur_lines.join(" ");
                let (source, url) = $footer.unwrap_or_default();
                match cur_section {
                    Some(si) => {
                        if let Some(sec) = sections.get_mut(si) {
                            sec.entries.push(Entry {
                                title,
                                explanation,
                                source,
                                url,
                            });
                        }
                    }
                    None => sections.push(Section {
                        name: "Other".to_string(),
                        entries: vec![Entry {
                            title,
                            explanation,
                            source,
                            url,
                        }],
                    }),
                }
                cur_lines.clear();
            }
        };
    }

    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("> **Top story:**") {
            top_story = Some(rest.trim().to_string());
            continue;
        }
        if trimmed == "_Nothing fresh today._" {
            empty_note = Some(trimmed.to_string());
            continue;
        }
        if let Some(name) = trimmed.strip_prefix("## ") {
            flush!(None);
            sections.push(Section {
                name: name.trim().to_string(),
                entries: Vec::new(),
            });
            cur_section = Some(sections.len() - 1);
            continue;
        }
        if let Some(title) = trimmed.strip_prefix("### ") {
            flush!(None);
            cur_title = Some(title.trim().to_string());
            continue;
        }
        if is_footer(trimmed) {
            flush!(Some(split_footer(trimmed)));
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        // stray content joins the current entry's explanation (if any)
        if cur_title.is_some() {
            cur_lines.push(trimmed.to_string());
        }
    }
    flush!(None);

    Briefing {
        date: date.to_string(),
        top_story,
        sections,
        empty_note,
    }
}

/// `*source · url*` — italic footer line.
fn is_footer(trimmed: &str) -> bool {
    trimmed.len() > 2
        && trimmed.starts_with('*')
        && trimmed.ends_with('*')
        && trimmed.contains(" · ")
}

/// Split a footer into (source, url); malformed footers keep the whole text
/// as source and an empty url.
fn split_footer(trimmed: &str) -> (String, String) {
    let inner = &trimmed[1..trimmed.len() - 1];
    match inner.split_once(" · ") {
        Some((source, url)) => (source.trim().to_string(), url.trim().to_string()),
        None => (inner.trim().to_string(), String::new()),
    }
}

/// All briefing dates under `{data_dir}/briefings/`, newest first. Only
/// `YYYY-MM-DD.md` filenames count; everything else is ignored.
pub fn list_dates(data_dir: &str) -> Vec<String> {
    let dir = Path::new(data_dir).join("briefings");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut dates: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".md")?;
            NaiveDate::parse_from_str(stem, "%Y-%m-%d").ok()?;
            Some(stem.to_string())
        })
        .collect();
    dates.sort();
    dates.reverse();
    dates
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"# AI Briefing — 2026-12-12

> **Top story:** Top thing happens

Top story explanation lives here.

## Papers
### Paper one

Explanation line one of paper one.
Explanation line two of paper one.

*hackernews-frontpage · https://x/1*

### Paper two

Short explanation.

*arxiv-cs.ai · https://x/2*

## News
### News item

*theverge-ai · https://x/3*
"#;

    #[test]
    fn test_parse_full_briefing() {
        let b = parse("2026-12-12", SAMPLE);
        assert_eq!(b.date, "2026-12-12");
        assert_eq!(b.top_story.as_deref(), Some("Top thing happens"));
        assert_eq!(b.empty_note, None);
        assert_eq!(b.sections.len(), 2);
        assert_eq!(b.sections[0].name, "Papers");
        assert_eq!(b.sections[1].name, "News");
        assert_eq!(b.sections[0].entries.len(), 2);
        // multi-line explanations join with spaces
        assert_eq!(
            b.sections[0].entries[0].explanation,
            "Explanation line one of paper one. Explanation line two of paper one."
        );
        assert_eq!(b.sections[0].entries[0].source, "hackernews-frontpage");
        assert_eq!(b.sections[0].entries[0].url, "https://x/1");
        assert_eq!(b.sections[1].entries[0].title, "News item");
        // sections keep document order
        let titles: Vec<&str> = b
            .sections
            .iter()
            .flat_map(|s| s.entries.iter())
            .map(|e| e.title.as_str())
            .collect();
        assert_eq!(titles, vec!["Paper one", "Paper two", "News item"]);
    }

    #[test]
    fn test_parse_empty_briefing() {
        let md = "# AI Briefing — 2026-12-13\n\n_Nothing fresh today._\n";
        let b = parse("2026-12-13", md);
        assert_eq!(b.empty_note.as_deref(), Some("_Nothing fresh today._"));
        assert!(b.sections.is_empty());
        assert_eq!(b.top_story, None);
    }

    #[test]
    fn test_parse_tolerates_malformed() {
        // entry without footer, stray lines before any section, footer-less
        // top story — best effort, no panic
        let md = "stray line before everything\n### Orphan entry\n\nSome explanation.\n\n> **Top story:** Mystery\n";
        let b = parse("2026-12-12", md);
        assert_eq!(b.top_story.as_deref(), Some("Mystery"));
        // the orphan entry lands in an implicit "Other" section
        assert_eq!(b.sections.len(), 1);
        assert_eq!(b.sections[0].name, "Other");
        assert_eq!(b.sections[0].entries[0].title, "Orphan entry");
        assert_eq!(b.sections[0].entries[0].explanation, "Some explanation.");
        assert_eq!(b.sections[0].entries[0].source, "");
        assert_eq!(b.sections[0].entries[0].url, "");
        // a bare italic line (no " · " separator) is not a footer — it joins
        // the explanation, keeping the parse strict about the real format
        let md2 = "### T\n\n*justsource*\n";
        let b2 = parse("2026-12-12", md2);
        assert_eq!(b2.sections[0].entries[0].explanation, "*justsource*");
        assert_eq!(b2.sections[0].entries[0].source, "");
        // footer with an empty url side still parses
        let md3 = "### T\n\n*source · *\n";
        let b3 = parse("2026-12-12", md3);
        assert_eq!(b3.sections[0].entries[0].source, "source");
        assert_eq!(b3.sections[0].entries[0].url, "");
    }

    #[test]
    fn test_list_dates_sorted_and_filtered() {
        let dir = std::env::temp_dir().join("ai-briefing-listdates-test");
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(dir.join("briefings")).unwrap();
        std::fs::write(dir.join("briefings/2026-12-12.md"), "x").unwrap();
        std::fs::write(dir.join("briefings/2026-12-13.md"), "x").unwrap();
        std::fs::write(dir.join("briefings/notes.txt"), "x").unwrap();
        std::fs::write(dir.join("briefings/garbage.md"), "x").unwrap();
        let dates = list_dates(dir.to_str().unwrap());
        assert_eq!(dates, vec!["2026-12-13", "2026-12-12"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_list_dates_missing_dir_is_empty() {
        let dir = std::env::temp_dir().join("ai-briefing-listdates-missing");
        std::fs::remove_dir_all(&dir).ok();
        assert!(list_dates(dir.to_str().unwrap()).is_empty());
    }
}
