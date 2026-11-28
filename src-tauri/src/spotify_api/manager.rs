//! The token manager (SPEC §3, steps 5–8): the refresh token from
//! `token.json`, the access token in memory only, and the auth state shown by
//! the tray and Settings.
//!
//! Use from the API client (E2):
//!
//! ```ignore
//! let token = manager.access_token()?;          // refreshed 60 s before expiry
//! let mut response = send(&token);
//! if response.status() == 401 {
//!     let token = manager.on_unauthorized(&token)?; // one refresh…
//!     response = send(&token);                      // …and one retry, no more
//! }
//! ```
//!
//! Refreshes are serialized: concurrent callers wait for the one in flight
//! and share its outcome. Only `400 invalid_grant` disconnects (token
//! deleted); a network error or a 5xx leaves the state « Hors ligne », the
//! token kept, and the next call tries again.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use time::OffsetDateTime;
use tracing::{error, info, warn};

use super::expiry::{expires_at, reconnect_message, warning_from};
use super::login::Grant;
use super::token_endpoint::{TokenEndpoint, TokenError, TokenReply};
use super::token_store::{StoredToken, TokenStore, TOKEN_FILE};

/// The access token is refreshed this long before it expires.
const REFRESH_MARGIN: Duration = Duration::from_secs(60);

/// Auth state for the tray header and Settings (SPEC §3, §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthState {
    /// No token: « Se connecter avec Spotify ».
    Disconnected,
    Connected { expires_at: OffsetDateTime },
    /// From J-7: badge on the tray icon and « Reconnexion requise avant le JJ/MM ».
    ExpiringSoon { expires_at: OffsetDateTime },
    /// Spotify refused the token (`invalid_grant`, or another 4xx), or the
    /// 6 months are over.
    ReconnectRequired,
    /// The last refresh got no usable answer (network, timeout, 5xx). The
    /// token is kept; the next action or poll tries again.
    Offline { expires_at: OffsetDateTime },
}

impl AuthState {
    pub fn expires_at(&self) -> Option<OffsetDateTime> {
        match *self {
            Self::Connected { expires_at } | Self::ExpiringSoon { expires_at } | Self::Offline { expires_at } => {
                Some(expires_at)
            }
            Self::Disconnected | Self::ReconnectRequired => None,
        }
    }

    /// « Reconnexion requise avant le JJ/MM » from J-7, with the local date.
    pub fn warning(&self) -> Option<String> {
        match *self {
            Self::ExpiringSoon { expires_at } => Some(reconnect_message(to_local(expires_at))),
            _ => None,
        }
    }
}

/// In the same local offset as the log timestamps (UTC if unknown).
fn to_local(at: OffsetDateTime) -> OffsetDateTime {
    at.to_offset(crate::logging::local_now().offset())
}

/// Why no access token is available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    /// No `token.json`: the user has never connected, or logged out.
    NotConnected,
    ReconnectRequired,
    /// Network error, timeout or 5xx from the accounts service (detail for the log).
    Offline(String),
}

impl AuthError {
    /// Text for the OSD and the tray, in French.
    pub fn user_message(&self) -> &'static str {
        match self {
            Self::NotConnected => "Mode API Spotify : non connecté",
            Self::ReconnectRequired => "Reconnexion nécessaire",
            Self::Offline(_) => "Hors ligne",
        }
    }
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConnected => f.write_str("not connected to the Spotify API"),
            Self::ReconnectRequired => f.write_str("Spotify reconnection required"),
            Self::Offline(detail) => write!(f, "Spotify accounts service unreachable: {detail}"),
        }
    }
}

impl std::error::Error for AuthError {}

/// The access token in memory. No `Debug`.
struct Access {
    token: String,
    refresh_after: Instant,
}

impl Access {
    fn new(token: String, expires: Instant) -> Self {
        Self {
            token,
            refresh_after: expires.checked_sub(REFRESH_MARGIN).unwrap_or(expires),
        }
    }

    fn is_fresh(&self, now: Instant) -> bool {
        now < self.refresh_after
    }
}

