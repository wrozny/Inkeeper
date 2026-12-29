//! Asks the services that know which versions there are. What is large is fetched by the server itself.

use serde::de::DeserializeOwned;
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// No answer, usually because this computer is offline.
    NoAnswer(String),
    /// The key is wrong, or may not do this.
    Refused,
    Missing,
    Other(String),
}

/// Tests put a server of their own in the place of all others. Never possible in a release.
pub(crate) fn address(url: &str) -> String {
    #[cfg(debug_assertions)]
    if let Ok(other) = std::env::var("INKEEPER_WEB") {
        return url.replacen("https://", &format!("{other}/"), 1);
    }
    url.to_owned()
}

/// Text as a part of an address.
pub(crate) fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                char::from(byte).to_string()
            }
            byte => format!("%{byte:02X}"),
        })
        .collect()
}

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    #[expect(
        deprecated,
        reason = "small, and no secret here has to last for decades"
    )]
    let ring = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder().unversioned_rustls_crypto_provider(ring);
    ureq::Agent::config_builder()
        .tls_config(tls.build())
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .user_agent("minecraft-setup/1.0")
        .build()
        .into()
});

/// Reads what is at an address, or what it answers to `body`. The key only goes to CurseForge.
pub(crate) async fn text(
    url: &str,
    key: Option<&str>,
    body: Option<serde_json::Value>,
) -> Result<String, Failure> {
    let (url, key) = (address(url), key.map(str::to_owned));
    let ask = move || {
        let answer = match body {
            Some(body) => {
                let mut request = AGENT.post(&url).header("content-type", "application/json");
                if let Some(key) = &key {
                    request = request.header("x-api-key", key);
                }
                request.send(body.to_string())
            }
            None => {
                let mut request = AGENT.get(&url);
                if let Some(key) = &key {
                    request = request.header("x-api-key", key);
                }
                request.call()
            }
        };
        let mut answer = answer.map_err(|error| Failure::NoAnswer(error.to_string()))?;
        match answer.status().as_u16() {
            200..=299 => {}
            // CurseForge answers 403 to a wrong key. Elsewhere there is no key that could be wrong.
            401 | 403 if key.is_some() => return Err(Failure::Refused),
            404 => return Err(Failure::Missing),
            status => return Err(Failure::Other(format!("{url}: HTTP {status}"))),
        }
        let body = answer.body_mut().with_config().limit(64 * 1024 * 1024);
        body.read_to_string()
            .map_err(|error| Failure::NoAnswer(error.to_string()))
    };
    tokio::task::spawn_blocking(ask)
        .await
        .unwrap_or_else(|error| Err(Failure::Other(error.to_string())))
}

pub(crate) async fn json<T: DeserializeOwned>(url: &str, key: Option<&str>) -> Result<T, Failure> {
    read(url, &text(url, key, None).await?)
}

pub(crate) async fn post<T: DeserializeOwned>(
    url: &str,
    key: &str,
    body: serde_json::Value,
) -> Result<T, Failure> {
    read(url, &text(url, Some(key), Some(body)).await?)
}

fn read<T: DeserializeOwned>(url: &str, text: &str) -> Result<T, Failure> {
    serde_json::from_str(text).map_err(|error| Failure::Other(format!("{url}: {error}")))
}
