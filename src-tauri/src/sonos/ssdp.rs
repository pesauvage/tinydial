//! SSDP search for Sonos speakers (`urn:schemas-upnp-org:device:ZonePlayer:1`)
//! with a standard `UdpSocket`.
//!
//! One answer is enough: `GetZoneGroupState` on any speaker lists the whole
//! household. So the search stops shortly after the first Sonos answer.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use super::parse::host_from_location;

const MULTICAST: (Ipv4Addr, u16) = (Ipv4Addr::new(239, 255, 255, 250), 1900);
const SEARCH_TARGET: &str = "urn:schemas-upnp-org:device:ZonePlayer:1";
/// The request is sent again at these delays while nothing has answered:
/// multicast over Wi-Fi gets lost (seen on the real speakers: one of two
/// answered a single request).
const RESENDS: [Duration; 2] = [Duration::from_millis(300), Duration::from_millis(700)];
/// Room for any SSDP answer: Windows fails a read into a smaller buffer
/// (`WSAEMSGSIZE`) where macOS cuts the datagram.
const BUFFER: usize = 8192;
/// Windows' `WSAEMSGSIZE`.
const WSAEMSGSIZE: i32 = 10040;

/// One Sonos answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// `ip:port` of the speaker's UPnP server, from `LOCATION`.
    pub host: String,
    /// `RINCON_…` from `USN`.
    pub uuid: Option<String>,
    /// Sonos household (`X-RINCON-HOUSEHOLD`).
    pub household: Option<String>,
    /// Time from the first request to this answer.
    pub after: Duration,
}

fn request() -> String {
    format!(
        "M-SEARCH * HTTP/1.1\r\n\
         HOST: 239.255.255.250:1900\r\n\
         MAN: \"ssdp:discover\"\r\n\
         MX: 1\r\n\
         ST: {SEARCH_TARGET}\r\n\r\n"
    )
}

/// Parses a datagram; `None` unless it is a Sonos ZonePlayer answer (other
/// UPnP devices, such as a Hue bridge, answer every search).
pub fn parse_answer(data: &[u8], from: SocketAddr, after: Duration) -> Option<Answer> {
    let text = std::str::from_utf8(data).ok()?;
    let mut lines = text.lines();
    if !lines.next()?.trim().starts_with("HTTP/1.1 200") {
        return None;
    }
    let (mut st, mut location, mut usn, mut household) = (None, None, None, None);
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_uppercase().as_str() {
            "ST" => st = Some(value),
            "LOCATION" => location = Some(value),
            "USN" => usn = Some(value),
            "X-RINCON-HOUSEHOLD" => household = Some(value.to_owned()),
            _ => {}
        }
    }
    if st? != SEARCH_TARGET {
        return None;
    }
    let host = location
        .and_then(host_from_location)
        .unwrap_or_else(|| format!("{}:{}", from.ip(), super::DEFAULT_PORT));
    let uuid = usn
        .and_then(|u| u.strip_prefix("uuid:"))
        .map(|u| u.split("::").next().unwrap_or(u).to_owned());
    Some(Answer {
        host,
        uuid,
        household,
        after,
    })
}

