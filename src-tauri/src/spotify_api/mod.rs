//! Spotify Web API mode (SPEC §3): authentication with Authorization Code +
//! PKCE, the stored refresh token, and the in-memory access token.
//!
//! - [`login`]: one login flow (callback server on `127.0.0.1`, code exchange);
//! - [`TokenManager`]: `token.json`, refresh, auth state for the tray and Settings;
//! - [`cli`]: `scvc --spotify-auth login|status|refresh|logout`.
//!
//! Everything here is blocking (reqwest's blocking client, std sockets): call
//! it from a plain thread, never from the main thread or an async task.
//!
//! Never log a token, an authorization code or a PKCE verifier: only
//! endpoints, status codes and durations (SPEC §8).

mod callback;
pub mod cli;
mod expiry;
pub mod login;
mod manager;
mod pkce;
mod token_endpoint;
mod token_store;
#[cfg(test)]
mod test_server;

use std::fmt;
use std::time::Duration;

// The API for E2 (client) and E3 (Settings); only the dev tool uses part of
// it so far.
#[allow(unused_imports)]
pub use expiry::{expires_at, warning_from, EXPIRY_WARNING};
#[allow(unused_imports)]
pub use login::{Grant, LoginCancel, LoginError, PendingLogin};
#[allow(unused_imports)]
pub use manager::{AuthError, AuthState, TokenManager};
#[allow(unused_imports)]
pub use token_endpoint::{TokenEndpoint, TokenError};
#[allow(unused_imports)]
pub use token_store::{TokenStore, TOKEN_FILE};

pub const ACCOUNTS_URL: &str = "https://accounts.spotify.com";
pub const AUTHORIZE_URL: &str = "https://accounts.spotify.com/authorize";
pub const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";
pub const SCOPES: &str = "user-read-playback-state user-modify-playback-state";
/// Per request, connection included (SPEC §2).
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(5);

/// `http://127.0.0.1:<port>/callback`, to be declared as is in the Spotify
/// Developer dashboard (SPEC §3).
pub fn redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}/callback")
}

/// Why a Client ID was refused before opening the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientIdError {
    Missing,
    Malformed,
}

impl ClientIdError {
    /// Text for Settings (French, like the rest of the UI).
    pub fn user_message(self) -> &'static str {
        match self {
            Self::Missing => "Renseignez le Client ID de votre app Spotify Developer",
            Self::Malformed => "Client ID invalide : il faut les 32 caractères hexadécimaux du dashboard Spotify",
        }
    }
}

impl fmt::Display for ClientIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "no Client ID in the config",
            Self::Malformed => "the Client ID is not 32 hexadecimal characters",
        })
    }
}

impl std::error::Error for ClientIdError {}

/// Checks the Client ID format (32 hexadecimal characters, SPEC §3) and
/// returns it without the surrounding whitespace a paste may bring.
pub fn validate_client_id(raw: &str) -> Result<&str, ClientIdError> {
    let id = raw.trim();
    if id.is_empty() {
        Err(ClientIdError::Missing)
    } else if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(id)
    } else {
        Err(ClientIdError::Malformed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_id_is_32_hex_characters() {
        let id = "0123456789abcdef0123456789ABCDEF";
        assert_eq!(validate_client_id(id), Ok(id));
        assert_eq!(validate_client_id(&format!("  {id}\n")), Ok(id));

        assert_eq!(validate_client_id(""), Err(ClientIdError::Missing));
        assert_eq!(validate_client_id(" \t\n"), Err(ClientIdError::Missing));
        for bad in [
            "0123456789abcdef0123456789abcde",   // 31
            "0123456789abcdef0123456789abcdef0", // 33
            "0123456789abcdef0123456789abcdeg",  // not hex
            "0123456789abcdef 123456789abcdef",  // inner space
            "0123456789abcdef0123456789abcdé",   // non-ASCII, 32 bytes
        ] {
            assert_eq!(validate_client_id(bad), Err(ClientIdError::Malformed), "{bad:?}");
        }
    }

    #[test]
    fn redirect_uri_matches_the_dashboard_entry() {
        assert_eq!(redirect_uri(8765), "http://127.0.0.1:8765/callback");
    }
}
