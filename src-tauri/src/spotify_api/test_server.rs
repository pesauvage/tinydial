//! A fake Spotify token endpoint on `127.0.0.1` for unit tests.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use super::TokenEndpoint;

type Form = HashMap<String, String>;

/// Answers each `POST` with the next scripted reply (the last one repeats),
/// after `delay`, and records the form it received.
pub struct FakeAccounts {
    url: String,
    requests: Arc<Mutex<Vec<Form>>>,
}

impl FakeAccounts {
    pub fn start(replies: Vec<(u16, &'static str)>) -> Self {
        Self::start_with_delay(replies, Duration::ZERO)
    }

    pub fn start_with_delay(replies: Vec<(u16, &'static str)>, delay: Duration) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://{}/api/token", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { continue };
                let Some(form) = read_form(&mut stream) else { continue };
                recorded.lock().unwrap().push(form);
                thread::sleep(delay);
                let (status, body) = replies.get(n.min(replies.len().saturating_sub(1))).copied().unwrap_or((500, ""));
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        Self { url, requests }
    }

    pub fn endpoint(&self) -> TokenEndpoint {
        TokenEndpoint::new(self.url.clone())
    }

    pub fn requests(&self) -> Vec<Form> {
        self.requests.lock().unwrap().clone()
    }

    pub fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

/// The URL of a port where nothing listens.
pub fn closed_url() -> String {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/api/token", listener.local_addr().unwrap());
    drop(listener);
    url
}

/// Reads the headers, then the body announced by Content-Length, and parses
/// it as a form.
fn read_form(stream: &mut TcpStream) -> Option<Form> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut request = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        request.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&request).into_owned();
        let Some(end) = text.find("\r\n\r\n") else { continue };
        let length = text[..end]
            .lines()
            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().to_owned()))
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        if request.len() >= end + 4 + length {
            let body = &request[end + 4..end + 4 + length];
            return Some(form_urlencoded::parse(body).into_owned().collect());
        }
    }
}
