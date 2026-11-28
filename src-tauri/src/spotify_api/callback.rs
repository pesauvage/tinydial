//! The OAuth callback server (SPEC §3, step 4): bound to `127.0.0.1` only,
//! it waits for the single `GET /callback` that carries the right `state`,
//! then closes its socket. It stops after 5 min or when cancelled.
//!
//! One connection at a time on the calling thread: a browser sends one
//! request here, and a stray connection costs at most [`READ_TIMEOUT`].

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tracing::{debug, warn};

/// How often the accept loop checks for cancellation and the deadline.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Time allowed to receive a request's headers once connected.
const READ_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_REQUEST_HEAD: usize = 16 * 1024;
/// How long [`LoginCancel::cancel`] waits for the socket to close.
const CANCEL_WAIT: Duration = Duration::from_secs(1);

/// What the browser brought back on `/callback` with the right state.
#[derive(PartialEq, Eq)]
pub enum Callback {
    Code(String),
    /// `?error=access_denied`: the user clicked Cancel on Spotify's page.
    Denied,
    /// Any other `?error=`, sanitized for the log.
    Error(String),
}

/// Never shows the code.
impl std::fmt::Debug for Callback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Code(_) => f.write_str("Code(<redacted>)"),
            Self::Denied => f.write_str("Denied"),
            Self::Error(code) => write!(f, "Error({code})"),
        }
    }
}

/// What to do with one HTTP request.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Not `GET /callback`: 404, keep waiting.
    NotFound,
    /// `/callback` with a missing or wrong state, or without code nor error:
    /// 400, keep waiting (it may be a stale tab from an earlier attempt).
    BadRequest,
    /// The one callback: stop listening.
    Accept(Callback),
}

/// Judges a request from its head (request line and headers).
pub fn judge(head: &str, expected_state: &str) -> Verdict {
    let mut parts = head.lines().next().unwrap_or("").split(' ');
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Verdict::BadRequest;
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if method != "GET" || path != "/callback" {
        return Verdict::NotFound;
    }
    let mut state = None;
    let mut code = None;
    let mut error = None;
    for (key, value) in form_urlencoded::parse(query.as_bytes()) {
        let slot = match key.as_ref() {
            "state" => &mut state,
            "code" => &mut code,
            "error" => &mut error,
            _ => continue,
        };
        // A repeated parameter is ambiguous: refuse the request.
        if slot.replace(value.into_owned()).is_some() {
            return Verdict::BadRequest;
        }
    }
    if !state.is_some_and(|s| constant_time_eq(s.as_bytes(), expected_state.as_bytes())) {
        return Verdict::BadRequest;
    }
    match (error, code) {
        (Some(e), _) if e == "access_denied" => Verdict::Accept(Callback::Denied),
        (Some(e), _) => Verdict::Accept(Callback::Error(sanitize(&e))),
        (None, Some(code)) if !code.is_empty() => Verdict::Accept(Callback::Code(code)),
        (None, _) => Verdict::BadRequest,
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// An error code from the URL, safe for the log: at most 64 characters among
/// `[A-Za-z0-9_.-]`.
fn sanitize(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric() || "_.-".contains(*c))
        .take(64)
        .collect()
}

/// A page for the browser tab.
pub struct Page {
    pub status: u16,
    pub message: &'static str,
}

pub const PAGE_CONNECTED: Page = Page { status: 200, message: "Connecté, vous pouvez fermer cet onglet." };
pub const PAGE_DENIED: Page = Page { status: 200, message: "Connexion annulée." };
pub const PAGE_FAILED: Page = Page {
    status: 200,
    message: "Échec de la connexion à Spotify. Réessayez depuis les Réglages de SCVC.",
};
const PAGE_BAD_REQUEST: Page = Page { status: 400, message: "Requête invalide." };
const PAGE_NOT_FOUND: Page = Page { status: 404, message: "Page introuvable." };

/// The full HTTP response for `page`: minimal French HTML, never cached.
pub fn response(page: &Page) -> String {
    let reason = match page.status {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    };
    let body = format!(
        "<!doctype html><html lang=\"fr\"><head><meta charset=\"utf-8\"><title>SCVC</title></head>\
         <body style=\"font-family:-apple-system,system-ui,sans-serif;text-align:center;margin-top:20vh\">\
         <p>{}</p></body></html>",
        page.message
    );
    format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        page.status,
        body.len()
    )
}

/// Writes `page` and closes the connection. The browser may be gone already.
pub fn respond(mut stream: TcpStream, page: &Page) {
    if let Err(e) = stream.write_all(response(page).as_bytes()).and_then(|()| stream.flush()) {
        debug!("callback page not delivered: {e}");
    }
}

/// Stops a pending login from another thread: Settings closing, or a new
/// click on « Se connecter » (SPEC §3).
#[derive(Clone)]
pub struct LoginCancel(Arc<CancelInner>);

struct CancelInner {
    cancelled: AtomicBool,
    /// True while the callback socket is open.
    listening: Mutex<bool>,
    closed: Condvar,
}

