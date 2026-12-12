//! Local model client. Talks to a local Ollama server (localhost by default);
//! no cloud endpoints anywhere. Callers go through the `Model` trait so tests
//! can inject mocks and the pipeline can fall back when Ollama is down.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde_json::{Value, json};

/// One local model. Implementations: [`OllamaClient`] (production) and test
/// doubles. Everything the pipeline needs from a model lives here.
#[async_trait]
pub trait Model: Send + Sync {
    /// One completion for `prompt`; `Err` when the model or server fails.
    async fn complete(&self, prompt: &str) -> Result<String>;
    /// True when the local server answers (cheap GET /api/version).
    async fn available(&self) -> bool;
}

pub struct OllamaClient {
    base_url: String,
    model: String,
    http: reqwest::Client,
}

impl OllamaClient {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            model: model.into(),
            http: reqwest::Client::builder()
                // Measured live latency for a 10-candidate scoring prompt with
                // qwen2.5:1.5b-instruct: ~31 s idle, ~97 s under CPU contention.
                // 240 s keeps a 2.5x margin so slow days degrade via parse
                // fallback instead of transport errors (which skip the retry).
                .timeout(Duration::from_secs(240))
                .build()
                .expect("reqwest client builder"),
        }
    }
}

#[async_trait]
impl Model for OllamaClient {
    async fn complete(&self, prompt: &str) -> Result<String> {
        let body = json!({
            "model": self.model,
            "prompt": prompt,
            "stream": false,
            "format": "json",
            "options": { "temperature": 0.2 },
        });
        let resp = self
            .http
            .post(format!("{}/api/generate", self.base_url))
            .json(&body)
            .send()
            .await
            .context("ollama generate request failed")?;
        let status = resp.status();
        let text = resp.text().await.context("reading ollama response body")?;
        if !status.is_success() {
            let snippet: String = text.chars().take(200).collect();
            bail!("ollama returned {status}: {snippet}");
        }
        let value: Value = serde_json::from_str(&text).context("ollama response is not JSON")?;
        value
            .get("response")
            .and_then(Value::as_str)
            .map(String::from)
            .context("ollama response missing `response` field")
    }

    async fn available(&self) -> bool {
        match tokio::time::timeout(
            Duration::from_secs(5),
            self.http
                .get(format!("{}/api/version", self.base_url))
                .send(),
        )
        .await
        {
            Ok(Ok(resp)) => resp.status().is_success(),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;

    /// Minimal single-request HTTP server: reads one request, answers with
    /// `response_body`/`status`, and captures the request text.
    fn spawn_server(response_body: String, status: u16) -> (String, Arc<Mutex<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let cap = captured.clone();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = vec![0u8; 16384];
                let _ = stream.read(&mut buf);
                *cap.lock().unwrap() = String::from_utf8_lossy(&buf).to_string();
                let reason = if status == 200 { "OK" } else { "Error" };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{response_body}",
                    response_body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                let _ = stream.read(&mut buf); // let the client finish cleanly
            }
        });
        (format!("http://{}", addr), captured)
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Runtime::new().unwrap()
    }

    #[test]
    fn test_complete_returns_response_field() {
        let (url, _captured) = spawn_server(r#"{"response":"hello from model"}"#.to_string(), 200);
        let client = OllamaClient::new(url, "test-model");
        let out = runtime().block_on(client.complete("prompt")).unwrap();
        assert_eq!(out, "hello from model");
    }

    #[test]
    fn test_complete_sends_expected_request_fields() {
        let (url, captured) = spawn_server(r#"{"response":"ok"}"#.to_string(), 200);
        let client = OllamaClient::new(url, "test-model");
        runtime().block_on(client.complete("hello")).unwrap();
        let req = captured.lock().unwrap().clone();
        assert!(req.starts_with("POST /api/generate"), "got: {req}");
        assert!(req.contains("\"model\":\"test-model\""), "got: {req}");
        assert!(req.contains("\"stream\":false"), "got: {req}");
        assert!(req.contains("\"format\":\"json\""), "got: {req}");
    }

    #[test]
    fn test_complete_errors_on_non_2xx() {
        let (url, _captured) = spawn_server("{}".to_string(), 500);
        let client = OllamaClient::new(url, "test-model");
        assert!(runtime().block_on(client.complete("p")).is_err());
    }

    #[test]
    fn test_available_true_when_server_up() {
        let (url, _captured) = spawn_server(r#"{"version":"0.1"}"#.to_string(), 200);
        let client = OllamaClient::new(url, "test-model");
        assert!(runtime().block_on(client.available()));
    }

    #[test]
    fn test_available_false_when_server_unreachable() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener); // port now unused -> connection refused
        let client = OllamaClient::new(url, "test-model");
        assert!(!runtime().block_on(client.available()));
    }
}