/// Searches for at most `timeout`, and stops `grace` after the first answer.
/// An error means the request could not be sent at all: on macOS,
/// `HostUnreachable` (`EHOSTUNREACH`) there means the Local Network
/// permission is missing (SPEC §9, step 0).
///
/// Windows: its firewall lets unicast answers to a multicast request in for
/// 3 s by default, and the speakers answer within 1 s: no firewall rule is
/// needed (C3, decided 30/11/2026; to check on a PC).
pub fn search(timeout: Duration, grace: Duration) -> io::Result<Vec<Answer>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_multicast_ttl_v4(2)?;
    let request = request();
    let started = Instant::now();
    socket.send_to(request.as_bytes(), MULTICAST)?;
    let mut resends = RESENDS.iter().peekable();
    let mut deadline = started + timeout;
    let mut answers: Vec<Answer> = Vec::new();
    let mut buf = vec![0u8; BUFFER];
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        if answers.is_empty() {
            if let Some(&&at) = resends.peek() {
                if now >= started + at {
                    resends.next();
                    // Losing a resend is not worth failing the search.
                    let _ = socket.send_to(request.as_bytes(), MULTICAST);
                    continue;
                }
            }
        }
        let mut wait = deadline - now;
        if answers.is_empty() {
            if let Some(&&at) = resends.peek() {
                wait = wait.min((started + at).saturating_duration_since(now));
            }
        }
        socket.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
        match socket.recv_from(&mut buf) {
            Ok((n, from)) => {
                let Some(answer) = parse_answer(&buf[..n], from, started.elapsed()) else {
                    continue;
                };
                if answers.iter().all(|a| a.host != answer.host) {
                    if answers.is_empty() {
                        deadline = deadline.min(Instant::now() + grace);
                    }
                    answers.push(answer);
                }
            }
            Err(e) if is_harmless(&e) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(answers)
}

/// Read errors that end neither the search nor the discovery: the wait
/// is over; Windows reports an ICMP « port unreachable » from an earlier
/// send as `ConnectionReset` on the next read, and a datagram too big for
/// the buffer as `WSAEMSGSIZE`.
fn is_harmless(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::ConnectionReset)
        || (cfg!(windows) && e.raw_os_error() == Some(WSAEMSGSIZE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harmless_read_errors() {
        for kind in [io::ErrorKind::WouldBlock, io::ErrorKind::TimedOut, io::ErrorKind::ConnectionReset] {
            assert!(is_harmless(&io::Error::from(kind)), "{kind:?}");
        }
        assert!(!is_harmless(&io::Error::from(io::ErrorKind::HostUnreachable)));
        assert_eq!(is_harmless(&io::Error::from_raw_os_error(WSAEMSGSIZE)), cfg!(windows));
    }

    fn from() -> SocketAddr {
        "192.168.1.200:1900".parse().unwrap()
    }

    #[test]
    fn request_format() {
        let request = request();
        assert!(request.starts_with("M-SEARCH * HTTP/1.1\r\n"));
        assert!(request.contains("\r\nST: urn:schemas-upnp-org:device:ZonePlayer:1\r\n"));
        assert!(request.ends_with("\r\n\r\n"));
    }

    #[test]
    fn sonos_answer() {
        let data = include_bytes!("fixtures/ssdp_sonos.txt");
        let answer = parse_answer(data, from(), Duration::from_millis(578)).unwrap();
        assert_eq!(answer.host, "192.168.1.200:1400");
        assert_eq!(answer.uuid.as_deref(), Some("RINCON_000E58A0000101400"));
        assert_eq!(answer.household.as_deref(), Some("Sonos_HouseholdId0000000000000"));
        assert_eq!(answer.after, Duration::from_millis(578));
    }

    #[test]
    fn other_devices_are_ignored() {
        let hue = include_bytes!("fixtures/ssdp_hue.txt");
        assert_eq!(parse_answer(hue, from(), Duration::ZERO), None);
        assert_eq!(parse_answer(b"NOTIFY * HTTP/1.1\r\n\r\n", from(), Duration::ZERO), None);
        assert_eq!(parse_answer(b"\xff\xfe", from(), Duration::ZERO), None);
    }

    #[test]
    fn answer_without_location_uses_the_sender() {
        let data = b"HTTP/1.1 200 OK\nst: urn:schemas-upnp-org:device:ZonePlayer:1\nusn: uuid:RINCON_X\n\n";
        let answer = parse_answer(data, from(), Duration::ZERO).unwrap();
        assert_eq!(answer.host, "192.168.1.200:1400");
        assert_eq!(answer.uuid.as_deref(), Some("RINCON_X"));
        assert_eq!(answer.household, None);
    }
}
