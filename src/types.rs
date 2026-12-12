use std::str::FromStr;

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Paper,
    News,
    Repo,
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Paper => "paper",
            Kind::News => "news",
            Kind::Repo => "repo",
        }
    }
}

impl FromStr for Kind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "paper" => Ok(Kind::Paper),
            "news" => Ok(Kind::News),
            "repo" => Ok(Kind::Repo),
            other => Err(format!("unknown kind: {other}")),
        }
    }
}

impl<'de> Deserialize<'de> for Kind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Kind::from_str(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone)]
pub struct RawItem {
    pub url: String,
    pub title: String,
    pub source: String,
    pub kind: Kind,
    pub published_at: Option<chrono::DateTime<chrono::Utc>>,
    pub summary: Option<String>,
}

#[async_trait::async_trait]
#[allow(dead_code)] // wired up by the collect command (Task 6)
pub trait Source: Send + Sync {
    fn name(&self) -> String;
    async fn fetch(&self) -> anyhow::Result<Vec<RawItem>>;
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use std::str::FromStr;

    use crate::config::Config;
    use crate::types::{Kind, RawItem};

    #[test]
    fn test_kind_roundtrip() {
        for k_str in ["paper", "news", "repo"] {
            let k = Kind::from_str(k_str).unwrap();
            assert_eq!(k.as_str(), k_str);
        }
    }

    #[test]
    fn test_unknown_kind_is_error() {
        assert!(Kind::from_str("podcast").is_err());
    }

    #[test]
    fn test_default_config_feeds_have_kinds() {
        let cfg = Config::default();
        let arxiv = cfg
            .feeds
            .rss
            .iter()
            .find(|f| f.name == "arxiv-cs.ai")
            .expect("arxiv feed in defaults");
        assert_eq!(arxiv.kind, Kind::Paper);
    }

    #[test]
    fn test_raw_item_holds_fields() {
        let ts = Utc.with_ymd_and_hms(2026, 12, 11, 10, 0, 0).unwrap();
        let item = RawItem {
            url: "https://example.com/a".into(),
            title: "A".into(),
            source: "test".into(),
            kind: Kind::News,
            published_at: Some(ts),
            summary: None,
        };
        assert_eq!(item.kind, Kind::News);
        assert_eq!(item.published_at, Some(ts));
    }
}
