//! UPnP/SOAP over plain HTTP to a speaker's port 1400. Every call is logged
//! with the speaker, the action, the HTTP status and the duration (SPEC §8).

use std::error::Error as _;
use std::io;
use std::time::{Duration, Instant};

use tracing::{debug, info, warn};

use super::parse::{self, Reply};
use super::{SonosError, Speaker};

/// The UPnP services Tinydial uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    AvTransport,
    RenderingControl,
    GroupRenderingControl,
    ZoneGroupTopology,
    /// The speaker itself (`GetZoneInfo`: the TV input's sound, C9).
    DeviceProperties,
}

impl Service {
    fn name(self) -> &'static str {
        match self {
            Self::AvTransport => "AVTransport",
            Self::RenderingControl => "RenderingControl",
            Self::GroupRenderingControl => "GroupRenderingControl",
            Self::ZoneGroupTopology => "ZoneGroupTopology",
            Self::DeviceProperties => "DeviceProperties",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::AvTransport => "/MediaRenderer/AVTransport/Control",
            Self::RenderingControl => "/MediaRenderer/RenderingControl/Control",
            Self::GroupRenderingControl => "/MediaRenderer/GroupRenderingControl/Control",
            Self::ZoneGroupTopology => "/ZoneGroupTopology/Control",
            Self::DeviceProperties => "/DeviceProperties/Control",
        }
    }

    fn urn(self) -> String {
        format!("urn:schemas-upnp-org:service:{}:1", self.name())
    }

    /// Every action of the media renderer services takes `InstanceID` first.
    fn takes_instance_id(self) -> bool {
        !matches!(self, Self::ZoneGroupTopology | Self::DeviceProperties)
    }
}

/// The SOAP request body for `action` with its in arguments (values escaped).
pub fn envelope(service: Service, action: &str, args: &[(&str, &str)]) -> String {
    let mut body = String::new();
    if service.takes_instance_id() {
        body.push_str("<InstanceID>0</InstanceID>");
    }
    for (name, value) in args {
        body.push_str(&format!("<{name}>{}</{name}>", quick_xml::escape::escape(*value)));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
         <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
         <u:{action} xmlns:u=\"{urn}\">{body}</u:{action}></s:Body></s:Envelope>",
        urn = service.urn()
    )
}

/// The `SOAPACTION` header value.
pub fn soap_action(service: Service, action: &str) -> String {
    format!("\"{}#{action}\"", service.urn())
}

/// Blocking HTTP client shared by all calls. reqwest's blocking client runs
/// its own small runtime thread: never create or drop it inside an async
/// (tokio) context, where it panics.
pub struct Client {
    http: reqwest::blocking::Client,
}

impl Client {
    /// `timeout` covers the whole request, connection included (SPEC §2: 2 s).
    pub fn new(timeout: Duration) -> Result<Self, SonosError> {
        let http = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .connect_timeout(timeout)
            // A LAN connection costs ~1 ms; a pooled one that the speaker has
            // closed in the meantime would fail the next command.
            .pool_max_idle_per_host(0)
            // Speakers are on the LAN: never go through a proxy.
            .no_proxy()
            .build()
            .map_err(|e| SonosError::Init(e.to_string()))?;
        Ok(Self { http })
    }

    /// Sends `action` to `speaker` and returns its out arguments.
    pub fn call(
        &self,
        speaker: &Speaker,
        service: Service,
        action: &'static str,
        args: &[(&str, &str)],
    ) -> Result<Vec<(String, String)>, SonosError> {
        self.call_with(speaker, service, action, args, None, false)
    }

    /// Like [`Client::call`], for a speaker that may be gone (discovery): at
    /// most `timeout`, and a failure is only logged at debug level, as the
    /// discovery reports its own outcome.
    pub fn probe(
        &self,
        speaker: &Speaker,
        service: Service,
        action: &'static str,
        timeout: Duration,
    ) -> Result<Vec<(String, String)>, SonosError> {
        self.call_with(speaker, service, action, &[], Some(timeout), true)
    }

