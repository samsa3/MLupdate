//! GNews fetcher — optional tier, enabled only when a key is stored in
//! data/keys.toml. The key travels as a query parameter, so transport errors
//! are sanitized: the key can never leak into reports or logs.

use anyhow::{Result, bail};
use async_trait::async_trait;
use serde::Deserialize;

use crate::config::ProviderCfg;
use crate::fetch;
use crate::textutil::truncate_chars;
use crate::types::{Kind, RawItem, Source};

pub const BASE: &str = "https://gnews.io/api/v4";
const SUMMARY_LIMIT: usize = 1000;

pub struct GNewsSource {
    cfg: ProviderCfg,
    key: String,
    base: String,
}

impl GNewsSource {
    pub fn new(cfg: ProviderCfg, key: String, base: &str) -> Self {
        Self {
            cfg,
            key,
            base: base.to_string(),
        }
    }
}

/// Production entry point: check a key against the live GNews API.
pub async fn validate_key(key: &str) -> Result<(), String> {
    validate_with_base(BASE, key).await
}

/// Same check against an injectable base (test seam for mock servers).
/// Minimal call: search with max=1. Error strings never contain the key.
pub async fn validate_with_base(base: &str, key: &str) -> Result<(), String> {
    let resp = fetch::http_client()
        .get(format!("{base}/search"))
        .query(&[("token", key), ("max", "1")])
        .send()
        .await;
    match resp {
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if status.is_success() {
                match serde_json::from_str::<GNewsResponse>(&body) {
                    Ok(parsed) if parsed.errors.is_none() => Ok(()),
                    _ => Err(format!("gnews: unexpected response (HTTP {status})")),
                }
            } else {
                Err(format!(
                    "gnews: key rejected (HTTP {status}: {})",
                    fetch::snippet(&body, key)
                ))
            }
        }
        Err(_) => Err(fetch::transport_err("gnews").to_string()),
    }
}

#[derive(Deserialize)]
struct GNewsResponse {
    #[serde(default)]
    errors: Option<Vec<String>>,
    #[serde(default)]
    articles: Vec<GNewsArticle>,
}

#[derive(Deserialize)]
struct GNewsArticle {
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
impl Source for GNewsSource {
    fn name(&self) -> String {
        "gnews".to_string()
    }

    async fn fetch(&self) -> Result<Vec<RawItem>> {
        let mut params: Vec<(&str, String)> = vec![
            ("q", self.cfg.queries.join(" ")),
            ("max", self.cfg.limit.to_string()),
        ];
        params.push(("token", self.key.clone()));
        let resp = fetch::http_client()
            .get(format!("{}/search", self.base))
            .query(&params)
            .send()
            .await
            .map_err(|_| fetch::transport_err("gnews"))?;
        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|_| fetch::transport_err("gnews"))?;
        if !status.is_success() {
            bail!("gnews: HTTP {status}: {}", fetch::snippet(&body, &self.key));
        }
        let parsed: GNewsResponse = serde_json::from_str(&body)
            .map_err(|_| anyhow::anyhow!("gnews: malformed response"))?;
        if let Some(errors) = parsed.errors {
            bail!(
                "gnews: API error: {}",
                fetch::snippet(&errors.join("; "), &self.key)
            );
        }
        let mut items = Vec::new();
        for article in parsed.articles {
            let (Some(title), Some(url)) = (article.title, article.url) else {
                continue;
            };
            items.push(RawItem {
                url,
                title,
                source: "gnews".to_string(),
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
            queries: vec!["AI".into()],
            tags: Vec::new(),
            limit: 10,
        }
    }

    #[tokio::test]
    async fn test_gnews_fetch_maps_articles() {
        let body = r#"{"articles":[{"title":"GPT-5 announced","description":"OpenAI ships.","url":"https://g/1","publishedAt":"2026-12-12T08:00:00Z"}]}"#;
        let (base, captured) = spawn_http_server(body.to_string(), 200);
        let src = GNewsSource::new(cfg(), "tok".into(), &base);
        let items = src.fetch().await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "GPT-5 announced");
        assert_eq!(items[0].url, "https://g/1");
        assert_eq!(items[0].source, "gnews");
        assert_eq!(src.name(), "gnews");
        let req = captured.lock().unwrap().clone();
        assert!(
            req.starts_with("GET /api/v4/search") || req.starts_with("GET /search"),
            "got: {req}"
        );
        assert!(req.contains("token=tok"), "got: {req}");
        assert!(req.contains("max=10"), "got: {req}");
    }

    #[tokio::test]
    async fn test_gnews_validate_key_ok_and_invalid() {
        let (ok_base, _c1) = spawn_http_server(r#"{"articles":[]}"#.to_string(), 200);
        assert!(validate_with_base(&ok_base, "goodkey").await.is_ok());
        let (bad_base, _c2) = spawn_http_server(
            r#"{"errors":["The API key is malformed or missing."]}"#.to_string(),
            400,
        );
        let err = validate_with_base(&bad_base, "badkey").await.unwrap_err();
        assert!(err.contains("400"), "{err}");
        assert!(!err.contains("badkey"), "key leaked into error: {err}");
    }

    #[tokio::test]
    async fn test_gnews_transport_error_never_contains_key() {
        let dead = dead_port_url();
        let err = validate_with_base(&dead, "secretkey").await.unwrap_err();
        assert!(!err.contains("secretkey"), "{err}");
        assert!(!err.contains("127.0.0.1"), "{err}");
    }
}
