use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::config::Config;

/// Location of the keys file inside a data directory.
pub fn keys_path(data_dir: &str) -> PathBuf {
    Path::new(data_dir).join("keys.toml")
}

/// Providers that accept a bring-your-own key.
pub fn is_optional_provider(provider: &str) -> bool {
    matches!(provider, "newsapi" | "gnews" | "guardian")
}

/// Live key validation dispatched by provider name (production path).
/// Error strings are provider-sanitized: they never contain the key.
pub async fn validate_key(provider: &str, key: &str) -> Result<(), String> {
    match provider {
        "newsapi" => crate::fetch::newsapi::validate_key(key).await,
        "gnews" => crate::fetch::gnews::validate_key(key).await,
        "guardian" => crate::fetch::guardian::validate_key(key).await,
        _ => Err(format!("unknown provider '{provider}'")),
    }
}

/// Persist a key without validation — validation is the caller's job (the
/// interactive menu validates first, then stores).
pub fn store_key(path: &Path, provider: &str, key: &str) -> Result<()> {
    let mut keys = load_keys(path);
    keys.insert(provider.to_string(), key.to_string());
    save_keys(path, &keys)
}

/// Add a key: validate against the live provider first, then persist. The
/// validator is injected so tests run offline; production callers pass
/// [`validate_key`]. An invalid key never touches the file. The validator
/// receives an owned key so its future borrows nothing.
pub async fn add_key<F, Fut>(
    path: &Path,
    provider: &str,
    key: &str,
    validate: F,
) -> Result<(), String>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    if !is_optional_provider(provider) {
        return Err(format!(
            "unknown provider '{provider}' (valid: newsapi, gnews, guardian)"
        ));
    }
    validate(key.to_string()).await?;
    store_key(path, provider, key).map_err(|e| e.to_string())?;
    Ok(())
}

/// Provider status shown in the sources list and menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderStatus {
    /// Always-on source, no key needed.
    Keyless,
    /// Keyless source turned off in config.
    Disabled,
    /// Optional provider waiting for a key.
    NeedsKey,
    /// Optional provider with a stored key.
    Enabled,
}

impl ProviderStatus {
    pub fn label(&self) -> &'static str {
        match self {
            ProviderStatus::Keyless => "enabled (keyless)",
            ProviderStatus::Disabled => "disabled",
            ProviderStatus::NeedsKey => "needs key",
            ProviderStatus::Enabled => "enabled",
        }
    }
}

/// (name, kind, status) for every source in the registry, in display order:
/// RSS feeds, then github-trending/tensorfeed, then the optional providers.
pub fn provider_statuses(
    cfg: &Config,
    keys: &HashMap<String, String>,
) -> Vec<(String, String, ProviderStatus)> {
    let mut out = Vec::new();
    for feed in &cfg.feeds.rss {
        out.push((
            feed.name.clone(),
            feed.kind.as_str().to_string(),
            ProviderStatus::Keyless,
        ));
    }
    out.push((
        "github-trending".to_string(),
        "repo".to_string(),
        if cfg.feeds.github_trending.enabled {
            ProviderStatus::Keyless
        } else {
            ProviderStatus::Disabled
        },
    ));
    out.push((
        "tensorfeed".to_string(),
        "news".to_string(),
        if cfg.feeds.tensorfeed.enabled {
            ProviderStatus::Keyless
        } else {
            ProviderStatus::Disabled
        },
    ));
    for name in ["newsapi", "gnews", "guardian"] {
        out.push((
            name.to_string(),
            "news".to_string(),
            if keys.contains_key(name) {
                ProviderStatus::Enabled
            } else {
                ProviderStatus::NeedsKey
            },
        ));
    }
    out
}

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

/// Persist provider keys to `keys.toml`: deterministic content (sorted by
/// provider), written atomically (temp file + rename) with owner-only
/// permissions (0600 on unix). Parent directories are created as needed.
pub fn save_keys(path: &Path, keys: &HashMap<String, String>) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let sorted: BTreeMap<String, String> =
        keys.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let text = toml::to_string(&sorted).context("serializing keys")?;
    let tmp = std::path::PathBuf::from(format!("{}.tmp", path.display()));
    std::fs::write(&tmp, &text).with_context(|| format!("writing {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("setting permissions on {}", tmp.display()))?;
    }
    std::fs::rename(&tmp, path)
        .with_context(|| format!("moving keys into place at {}", path.display()))?;
    Ok(())
}

/// Remove one provider's key. Returns `true` when a key was removed,
/// `false` when none was stored (the file is left untouched).
pub fn remove_key(path: &Path, provider: &str) -> Result<bool> {
    let mut keys = load_keys(path);
    if keys.remove(provider).is_none() {
        return Ok(false);
    }
    save_keys(path, &keys)?;
    Ok(true)
}

