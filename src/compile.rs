//! Markdown briefing compiler: renders scored + explained items into the
//! daily news-style markdown file.

use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::scorer::{Category, ScoredItem};

/// A scored item plus its plain-language explanation.
#[derive(Debug, Clone)]
pub struct BriefingItem {
    pub scored: ScoredItem,
    pub explanation: String,
}

/// Render the daily briefing markdown: header, top story, then Papers/Repos/
/// News sections (only non-empty ones; items sorted by score DESC inside
/// each). `Release`-category items render under News.
pub fn render_briefing(date: &str, items: &[BriefingItem]) -> String {
    let mut out = String::new();
    out.push_str(&format!("# AI Briefing — {date}\n\n"));
    if items.is_empty() {
        out.push_str("_Nothing fresh today._\n");
        return out;
    }
    // Top story: first item with the highest score (input may be unsorted).
    let mut top = &items[0];
    for candidate in items.iter().skip(1) {
        if candidate.scored.score > top.scored.score {
            top = candidate;
        }
    }
    out.push_str(&format!(
        "> **Top story:** {}\n\n{}\n\n",
        top.scored.item.title, top.explanation
    ));
    let sections: [(&str, &[Category]); 3] = [
        ("## Papers", &[Category::Paper]),
        ("## Repos", &[Category::Repo]),
        ("## News", &[Category::News, Category::Release]),
    ];
    for (heading, categories) in sections {
        let mut section_items: Vec<&BriefingItem> = items
            .iter()
            .filter(|b| categories.contains(&b.scored.category))
            .collect();
        if section_items.is_empty() {
            continue;
        }
        section_items.sort_by_key(|b| std::cmp::Reverse(b.scored.score));
        out.push_str(heading);
        out.push('\n');
        for b in section_items {
            out.push_str(&format!(
                "### {}\n\n{}\n\n*{} · {}*\n\n",
                b.scored.item.title, b.explanation, b.scored.item.source, b.scored.item.url
            ));
        }
    }
    out
}

/// `{data_dir}/briefings/{date}.md`
pub fn briefing_path(data_dir: &str, date: &str) -> PathBuf {
    PathBuf::from(data_dir)
        .join("briefings")
        .join(format!("{date}.md"))
}

/// Create the briefings directory if needed and write the file.
pub fn write_briefing(data_dir: &str, date: &str, md: &str) -> Result<PathBuf> {
    let path = briefing_path(data_dir, date);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::write(&path, md).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scorer::{Category, ScoredItem};
    use crate::testutil::test_item;

    fn briefing_item(
        title: &str,
        score: u8,
        category: Category,
        explanation: &str,
    ) -> BriefingItem {
        BriefingItem {
            scored: ScoredItem {
                item: test_item(title),
                score,
                category,
            },
            explanation: explanation.to_string(),
        }
    }

    #[test]
    fn test_render_briefing_sections_and_top_story() {
        let items = vec![
            briefing_item("Paper A", 9, Category::Paper, "Explanation A."),
            briefing_item("Paper B", 5, Category::Paper, "Explanation B."),
            briefing_item("Repo C", 7, Category::Repo, "Explanation C."),
        ];
        let md = render_briefing("2026-12-12", &items);
        assert!(md.starts_with("# AI Briefing — 2026-12-12"));
        assert!(md.contains("> **Top story:** Paper A"));
        assert!(md.contains("Explanation A."));
        // section order: Papers before Repos, no News section
        let papers_pos = md.find("## Papers").unwrap();
        let repos_pos = md.find("## Repos").unwrap();
        assert!(papers_pos < repos_pos);
        assert!(!md.contains("## News"));
        // within Papers: higher score first
        let a_pos = md.find("### Paper A").unwrap();
        let b_pos = md.find("### Paper B").unwrap();
        assert!(a_pos < b_pos);
    }

    #[test]
    fn test_render_briefing_empty() {
        let md = render_briefing("2026-12-12", &[]);
        assert!(md.contains("_Nothing fresh today._"));
        assert!(md.starts_with("# AI Briefing — 2026-12-12"));
    }

    #[test]
    fn test_item_block_format() {
        let items = vec![briefing_item("Repo C", 7, Category::Repo, "Explanation C.")];
        let md = render_briefing("2026-12-12", &items);
        assert!(md.contains("### Repo C"));
        assert!(md.contains("Explanation C."));
        assert!(md.contains("*test-source · https://example.com/Repo C*"));
    }

    #[test]
    fn test_render_briefing_release_category_goes_under_news() {
        let items = vec![briefing_item(
            "Release X",
            6,
            Category::Release,
            "Explanation X.",
        )];
        let md = render_briefing("2026-12-12", &items);
        assert!(md.contains("## News"));
        assert!(md.contains("### Release X"));
    }

    #[test]
    fn test_top_story_is_highest_score_even_when_unsorted_input() {
        let items = vec![
            briefing_item("Paper Low", 2, Category::Paper, "Low."),
            briefing_item("Repo High", 9, Category::Repo, "High."),
        ];
        let md = render_briefing("2026-12-12", &items);
        assert!(md.contains("> **Top story:** Repo High"));
    }

    #[test]
    fn test_write_briefing_creates_file() {
        let dir = std::env::temp_dir().join("ai-briefing-compile-test");
        let path = write_briefing(dir.to_str().unwrap(), "2026-12-12", "# test").unwrap();
        assert_eq!(path, briefing_path(dir.to_str().unwrap(), "2026-12-12"));
        assert!(path.exists());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# test");
        std::fs::remove_dir_all(&dir).ok();
    }
}
