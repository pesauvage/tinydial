//! A fake speaker for unit tests: a one-shot HTTP server on loopback.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

/// Accepts one connection, reads the request, answers with `status` and
/// `body`, and returns the `ip:port` to call.
pub fn serve_once(status: &'static str, body: &'static str) -> String {
    serve_sequence(vec![(status, body)])
}

/// The same for several calls in turn: one connection per reply (each
/// reply closes its connection).
pub fn serve_sequence(replies: Vec<(&'static str, &'static str)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = listener.local_addr().unwrap().to_string();
    thread::spawn(move || {
        for (status, body) in replies {
            let (stream, _) = listener.accept().unwrap();
            answer(stream, status, body);
        }
    });
    host
}

fn answer(mut stream: std::net::TcpStream, status: &str, body: &str) {
    let mut request = Vec::new();
    let mut buf = [0u8; 4096];
    // Read the headers, then the body announced by Content-Length.
    loop {
        let n = stream.read(&mut buf).unwrap();
        request.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&request);
        if let Some(end) = text.find("\r\n\r\n") {
            let length = text[..end]
                .lines()
                .find_map(|l| {
                    let l = l.to_ascii_lowercase();
                    l.strip_prefix("content-length:").map(|v| v.trim().to_owned())
                })
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0);
            if request.len() >= end + 4 + length {
                break;
            }
        }
        if n == 0 {
            break;
        }
    }
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(reply.as_bytes()).unwrap();
}