struct Inner {
    client_id: String,
    token: Option<StoredToken>,
    access: Option<Access>,
    offline: bool,
    /// Set by a refused refresh; cleared by a new login or a logout.
    reconnect_required: bool,
    /// Bumped by every refresh, login and logout, with its outcome: callers
    /// that waited for a refresh in flight take its outcome instead of
    /// sending their own request.
    generation: u64,
    last_outcome: Result<(), AuthError>,
}

impl Inner {
    /// The stored token, if it can still be refreshed.
    fn usable(&self, now: OffsetDateTime) -> Result<&StoredToken, AuthError> {
        if self.reconnect_required {
            return Err(AuthError::ReconnectRequired);
        }
        let token = self.token.as_ref().ok_or(AuthError::NotConnected)?;
        if now >= expires_at(token.authorized_at()) {
            return Err(AuthError::ReconnectRequired);
        }
        Ok(token)
    }

    fn fresh_access(&self, now: Instant) -> Option<&str> {
        self.access
            .as_ref()
            .filter(|a| a.is_fresh(now))
            .map(|a| a.token.as_str())
    }

    fn bump(&mut self, outcome: Result<(), AuthError>) {
        self.generation += 1;
        self.last_outcome = outcome;
    }
}

pub struct TokenManager {
    store: TokenStore,
    endpoint: TokenEndpoint,
    inner: Mutex<Inner>,
    /// Held for a whole refresh, login or logout, so they never interleave.
    serial: Mutex<()>,
}

impl TokenManager {
    /// Loads `token.json` from the data folder, after the startup permission
    /// check. `client_id` comes from the config.
    pub fn new(data_dir: PathBuf, client_id: &str) -> Self {
        Self::with_endpoint(data_dir, client_id, TokenEndpoint::spotify())
    }

    /// [`Self::new`] with another token endpoint (tests).
    pub fn with_endpoint(data_dir: PathBuf, client_id: &str, endpoint: TokenEndpoint) -> Self {
        let store = TokenStore::new(data_dir);
        store.secure();
        let token = store.load().unwrap_or_else(|e| {
            warn!("ignoring {TOKEN_FILE}, reconnection needed: {e}");
            None
        });
        Self {
            store,
            endpoint,
            inner: Mutex::new(Inner {
                client_id: client_id.trim().to_owned(),
                token,
                access: None,
                offline: false,
                reconnect_required: false,
                generation: 0,
                last_outcome: Ok(()),
            }),
            serial: Mutex::new(()),
        }
    }

    pub fn state(&self) -> AuthState {
        self.state_at(OffsetDateTime::now_utc())
    }

    pub fn state_at(&self, now: OffsetDateTime) -> AuthState {
        let inner = self.lock();
        match inner.usable(now) {
            Err(AuthError::NotConnected) => AuthState::Disconnected,
            Err(_) => AuthState::ReconnectRequired,
            Ok(token) => {
                let expires_at = expires_at(token.authorized_at());
                if inner.offline {
                    AuthState::Offline { expires_at }
                } else if now >= warning_from(expires_at) {
                    AuthState::ExpiringSoon { expires_at }
                } else {
                    AuthState::Connected { expires_at }
                }
            }
        }
    }

    /// Start of the 6-month authorization, for Settings.
    pub fn authorized_at(&self) -> Option<OffsetDateTime> {
        self.lock().token.as_ref().map(StoredToken::authorized_at)
    }

    /// A valid access token, refreshed when it expires within 60 s.
    pub fn access_token(&self) -> Result<String, AuthError> {
        let generation = {
            let inner = self.lock();
            inner.usable(OffsetDateTime::now_utc())?;
            if let Some(token) = inner.fresh_access(Instant::now()) {
                return Ok(token.to_owned());
            }
            inner.generation
        };
        self.refresh(generation, None)
    }

    /// After a 401 with `rejected`: refreshes once, unless another caller has
    /// already replaced that token, and returns the token for the one retry.
    pub fn on_unauthorized(&self, rejected: &str) -> Result<String, AuthError> {
        let generation = {
            let inner = self.lock();
            inner.usable(OffsetDateTime::now_utc())?;
            inner.generation
        };
        self.refresh(generation, Some(rejected))
    }

