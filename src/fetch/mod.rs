pub mod github;
pub mod gnews;
pub mod guardian;
pub mod newsapi;
pub mod rss;
pub mod tensorfeed;

use std::time::Duration;

use chrono::{DateTime, Utc};

/// Shared HTTP client for the optional providers: short timeout, honest UA.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("ai-briefing/0.1")
        .build()
        .expect("reqwest client builder")
}

/// Transport errors must never carry the key: reqwest's `Error` Display
/// embeds the request URL, which contains the apiKey/token/api-key query
/// parameter. Report the provider name and nothing else.
pub fn transport_err(provider: &str) -> anyhow::Error {
    anyhow::anyhow!("{provider}: network error contacting provider (details redacted)")
}

/// Short, safe body excerpt for error messages: the secret is redacted even
/// if a provider ever echoes it back. Redaction happens on the FULL body
/// before truncation — truncating first would leak a key prefix when the
/// secret straddles the 160-char boundary (or is longer than it).
pub fn snippet(body: &str, secret: &str) -> String {
    if secret.is_empty() {
        return body.chars().take(160).collect();
    }
    body.replace(secret, "***").chars().take(160).collect()
}

/// RFC3339 → UTC, tolerant of missing or malformed values.
pub fn parse_rfc3339(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_snippet_redacts_secret_straddling_truncation_boundary() {
        // secret starts at char 155, truncation at 160: truncating before
        // redacting would leak the first 5 chars of the key into the error
        let secret = "SECRETKEY123…";
        let body = format!("{}{}tail", "a".repeat(155), secret);
        let out = snippet(&body, secret);
        assert!(!out.contains(&secret[..5]), "key prefix leaked: {out}");
        assert!(out.contains("***"), "redaction missing: {out}");
    }

    #[test]
    fn test_snippet_redacts_secret_longer_than_truncation() {
        let secret = "k".repeat(200);
        let body = format!("{secret}tail");
        let out = snippet(&body, &secret);
        assert!(!out.contains(&secret[..5]), "key prefix leaked: {out}");
        assert!(out.contains("***"), "redaction missing: {out}");
    }

    #[test]
    fn test_snippet_empty_secret_is_plain_truncation() {
        let out = snippet(&"x".repeat(200), "");
        assert_eq!(out.chars().count(), 160);
    }
}