    fn call_with(
        &self,
        speaker: &Speaker,
        service: Service,
        action: &'static str,
        args: &[(&str, &str)],
        timeout: Option<Duration>,
        quiet: bool,
    ) -> Result<Vec<(String, String)>, SonosError> {
        let started = Instant::now();
        let result = self.send(speaker, service, action, args, timeout);
        let ms = started.elapsed().as_millis();
        let who = if speaker.room.is_empty() {
            speaker.host.clone()
        } else {
            format!("{} ({})", speaker.room, speaker.host)
        };
        match &result {
            // Reads come with every poll: keep them out of the default log.
            Ok((status, _)) if action.starts_with("Get") => {
                debug!("sonos {who} {action}: {status} in {ms} ms")
            }
            Ok((status, _)) => info!("sonos {who} {action}: {status} in {ms} ms"),
            Err(e) if quiet => debug!("sonos {who} {action}: {e} after {ms} ms"),
            Err(e) => warn!("sonos {who} {action}: {e} after {ms} ms"),
        }
        result.map(|(_, values)| values)
    }

    fn send(
        &self,
        speaker: &Speaker,
        service: Service,
        action: &'static str,
        args: &[(&str, &str)],
        timeout: Option<Duration>,
    ) -> Result<(u16, Vec<(String, String)>), SonosError> {
        let host = &speaker.host;
        let unreachable = |e: reqwest::Error| SonosError::Unreachable {
            host: host.clone(),
            action,
            host_unreachable: io_error_kind(&e) == Some(io::ErrorKind::HostUnreachable),
            detail: describe(&e),
        };
        let mut request = self
            .http
            .post(format!("http://{host}{}", service.path()))
            .header("Content-Type", "text/xml; charset=\"utf-8\"")
            .header("SOAPACTION", soap_action(service, action))
            .body(envelope(service, action, args));
        if let Some(timeout) = timeout {
            request = request.timeout(timeout);
        }
        let response = request.send().map_err(unreachable)?;
        let status = response.status().as_u16();
        let body = response.bytes().map_err(unreachable)?;
        let body = String::from_utf8_lossy(&body);
        let bad = |detail: String| SonosError::BadResponse {
            host: host.clone(),
            action,
            detail,
        };
        match parse::soap_reply(&body, action) {
            Ok(Reply::Values(values)) if (200..300).contains(&status) => Ok((status, values)),
            Ok(Reply::Values(_)) => Err(bad(format!("HTTP {status} without a fault"))),
            Ok(Reply::Fault { code, description }) => Err(SonosError::Upnp {
                host: host.clone(),
                action,
                status,
                code,
                description,
            }),
            Err(e) => Err(bad(format!("HTTP {status}, unreadable reply: {e}"))),
        }
    }
}

/// The I/O error behind a reqwest error, if any (e.g. `HostUnreachable`,
/// which is what macOS returns when the Local Network permission is missing).
fn io_error_kind(e: &reqwest::Error) -> Option<io::ErrorKind> {
    let mut source = e.source();
    while let Some(err) = source {
        if let Some(io) = err.downcast_ref::<io::Error>() {
            return Some(io.kind());
        }
        source = err.source();
    }
    None
}

