//! `POST /api/token` on the Spotify accounts service: code exchange and
//! refresh (public PKCE client, no secret). The URL is injectable for tests.
//!
//! Logged: endpoint, grant type, status, Spotify's `error` code and duration.
//! Never the request or the reply bodies.

use std::fmt;
use std::sync::OnceLock;
use std::time::Instant;

use serde::Deserialize;
use tracing::{info, warn};

use super::{HTTP_TIMEOUT, TOKEN_URL};

/// What a successful reply carries. No `Debug` with the tokens in it.
#[derive(Deserialize)]
pub struct TokenReply {
    pub access_token: String,
    /// Seconds (3600 in practice).
    pub expires_in: u64,
    /// Present after a code exchange; after a refresh only when Spotify
    /// rotates it.
    #[serde(default)]
    pub refresh_token: Option<String>,
}

impl fmt::Debug for TokenReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenReply")
            .field("expires_in", &self.expires_in)
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "<redacted>"))
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenError {
    /// `400 invalid_grant`: the refresh token (or code) is dead. The only
    /// error that disconnects (SPEC §3).
    InvalidGrant,
    /// Another 4xx (`invalid_client`, `invalid_request`…): our request or the
    /// app registration is wrong; retrying the same request will not help.
    Rejected { status: u16, error: String },
    /// 5xx or 429: Spotify is unavailable for now.
    Unavailable { status: u16 },
    /// No reply: DNS, connection, TLS, timeout.
    Network(String),
    /// 2xx whose body is not a token reply.
    BadReply(String),
}

impl TokenError {
    /// Whether a later attempt may succeed: the token is kept and the state
    /// becomes « Hors ligne ».
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Unavailable { .. } | Self::Network(_) | Self::BadReply(_))
    }
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGrant => f.write_str("400 invalid_grant"),
            Self::Rejected { status, error } => write!(f, "{status} {error}"),
            Self::Unavailable { status } => write!(f, "HTTP {status}"),
            Self::Network(detail) => write!(f, "network error: {detail}"),
            Self::BadReply(detail) => write!(f, "unreadable reply: {detail}"),
        }
    }
}

impl std::error::Error for TokenError {}

/// The OAuth error body: `{"error": "invalid_grant", "error_description": …}`.
#[derive(Deserialize)]
struct ErrorReply {
    error: String,
}

/// The token endpoint and its HTTP client, created on first use (a blocking
/// reqwest client owns a runtime thread). Create, use and drop it outside any
/// async runtime: reqwest's blocking client panics there.
pub struct TokenEndpoint {
    url: String,
    http: OnceLock<Result<reqwest::blocking::Client, String>>,
}

impl TokenEndpoint {
    /// `https://accounts.spotify.com/api/token`.
    pub fn spotify() -> Self {
        Self::new(TOKEN_URL)
    }

