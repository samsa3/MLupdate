//! NewsAPI.org fetcher — optional tier, enabled only when a key is stored
//! in data/keys.toml. The key travels as a query parameter, so transport
//! errors are sanitized: the key can never leak into reports or logs.

use anyhow::{Result, bail};
use async_trait::async_trait;
use serde::Deserialize;

use crate::config::ProviderCfg;
use crate::fetch;
use crate::textutil::truncate_chars;
use crate::types::{Kind, RawItem, Source};

pub const BASE: &str = "https://newsapi.org";
const SUMMARY_LIMIT: usize = 1000;

pub struct NewsApiSource {
    cfg: ProviderCfg,
    key: String,
    base: String,
}

impl NewsApiSource {
    pub fn new(cfg: ProviderCfg, key: String, base: &str) -> Self {
        Self {
            cfg,
            key,
            base: base.to_string(),
        }
    }
}

/// Production entry point: check a key against the live NewsAPI.
pub async fn validate_key(key: &str) -> Result<(), String> {
    validate_with_base(BASE, key).await
}

/// Same check against an injectable base (test seam for mock servers).
/// Minimal call: top-headlines with pageSize=1. Error strings never contain
/// the key.
pub async fn validate_with_base(base: &str, key: &str) -> Result<(), String> {
    let resp = fetch::http_client()
        .get(format!("{base}/v2/top-headlines"))
        .query(&[("apiKey", key), ("pageSize", "1")])
        .send()
        .await;
    match resp {
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if status.is_success() {
                match serde_json::from_str::<NewsApiResponse>(&body) {
                    Ok(parsed) if parsed.status.as_deref() == Some("ok") => Ok(()),
                    _ => Err(format!("newsapi: unexpected response (HTTP {status})")),
                }
            } else {
                Err(format!(
                    "newsapi: key rejected (HTTP {status}: {})",
                    fetch::snippet(&body, key)
                ))
            }
        }
        Err(_) => Err(fetch::transport_err("newsapi").to_string()),
    }
}

#[derive(Deserialize)]
struct NewsApiResponse {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    articles: Vec<NewsApiArticle>,
}

#[derive(Deserialize)]
struct NewsApiArticle {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default, rename = "publishedAt")]
    published_at: Option<String>,
}

#[async_trait]
impl Source for NewsApiSource {
    fn name(&self) -> String {
        "newsapi".to_string()
    }

    async fn fetch(&self) -> Result<Vec<RawItem>> {
        // configured queries → /v2/everything search; otherwise top headlines
        let (path, mut params): (String, Vec<(&str, String)>) = if self.cfg.queries.is_empty() {
            (
                "/v2/top-headlines".to_string(),
                vec![("pageSize", self.cfg.limit.to_string())],
            )
        } else {
            (
                "/v2/everything".to_string(),
                vec![
                    ("q", self.cfg.queries.join(" OR ")),
                    ("pageSize", self.cfg.limit.to_string()),
                    ("sortBy", "publishedAt".to_string()),
                ],
            )
        };
        params.push(("apiKey", self.key.clone()));
        let resp = fetch::http_client()
            .get(format!("{}{path}", self.base))
            .query(&params)
            .send()
            .await
            .map_err(|_| fetch::transport_err("newsapi"))?;
        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|_| fetch::transport_err("newsapi"))?;
        if !status.is_success() {
            bail!(
                "newsapi: HTTP {status}: {}",
                fetch::snippet(&body, &self.key)
            );
        }
        let parsed: NewsApiResponse = serde_json::from_str(&body)
            .map_err(|_| anyhow::anyhow!("newsapi: malformed response"))?;
        let mut items = Vec::new();
        for article in parsed.articles {
            let (Some(title), Some(url)) = (article.title, article.url) else {
                continue;
            };
            items.push(RawItem {
                url,
                title,
                source: "newsapi".to_string(),
                kind: Kind::News,
                published_at: article
                    .published_at
                    .as_deref()
                    .and_then(fetch::parse_rfc3339),
                summary: article
                    .description
                    .map(|d| truncate_chars(&d, SUMMARY_LIMIT)),
            });
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProviderCfg;
    use crate::testutil::{dead_port_url, spawn_http_server};

    fn cfg() -> ProviderCfg {
        ProviderCfg {
            queries: vec!["artificial intelligence".into()],
            tags: Vec::new(),
            limit: 20,
        }
    }

    #[tokio::test]
    async fn test_newsapi_fetch_maps_articles() {
        let body = r#"{"status":"ok","articles":[
            {"title":"AI breakthrough","description":"A big model drop.","url":"https://x/1","publishedAt":"2026-12-12T08:00:00Z"},
            {"title":"Undated item","description":null,"url":"https://x/2","publishedAt":null}
        ]}"#;
        let (base, captured) = spawn_http_server(body.to_string(), 200);
        let src = NewsApiSource::new(cfg(), "testkey".into(), &base);
        let items = src.fetch().await.unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "AI breakthrough");
        assert_eq!(items[0].url, "https://x/1");
        assert_eq!(items[0].summary.as_deref(), Some("A big model drop."));
        assert!(items[0].published_at.is_some());
        assert!(items[1].published_at.is_none());
        assert_eq!(src.name(), "newsapi");
        let req = captured.lock().unwrap().clone();
        assert!(req.starts_with("GET /v2/everything"), "got: {req}");
        assert!(req.contains("apiKey=testkey"), "got: {req}");
        assert!(req.contains("pageSize=20"), "got: {req}");
    }

    #[tokio::test]
    async fn test_newsapi_validate_key_ok_and_invalid() {
        let (ok_base, _c1) = spawn_http_server(r#"{"status":"ok","articles":[]}"#.to_string(), 200);
        assert!(validate_with_base(&ok_base, "goodkey").await.is_ok());
        let (bad_base, _c2) = spawn_http_server(
            r#"{"status":"error","code":"apiKeyInvalid","message":"Requested resource access is restricted."}"#.
                .to_string(),
            401,
        );
        let err = validate_with_base(&bad_base, "badkey").await.unwrap_err();
        assert!(err.contains("401"), "{err}");
        assert!(!err.contains("badkey"), "key leaked into error: {err}");
    }

    #[tokio::test]
    async fn test_newsapi_transport_error_never_contains_key() {
        let dead = dead_port_url();
        let err = validate_with_base(&dead, "secretkey").await.unwrap_err();
        assert!(!err.contains("secretkey"), "{err}");
        assert!(!err.contains("127.0.0.1"), "{err}");
    }
}
