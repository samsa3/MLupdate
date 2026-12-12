use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::types::{Kind, RawItem, Source};

const SUMMARY_LIMIT: usize = 1000;
const USER_AGENT: &str = "ai-briefing/0.1";
const TIMEOUT_SECS: u64 = 20;

// ---------- pure parsing ----------

#[derive(Deserialize)]
struct RssRoot {
    channel: RssChannel,
}

#[derive(Deserialize)]
struct RssChannel {
    #[serde(default)]
    item: Vec<RssItem>,
}

#[derive(Deserialize)]
struct RssItem {
    title: Option<String>,
    link: Option<String>,
    #[serde(rename = "pubDate")]
    pub_date: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct AtomRoot {
    #[serde(default)]
    entry: Vec<AtomEntry>,
}

#[derive(Deserialize)]
struct AtomEntry {
    title: Option<String>,
    #[serde(default)]
    link: Vec<AtomLink>,
    published: Option<String>,
    updated: Option<String>,
    summary: Option<String>,
    content: Option<String>,
}

#[derive(Deserialize)]
struct AtomLink {
    #[serde(rename = "@href")]
    href: String,
    #[serde(rename = "@rel", default)]
    rel: Option<String>,
}

/// Parse an RSS 2.0 or Atom feed body into raw items.
/// Returns `Err` when the document is not a feed (e.g. an HTML error page).
pub fn parse_feed(xml: &str, source_name: &str, kind: Kind) -> Result<Vec<RawItem>> {
    let root = root_element(xml)?;
    match root.to_lowercase().as_str() {
        "rss" => {
            let parsed: RssRoot = quick_xml::de::from_str(xml).context("parsing RSS body")?;
            Ok(parsed
                .channel
                .item
                .iter()
                .filter_map(|i| rss_to_item(i, source_name, kind))
                .collect())
        }
        "feed" => {
            let parsed: AtomRoot = quick_xml::de::from_str(xml).context("parsing Atom body")?;
            Ok(parsed
                .entry
                .iter()
                .filter_map(|e| atom_to_entry(e, source_name, kind))
                .collect())
        }
        other => bail!("not a feed: unexpected root element <{other}>"),
    }
}

fn root_element(xml: &str) -> Result<String> {
    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e)) => {
                return Ok(e.local_name().into_inner().to_string());
            }
            Ok(quick_xml::events::Event::Eof) => bail!("empty document: no root element"),
            Ok(_) => {}
            Err(e) => return Err(anyhow::Error::new(e).context("XML parse error")),
        }
    }
}

fn rss_to_item(i: &RssItem, source: &str, kind: Kind) -> Option<RawItem> {
    let url = i.link.as_deref()?.trim().to_string();
    if url.is_empty() {
        return None;
    }
    Some(RawItem {
        title: i.title.as_deref().map(strip_html).unwrap_or_default(),
        url,
        source: source.to_string(),
        kind,
        published_at: parse_date(i.pub_date.as_deref()),
        summary: i
            .description
            .as_deref()
            .map(|d| truncate_summary(&strip_html(d))),
    })
}

fn atom_to_entry(e: &AtomEntry, source: &str, kind: Kind) -> Option<RawItem> {
    let url = atom_link(e)?;
    let date = e.published.as_deref().or(e.updated.as_deref());
    let summary = e.summary.as_deref().or(e.content.as_deref());
    Some(RawItem {
        title: e.title.as_deref().map(strip_html).unwrap_or_default(),
        url,
        source: source.to_string(),
        kind,
        published_at: parse_date(date),
        summary: summary.map(|s| truncate_summary(&strip_html(s))),
    })
}

fn atom_link(e: &AtomEntry) -> Option<String> {
    e.link
        .iter()
        .find(|l| l.rel.is_none() || l.rel.as_deref() == Some("alternate"))
        .or_else(|| e.link.first())
        .map(|l| l.href.trim().to_string())
        .filter(|h| !h.is_empty())
}

/// Parse a timestamp from the many shapes feeds use: RFC3339, RFC2822
/// (with or without a leading weekday — chrono 0.4.46 cannot parse the
/// weekday prefix itself), and a few common strftime fallbacks.
/// Anything unparseable yields `None` (item is still stored).
pub fn parse_date(s: Option<&str>) -> Option<DateTime<Utc>> {
    let s = s?.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    if let Ok(t) = DateTime::parse_from_rfc2822(s) {
        return Some(t.with_timezone(&Utc));
    }
    // "Thu, 11 Dec 2026 10:00:00 +0000" -> drop everything up to and
    // including the first ", " and retry.
    if let Some(comma) = s.find(", ") {
        if let Ok(t) = DateTime::parse_from_rfc2822(&s[comma + 2..]) {
            return Some(t.with_timezone(&Utc));
        }
    }
    for fmt in [
        "%d %b %Y %H:%M:%S %z",
        "%b %d, %Y %H:%M:%S %z",
        "%Y-%m-%d %H:%M:%S %z",
    ] {
        if let Ok(t) = DateTime::parse_from_str(s, fmt) {
            return Some(t.with_timezone(&Utc));
        }
    }
    None
}