/// Render the source registry with per-source status.
pub fn render_sources(cfg: &Config, keys: &HashMap<String, String>) -> String {
    let mut out = String::new();
    for (name, kind, status) in provider_statuses(cfg, keys) {
        out.push_str(&format!("{name:<24} {kind:<6} {}\n", status.label()));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use crate::config::Config;
    use crate::sources::{
        ProviderStatus, add_key, load_keys, provider_statuses, remove_key, render_sources,
        save_keys,
    };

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

    #[test]
    fn test_save_keys_roundtrip_and_permissions() {
        let dir = std::env::temp_dir().join("ai-briefing-test-keys-roundtrip");
        std::fs::remove_dir_all(&dir).ok();
        let path = dir.join("keys.toml"); // parent dir does not exist yet
        let mut keys = HashMap::new();
        keys.insert("newsapi".to_string(), "abc123".to_string());
        keys.insert("guardian".to_string(), "xyz".to_string());
        save_keys(&path, &keys).unwrap();
        let loaded = load_keys(&path);
        assert_eq!(loaded.get("newsapi").map(String::as_str), Some("abc123"));
        assert_eq!(loaded.get("guardian").map(String::as_str), Some("xyz"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "keys file must be owner-only (0600)");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_save_keys_is_atomic_leaves_no_tmp() {
        let dir = std::env::temp_dir().join("ai-briefing-test-keys-atomic");
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keys.toml");
        let mut keys = HashMap::new();
        keys.insert("gnews".to_string(), "k".to_string());
        save_keys(&path, &keys).unwrap();
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leftovers, vec!["keys.toml".to_string()]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_remove_key_removes_and_reports() {
        let dir = std::env::temp_dir().join("ai-briefing-test-keys-remove");
        std::fs::remove_dir_all(&dir).ok();
        let path = dir.join("keys.toml");
        let mut keys = HashMap::new();
        keys.insert("newsapi".to_string(), "abc".to_string());
        save_keys(&path, &keys).unwrap();
        assert!(
            remove_key(&path, "newsapi").unwrap(),
            "existing key removed"
        );
        assert!(load_keys(&path).is_empty());
        assert!(
            !remove_key(&path, "newsapi").unwrap(),
            "absent key -> false"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_provider_statuses_keyless_and_optional() {
        let cfg = Config::default();
        let statuses = provider_statuses(&cfg, &HashMap::new());
        let find = |name: &str| {
            statuses
                .iter()
                .find(|(n, _, _)| n == name)
                .unwrap_or_else(|| panic!("{name} not in registry"))
                .2
        };
        assert_eq!(find("arxiv-cs.ai"), ProviderStatus::Keyless);
        assert_eq!(find("github-trending"), ProviderStatus::Keyless);
        assert_eq!(find("newsapi"), ProviderStatus::NeedsKey);
        assert_eq!(find("gnews"), ProviderStatus::NeedsKey);
        assert_eq!(find("guardian"), ProviderStatus::NeedsKey);
        let mut keys = HashMap::new();
        keys.insert("newsapi".to_string(), "k".to_string());
        let statuses = provider_statuses(&cfg, &keys);
        let find = |name: &str| {
            statuses
                .iter()
                .find(|(n, _, _)| n == name)
                .unwrap_or_else(|| panic!("{name} not in registry"))
                .2
        };
        assert_eq!(find("newsapi"), ProviderStatus::Enabled);
        assert_eq!(find("gnews"), ProviderStatus::NeedsKey);
    }

    #[tokio::test]
    async fn test_add_key_valid_stores() {
        let dir = std::env::temp_dir().join("ai-briefing-test-addkey-ok");
        std::fs::remove_dir_all(&dir).ok();
        let path = dir.join("keys.toml");
        add_key(&path, "newsapi", "goodkey", |k: String| async move {
            assert_eq!(k, "goodkey", "validator must receive the key");
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(
            load_keys(&path).get("newsapi").map(String::as_str),
            Some("goodkey")
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn test_add_key_invalid_does_not_store() {
        let dir = std::env::temp_dir().join("ai-briefing-test-addkey-bad");
        std::fs::remove_dir_all(&dir).ok();
        let path = dir.join("keys.toml");
        let err = add_key(&path, "gnews", "badkey", |k: String| async move {
            Err(format!("gnews: key rejected (HTTP 400): {k}"))
        })
        .await
        .unwrap_err();
        assert!(err.contains("400"), "{err}");
        assert!(!path.exists(), "invalid key must not create keys.toml");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn test_add_key_unknown_provider_lists_valid() {
        let dir = std::env::temp_dir().join("ai-briefing-test-addkey-unknown");
        std::fs::remove_dir_all(&dir).ok();
        let path = dir.join("keys.toml");
        let err = add_key(&path, "bogus", "k", |_k: String| async move { Ok(()) })
            .await
            .unwrap_err();
        for name in ["newsapi", "gnews", "guardian"] {
            assert!(err.contains(name), "{err}");
        }
        // unknown providers never reach the validator and leave no file
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
