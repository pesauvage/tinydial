//! One « Se connecter avec Spotify » attempt (SPEC §3, steps 2–4).
//!
//! ```ignore
//! let pending = login::start(&config.client_id, config.redirect_port)?; // checks, binds
//! settings_state.cancel = Some(pending.cancel_handle());               // Settings closing, new click
//! login::open_browser(pending.authorize_url())?;
//! let grant = pending.wait()?;    // blocks: callback, 5 min, or cancel; then POST /api/token
//! manager.store_grant(grant)?;    // token.json
//! ```

use std::fmt;
use std::io;
use std::process::Command;
use std::time::{Duration, Instant};

use time::OffsetDateTime;
use tracing::{info, warn};

use super::callback::{self, Callback, CallbackServer, WaitError, PAGE_CONNECTED, PAGE_DENIED, PAGE_FAILED};
use super::pkce::Pkce;
use super::token_endpoint::{TokenEndpoint, TokenError};
use super::{redirect_uri, validate_client_id, ClientIdError, AUTHORIZE_URL, SCOPES};

pub use super::callback::LoginCancel;

/// The callback server gives up after 5 min (SPEC §3).
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginError {
    ClientId(ClientIdError),
    /// The callback port is taken by another app.
    PortBusy(u16),
    /// Another error of the callback socket.
    Server(String),
    Random(String),
    /// `?error=access_denied`: the user cancelled on Spotify's page.
    Denied,
    /// Another `?error=` from Spotify.
    Authorize(String),
    /// No callback within 5 min.
    TimedOut,
    /// Stopped by [`LoginCancel`].
    Aborted,
    /// `POST /api/token` failed.
    Exchange(TokenError),
}

impl LoginError {
    /// Text for Settings, in French.
    pub fn user_message(&self) -> String {
        match self {
            Self::ClientId(e) => e.user_message().to_owned(),
            Self::PortBusy(port) => format!(
                "Port {port} occupé : fermez l'app qui l'utilise ou changez `redirect_port` (et la Redirect URI)"
            ),
            Self::Server(_) | Self::Random(_) => "Connexion impossible : erreur interne (voir le journal)".to_owned(),
            Self::Denied => "Connexion annulée".to_owned(),
            Self::Authorize(_) => "Spotify a refusé la connexion (voir le journal)".to_owned(),
            Self::TimedOut => "Connexion abandonnée : pas de réponse de Spotify en 5 min".to_owned(),
            Self::Aborted => "Connexion interrompue".to_owned(),
            Self::Exchange(e) if e.is_transient() => "Hors ligne : Spotify injoignable, réessayez".to_owned(),
            Self::Exchange(_) => "Spotify a refusé la connexion (voir le journal)".to_owned(),
        }
    }
}

impl fmt::Display for LoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ClientId(e) => write!(f, "{e}"),
            Self::PortBusy(port) => write!(f, "port {port} is busy"),
            Self::Server(e) => write!(f, "callback server: {e}"),
            Self::Random(e) => write!(f, "random generator: {e}"),
            Self::Denied => f.write_str("access denied by the user"),
            Self::Authorize(code) => write!(f, "authorization refused: {code}"),
            Self::TimedOut => f.write_str("no callback within 5 min"),
            Self::Aborted => f.write_str("login cancelled by the app"),
            Self::Exchange(e) => write!(f, "code exchange: {e}"),
        }
    }
}

impl std::error::Error for LoginError {}

/// A successful login, to hand to [`super::TokenManager::store_grant`].
pub struct Grant {
    pub client_id: String,
    pub refresh_token: String,
    pub access_token: String,
    /// When the access token expires (from `expires_in`, counted from the
    /// moment the request was sent).
    pub access_expires: Instant,
    /// Start of the 6-month limit.
    pub authorized_at: OffsetDateTime,
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grant")
            .field("client_id", &self.client_id)
            .field("authorized_at", &self.authorized_at)
            .finish_non_exhaustive()
    }
}

/// A login waiting for its callback. Its port is bound until [`Self::wait`]
/// returns or the login is cancelled.
pub struct PendingLogin {
    server: CallbackServer,
    pkce: Pkce,
    client_id: String,
    redirect_uri: String,
    authorize_url: String,
    cancel: LoginCancel,
    endpoint: TokenEndpoint,
}

