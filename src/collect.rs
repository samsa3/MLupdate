use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::Result;

use crate::config::Config;
use crate::fetch::github::GithubSource;
use crate::fetch::gnews::GNewsSource;
use crate::fetch::guardian::GuardianSource;
use crate::fetch::newsapi::NewsApiSource;
use crate::fetch::rss::RssSource;
use crate::fetch::tensorfeed::TensorFeedSource;
use crate::store;
use crate::types::Source;

#[derive(Debug)]
pub struct CollectReport {
    /// One entry per source: fetched-item count, or the failure reason.
    pub per_source: Vec<(String, Result<usize, String>)>,
    pub stored: usize,
    pub duplicates: usize,
}

/// Build every enabled source from config plus stored keys: the keyless set
/// (RSS feeds, github-trending, tensorfeed) always, then each optional
/// provider (newsapi/gnews/guardian) iff its key exists in `keys`.
pub fn build_sources(cfg: &Config, keys: &HashMap<String, String>) -> Vec<Box<dyn Source>> {
    let mut sources: Vec<Box<dyn Source>> = Vec::new();
    for feed in &cfg.feeds.rss {
        sources.push(Box::new(RssSource::new(feed.clone())));
    }
    if cfg.feeds.github_trending.enabled {
        sources.push(Box::new(GithubSource::new(
            cfg.feeds.github_trending.clone(),
            cfg.github.clone(),
            cfg.pipeline.recency_window_hours,
        )));
    }
    if cfg.feeds.tensorfeed.enabled {
        sources.push(Box::new(TensorFeedSource::new(
            cfg.feeds.tensorfeed.clone(),
        )));
    }
    if let Some(key) = keys.get("newsapi") {
        sources.push(Box::new(NewsApiSource::new(
            cfg.optional.newsapi.clone(),
            key.clone(),
            crate::fetch::newsapi::BASE,
        )));
    }
    if let Some(key) = keys.get("gnews") {
        sources.push(Box::new(GNewsSource::new(
            cfg.optional.gnews.clone(),
            key.clone(),
            crate::fetch::gnews::BASE,
        )));
    }
    if let Some(key) = keys.get("guardian") {
        sources.push(Box::new(GuardianSource::new(
            cfg.optional.guardian.clone(),
            key.clone(),
            crate::fetch::guardian::BASE,
        )));
    }
    sources
}

/// Fetch all sources concurrently, dedupe by URL (in-run and against the
/// store), and persist. Per-source failures are reported, never fatal;
/// only storage failures abort.
pub async fn collect_with(sources: Vec<Box<dyn Source>>, cfg: &Config) -> Result<CollectReport> {
    let mut join_set = tokio::task::JoinSet::new();
    for src in sources {
        join_set.spawn(async move { (src.name(), src.fetch().await) });
    }

    let db_path = Path::new(&cfg.pipeline.data_dir).join("ai-briefing.db");
    let conn = store::open(&db_path)?;

    let mut per_source = Vec::new();
    let mut seen = HashSet::new();
    let mut stored = 0usize;
    let mut duplicates = 0usize;

    while let Some(joined) = join_set.join_next().await {
        match joined {
            Ok((name, Ok(items))) => {
                let mut count = 0;
                for item in items {
                    count += 1;
                    if !seen.insert(item.url.clone()) {
                        duplicates += 1;
                        continue;
                    }
                    if store::upsert_item(&conn, &item)? {
                        stored += 1;
                    } else {
                        duplicates += 1;
                    }
                }
                per_source.push((name, Ok(count)));
            }
            Ok((name, Err(e))) => per_source.push((name, Err(e.to_string()))),
            Err(e) => per_source.push(("<task join error>".into(), Err(e.to_string()))),
        }
    }

    Ok(CollectReport {
        per_source,
        stored,
        duplicates,
    })
}

/// Convenience wrapper: build sources from config + keys, then collect.
pub async fn collect(cfg: &Config, keys: &HashMap<String, String>) -> Result<CollectReport> {
    collect_with(build_sources(cfg, keys), cfg).await
}

/// Plain-text report: one line per source, then totals.
pub fn render_report(report: &CollectReport) -> String {
    let mut out = String::new();
    for (name, res) in &report.per_source {
        match res {
            Ok(n) => out.push_str(&format!("{name}: {n} items\n")),
            Err(e) => out.push_str(&format!("{name}: FAILED: {e}\n")),
        }
    }
    out.push_str(&format!(
        "stored {}, skipped {} duplicates\n",
        report.stored, report.duplicates
    ));
    out
}

#[cfg(test)]
mod tests {
    use crate::collect::{CollectReport, build_sources, collect_with, render_report};
    use crate::config::Config;
    use crate::types::{Kind, RawItem, Source};

    use std::collections::HashMap;

