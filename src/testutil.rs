//! Shared test doubles. Compiled only under `cfg(test)` — never in the binary.

use std::sync::Mutex;

use anyhow::{Result, bail};
use async_trait::async_trait;

use crate::ollama::Model;
use crate::store::StoredItem;
use crate::types::Kind;

/// Model double: returns canned responses in order (each `Ok(text)` or
/// `Err(msg)`), counts `complete()` calls, always reports available.
/// Running out of responses panics the test — a loud failure, by design.
pub struct ScriptedModel {
    responses: Mutex<Vec<std::result::Result<String, String>>>,
    calls: Mutex<usize>,
}

impl ScriptedModel {
    pub fn new(responses: Vec<std::result::Result<String, String>>) -> Self {
        Self {
            responses: Mutex::new(responses),
            calls: Mutex::new(0),
        }
    }

    /// Convenience: all responses are `Ok`.
    pub fn ok(responses: Vec<&str>) -> Self {
        Self::new(responses.into_iter().map(|r| Ok(r.to_string())).collect())
    }

    pub fn call_count(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

#[async_trait]
impl Model for ScriptedModel {
    async fn complete(&self, _prompt: &str) -> Result<String> {
        *self.calls.lock().unwrap() += 1;
        match self.responses.lock().unwrap().remove(0) {
            Ok(text) => Ok(text),
            Err(msg) => bail!("{msg}"),
        }
    }

    async fn available(&self) -> bool {
        true
    }
}

/// Model double: never available, always errors (simulates Ollama being
/// down). Counts `complete()` calls so tests can pin that a downed model
/// costs zero calls.
#[derive(Default)]
pub struct DeadModel {
    calls: std::sync::Mutex<usize>,
}

impl DeadModel {
    pub fn call_count(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

#[async_trait::async_trait]
impl Model for DeadModel {
    async fn complete(&self, _prompt: &str) -> Result<String> {
        *self.calls.lock().unwrap() += 1;
        bail!("model unavailable")
    }

    async fn available(&self) -> bool {
        false
    }
}

/// `StoredItem` fixture for pipeline tests.
pub fn test_item(title: &str) -> StoredItem {
    StoredItem {
        url: format!("https://example.com/{}", title),
        title: title.to_string(),
        source: "test-source".to_string(),
        kind: Kind::News,
        published_at: Some("2026-12-12T08:00:00+00:00".to_string()),
        fetched_at: "2026-12-12T08:00:00+00:00".to_string(),
        summary: None,
    }
}