    fn refresh(&self, seen: u64, rejected: Option<&str>) -> Result<String, AuthError> {
        let _serial = self.serial.lock().unwrap_or_else(PoisonError::into_inner);
        let (client_id, refresh_token, authorized_at) = {
            let inner = self.lock();
            if inner.generation != seen {
                // A refresh (or login, logout) finished while this caller
                // waited: share its outcome.
                inner.last_outcome.clone()?;
            }
            let token = inner.usable(OffsetDateTime::now_utc())?;
            if let Some(current) = inner.fresh_access(Instant::now()) {
                if Some(current) != rejected {
                    return Ok(current.to_owned());
                }
            }
            (inner.client_id.clone(), token.refresh_token.clone(), token.authorized_at)
        };

        let sent = Instant::now();
        let result = self.endpoint.refresh(&client_id, &refresh_token);
        let mut inner = self.lock();
        let outcome = match result {
            Ok(reply) => Ok(self.apply(&mut inner, reply, &refresh_token, authorized_at, sent)),
            Err(TokenError::InvalidGrant) => {
                warn!("Spotify refused the refresh token (invalid_grant): {TOKEN_FILE} deleted, reconnection required");
                if let Err(e) = self.store.delete() {
                    error!("cannot delete {TOKEN_FILE}: {e}");
                }
                inner.token = None;
                inner.access = None;
                inner.offline = false;
                inner.reconnect_required = true;
                Err(AuthError::ReconnectRequired)
            }
            Err(e) if e.is_transient() => {
                inner.offline = true;
                inner.access = None;
                Err(AuthError::Offline(e.to_string()))
            }
            Err(e) => {
                // invalid_client and the like: the same request will fail
                // again. Only invalid_grant deletes the token (SPEC §3).
                warn!("Spotify refused the refresh ({e}): reconnection required, {TOKEN_FILE} kept");
                inner.offline = false;
                inner.access = None;
                inner.reconnect_required = true;
                Err(AuthError::ReconnectRequired)
            }
        };
        inner.bump(outcome.as_ref().map(|_| ()).map_err(Clone::clone));
        outcome
    }

    /// Keeps the new access token, and persists a rotated refresh token.
    fn apply(
        &self,
        inner: &mut Inner,
        reply: TokenReply,
        old_refresh_token: &str,
        authorized_at: i64,
        sent: Instant,
    ) -> String {
        if let Some(new) = reply
            .refresh_token
            .filter(|t| !t.is_empty() && t != old_refresh_token)
        {
            let token = StoredToken {
                refresh_token: new,
                authorized_at,
            };
            match self.store.save(&token) {
                Ok(()) => info!("Spotify rotated the refresh token, {TOKEN_FILE} updated"),
                // Kept in memory: the old one may be dead already.
                Err(e) => error!("cannot save the rotated refresh token to {TOKEN_FILE}: {e}"),
            }
            inner.token = Some(token);
        }
        inner.offline = false;
        let access = Access::new(reply.access_token, sent + Duration::from_secs(reply.expires_in));
        let token = access.token.clone();
        inner.access = Some(access);
        token
    }

    /// Saves a new login to `token.json` and uses it at once. The token is
    /// kept in memory even if the file cannot be written (the error is
    /// returned: Settings should show it).
    pub fn store_grant(&self, grant: Grant) -> io::Result<()> {
        let _serial = self.serial.lock().unwrap_or_else(PoisonError::into_inner);
        let token = StoredToken {
            refresh_token: grant.refresh_token,
            authorized_at: grant.authorized_at.unix_timestamp(),
        };
        let saved = self.store.save(&token);
        if let Err(e) = &saved {
            error!("cannot save {TOKEN_FILE}: {e}");
        }
        let mut inner = self.lock();
        inner.client_id = grant.client_id;
        inner.token = Some(token);
        inner.access = Some(Access::new(grant.access_token, grant.access_expires));
        inner.offline = false;
        inner.reconnect_required = false;
        inner.bump(Ok(()));
        saved
    }