/// Checks the Client ID, generates the PKCE values and binds the callback
/// port. Nothing is opened when this fails.
pub fn start(client_id: &str, redirect_port: u16) -> Result<PendingLogin, LoginError> {
    start_with(client_id, redirect_port, TokenEndpoint::spotify())
}

/// [`start`] with another token endpoint (tests). Port 0 picks a free port.
pub fn start_with(client_id: &str, port: u16, endpoint: TokenEndpoint) -> Result<PendingLogin, LoginError> {
    let client_id = validate_client_id(client_id).map_err(LoginError::ClientId)?.to_owned();
    let pkce = Pkce::generate().map_err(|e| LoginError::Random(e.to_string()))?;
    let cancel = LoginCancel::new();
    let server = CallbackServer::bind(port, cancel.clone()).map_err(|e| {
        if e.kind() == io::ErrorKind::AddrInUse {
            warn!("Spotify login: port {port} is busy");
            LoginError::PortBusy(port)
        } else {
            warn!("Spotify login: cannot bind 127.0.0.1:{port}: {e}");
            LoginError::Server(e.to_string())
        }
    })?;
    let port = server.port();
    let redirect_uri = redirect_uri(port);
    let authorize_url = authorize_url(&client_id, &redirect_uri, &pkce.challenge, &pkce.state);
    info!("Spotify login: waiting for the callback on 127.0.0.1:{port}");
    Ok(PendingLogin {
        server,
        pkce,
        client_id,
        redirect_uri,
        authorize_url,
        cancel,
        endpoint,
    })
}

/// `https://accounts.spotify.com/authorize?…` with the PKCE challenge.
pub fn authorize_url(client_id: &str, redirect_uri: &str, challenge: &str, state: &str) -> String {
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", client_id)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", challenge)
        .append_pair("scope", SCOPES)
        .append_pair("state", state)
        .finish();
    format!("{AUTHORIZE_URL}?{query}")
}

impl PendingLogin {
    /// The page to open in the browser. It holds no secret (the challenge is
    /// a hash), but is not logged either.
    pub fn authorize_url(&self) -> &str {
        &self.authorize_url
    }

    pub fn cancel_handle(&self) -> LoginCancel {
        self.cancel.clone()
    }

    /// Waits for the callback (5 min at most), exchanges the code, and shows
    /// the outcome in the browser tab.
    pub fn wait(self) -> Result<Grant, LoginError> {
        self.wait_for(LOGIN_TIMEOUT)
    }

    fn wait_for(self, timeout: Duration) -> Result<Grant, LoginError> {
        let Self {
            server,
            pkce,
            client_id,
            redirect_uri,
            cancel,
            endpoint,
            ..
        } = self;
        // The socket is closed when this returns, whatever the outcome.
        let (callback, stream) = server.wait(&pkce.state, timeout).map_err(|e| match e {
            WaitError::TimedOut => {
                info!("Spotify login: no callback within 5 min");
                LoginError::TimedOut
            }
            WaitError::Cancelled => {
                info!("Spotify login: cancelled by the app");
                LoginError::Aborted
            }
            WaitError::Io(_, e) => {
                warn!("Spotify login: callback server failed: {e}");
                LoginError::Server(e)
            }
        })?;
        let code = match callback {
            Callback::Code(code) => code,
            Callback::Denied => {
                info!("Spotify login: access denied in the browser");
                callback::respond(stream, &PAGE_DENIED);
                return Err(LoginError::Denied);
            }
            Callback::Error(error) => {
                warn!("Spotify login: authorization refused: {error}");
                callback::respond(stream, &PAGE_FAILED);
                return Err(LoginError::Authorize(error));
            }
        };

        let authorized_at = OffsetDateTime::now_utc();
        let sent = Instant::now();
        let result = endpoint
            .exchange_code(&client_id, &code, &redirect_uri, &pkce.verifier)
            .and_then(|reply| match reply.refresh_token {
                Some(refresh_token) if !refresh_token.is_empty() => Ok(Grant {
                    client_id,
                    refresh_token,
                    access_token: reply.access_token,
                    access_expires: sent + Duration::from_secs(reply.expires_in),
                    authorized_at,
                }),
                _ => Err(TokenError::BadReply("no refresh_token".into())),
            });
        match result {
            // A newer attempt may own the port by now: drop this grant.
            Ok(_) if cancel.is_cancelled() => {
                info!("Spotify login: cancelled by the app during the code exchange");
                callback::respond(stream, &PAGE_FAILED);
                Err(LoginError::Aborted)
            }
            Ok(grant) => {
                info!("Spotify login: connected");
                callback::respond(stream, &PAGE_CONNECTED);
                Ok(grant)
            }
            Err(e) => {
                callback::respond(stream, &PAGE_FAILED);
                Err(LoginError::Exchange(e))
            }
        }
    }
}