/// The reqwest error with its causes, on one line.
fn describe(e: &reqwest::Error) -> String {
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
    use std::net::TcpListener;
    use std::thread;

    use super::super::fake::serve_once;
    use super::*;

    #[test]
    fn envelope_and_header() {
        let body = envelope(Service::AvTransport, "Seek", &[("Unit", "REL_TIME"), ("Target", "0:00:00")]);
        assert!(body.contains(
            "<u:Seek xmlns:u=\"urn:schemas-upnp-org:service:AVTransport:1\">\
             <InstanceID>0</InstanceID><Unit>REL_TIME</Unit><Target>0:00:00</Target></u:Seek>"
        ));
        let topology = envelope(Service::ZoneGroupTopology, "GetZoneGroupState", &[]);
        assert!(topology.contains("<u:GetZoneGroupState xmlns:u=\"urn:schemas-upnp-org:service:ZoneGroupTopology:1\"></u:GetZoneGroupState>"));
        let zone = envelope(Service::DeviceProperties, "GetZoneInfo", &[]);
        assert!(zone.contains("<u:GetZoneInfo xmlns:u=\"urn:schemas-upnp-org:service:DeviceProperties:1\"></u:GetZoneInfo>"));
        assert_eq!(Service::DeviceProperties.path(), "/DeviceProperties/Control");
        let escaped = envelope(Service::RenderingControl, "X", &[("A", "<&>")]);
        assert!(escaped.contains("<A>&lt;&amp;&gt;</A>"));
        assert_eq!(
            soap_action(Service::GroupRenderingControl, "SetRelativeGroupVolume"),
            "\"urn:schemas-upnp-org:service:GroupRenderingControl:1#SetRelativeGroupVolume\""
        );
    }

    fn speaker(host: String) -> Speaker {
        Speaker {
            uuid: "RINCON_TEST".into(),
            room: "Test".into(),
            host,
        }
    }

    #[test]
    fn call_returns_values() {
        let host = serve_once("200 OK", include_str!("fixtures/set_relative_group_volume.xml"));
        let client = Client::new(Duration::from_secs(2)).unwrap();
        let values = client
            .call(&speaker(host), Service::GroupRenderingControl, "SetRelativeGroupVolume", &[("Adjustment", "5")])
            .unwrap();
        assert_eq!(parse::value(&values, "NewVolume"), Some("24"));
    }

    #[test]
    fn call_reports_upnp_faults() {
        let host = serve_once(
            "500 Internal Server Error",
            include_str!("fixtures/fault_701_not_coordinator.xml"),
        );
        let client = Client::new(Duration::from_secs(2)).unwrap();
        let err = client
            .call(&speaker(host), Service::AvTransport, "Play", &[("Speed", "1")])
            .unwrap_err();
        assert!(matches!(err, SonosError::Upnp { code: Some(701), status: 500, .. }), "{err:?}");
        assert_eq!(err.user_message(), "Action impossible sur cette enceinte");
        assert!(err.to_string().contains("701"), "{err}");
    }

    #[test]
    fn call_reports_unreadable_replies() {
        let host = serve_once("404 Not Found", "<html>nope</html>");
        let client = Client::new(Duration::from_secs(2)).unwrap();
        let err = client.call(&speaker(host), Service::AvTransport, "Next", &[]).unwrap_err();
        assert!(matches!(err, SonosError::BadResponse { .. }), "{err:?}");
        assert_eq!(err.user_message(), "Action impossible sur cette enceinte");
    }

    #[test]
    fn call_times_out() {
        // Accepts the connection but never answers.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let keep = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            thread::sleep(Duration::from_millis(600));
            drop(stream);
        });
        let client = Client::new(Duration::from_millis(200)).unwrap();
        let started = Instant::now();
        let err = client.call(&speaker(host), Service::AvTransport, "Next", &[]).unwrap_err();
        assert!(started.elapsed() < Duration::from_millis(550));
        assert!(matches!(err, SonosError::Unreachable { .. }), "{err:?}");
        assert!(err.to_string().contains("timeout"), "{err}");
        assert_eq!(err.user_message(), "Sonos injoignable");
        keep.join().unwrap();
    }

    #[test]
    fn probe_has_its_own_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let keep = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            thread::sleep(Duration::from_millis(600));
            drop(stream);
        });
        let client = Client::new(Duration::from_secs(2)).unwrap();
        let started = Instant::now();
        let err = client
            .probe(&speaker(host), Service::ZoneGroupTopology, "GetZoneGroupState", Duration::from_millis(150))
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_millis(550), "{:?}", started.elapsed());
        assert!(matches!(err, SonosError::Unreachable { .. }), "{err:?}");
        keep.join().unwrap();
    }

    #[test]
    fn call_reports_refused_connections() {
        // Bind then drop, so nothing listens on that port.
        let host = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        let client = Client::new(Duration::from_secs(2)).unwrap();
        let err = client.call(&speaker(host), Service::AvTransport, "Next", &[]).unwrap_err();
        assert!(
            matches!(err, SonosError::Unreachable { host_unreachable: false, .. }),
            "{err:?}"
        );
    }
}