    /// Logout from Settings: deletes `token.json`. The Client ID stays in the
    /// config, for a one-click reconnection.
    pub fn logout(&self) -> io::Result<()> {
        let _serial = self.serial.lock().unwrap_or_else(PoisonError::into_inner);
        let deleted = self.store.delete();
        let mut inner = self.lock();
        inner.token = None;
        inner.access = None;
        inner.offline = false;
        inner.reconnect_required = false;
        inner.bump(Err(AuthError::NotConnected));
        match &deleted {
            Ok(true) => info!("Spotify API: logged out, {TOKEN_FILE} deleted"),
            Ok(false) => info!("Spotify API: logged out (no {TOKEN_FILE})"),
            Err(e) => error!("Spotify API: logged out, but cannot delete {TOKEN_FILE}: {e}"),
        }
        deleted.map(|_| ())
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};
    use std::thread;

    use super::*;
    use crate::spotify_api::test_server::{closed_url, FakeAccounts};
    use crate::test_support::TempDir;

    const CLIENT_ID: &str = "0123456789abcdef0123456789abcdef";
    const OK_3600: &str = r#"{"access_token":"AT-1","token_type":"Bearer","expires_in":3600}"#;

    /// A data folder holding a token authorized `age` ago.
    fn connected_dir(age: time::Duration) -> TempDir {
        let dir = TempDir::new();
        let token = StoredToken {
            refresh_token: "RT-0".into(),
            authorized_at: (OffsetDateTime::now_utc() - age).unix_timestamp(),
        };
        TokenStore::new(dir.path().to_owned()).save(&token).unwrap();
        dir
    }

    fn manager(dir: &TempDir, endpoint: TokenEndpoint) -> TokenManager {
        TokenManager::with_endpoint(dir.path().to_owned(), CLIENT_ID, endpoint)
    }

    fn stored(dir: &TempDir) -> Option<StoredToken> {
        TokenStore::new(dir.path().to_owned()).load().unwrap()
    }

    #[test]
    fn no_token_is_disconnected_without_any_request() {
        let dir = TempDir::new();
        let accounts = FakeAccounts::start(vec![(200, OK_3600)]);
        let m = manager(&dir, accounts.endpoint());
        assert_eq!(m.state(), AuthState::Disconnected);
        assert_eq!(m.access_token(), Err(AuthError::NotConnected));
        assert_eq!(m.on_unauthorized("x"), Err(AuthError::NotConnected));
        assert_eq!(accounts.count(), 0);
    }

    #[test]
    fn refresh_then_reuse_until_60_s_before_expiry() {
        let dir = connected_dir(time::Duration::days(1));
        let accounts = FakeAccounts::start(vec![(200, OK_3600)]);
        let m = manager(&dir, accounts.endpoint());
        assert!(matches!(m.state(), AuthState::Connected { .. }));

        assert_eq!(m.access_token().unwrap(), "AT-1");
        assert_eq!(m.access_token().unwrap(), "AT-1");
        assert_eq!(accounts.count(), 1);
        let form = &accounts.requests()[0];
        assert_eq!(form["grant_type"], "refresh_token");
        assert_eq!(form["refresh_token"], "RT-0");
        assert_eq!(form["client_id"], CLIENT_ID);
        // Not rotated: the file is unchanged.
        assert_eq!(stored(&dir).unwrap().refresh_token, "RT-0");
    }

