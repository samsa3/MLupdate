use anyhow::{bail, Context, Result};
use serde::Deserialize;

use crate::config::{GithubCfg, GithubTrendingCfg};
use crate::fetch::rss::parse_date;
use crate::types::{Kind, RawItem, Source};

const USER_AGENT: &str = "ai-briefing/0.1";
const TIMEOUT_SECS: u64 = 20;
const PER_PAGE: u32 = 30;
const MAX_QUERIES: usize = 3;

/// Build a GitHub search query: `<topic> pushed:><date> stars:>=<min>`.
pub fn build_query(topic: &str, window_hours: u32, min_stars: u32) -> String {
    let date =
        (chrono::Utc::now() - chrono::Duration::hours(i64::from(window_hours))).format("%Y-%m-%d");
    format!("{topic} pushed:>{date} stars:>={min_stars}")
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    items: Vec<Repo>,
}

#[derive(Deserialize)]
struct Repo {
    full_name: String,
    html_url: String,
    description: Option<String>,
    pushed_at: Option<String>,
    stargazers_count: u64,
}

/// Parse a GitHub search API response into raw repo items.
pub fn parse_search(json: &str, topic: &str) -> Result<Vec<RawItem>> {
    let resp: SearchResponse =
        serde_json::from_str(json).context("parsing GitHub search response")?;
    Ok(resp
        .items
        .into_iter()
        .map(|r| repo_to_item(r, topic))
        .collect())
}

fn repo_to_item(r: Repo, topic: &str) -> RawItem {
    let summary = match r.description {
        Some(d) if !d.trim().is_empty() => format!("⭐ {} — {}", r.stargazers_count, d.trim()),
        _ => format!("⭐ {}", r.stargazers_count),
    };
    RawItem {
        title: r.full_name,
        url: r.html_url,
        source: format!("github:{topic}"),
        kind: Kind::Repo,
        published_at: parse_date(r.pushed_at.as_deref()),
        summary: Some(summary),
    }
}

pub struct GithubSource {
    pub trending: GithubTrendingCfg,
    pub github: GithubCfg,
    pub window_hours: u32,
    client: reqwest::Client,
}

impl GithubSource {
    pub fn new(trending: GithubTrendingCfg, github: GithubCfg, window_hours: u32) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(std::time::Duration::from_secs(TIMEOUT_SECS))
            .build()
            .expect("failed to build HTTP client");
        Self {
            trending,
            github,
            window_hours,
            client,
        }
    }
}

/// Warnings for partial failures: when some topic queries failed but
/// items came back, the failures must still be surfaced — otherwise a
/// rate-limited run looks like a complete one.
pub fn partial_failure_warnings(errors: &[String]) -> Vec<String> {
    errors
        .iter()
        .map(|e| format!("github-trending: query failed — {e}"))
        .collect()
}

#[async_trait::async_trait]
impl Source for GithubSource {
    fn name(&self) -> String {
        "github-trending".to_string()
    }

    async fn fetch(&self) -> Result<Vec<RawItem>> {
        let mut items = Vec::new();
        let mut errors = Vec::new();
        for topic in self.trending.queries.iter().take(MAX_QUERIES) {
            let query = build_query(topic, self.window_hours, self.trending.min_stars);
            match self.fetch_topic(topic, &query).await {
                Ok(mut got) => items.append(&mut got),
                Err(e) => errors.push(e),
            }
        }
        let msgs: Vec<String> = errors.iter().map(|e| e.to_string()).collect();
        if items.is_empty() && !errors.is_empty() {
            bail!("github-trending: {}", msgs.join("; "));
        }
        for warning in partial_failure_warnings(&msgs) {
            eprintln!("warning: {warning}");
        }
        Ok(items)
    }
}

impl GithubSource {
    async fn fetch_topic(&self, topic: &str, query: &str) -> Result<Vec<RawItem>> {
        let mut req = self
            .client
            .get("https://api.github.com/search/repositories")
            .query(&[
                ("q", query),
                ("sort", "stars"),
                ("order", "desc"),
                ("per_page", &PER_PAGE.to_string()),
            ]);
        let token = self.github.token.trim();
        if !token.is_empty() {
            req = req.bearer_auth(token.to_string());
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("github search '{topic}'"))?;
        if resp.status() == reqwest::StatusCode::FORBIDDEN {
            bail!("github rate limit hit (query '{topic}')");
        }
        if !resp.status().is_success() {
            bail!("github search '{topic}': HTTP {}", resp.status());
        }
        let body = resp.text().await.context("reading github response")?;
        parse_search(&body, topic)
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, Utc};

    #[test]
    fn test_partial_failure_warnings_surface_errors() {
        let errors = vec!["HTTP 403 for topic \"llm\"".to_string()];
        let warnings = partial_failure_warnings(&errors);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("403"), "{}", warnings[0]);
        assert!(warnings[0].contains("github-trending"), "{}", warnings[0]);
    }

    #[test]
    fn test_no_errors_no_warnings() {
        assert!(partial_failure_warnings(&[]).is_empty());
    }

    use crate::fetch::github::{build_query, parse_search, partial_failure_warnings};
    use crate::types::Kind;

    const SEARCH_FIXTURE: &str = r#"{
      "total_count": 25812,
      "items": [
        {
          "full_name": "owner/repo1",
          "html_url": "https://github.com/owner/repo1",
          "description": "First repo",
          "pushed_at": "2026-12-11T09:00:00Z",
          "stargazers_count": 1234
        },
        {
          "full_name": "owner/repo2",
          "html_url": "https://github.com/owner/repo2",
          "description": null,
          "pushed_at": null,
          "stargazers_count": 500
        }
      ]
    }"#;

    #[test]
    fn test_query_contains_pushed_window() {
        let q = build_query("llm", 24, 50);
        let yesterday = (Utc::now() - Duration::days(1)).format("%Y-%m-%d");
        assert!(q.starts_with("llm"), "query starts with topic: {q}");
        assert!(
            q.contains(&format!("pushed:>{yesterday}")),
            "query contains pushed window: {q}"
        );
        assert!(q.contains("stars:>=50"), "query contains star floor: {q}");
    }

    #[test]
    fn test_parse_search_fixture() {
        let items = parse_search(SEARCH_FIXTURE, "llm").unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "owner/repo1");
        assert_eq!(items[0].url, "https://github.com/owner/repo1");
        assert_eq!(items[0].kind, Kind::Repo);
        assert!(items[0].published_at.is_some());
        let summary = items[0].summary.as_deref().unwrap();
        assert!(summary.contains("1234"), "stars in summary: {summary}");
        assert!(
            summary.contains("First repo"),
            "description in summary: {summary}"
        );
    }

    #[test]
    fn test_missing_description() {
        let items = parse_search(SEARCH_FIXTURE, "llm").unwrap();
        let summary = items[1].summary.as_deref().unwrap();
        assert!(summary.contains("500"), "stars still present: {summary}");
        assert!(items[1].published_at.is_none());
    }

    #[test]
    fn test_parse_bad_json_is_error() {
        assert!(parse_search("not json", "llm").is_err());
    }
}
