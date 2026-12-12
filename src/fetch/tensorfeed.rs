use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::config::TensorFeedCfg;
use crate::fetch::rss::{strip_html, truncate_summary};
use crate::types::{Kind, RawItem, Source};

const USER_AGENT: &str = "ai-briefing/0.1";
const TIMEOUT_SECS: u64 = 20;

#[derive(Deserialize)]
struct FeedResponse {
    articles: Vec<Article>,
}

#[derive(Deserialize)]
struct Article {
    title: String,
    url: String,
    source: Option<String>,
    snippet: Option<String>,
    #[serde(rename = "publishedAt")]
    published_at: Option<String>,
}

/// Parse a TensorFeed `/api/news` response into raw news items.
pub fn parse_tensorfeed(json: &str) -> Result<Vec<RawItem>> {
    let resp: FeedResponse = serde_json::from_str(json).context("parsing TensorFeed response")?;
    if resp.articles.is_empty() {
        // Any empty/missing articles list is a source failure: a news
        // aggregator returning nothing almost certainly means an API change
        // or an outage, and silently storing zero items would hide it.
        bail!("TensorFeed returned no articles");
    }
    Ok(resp
        .articles
        .into_iter()
        .map(|a| RawItem {
            title: a.title,
            url: a.url,
            source: a.source.unwrap_or_else(|| "tensorfeed".to_string()),
            kind: Kind::News,
            published_at: crate::fetch::rss::parse_date(a.published_at.as_deref()),
            summary: a.snippet.map(|s| truncate_summary(&strip_html(&s))),
        })
        .collect())
}

pub struct TensorFeedSource {
    pub cfg: TensorFeedCfg,
    client: reqwest::Client,
}

impl TensorFeedSource {
    pub fn new(cfg: TensorFeedCfg) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(std::time::Duration::from_secs(TIMEOUT_SECS))
            .build()
            .expect("failed to build HTTP client");
        Self { cfg, client }
    }
}

#[async_trait::async_trait]
impl Source for TensorFeedSource {
    fn name(&self) -> String {
        "tensorfeed".to_string()
    }

    async fn fetch(&self) -> Result<Vec<RawItem>> {
        let resp = self
            .client
            .get(&self.cfg.url)
            .query(&[("limit", &self.cfg.limit.to_string())])
            .send()
            .await
            .context("fetching tensorfeed")?;
        if !resp.status().is_success() {
            bail!("tensorfeed: HTTP {}", resp.status());
        }
        let body = resp.text().await.context("reading tensorfeed body")?;
        parse_tensorfeed(&body)
    }
}

#[cfg(test)]
mod tests {
    use crate::fetch::tensorfeed::parse_tensorfeed;
    use crate::types::Kind;

    const FIXTURE: &str = r#"{
      "ok": true,
      "source": "tensorfeed.ai",
      "updated": "2026-12-11T22:54:28.211Z",
      "count": 2,
      "articles": [
        {
          "id": "lg5omf",
          "title": "Enough About AI, Let's Talk About Local Job Markets",
          "url": "https://www.governance.fyi/p/enough-about-ai",
          "source": "Hacker News AI",
          "sourceDomain": "news.ycombinator.com",
          "snippet": "Article URL: https://example.com <b>bold</b> &amp; more",
          "categories": ["Community"],
          "publishedAt": "2026-12-11T21:29:26.000Z",
          "fetchedAt": "2026-12-11T21:50:05.053Z"
        },
        {
          "id": "abc123",
          "title": "Second story",
          "url": "https://example.com/two",
          "source": "Some Blog",
          "snippet": null,
          "publishedAt": "2026-12-11T20:00:00.000Z"
        }
      ]
    }"#;

    #[test]
    fn test_parse_fixture() {
        let items = parse_tensorfeed(FIXTURE).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0].title,
            "Enough About AI, Let's Talk About Local Job Markets"
        );
        assert_eq!(items[0].url, "https://www.governance.fyi/p/enough-about-ai");
        assert_eq!(items[0].source, "Hacker News AI");
        assert_eq!(items[0].kind, Kind::News);
        assert!(items[0].published_at.is_some());
    }

    #[test]
    fn test_html_snippet_stripped() {
        let items = parse_tensorfeed(FIXTURE).unwrap();
        let summary = items[0].summary.as_deref().unwrap();
        assert!(!summary.contains('<'), "tags stripped: {summary}");
        assert!(summary.contains('&'), "entity decoded: {summary}");
        assert!(summary.contains("more"), "text kept: {summary}");
    }

    #[test]
    fn test_missing_snippet_is_none() {
        let items = parse_tensorfeed(FIXTURE).unwrap();
        assert!(items[1].summary.is_none());
    }

    #[test]
    fn test_bad_json_is_error() {
        assert!(parse_tensorfeed("not json").is_err());
    }

    #[test]
    fn test_missing_articles_is_error() {
        assert!(parse_tensorfeed(r#"{"ok": true}"#).is_err());
    }
}