impl LoginCancel {
    pub(super) fn new() -> Self {
        Self(Arc::new(CancelInner {
            cancelled: AtomicBool::new(false),
            listening: Mutex::new(false),
            closed: Condvar::new(),
        }))
    }

    /// Asks the login to stop, and waits (up to 1 s) until the callback port
    /// is free, so that a new login can bind it right away. A code exchange
    /// already sent finishes on its own and is then discarded.
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        let listening = self.0.listening.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self
            .0
            .closed
            .wait_timeout_while(listening, CANCEL_WAIT, |listening| *listening);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    fn set_listening(&self, value: bool) {
        *self.0.listening.lock().unwrap_or_else(PoisonError::into_inner) = value;
        if !value {
            self.0.closed.notify_all();
        }
    }
}

/// Why the server stopped without a callback.
#[derive(Debug, PartialEq, Eq)]
pub enum WaitError {
    TimedOut,
    Cancelled,
    Io(io::ErrorKind, String),
}

/// The bound callback socket.
pub struct CallbackServer {
    // Fields drop in order: the socket closes before the guard reports it.
    listener: TcpListener,
    guard: ListeningGuard,
    port: u16,
}

/// Marks the login as listening while alive, and wakes [`LoginCancel::cancel`]
/// when dropped.
struct ListeningGuard(LoginCancel);

impl Drop for ListeningGuard {
    fn drop(&mut self) {
        self.0.set_listening(false);
    }
}

impl CallbackServer {
    /// Binds `127.0.0.1:port`. `AddrInUse` means another app holds the port.
    pub fn bind(port: u16, cancel: LoginCancel) -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        cancel.set_listening(true);
        Ok(Self {
            listener,
            guard: ListeningGuard(cancel),
            port,
        })
    }

    /// The bound port (the one asked for, unless it was 0).
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Serves requests until the callback arrives, `timeout` elapses or the
    /// login is cancelled. Returns the callback with its open connection, to
    /// answer once the outcome is known; the socket is closed by then.
    pub fn wait(self, state: &str, timeout: Duration) -> Result<(Callback, TcpStream), WaitError> {
        let deadline = Instant::now() + timeout;
        // Dropped however this returns: closes the socket and wakes `cancel()`.
        let server = self;
        loop {
            if server.guard.0.is_cancelled() {
                return Err(WaitError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(WaitError::TimedOut);
            }
            let stream = match server.listener.accept() {
                Ok((stream, peer)) if peer.ip().is_loopback() => stream,
                Ok((_, peer)) => {
                    warn!("callback connection from {peer} refused");
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(POLL_INTERVAL);
                    continue;
                }
                // A client that gave up before being accepted.
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset
                    ) =>
                {
                    continue
                }
                Err(e) => return Err(WaitError::Io(e.kind(), e.to_string())),
            };
            match handle(stream, state) {
                Some(found) => return Ok(found),
                None => continue,
            }
        }
    }
}

/// Reads one request and answers it, except the callback, whose connection
/// is handed back unanswered.
fn handle(mut stream: TcpStream, state: &str) -> Option<(Callback, TcpStream)> {
    let head = match read_head(&mut stream) {
        Ok(head) => head,
        Err(e) => {
            debug!("callback connection dropped: {e}");
            return None;
        }
    };
    match judge(&head, state) {
        Verdict::Accept(callback) => Some((callback, stream)),
        Verdict::BadRequest => {
            warn!("callback request refused (400): wrong or missing state");
            respond(stream, &PAGE_BAD_REQUEST);
            None
        }
        Verdict::NotFound => {
            debug!("callback server: 404");
            respond(stream, &PAGE_NOT_FOUND);
            None
        }
    }
}