    fn item(url: &str) -> RawItem {
        RawItem {
            url: url.into(),
            title: format!("title {url}"),
            source: "mock".into(),
            kind: Kind::News,
            published_at: None,
            summary: None,
        }
    }

    struct MockSource {
        name: String,
        result: Result<Vec<RawItem>, String>,
    }

    #[async_trait::async_trait]
    impl Source for MockSource {
        fn name(&self) -> String {
            self.name.clone()
        }
        async fn fetch(&self) -> anyhow::Result<Vec<RawItem>> {
            match &self.result {
                Ok(items) => Ok(items.clone()),
                Err(e) => anyhow::bail!("{e}"),
            }
        }
    }

    fn temp_cfg(name: &str) -> Config {
        let mut cfg = Config::default();
        cfg.pipeline.data_dir = std::env::temp_dir()
            .join(format!("ai-briefing-collect-test-{name}"))
            .to_string_lossy()
            .into_owned();
        cfg
    }

    #[test]
    fn test_collect_stores_and_dedupes() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let cfg = temp_cfg("dedupe");
        let sources: Vec<Box<dyn Source>> = vec![
            Box::new(MockSource {
                name: "a".into(),
                result: Ok(vec![item("https://x/1")]),
            }),
            Box::new(MockSource {
                name: "b".into(),
                result: Ok(vec![item("https://x/1")]),
            }),
        ];
        let report = rt.block_on(collect_with(sources, &cfg)).unwrap();
        assert_eq!(report.stored, 1);
        assert_eq!(report.duplicates, 1);
        std::fs::remove_dir_all(&cfg.pipeline.data_dir).ok();
    }

    #[test]
    fn test_failing_source_does_not_abort() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let cfg = temp_cfg("failure");
        let sources: Vec<Box<dyn Source>> = vec![
            Box::new(MockSource {
                name: "bad".into(),
                result: Err("boom".into()),
            }),
            Box::new(MockSource {
                name: "good".into(),
                result: Ok(vec![item("https://x/2")]),
            }),
        ];
        let report = rt.block_on(collect_with(sources, &cfg)).unwrap();
        assert_eq!(report.stored, 1);
        let bad = report.per_source.iter().find(|(n, _)| n == "bad").unwrap();
        assert!(bad.1.is_err());
        let good = report.per_source.iter().find(|(n, _)| n == "good").unwrap();
        assert!(good.1.is_ok());
        std::fs::remove_dir_all(&cfg.pipeline.data_dir).ok();
    }

    #[test]
    fn test_report_rendering() {
        let report = CollectReport {
            per_source: vec![
                ("mock-a".into(), Ok(3)),
                ("mock-b".into(), Err("rate limit".into())),
            ],
            stored: 3,
            duplicates: 1,
        };
        let out = render_report(&report);
        assert!(out.contains("mock-a: 3 items"), "{out}");
        assert!(out.contains("mock-b: FAILED: rate limit"), "{out}");
        assert!(out.contains("stored 3, skipped 1 duplicates"), "{out}");
    }

    #[test]
    fn test_build_sources_with_no_keys_unchanged() {
        let cfg = Config::default();
        let sources = build_sources(&cfg, &HashMap::new());
        let names: Vec<String> = sources.iter().map(|s| s.name()).collect();
        // keyless set: every RSS feed + github-trending + tensorfeed (both on)
        assert_eq!(names.len(), cfg.feeds.rss.len() + 2, "{names:?}");
        for optional in ["newsapi", "gnews", "guardian"] {
            assert!(!names.iter().any(|n| n == optional), "{names:?}");
        }
    }

    #[test]
    fn test_build_sources_includes_keyed_providers() {
        let cfg = Config::default();
        let mut keys = HashMap::new();
        keys.insert("newsapi".to_string(), "k1".to_string());
        keys.insert("gnews".to_string(), "k2".to_string());
        keys.insert("guardian".to_string(), "k3".to_string());
        let names: Vec<String> = build_sources(&cfg, &keys)
            .iter()
            .map(|s| s.name())
            .collect();
        for optional in ["newsapi", "gnews", "guardian"] {
            assert!(names.iter().any(|n| n == optional), "{names:?}");
        }
        assert_eq!(names.len(), cfg.feeds.rss.len() + 5, "{names:?}");
        // partial keys only add what was keyed
        let mut partial = HashMap::new();
        partial.insert("newsapi".to_string(), "k1".to_string());
        let names: Vec<String> = build_sources(&cfg, &partial)
            .iter()
            .map(|s| s.name())
            .collect();
        assert!(names.iter().any(|n| n == "newsapi"), "{names:?}");
        assert!(!names.iter().any(|n| n == "gnews"), "{names:?}");
        assert!(!names.iter().any(|n| n == "guardian"), "{names:?}");
    }
}