    /// Another URL, e.g. a fake server on `127.0.0.1` in tests.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            http: OnceLock::new(),
        }
    }

    pub fn exchange_code(
        &self,
        client_id: &str,
        code: &str,
        redirect_uri: &str,
        verifier: &str,
    ) -> Result<TokenReply, TokenError> {
        self.post(
            "authorization_code",
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect_uri),
                ("client_id", client_id),
                ("code_verifier", verifier),
            ],
        )
    }

    pub fn refresh(&self, client_id: &str, refresh_token: &str) -> Result<TokenReply, TokenError> {
        self.post(
            "refresh_token",
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
                ("client_id", client_id),
            ],
        )
    }

    fn client(&self) -> Result<&reqwest::blocking::Client, TokenError> {
        let loopback = self.url.starts_with("http://127.0.0.1:");
        self.http
            .get_or_init(|| {
                let builder = reqwest::blocking::Client::builder()
                    .timeout(HTTP_TIMEOUT)
                    .connect_timeout(HTTP_TIMEOUT)
                    // Credentials go to this URL only.
                    .redirect(reqwest::redirect::Policy::none());
                // A test server is never behind the user's proxy.
                let builder = if loopback { builder.no_proxy() } else { builder };
                builder.build().map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(|e| TokenError::Network(format!("HTTP client: {e}")))
    }

    fn post(&self, grant: &str, form: &[(&str, &str)]) -> Result<TokenReply, TokenError> {
        let started = Instant::now();
        let result = self.send(form);
        let ms = started.elapsed().as_millis();
        match &result {
            Ok(_) => info!("spotify POST /api/token ({grant}): 200 in {ms} ms"),
            Err(e) => warn!("spotify POST /api/token ({grant}): {e} after {ms} ms"),
        }
        result
    }

    fn send(&self, form: &[(&str, &str)]) -> Result<TokenReply, TokenError> {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        let response = self
            .client()?
            .post(&self.url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .map_err(|e| TokenError::Network(describe(&e)))?;
        let status = response.status().as_u16();
        let bytes = response.bytes().map_err(|e| TokenError::Network(describe(&e)))?;
        classify(status, &bytes)
    }
}

/// Maps a reply to a result (SPEC §3: only `400 invalid_grant` disconnects).
fn classify(status: u16, body: &[u8]) -> Result<TokenReply, TokenError> {
    match status {
        200..=299 => {
            // Not serde_json's message, which may quote a value.
            let reply: TokenReply = serde_json::from_slice(body).map_err(|e| {
                TokenError::BadReply(format!("{:?} error at line {} column {}", e.classify(), e.line(), e.column()))
            })?;
            if reply.access_token.is_empty() {
                return Err(TokenError::BadReply("empty access_token".into()));
            }
            Ok(reply)
        }
        429 | 500..=599 => Err(TokenError::Unavailable { status }),
        _ => {
            let error = serde_json::from_slice::<ErrorReply>(body)
                .map(|e| sanitize(&e.error))
                .unwrap_or_default();
            if status == 400 && error == "invalid_grant" {
                Err(TokenError::InvalidGrant)
            } else {
                Err(TokenError::Rejected { status, error })
            }
        }
    }
}

/// An OAuth error code, safe for the log.
fn sanitize(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(64)
        .collect()
}

/// The reqwest error with its causes, on one line. The URL is the token
/// endpoint's, without any secret in it.
fn describe(e: &reqwest::Error) -> String {
    use std::error::Error;
    let mut text = if e.is_timeout() {
        "timeout".to_owned()
    } else {
        e.to_string()
    };
    let mut source = e.source();
    while let Some(err) = source {
        text.push_str(": ");
        text.push_str(&err.to_string());
        source = err.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_success() {
        let reply = classify(
            200,
            br#"{"access_token":"AT","token_type":"Bearer","expires_in":3600,"refresh_token":"RT","scope":"x"}"#,
        )
        .unwrap();
        assert_eq!(reply.access_token, "AT");
        assert_eq!(reply.expires_in, 3600);
        assert_eq!(reply.refresh_token.as_deref(), Some("RT"));

        let reply = classify(200, br#"{"access_token":"AT","expires_in":3600}"#).unwrap();
        assert_eq!(reply.refresh_token, None);
    }

    #[test]
    fn classify_errors() {
        assert_eq!(
            classify(400, br#"{"error":"invalid_grant","error_description":"Refresh token revoked"}"#).unwrap_err(),
            TokenError::InvalidGrant
        );
        assert_eq!(
            classify(400, br#"{"error":"invalid_client"}"#).unwrap_err(),
            TokenError::Rejected { status: 400, error: "invalid_client".into() }
        );
        // invalid_grant counts only with a 400.
        assert_eq!(
            classify(401, br#"{"error":"invalid_grant"}"#).unwrap_err(),
            TokenError::Rejected { status: 401, error: "invalid_grant".into() }
        );
        assert_eq!(
            classify(403, b"<html>").unwrap_err(),
            TokenError::Rejected { status: 403, error: String::new() }
        );
        assert_eq!(classify(503, b"").unwrap_err(), TokenError::Unavailable { status: 503 });
        assert_eq!(classify(429, b"").unwrap_err(), TokenError::Unavailable { status: 429 });
        assert!(matches!(classify(200, b"not json").unwrap_err(), TokenError::BadReply(_)));
        // The message never quotes a value from the body.
        let err = classify(200, br#"{"access_token":"SECRET","expires_in":"SECRET2"}"#).unwrap_err();
        assert!(matches!(&err, TokenError::BadReply(m) if !m.contains("SECRET")), "{err}");
        assert!(matches!(
            classify(200, br#"{"access_token":"","expires_in":3600}"#).unwrap_err(),
            TokenError::BadReply(_)
        ));
        assert_eq!(
            classify(400, br#"{"error":"bad\ncode<script>"}"#).unwrap_err(),
            TokenError::Rejected { status: 400, error: "badcodescript".into() }
        );
    }

    #[test]
    fn transient_errors_keep_the_token() {
        assert!(TokenError::Unavailable { status: 502 }.is_transient());
        assert!(TokenError::Network("timeout".into()).is_transient());
        assert!(TokenError::BadReply("x".into()).is_transient());
        assert!(!TokenError::InvalidGrant.is_transient());
        assert!(!TokenError::Rejected { status: 400, error: "invalid_client".into() }.is_transient());
    }

    #[test]
    fn debug_never_shows_tokens() {
        let reply = TokenReply {
            access_token: "SECRET-AT".into(),
            expires_in: 3600,
            refresh_token: Some("SECRET-RT".into()),
        };
        let text = format!("{reply:?}");
        assert!(!text.contains("SECRET"), "{text}");
    }
}