/// The request line and headers, up to the blank line.
fn read_head(stream: &mut TcpStream) -> io::Result<String> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(READ_TIMEOUT))?;
    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.extend_from_slice(&buf[..n]);
        if head.len() > MAX_REQUEST_HEAD {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "request head too large"));
        }
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    const STATE: &str = "s7aTe_-x";

    fn get(target: &str) -> String {
        format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:8765\r\n\r\n")
    }

    #[test]
    fn good_state_with_code_is_accepted() {
        assert_eq!(
            judge(&get("/callback?code=AQB-x_y&state=s7aTe_-x"), STATE),
            Verdict::Accept(Callback::Code("AQB-x_y".into()))
        );
        // Percent-encoded values are decoded before comparison.
        assert_eq!(
            judge(&get("/callback?state=s7aTe%5F-x&code=a%2Bb"), STATE),
            Verdict::Accept(Callback::Code("a+b".into()))
        );
    }

    #[test]
    fn wrong_or_missing_state_is_a_400() {
        for target in [
            "/callback?code=abc&state=other",
            "/callback?code=abc&state=s7aTe_-",
            "/callback?code=abc&state=s7aTe_-xx",
            "/callback?code=abc",
            "/callback?code=abc&state=",
            "/callback?error=access_denied&state=other",
            "/callback?error=access_denied",
            // Repeated parameters.
            "/callback?code=abc&state=other&state=s7aTe_-x",
            "/callback?code=abc&state=s7aTe_-x&state=s7aTe_-x",
            "/callback?code=a&code=b&state=s7aTe_-x",
            // Right state, but neither code nor error.
            "/callback?state=s7aTe_-x",
            "/callback?code=&state=s7aTe_-x",
        ] {
            assert_eq!(judge(&get(target), STATE), Verdict::BadRequest, "{target}");
        }
        assert_eq!(judge("", STATE), Verdict::BadRequest);
        assert_eq!(judge("GET\r\n\r\n", STATE), Verdict::BadRequest);
    }

    #[test]
    fn access_denied_and_other_errors() {
        assert_eq!(
            judge(&get("/callback?error=access_denied&state=s7aTe_-x"), STATE),
            Verdict::Accept(Callback::Denied)
        );
        // An error wins over a code.
        assert_eq!(
            judge(&get("/callback?error=access_denied&code=abc&state=s7aTe_-x"), STATE),
            Verdict::Accept(Callback::Denied)
        );
        assert_eq!(
            judge(&get("/callback?error=server_error%0Ainjected%3Cb%3E&state=s7aTe_-x"), STATE),
            Verdict::Accept(Callback::Error("server_errorinjectedb".into()))
        );
    }

    #[test]
    fn other_paths_and_methods_are_404() {
        for head in [
            get("/"),
            get("/favicon.ico"),
            get("/callback/x?code=abc&state=s7aTe_-x"),
            get("/CALLBACK?code=abc&state=s7aTe_-x"),
            "POST /callback?code=abc&state=s7aTe_-x HTTP/1.1\r\n\r\n".to_owned(),
            "HEAD /callback?code=abc&state=s7aTe_-x HTTP/1.1\r\n\r\n".to_owned(),
        ] {
            assert_eq!(judge(&head, STATE), Verdict::NotFound, "{head}");
        }
    }

    #[test]
    fn response_is_minimal_french_html() {
        let text = response(&PAGE_CONNECTED);
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"), "{text}");
        assert!(text.contains("Content-Type: text/html; charset=utf-8\r\n"));
        assert!(text.contains("Cache-Control: no-store\r\n"));
        assert!(text.contains("<p>Connecté, vous pouvez fermer cet onglet.</p>"));
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.contains(&format!("Content-Length: {}\r\n", body.len())));
        assert!(response(&PAGE_BAD_REQUEST).starts_with("HTTP/1.1 400 Bad Request\r\n"));
        assert!(response(&PAGE_NOT_FOUND).starts_with("HTTP/1.1 404 Not Found\r\n"));
    }

    /// Sends a raw request and returns the whole reply.
    fn send(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    #[test]
    fn server_answers_strays_then_hands_back_the_callback_and_closes() {
        let cancel = LoginCancel::new();
        let server = CallbackServer::bind(0, cancel.clone()).unwrap();
        let port = server.port();
        let waiter = thread::spawn(move || server.wait(STATE, Duration::from_secs(10)));

        // A connection that sends nothing, then closes.
        drop(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap());
        assert!(send(port, &get("/favicon.ico")).starts_with("HTTP/1.1 404"));
        let reply = send(port, &get("/callback?code=abc&state=wrong"));
        assert!(reply.starts_with("HTTP/1.1 400") && reply.contains("Requête invalide"), "{reply}");

        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        client.write_all(get("/callback?code=the-code&state=s7aTe_-x").as_bytes()).unwrap();
        let (callback, stream) = waiter.join().unwrap().unwrap();
        assert_eq!(callback, Callback::Code("the-code".into()));

        // A second request finds the socket closed.
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
        assert!(!*cancel.0.listening.lock().unwrap());

        // The callback is answered once the outcome is known.
        respond(stream, &PAGE_CONNECTED);
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        assert!(reply.contains("Connecté, vous pouvez fermer cet onglet."), "{reply}");
    }

    #[test]
    fn server_times_out() {
        let server = CallbackServer::bind(0, LoginCancel::new()).unwrap();
        let started = Instant::now();
        assert_eq!(server.wait(STATE, Duration::from_millis(150)).unwrap_err(), WaitError::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn cancel_frees_the_port_before_returning() {
        let cancel = LoginCancel::new();
        let server = CallbackServer::bind(0, cancel.clone()).unwrap();
        let port = server.port();
        let waiter = thread::spawn(move || server.wait(STATE, Duration::from_secs(60)));
        thread::sleep(Duration::from_millis(100));

        let started = Instant::now();
        cancel.cancel();
        assert!(started.elapsed() < CANCEL_WAIT, "{:?}", started.elapsed());
        // Free at once for a new login.
        let again = CallbackServer::bind(port, LoginCancel::new()).unwrap();
        assert_eq!(again.port(), port);
        assert_eq!(waiter.join().unwrap().unwrap_err(), WaitError::Cancelled);
    }

    #[test]
    fn busy_port_is_addr_in_use() {
        let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        let err = CallbackServer::bind(port, LoginCancel::new()).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
    }
}
