//! Guardian Open Platform fetcher — optional tier, enabled only when a key
//! is stored in data/keys.toml. The key travels as a query parameter, so
//! transport errors are sanitized: the key can never leak into reports or logs.

use anyhow::{Result, bail};
use async_trait::async_trait;
use serde::Deserialize;

use crate::config::ProviderCfg;
use crate::fetch;
use crate::textutil::truncate_chars;
use crate::types::{Kind, RawItem, Source};

pub const BASE: &str = "https://content.guardianapis.com";
const SUMMARY_LIMIT: usize = 1000;

pub struct GuardianSource {
    cfg: ProviderCfg,
    key: String,
    base: String,
}

impl GuardianSource {
    pub fn new(cfg: ProviderCfg, key: String, base: &str) -> Self {
        Self {
            cfg,
            key,
            base: base.to_string(),
        }
    }
}

/// Production entry point: check a key against the live Guardian API.
pub async fn validate_key(key: &str) -> Result<(), String> {
    validate_with_base(BASE, key).await
}

/// Same check against an injectable base (test seam for mock servers).
/// Minimal call: search with page-size=1. Error strings never contain the key.
pub async fn validate_with_base(base: &str, key: &str) -> Result<(), String> {
    let resp = fetch::http_client()
        .get(format!("{base}/search"))
        .query(&[("api-key", key), ("page-size", "1")])
        .send()
        .await;
    match resp {
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if status.is_success() {
                match serde_json::from_str::<GuardianResponse>(&body) {
                    Ok(parsed) if parsed.response.status.as_deref() == Some("ok") => Ok(()),
                    _ => Err(format!("guardian: unexpected response (HTTP {status})")),
                }
            } else {
                Err(format!(
                    "guardian: key rejected (HTTP {status}: {})",
                    fetch::snippet(&body, key)
                ))
            }
        }
        Err(_) => Err(fetch::transport_err("guardian").to_string()),
    }
}

#[derive(Deserialize)]
struct GuardianResponse {
    response: GuardianBody,
}

#[derive(Deserialize)]
struct GuardianBody {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    results: Vec<GuardianArticle>,
}

#[derive(Deserialize)]
struct GuardianArticle {
    #[serde(default, rename = "webTitle")]
    web_title: Option<String>,
    #[serde(default, rename = "webUrl")]
    web_url: Option<String>,
    #[serde(default, rename = "trailText")]
    trail_text: Option<String>,
    #[serde(default, rename = "webPublicationDate")]
    web_publication_date: Option<String>,
}

#[async_trait]
impl Source for GuardianSource {
    fn name(&self) -> String {
        "guardian".to_string()
    }

    async fn fetch(&self) -> Result<Vec<RawItem>> {
        // tags → tag filter; otherwise configured queries → q
        let mut params: Vec<(&str, String)> = vec![("page-size", self.cfg.limit.to_string())];
        if !self.cfg.tags.is_empty() {
            params.push(("tag", self.cfg.tags.join(",")));
        } else if !self.cfg.queries.is_empty() {
            params.push(("q", self.cfg.queries.join(" ")));
        }
        params.push(("api-key", self.key.clone()));
        let resp = fetch::http_client()
            .get(format!("{}/search", self.base))
            .query(&params)
            .send()
            .await
            .map_err(|_| fetch::transport_err("guardian"))?;
        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|_| fetch::transport_err("guardian"))?;
        if !status.is_success() {
            bail!(
                "guardian: HTTP {status}: {}",
                fetch::snippet(&body, &self.key)
            );
        }
        let parsed: GuardianResponse = serde_json::from_str(&body)
            .map_err(|_| anyhow::anyhow!("guardian: malformed response"))?;
        if parsed.response.status.as_deref() != Some("ok") {
            bail!(
                "guardian: API error (status {})",
                parsed.response.status.as_deref().unwrap_or("?")
            );
        }
        let mut items = Vec::new();
        for article in parsed.response.results {
            let (Some(title), Some(url)) = (article.web_title, article.web_url) else {
                continue;
            };
            items.push(RawItem {
                url,
                title,
                source: "guardian".to_string(),
                kind: Kind::News,
                published_at: article
                    .web_publication_date
                    .as_deref()
                    .and_then(fetch::parse_rfc3339),
                summary: article
                    .trail_text
                    .map(|t| truncate_chars(&t, SUMMARY_LIMIT)),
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
            tags: vec!["technology/artificialintelligenceai".into()],
            limit: 10,
        }
    }

    #[tokio::test]
    async fn test_guardian_fetch_maps_articles() {
        let body = r#"{"response":{"status":"ok","results":[{"webTitle":"AI regulation update","webUrl":"https://guardian/1","trailText":"Brussels moves.","webPublicationDate":"2026-12-12T08:00:00Z"}]}}"#;
        let (base, captured) = spawn_http_server(body.to_string(), 200);
        let src = GuardianSource::new(cfg(), "gkey".into(), &base);
        let items = src.fetch().await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "AI regulation update");
        assert_eq!(items[0].url, "https://guardian/1");
        assert_eq!(items[0].summary.as_deref(), Some("Brussels moves."));
        assert_eq!(items[0].source, "guardian");
        assert_eq!(src.name(), "guardian");
        let req = captured.lock().unwrap().clone();
        assert!(req.starts_with("GET /search"), "got: {req}");
        assert!(req.contains("api-key=gkey"), "got: {req}");
        assert!(req.contains("page-size=10"), "got: {req}");
        assert!(req.contains("tag="), "got: {req}");
    }

    #[tokio::test]
    async fn test_guardian_validate_key_ok_and_invalid() {
        let (ok_base, _c1) = spawn_http_server(r#"{"response":{"status":"ok"}}"#.to_string(), 200);
        assert!(validate_with_base(&ok_base, "goodkey").await.is_ok());
        let (bad_base, _c2) = spawn_http_server(
            r#"{"message":"No API key found in request"}"#.to_string(),
            401,
        );
        let err = validate_with_base(&bad_base, "badkey").await.unwrap_err();
        assert!(err.contains("401"), "{err}");
        assert!(!err.contains("badkey"), "key leaked into error: {err}");
    }

    #[tokio::test]
    async fn test_guardian_transport_error_never_contains_key() {
        let dead = dead_port_url();
        let err = validate_with_base(&dead, "secretkey").await.unwrap_err();
        assert!(!err.contains("secretkey"), "{err}");
        assert!(!err.contains("127.0.0.1"), "{err}");
    }
}