/// Opens `url` in the default browser. The URL is not logged.
pub fn open_browser(url: &str) -> io::Result<()> {
    let (program, args): (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else if cfg!(windows) {
        ("explorer", vec![url])
    } else {
        ("xdg-open", vec![url])
    };
    let status = Command::new(program).args(args).status()?;
    // explorer exits with 1 even when it succeeds.
    if status.success() || cfg!(windows) {
        Ok(())
    } else {
        Err(io::Error::other(format!("{program} failed: {status}")))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpStream};
    use std::thread;

    use super::*;
    use crate::spotify_api::pkce;
    use crate::spotify_api::test_server::FakeAccounts;

    const CLIENT_ID: &str = "0123456789abcdef0123456789abcdef";

    fn query(url: &str) -> HashMap<String, String> {
        let (_, query) = url.split_once('?').unwrap();
        form_urlencoded::parse(query.as_bytes()).into_owned().collect()
    }

    #[test]
    fn authorize_url_has_every_parameter() {
        let url = authorize_url(CLIENT_ID, "http://127.0.0.1:8765/callback", "CHALLENGE", "STATE");
        assert!(url.starts_with("https://accounts.spotify.com/authorize?"), "{url}");
        assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A8765%2Fcallback"), "{url}");
        assert!(url.contains("scope=user-read-playback-state+user-modify-playback-state"), "{url}");
        let q = query(&url);
        assert_eq!(q.len(), 7);
        assert_eq!(q["client_id"], CLIENT_ID);
        assert_eq!(q["response_type"], "code");
        assert_eq!(q["redirect_uri"], "http://127.0.0.1:8765/callback");
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["code_challenge"], "CHALLENGE");
        assert_eq!(q["scope"], SCOPES);
        assert_eq!(q["state"], "STATE");
    }

    #[test]
    fn bad_client_id_fails_before_binding() {
        let endpoint = || TokenEndpoint::new("http://127.0.0.1:9/api/token");
        assert_eq!(
            start_with("", 0, endpoint()).err().unwrap(),
            LoginError::ClientId(ClientIdError::Missing)
        );
        assert_eq!(
            start_with("not-an-id", 0, endpoint()).err().unwrap(),
            LoginError::ClientId(ClientIdError::Malformed)
        );
    }

    #[test]
    fn busy_port_gives_the_spec_message() {
        let taken = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        let err = start_with(CLIENT_ID, port, TokenEndpoint::new("http://127.0.0.1:9/")).err().unwrap();
        assert_eq!(err, LoginError::PortBusy(port));
        assert_eq!(
            err.user_message(),
            format!("Port {port} occupé : fermez l'app qui l'utilise ou changez `redirect_port` (et la Redirect URI)")
        );
    }

    /// Plays the browser: connects and sends the callback request now (so
    /// requests queue in call order), and returns the page shown.
    fn browser_callback(pending: &PendingLogin, params: &str) -> thread::JoinHandle<String> {
        let port = query(pending.authorize_url())["redirect_uri"]
            .rsplit_once(':')
            .unwrap()
            .1
            .trim_end_matches("/callback")
            .parse::<u16>()
            .unwrap();
        let request = format!("GET /callback?{params} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        thread::spawn(move || {
            let mut page = String::new();
            stream.read_to_string(&mut page).unwrap();
            page
        })
    }

    #[test]
    fn full_login_against_a_fake_token_endpoint() {
        let accounts = FakeAccounts::start(vec![(
            200,
            r#"{"access_token":"AT-1","token_type":"Bearer","expires_in":3600,"refresh_token":"RT-1","scope":"x"}"#,
        )]);
        let pending = start_with(CLIENT_ID, 0, accounts.endpoint()).unwrap();
        let url = query(pending.authorize_url());
        let browser = browser_callback(&pending, &format!("code=CODE-1&state={}", url["state"]));
        let before = Instant::now();
        let grant = pending.wait_for(Duration::from_secs(10)).unwrap();

        assert!(browser.join().unwrap().contains("Connecté, vous pouvez fermer cet onglet."));
        assert_eq!(grant.client_id, CLIENT_ID);
        assert_eq!(grant.refresh_token, "RT-1");
        assert_eq!(grant.access_token, "AT-1");
        assert!(grant.access_expires >= before + Duration::from_secs(3600));
        assert!((OffsetDateTime::now_utc() - grant.authorized_at).whole_seconds() < 5);

        let requests = accounts.requests();
        assert_eq!(requests.len(), 1);
        let form = &requests[0];
        assert_eq!(form["grant_type"], "authorization_code");
        assert_eq!(form["code"], "CODE-1");
        assert_eq!(form["redirect_uri"], url["redirect_uri"]);
        assert_eq!(form["client_id"], CLIENT_ID);
        // The verifier sent matches the challenge given to /authorize.
        assert_eq!(pkce::challenge(&form["code_verifier"]), url["code_challenge"]);
        assert!(!format!("{grant:?}").contains("RT-1"));
    }

    #[test]
    fn access_denied_is_connexion_annulee() {
        let accounts = FakeAccounts::start(vec![]);
        let pending = start_with(CLIENT_ID, 0, accounts.endpoint()).unwrap();
        let state = query(pending.authorize_url())["state"].clone();
        let browser = browser_callback(&pending, &format!("error=access_denied&state={state}"));
        let err = pending.wait_for(Duration::from_secs(10)).unwrap_err();
        assert_eq!(err, LoginError::Denied);
        assert_eq!(err.user_message(), "Connexion annulée");
        assert!(browser.join().unwrap().contains("Connexion annulée."));
        assert!(accounts.requests().is_empty());
    }

    #[test]
    fn wrong_state_does_not_end_the_login() {
        let accounts = FakeAccounts::start(vec![(200, r#"{"access_token":"AT","expires_in":3600,"refresh_token":"RT"}"#)]);
        let pending = start_with(CLIENT_ID, 0, accounts.endpoint()).unwrap();
        let state = query(pending.authorize_url())["state"].clone();
        let stale = browser_callback(&pending, "code=OLD&state=stale-tab");
        let browser = browser_callback(&pending, &format!("code=NEW&state={state}"));
        let grant = pending.wait_for(Duration::from_secs(10)).unwrap();
        assert_eq!(grant.refresh_token, "RT");
        assert!(stale.join().unwrap().starts_with("HTTP/1.1 400"));
        assert!(browser.join().unwrap().contains("Connecté"));
        assert_eq!(accounts.requests()[0]["code"], "NEW");
    }

    #[test]
    fn failed_exchange_shows_a_failure_page() {
        let accounts = FakeAccounts::start(vec![(400, r#"{"error":"invalid_grant"}"#)]);
        let pending = start_with(CLIENT_ID, 0, accounts.endpoint()).unwrap();
        let state = query(pending.authorize_url())["state"].clone();
        let browser = browser_callback(&pending, &format!("code=C&state={state}"));
        assert_eq!(
            pending.wait_for(Duration::from_secs(10)).unwrap_err(),
            LoginError::Exchange(TokenError::InvalidGrant)
        );
        assert!(browser.join().unwrap().contains("Échec de la connexion"));
    }

    #[test]
    fn reply_without_refresh_token_is_a_failure() {
        let accounts = FakeAccounts::start(vec![(200, r#"{"access_token":"AT","expires_in":3600}"#)]);
        let pending = start_with(CLIENT_ID, 0, accounts.endpoint()).unwrap();
        let state = query(pending.authorize_url())["state"].clone();
        let browser = browser_callback(&pending, &format!("code=C&state={state}"));
        assert!(matches!(
            pending.wait_for(Duration::from_secs(10)).unwrap_err(),
            LoginError::Exchange(TokenError::BadReply(_))
        ));
        assert!(browser.join().unwrap().contains("Échec de la connexion"));
    }

    #[test]
    fn timeout_and_cancel() {
        let pending = start_with(CLIENT_ID, 0, TokenEndpoint::new("http://127.0.0.1:9/")).unwrap();
        assert_eq!(pending.wait_for(Duration::from_millis(100)).unwrap_err(), LoginError::TimedOut);

        let pending = start_with(CLIENT_ID, 0, TokenEndpoint::new("http://127.0.0.1:9/")).unwrap();
        let cancel = pending.cancel_handle();
        let waiter = thread::spawn(move || pending.wait());
        thread::sleep(Duration::from_millis(100));
        cancel.cancel();
        assert_eq!(waiter.join().unwrap().unwrap_err(), LoginError::Aborted);
    }
}
