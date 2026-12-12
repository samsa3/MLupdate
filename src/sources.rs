use std::collections::HashMap;
use std::path::Path;

use crate::config::Config;

/// Load provider keys from `keys.toml` (a flat table of `provider = "key"`).
/// A missing or malformed file yields an empty map (malformed warns on
/// stderr); keys are only ever written by the app (M3), never by hand.
pub fn load_keys(path: &Path) -> HashMap<String, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => return HashMap::new(),
    };
    match toml::from_str::<HashMap<String, String>>(&text) {
        Ok(map) => map,
        Err(e) => {
            eprintln!("warning: ignoring malformed {}: {e}", path.display());
            HashMap::new()
        }
    }
}

/// Render the source registry with per-source status.
///
/// Statuses: `enabled (keyless)` for always-on sources, `disabled` when the
/// config turns a keyless source off, `needs key` for optional providers
/// without a stored key, `enabled` for optional providers with a key.
pub fn render_sources(cfg: &Config, keys: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let line = |name: &str, kind: &str, status: &str, out: &mut String| {
        out.push_str(&format!("{name:<24} {kind:<6} {status}\n"));
    };

    for feed in &cfg.feeds.rss {
        line(
            &feed.name,
            feed.kind.as_str(),
            "enabled (keyless)",
            &mut out,
        );
    }

    if cfg.feeds.github_trending.enabled {
        line("github-trending", "repo", "enabled (keyless)", &mut out);
    } else {
        line("github-trending", "repo", "disabled", &mut out);
    }

    if cfg.feeds.tensorfeed.enabled {
        line("tensorfeed", "news", "enabled (keyless)", &mut out);
    } else {
        line("tensorfeed", "news", "disabled", &mut out);
    }

    for (name, provider) in [
        ("newsapi", &cfg.optional.newsapi),
        ("gnews", &cfg.optional.gnews),
        ("guardian", &cfg.optional.guardian),
    ] {
        let status = if keys.contains_key(name) {
            "enabled"
        } else {
            "needs key"
        };
        line(name, "news", status, &mut out);
        let _ = provider; // metadata (queries/tags) used at fetch time in M3
    }

    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use crate::config::Config;
    use crate::sources::{load_keys, render_sources};

    fn keys(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn test_keyless_sources_listed() {
        let cfg = Config::default();
        let out = render_sources(&cfg, &HashMap::new());
        assert!(out.contains("arxiv-cs.ai"), "{out}");
        assert!(out.contains("enabled (keyless)"), "{out}");
        assert!(out.contains("tensorfeed"), "{out}");
        assert!(out.contains("github-trending"), "{out}");
    }

    #[test]
    fn test_optional_needs_key_without_keys() {
        let cfg = Config::default();
        let out = render_sources(&cfg, &HashMap::new());
        for provider in ["newsapi", "gnews", "guardian"] {
            let line = out
                .lines()
                .find(|l| l.starts_with(provider))
                .unwrap_or_else(|| panic!("{provider} not listed: {out}"));
            assert!(line.contains("needs key"), "{provider} line: {line}");
        }
    }

    #[test]
    fn test_optional_enabled_with_key() {
        let cfg = Config::default();
        let out = render_sources(&cfg, &keys(&[("newsapi", "test-key")]));
        let line = out
            .lines()
            .find(|l| l.starts_with("newsapi"))
            .expect("newsapi listed");
        assert!(line.contains("enabled"), "newsapi line: {line}");
        assert!(!line.contains("needs key"), "newsapi line: {line}");
        // others still need keys
        assert!(
            out.contains("gnews")
                && out
                    .lines()
                    .find(|l| l.starts_with("gnews"))
                    .unwrap()
                    .contains("needs key")
        );
    }

    #[test]
    fn test_malformed_keys_file_is_tolerated() {
        let path = std::env::temp_dir().join("ai-briefing-test-badkeys.toml");
        std::fs::write(&path, "this is not {valid toml").unwrap();
        let loaded = load_keys(&path);
        assert!(loaded.is_empty());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn test_missing_keys_file_is_empty() {
        let loaded = load_keys(&PathBuf::from("/nonexistent/keys.toml"));
        assert!(loaded.is_empty());
    }

    #[test]
    fn test_valid_keys_file_loads() {
        let path = std::env::temp_dir().join("ai-briefing-test-goodkeys.toml");
        std::fs::write(&path, "newsapi = \"abc123\"\nguardian = \"xyz\"\n").unwrap();
        let loaded = load_keys(&path);
        assert_eq!(loaded.get("newsapi").map(String::as_str), Some("abc123"));
        assert_eq!(loaded.get("guardian").map(String::as_str), Some("xyz"));
        std::fs::remove_file(&path).ok();
    }
}
