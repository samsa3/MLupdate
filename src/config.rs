use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::types::Kind;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ModelCfg {
    pub name: String,
    pub ollama_url: String,
}

impl Default for ModelCfg {
    fn default() -> Self {
        Self {
            name: "qwen2.5:1.5b-instruct".into(),
            ollama_url: "http://localhost:11434".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct PipelineCfg {
    pub items_per_day: usize,
    pub recency_window_hours: u32,
    pub data_dir: String,
}

impl Default for PipelineCfg {
    fn default() -> Self {
        Self {
            items_per_day: 20,
            recency_window_hours: 24,
            data_dir: "data".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct GithubCfg {
    pub token: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RssFeed {
    pub name: String,
    pub url: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct GithubTrendingCfg {
    pub enabled: bool,
    pub queries: Vec<String>,
    pub min_stars: u32,
}

impl Default for GithubTrendingCfg {
    fn default() -> Self {
        Self {
            enabled: true,
            queries: vec!["artificial-intelligence", "llm", "machine-learning"]
                .into_iter()
                .map(String::from)
                .collect(),
            min_stars: 50,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct TensorFeedCfg {
    pub enabled: bool,
    pub url: String,
    pub limit: u32,
}

impl Default for TensorFeedCfg {
    fn default() -> Self {
        Self {
            enabled: true,
            url: "https://tensorfeed.ai/api/news".into(),
            limit: 30,
        }
    }
}

fn default_feeds() -> Vec<RssFeed> {
    vec![
        RssFeed {
            name: "arxiv-cs.ai".into(),
            url: "https://rss.arxiv.org/rss/cs.AI".into(),
            kind: Kind::Paper,
        },
        RssFeed {
            name: "arxiv-cs.LG".into(),
            url: "https://rss.arxiv.org/rss/cs.LG".into(),
            kind: Kind::Paper,
        },
        RssFeed {
            name: "arxiv-cs.CL".into(),
            url: "https://rss.arxiv.org/rss/cs.CL".into(),
            kind: Kind::Paper,
        },
        RssFeed {
            name: "hackernews-frontpage".into(),
            url: "https://hnrss.org/frontpage".into(),
            kind: Kind::News,
        },
        RssFeed {
            name: "huggingface-blog".into(),
            url: "https://huggingface.co/blog/feed.xml".into(),
            kind: Kind::News,
        },
        RssFeed {
            name: "simon-willison".into(),
            url: "https://simonwillison.net/atom/everything/".into(),
            kind: Kind::News,
        },
        RssFeed {
            name: "theverge-ai".into(),
            url: "https://www.theverge.com/rss/ai-artificial-intelligence/index.xml".into(),
            kind: Kind::News,
        },
        RssFeed {
            name: "techcrunch-ai".into(),
            url: "https://techcrunch.com/category/artificial-intelligence/feed/".into(),
            kind: Kind::News,
        },
        RssFeed {
            name: "mit-tech-review-ai".into(),
            url: "https://www.technologyreview.com/topic/artificial-intelligence/feed".into(),
            kind: Kind::News,
        },
    ]
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct FeedsCfg {
    pub rss: Vec<RssFeed>,
    pub github_trending: GithubTrendingCfg,
    pub tensorfeed: TensorFeedCfg,
}

impl Default for FeedsCfg {
    fn default() -> Self {
        Self {
            rss: default_feeds(),
            github_trending: GithubTrendingCfg::default(),
            tensorfeed: TensorFeedCfg::default(),
        }
    }
}

/// Metadata for an optional (bring-your-own-key) provider. Keys are never
/// stored here — they live in `data/keys.toml`, entered through the app's
/// sources menu. Presence of a key is the only enable gate.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ProviderCfg {
    pub queries: Vec<String>,
    pub tags: Vec<String>,
    pub limit: u32,
}

impl Default for ProviderCfg {
    fn default() -> Self {
        Self {
            queries: Vec::new(),
            tags: Vec::new(),
            limit: 20,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct OptionalCfg {
    pub newsapi: ProviderCfg,
    pub gnews: ProviderCfg,
    pub guardian: ProviderCfg,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub model: ModelCfg,
    pub pipeline: PipelineCfg,
    pub github: GithubCfg,
    pub feeds: FeedsCfg,
    pub optional: OptionalCfg,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: ModelCfg::default(),
            pipeline: PipelineCfg::default(),
            github: GithubCfg::default(),
            feeds: FeedsCfg::default(),
            optional: OptionalCfg::default(),
        }
    }
}

impl Config {
    /// Load config from an optional TOML file. Missing file (or `None`) yields
    /// built-in defaults; a present file overrides section-by-section, with
    /// missing fields inside a present section falling back to struct defaults.
    pub fn load(path: Option<&Path>) -> Result<Config> {
        match path {
            Some(p) if p.exists() => {
                let text = std::fs::read_to_string(p)
                    .with_context(|| format!("reading {}", p.display()))?;
                let cfg: Config =
                    toml::from_str(&text).with_context(|| format!("parsing {}", p.display()))?;
                Ok(cfg)
            }
            _ => Ok(Config::default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::config::Config;
    use crate::types::Kind;

    fn tmp_toml(name: &str, body: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("ai-briefing-test-{name}.toml"));
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn test_default_config_has_keyless_feeds() {
        let cfg = Config::load(None).unwrap();
        assert!(
            cfg.feeds.rss.len() >= 8,
            "expected >=8 default feeds, got {}",
            cfg.feeds.rss.len()
        );
        assert!(cfg.feeds.tensorfeed.enabled);
        assert_eq!(cfg.pipeline.recency_window_hours, 24);
        // optional providers carry metadata only; keys live in data/keys.toml
        assert_eq!(cfg.optional.newsapi.limit, 20);
    }

    #[test]
    fn test_toml_overrides_defaults() {
        let path = tmp_toml("override", "[pipeline]\nrecency_window_hours = 48\n");
        let cfg = Config::load(Some(&path)).unwrap();
        assert_eq!(cfg.pipeline.recency_window_hours, 48);
        // everything else stays default
        assert_eq!(cfg.pipeline.items_per_day, 20);
        assert_eq!(cfg.model.name, "qwen2.5:1.5b-instruct");
        assert!(cfg.feeds.rss.len() >= 8);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn test_example_config_parses() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("config.toml.example");
        let cfg = Config::load(Some(&path)).unwrap();
        let hf = cfg
            .feeds
            .rss
            .iter()
            .find(|f| f.name == "huggingface-blog")
            .expect("huggingface feed in example");
        assert_eq!(hf.url, "https://huggingface.co/blog/feed.xml");
        assert_eq!(hf.kind, Kind::News);
    }
}