/// Strip HTML tags and decode common entities; collapse whitespace.
pub fn strip_html(s: &str) -> String {
    let mut no_tags = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' if !in_tag => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                no_tags.push(' ');
            }
            _ if !in_tag => no_tags.push(c),
            _ => {}
        }
    }
    decode_entities(&no_tags)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        match rest[idx..].find(';') {
            Some(semi) if semi <= 10 => {
                let entity = &rest[idx..idx + semi + 1];
                match decode_entity(entity) {
                    Some(decoded) => out.push_str(&decoded),
                    None => out.push_str(entity),
                }
                rest = &rest[idx + semi + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[idx + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(e: &str) -> Option<String> {
    match e {
        "&amp;" => Some("&".into()),
        "&lt;" => Some("<".into()),
        "&gt;" => Some(">".into()),
        "&quot;" => Some("\"".into()),
        "&apos;" => Some("'".into()),
        // Common HTML named entities found in feed summaries.
        "&nbsp;" => Some('\u{a0}'.to_string()),
        "&mdash;" => Some('\u{2014}'.to_string()),
        "&ndash;" => Some('\u{2013}'.to_string()),
        "&hellip;" => Some('\u{2026}'.to_string()),
        "&ldquo;" => Some('\u{201c}'.to_string()),
        "&rdquo;" => Some('\u{201d}'.to_string()),
        "&lsquo;" => Some('\u{2018}'.to_string()),
        "&rsquo;" => Some('\u{2019}'.to_string()),
        "&bull;" => Some('\u{2022}'.to_string()),
        "&middot;" => Some('\u{00b7}'.to_string()),
        "&laquo;" => Some('\u{00ab}'.to_string()),
        "&raquo;" => Some('\u{00bb}'.to_string()),
        "&deg;" => Some('\u{00b0}'.to_string()),
        "&plusmn;" => Some('\u{00b1}'.to_string()),
        "&times;" => Some('\u{00d7}'.to_string()),
        "&divide;" => Some('\u{00f7}'.to_string()),
        "&eacute;" => Some('\u{00e9}'.to_string()),
        "&euml;" => Some('\u{00eb}'.to_string()),
        "&uuml;" => Some('\u{00fc}'.to_string()),
        "&szlig;" => Some('\u{00df}'.to_string()),
        "&euro;" => Some('\u{20ac}'.to_string()),
        "&pound;" => Some('\u{00a3}'.to_string()),
        "&yen;" => Some('\u{00a5}'.to_string()),
        "&copy;" => Some('\u{00a9}'.to_string()),
        "&reg;" => Some('\u{00ae}'.to_string()),
        "&trade;" => Some('\u{2122}'.to_string()),
        _ if e.starts_with("&#") => {
            let digits = &e[2..e.len() - 1];
            if let Some(hex) = digits.strip_prefix('x').or(digits.strip_prefix('X')) {
                u32::from_str_radix(hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string())
            } else {
                digits
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string())
            }
        }
        _ => None,
    }
}

/// Truncate a summary to the cap used across fetchers.
pub fn truncate_summary(s: &str) -> String {
    if s.chars().count() <= SUMMARY_LIMIT {
        return s.to_string();
    }
    let taken: String = s.chars().take(SUMMARY_LIMIT).collect();
    format!("{taken}…")
}

// ---------- network source ----------

pub struct RssSource {
    pub feed: crate::config::RssFeed,
    client: reqwest::Client,
}

impl RssSource {
    pub fn new(feed: crate::config::RssFeed) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(std::time::Duration::from_secs(TIMEOUT_SECS))
            .build()
            .expect("failed to build HTTP client");
        Self { feed, client }
    }
}

#[async_trait::async_trait]
impl Source for RssSource {
    fn name(&self) -> String {
        self.feed.name.clone()
    }

    async fn fetch(&self) -> Result<Vec<RawItem>> {
        let resp = self
            .client
            .get(&self.feed.url)
            .send()
            .await
            .with_context(|| format!("fetching {}", self.feed.name))?;
        let status = resp.status();
        if !status.is_success() {
            bail!("{}: HTTP {}", self.feed.name, status);
        }
        let body = resp
            .text()
            .await
            .with_context(|| format!("reading body of {}", self.feed.name))?;
        parse_feed(&body, &self.feed.name, self.feed.kind)
    }
}

#[cfg(test)]
mod tests {
    use crate::fetch::rss::{parse_feed, strip_html};
    use crate::types::Kind;

    #[test]
    fn test_html_named_entities_decoded() {
        let out = strip_html("A&nbsp;B&mdash;C&ldquo;D&hellip;&rdquo;");
        // &nbsp; decodes to U+00A0, which strip_html's whitespace
        // normalization collapses to a plain space — fine for display.
        assert_eq!(out, "A B\u{2014}C\u{201c}D\u{2026}\u{201d}", "{out:?}");
        assert!(!out.contains("&nbsp;"), "raw entity left: {out:?}");
        assert!(!out.contains("&mdash;"), "raw entity left: {out:?}");
        assert!(!out.contains("&ldquo;"), "raw entity left: {out:?}");
        assert!(!out.contains("&hellip;"), "raw entity left: {out:?}");
    }

    const RSS_FIXTURE: &str = r#"<?xml version="1.0"?>
<rss version="2.0"><channel>
<title>Test Feed</title>
<item>
<title>First paper</title>
<link>https://arxiv.org/abs/2401.00001</link>
<pubDate>Thu, 11 Dec 2026 10:00:00 +0000</pubDate>
<description>An abstract about things.</description>
</item>
<item>
<title>Second paper</title>
<link>https://arxiv.org/abs/2401.00002</link>
<pubDate>Fri, 12 Dec 2026 11:00:00 +0000</pubDate>
<description>Another abstract.</description>
</item>
</channel></rss>"#;

    const ATOM_FIXTURE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
<title>Simons Blog</title>
<entry>
<title>Atom entry one</title>
<link href="https://example.com/one" rel="alternate"/>
<published>2026-12-11T09:00:00Z</published>
<summary>Summary one</summary>
</entry>
<entry>
<title>Atom entry two</title>
<link href="https://example.com/two"/>
<updated>2026-12-10T08:00:00Z</updated>
</entry>
</feed>"#;

    const ARXIV_FIXTURE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
<channel>
<title>ArXiv cs.AI</title>
<item>
<title>Interesting Paper</title>
<dc:creator xmlns:dc="http://purl.org/dc/elements/1.1/">Jane Doe</dc:creator>
<pubDate>Wed, 10 Dec 2026 05:32:12 -0500</pubDate>
<description>arXiv:2412.00001v1 announced. Abstract: We show that things work.</description>
<link>https://arxiv.org/abs/2412.00001</link>
</item>
</channel></rss>"#;

    const BAD_DATE_FIXTURE: &str = r#"<?xml version="1.0"?>
<rss version="2.0"><channel>
<item>
<title>No date item</title>
<link>https://example.com/x</link>
<pubDate>not a date</pubDate>
<description>desc</description>
</item>
</channel></rss>"#;

    #[test]
    fn test_parse_rss2() {
        let items = parse_feed(RSS_FIXTURE, "test-feed", Kind::Paper).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "First paper");
        assert_eq!(items[0].url, "https://arxiv.org/abs/2401.00001");
        assert_eq!(items[0].source, "test-feed");
        assert_eq!(items[0].kind, Kind::Paper);
        assert!(items[0].published_at.is_some());
        assert_eq!(
            items[0].summary.as_deref(),
            Some("An abstract about things.")
        );
    }

    #[test]
    fn test_parse_atom() {
        let items = parse_feed(ATOM_FIXTURE, "atom-feed", Kind::News).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Atom entry one");
        assert_eq!(items[0].url, "https://example.com/one");
        assert!(items[0].published_at.is_some());
        // second entry uses <updated> instead of <published>
        assert_eq!(items[1].url, "https://example.com/two");
        assert!(items[1].published_at.is_some());
    }

    #[test]
    fn test_parse_arxiv_style() {
        let items = parse_feed(ARXIV_FIXTURE, "arxiv-cs.ai", Kind::Paper).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Interesting Paper");
        assert_eq!(items[0].url, "https://arxiv.org/abs/2412.00001");
        assert!(items[0].published_at.is_some());
        assert!(items[0].summary.as_ref().unwrap().contains("Abstract"));
    }

    #[test]
    fn test_html_body_is_error() {
        let result = parse_feed(
            "<!DOCTYPE html><html><body><p>not a feed</p></body></html>",
            "html-feed",
            Kind::News,
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_bad_date_is_none() {
        let items = parse_feed(BAD_DATE_FIXTURE, "bad-date", Kind::News).unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].published_at.is_none());
    }

    #[test]
    fn test_html_stripping() {
        assert_eq!(strip_html("<p>Hello <b>world</b></p>"), "Hello world");
        assert_eq!(strip_html("a &amp; b &lt;c&gt;"), "a & b <c>");
    }
}
