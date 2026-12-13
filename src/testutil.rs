//! Shared test doubles. Compiled only under `cfg(test)` — never in the binary.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::{Result, bail};
use async_trait::async_trait;

use crate::ollama::Model;
use crate::store::StoredItem;
use crate::types::Kind;

/// Minimal single-request HTTP server for provider tests: reads one request,
/// answers with `status`/`response_body`, and captures the raw request text
/// so tests can assert on query parameters.
pub fn spawn_http_server(response_body: String, status: u16) -> (String, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let captured: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let cap = captured.clone();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            // read until the header terminator — a single read can miss
            // requests split across TCP segments
            let mut req = String::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                req.push_str(&String::from_utf8_lossy(&buf[..n]));
                if req.contains("\r\n\r\n") {
                    break;
                }
            }
            *cap.lock().unwrap() = req;
            let reason = if status == 200 { "OK" } else { "Error" };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{response_body}",
                response_body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}"), captured)
}

/// URL on a port nothing listens on — for transport-failure tests.
pub fn dead_port_url() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{addr}")
}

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