    #[test]
    fn token_expiring_within_60_s_is_refreshed() {
        let dir = connected_dir(time::Duration::days(1));
        let accounts = FakeAccounts::start(vec![
            (200, r#"{"access_token":"AT-1","expires_in":60}"#),
            (200, r#"{"access_token":"AT-2","expires_in":61}"#),
            (200, r#"{"access_token":"AT-3","expires_in":3600}"#),
        ]);
        let m = manager(&dir, accounts.endpoint());
        assert_eq!(m.access_token().unwrap(), "AT-1");
        assert_eq!(m.access_token().unwrap(), "AT-2");
        // 61 s of validity: fresh for one second.
        assert_eq!(m.access_token().unwrap(), "AT-2");
        thread::sleep(Duration::from_millis(1100));
        assert_eq!(m.access_token().unwrap(), "AT-3");
        assert_eq!(accounts.count(), 3);
    }

    #[test]
    fn rotated_refresh_token_is_persisted_and_used() {
        let dir = connected_dir(time::Duration::days(10));
        let authorized_at = stored(&dir).unwrap().authorized_at;
        let accounts = FakeAccounts::start(vec![
            (200, r#"{"access_token":"AT-1","expires_in":3600,"refresh_token":"RT-1"}"#),
            (200, r#"{"access_token":"AT-2","expires_in":3600}"#),
        ]);
        let m = manager(&dir, accounts.endpoint());
        assert_eq!(m.access_token().unwrap(), "AT-1");
        let token = stored(&dir).unwrap();
        assert_eq!(token.refresh_token, "RT-1");
        // The 6 months still count from the initial authorization.
        assert_eq!(token.authorized_at, authorized_at);

        assert_eq!(m.on_unauthorized("AT-1").unwrap(), "AT-2");
        assert_eq!(accounts.requests()[1]["refresh_token"], "RT-1");
        assert_eq!(stored(&dir).unwrap().refresh_token, "RT-1");
    }

    #[test]
    fn invalid_grant_purges_and_stops_retrying() {
        let dir = connected_dir(time::Duration::days(1));
        let accounts = FakeAccounts::start(vec![(400, r#"{"error":"invalid_grant","error_description":"Refresh token revoked"}"#)]);
        let m = manager(&dir, accounts.endpoint());
        assert_eq!(m.access_token(), Err(AuthError::ReconnectRequired));
        assert_eq!(m.state(), AuthState::ReconnectRequired);
        assert_eq!(stored(&dir), None);
        assert!(!dir.path().join(TOKEN_FILE).exists());

        assert_eq!(m.access_token(), Err(AuthError::ReconnectRequired));
        assert_eq!(m.on_unauthorized("x"), Err(AuthError::ReconnectRequired));
        assert_eq!(accounts.count(), 1);
    }

    #[test]
    fn other_4xx_requires_reconnection_but_keeps_the_file() {
        let dir = connected_dir(time::Duration::days(1));
        let accounts = FakeAccounts::start(vec![(400, r#"{"error":"invalid_client"}"#)]);
        let m = manager(&dir, accounts.endpoint());
        assert_eq!(m.access_token(), Err(AuthError::ReconnectRequired));
        assert_eq!(m.state(), AuthState::ReconnectRequired);
        assert_eq!(stored(&dir).unwrap().refresh_token, "RT-0");
        assert_eq!(m.access_token(), Err(AuthError::ReconnectRequired));
        assert_eq!(accounts.count(), 1);
    }

    #[test]
    fn server_error_is_offline_keeps_the_token_and_retries() {
        let dir = connected_dir(time::Duration::days(1));
        let accounts = FakeAccounts::start(vec![(503, ""), (200, OK_3600)]);
        let m = manager(&dir, accounts.endpoint());
        assert!(matches!(m.access_token(), Err(AuthError::Offline(_))));
        assert!(matches!(m.state(), AuthState::Offline { .. }));
        assert_eq!(stored(&dir).unwrap().refresh_token, "RT-0");

        // The next action tries again.
        assert_eq!(m.access_token().unwrap(), "AT-1");
        assert!(matches!(m.state(), AuthState::Connected { .. }));
        assert_eq!(accounts.count(), 2);
    }

    #[test]
    fn network_error_is_offline() {
        let dir = connected_dir(time::Duration::days(1));
        let m = manager(&dir, TokenEndpoint::new(closed_url()));
        let err = m.access_token().unwrap_err();
        assert!(matches!(err, AuthError::Offline(_)), "{err:?}");
        assert_eq!(err.user_message(), "Hors ligne");
        assert!(matches!(m.state(), AuthState::Offline { .. }));
        assert!(stored(&dir).is_some());
    }

    #[test]
    fn concurrent_callers_share_one_refresh() {
        let dir = connected_dir(time::Duration::days(1));
        let accounts = FakeAccounts::start_with_delay(vec![(200, OK_3600)], Duration::from_millis(300));
        let m = Arc::new(manager(&dir, accounts.endpoint()));
        let barrier = Arc::new(Barrier::new(8));
        let callers: Vec<_> = (0..8)
            .map(|_| {
                let (m, barrier) = (Arc::clone(&m), Arc::clone(&barrier));
                thread::spawn(move || {
                    barrier.wait();
                    m.access_token()
                })
            })
            .collect();
        for caller in callers {
            assert_eq!(caller.join().unwrap().unwrap(), "AT-1");
        }
        assert_eq!(accounts.count(), 1);
    }

    #[test]
    fn concurrent_callers_share_one_failure() {
        let dir = connected_dir(time::Duration::days(1));
        let accounts = FakeAccounts::start_with_delay(vec![(503, ""), (200, OK_3600)], Duration::from_millis(500));
        let m = Arc::new(manager(&dir, accounts.endpoint()));
        let barrier = Arc::new(Barrier::new(6));
        let callers: Vec<_> = (0..6)
            .map(|_| {
                let (m, barrier) = (Arc::clone(&m), Arc::clone(&barrier));
                thread::spawn(move || {
                    barrier.wait();
                    m.access_token()
                })
            })
            .collect();
        for caller in callers {
            assert!(matches!(caller.join().unwrap(), Err(AuthError::Offline(_))));
        }
        assert_eq!(accounts.count(), 1);
    }

    #[test]
    fn concurrent_401s_share_one_refresh() {
        let dir = connected_dir(time::Duration::days(1));
        let accounts = FakeAccounts::start_with_delay(
            vec![(200, OK_3600), (200, r#"{"access_token":"AT-2","expires_in":3600}"#)],
            Duration::from_millis(200),
        );
        let m = Arc::new(manager(&dir, accounts.endpoint()));
        assert_eq!(m.access_token().unwrap(), "AT-1");
        let barrier = Arc::new(Barrier::new(5));
        let callers: Vec<_> = (0..5)
            .map(|_| {
                let (m, barrier) = (Arc::clone(&m), Arc::clone(&barrier));
                thread::spawn(move || {
                    barrier.wait();
                    m.on_unauthorized("AT-1")
                })
            })
            .collect();
        for caller in callers {
            assert_eq!(caller.join().unwrap().unwrap(), "AT-2");
        }
        // A late caller with the old token gets the new one without a request.
        assert_eq!(m.on_unauthorized("AT-1").unwrap(), "AT-2");
        assert_eq!(accounts.count(), 2);
    }

    #[test]
    fn expiry_states_over_six_months() {
        let dir = TempDir::new();
        let authorized = time::macros::datetime!(2026-08-31 12:00 UTC);
        TokenStore::new(dir.path().to_owned())
            .save(&StoredToken {
                refresh_token: "RT".into(),
                authorized_at: authorized.unix_timestamp(),
            })
            .unwrap();
        let m = manager(&dir, TokenEndpoint::new(closed_url()));
        let expires_at = time::macros::datetime!(2027-02-28 12:00 UTC);
        assert_eq!(m.authorized_at(), Some(authorized));

        let at = |now| m.state_at(now);
        assert_eq!(at(time::macros::datetime!(2026-12-01 00:00 UTC)), AuthState::Connected { expires_at });
        assert_eq!(at(time::macros::datetime!(2027-02-21 11:59 UTC)), AuthState::Connected { expires_at });
        assert_eq!(at(time::macros::datetime!(2027-02-21 12:00 UTC)), AuthState::ExpiringSoon { expires_at });
        assert_eq!(at(time::macros::datetime!(2027-02-28 11:59 UTC)), AuthState::ExpiringSoon { expires_at });
        assert_eq!(at(time::macros::datetime!(2027-02-28 12:00 UTC)), AuthState::ReconnectRequired);

        assert_eq!(AuthState::ExpiringSoon { expires_at }.expires_at(), Some(expires_at));
        assert!(AuthState::ExpiringSoon { expires_at }
            .warning()
            .is_some_and(|w| w.starts_with("Reconnexion requise avant le ")));
        assert_eq!(AuthState::Connected { expires_at }.warning(), None);
    }

    #[test]
    fn expired_authorization_sends_nothing() {
        let dir = connected_dir(time::Duration::days(200));
        let accounts = FakeAccounts::start(vec![(200, OK_3600)]);
        let m = manager(&dir, accounts.endpoint());
        assert_eq!(m.state(), AuthState::ReconnectRequired);
        assert_eq!(m.access_token(), Err(AuthError::ReconnectRequired));
        assert_eq!(accounts.count(), 0);
        // Kept until a new login replaces it.
        assert!(stored(&dir).is_some());
    }

    #[test]
    fn expiring_soon_from_j_minus_7() {
        let dir = connected_dir(time::Duration::days(180));
        let m = manager(&dir, TokenEndpoint::new(closed_url()));
        assert!(matches!(m.state(), AuthState::ExpiringSoon { .. }), "{:?}", m.state());
    }

    fn grant(refresh: &str, access: &str) -> Grant {
        Grant {
            client_id: "fedcba9876543210fedcba9876543210".into(),
            refresh_token: refresh.into(),
            access_token: access.into(),
            access_expires: Instant::now() + Duration::from_secs(3600),
            authorized_at: OffsetDateTime::now_utc(),
        }
    }

    #[test]
    fn login_after_invalid_grant_reconnects() {
        let dir = connected_dir(time::Duration::days(1));
        let accounts = FakeAccounts::start(vec![
            (400, r#"{"error":"invalid_grant"}"#),
            (200, r#"{"access_token":"AT-9","expires_in":3600}"#),
        ]);
        let m = manager(&dir, accounts.endpoint());
        assert_eq!(m.access_token(), Err(AuthError::ReconnectRequired));

        m.store_grant(grant("RT-NEW", "AT-NEW")).unwrap();
        assert!(matches!(m.state(), AuthState::Connected { .. }));
        // The access token from the login is used without a refresh.
        assert_eq!(m.access_token().unwrap(), "AT-NEW");
        assert_eq!(accounts.count(), 1);
        assert_eq!(stored(&dir).unwrap().refresh_token, "RT-NEW");

        // Refreshes use the new login's client ID and token.
        assert_eq!(m.on_unauthorized("AT-NEW").unwrap(), "AT-9");
        let form = &accounts.requests()[1];
        assert_eq!(form["refresh_token"], "RT-NEW");
        assert_eq!(form["client_id"], "fedcba9876543210fedcba9876543210");
    }

    #[test]
    fn logout_deletes_the_file() {
        let dir = connected_dir(time::Duration::days(1));
        let accounts = FakeAccounts::start(vec![(200, OK_3600)]);
        let m = manager(&dir, accounts.endpoint());
        assert_eq!(m.access_token().unwrap(), "AT-1");
        m.logout().unwrap();
        assert_eq!(m.state(), AuthState::Disconnected);
        assert_eq!(m.access_token(), Err(AuthError::NotConnected));
        assert!(!dir.path().join(TOKEN_FILE).exists());
        // Twice is fine.
        m.logout().unwrap();
    }

    #[test]
    fn corrupt_file_reads_as_disconnected() {
        let dir = TempDir::new();
        std::fs::write(dir.path().join(TOKEN_FILE), "{oops").unwrap();
        let m = manager(&dir, TokenEndpoint::new(closed_url()));
        assert_eq!(m.state(), AuthState::Disconnected);
    }

    #[cfg(unix)]
    #[test]
    fn startup_fixes_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = connected_dir(time::Duration::days(1));
        let path = dir.path().join(TOKEN_FILE);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let _m = manager(&dir, TokenEndpoint::new(closed_url()));
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
