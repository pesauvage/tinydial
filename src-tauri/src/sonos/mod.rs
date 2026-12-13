//! Sonos backend (SPEC §4 *Sonos*): SSDP discovery, group topology, state,
//! and the group commands, always sent to the group's coordinator over
//! UPnP/SOAP on port 1400. No third-party Sonos crate.
//!
//! The API is blocking on purpose. All commands go through one serialized
//! queue on a worker thread (SPEC §4 *File de commandes*), next to the local
//! Spotify app backend whose AppleScript calls block anyway; LAN calls take
//! 10–60 ms with a 2 s timeout. A blocking client keeps this module free of
//! any runtime and lets the dev CLI run it without Tauri. The one constraint:
//! create, use and drop [`Sonos`] outside any async (tokio) context.

pub mod cli;
mod parse;
mod soap;
mod ssdp;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tracing::{debug, info};

use crate::messages::Text;
use parse::value;
use soap::Service;

/// Port of the speakers' UPnP server.
pub const DEFAULT_PORT: u16 = 1400;
/// Per request, connection included (SPEC §2).
const HTTP_TIMEOUT: Duration = Duration::from_secs(2);
/// Upper bound of an SSDP search. Speakers answer within MX = 1 s.
const SSDP_TIMEOUT: Duration = Duration::from_millis(1500);
/// How long to keep listening after the first answer: one speaker is enough
/// to read the whole topology.
const SSDP_GRACE: Duration = Duration::from_millis(200);
/// `GetZoneGroupState` on a known speaker during a discovery: it may be gone
/// (another network, unplugged), and an answer takes 15–40 ms on the LAN
/// (300 ms at most seen). SSDP answers and `sonos_hosts` get the full 2 s.
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);
/// Above this position, Previous restarts the track (SPEC §4).
const RESTART_THRESHOLD: Duration = Duration::from_secs(3);

/// One speaker (a room), as listed by the topology.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speaker {
    /// `RINCON_…` identifier.
    pub uuid: String,
    /// Room name, as in the Sonos app (« Arc Ultra »).
    pub room: String,
    /// `ip:port` of its UPnP server.
    pub host: String,
}

/// A group of speakers playing together; a lone speaker is a group of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// Sonos group ID (`RINCON_…:N`), stable while the group exists.
    pub id: String,
    /// Receives every command: sent to another member, they fail with UPnP
    /// error 701.
    pub coordinator: Speaker,
    /// Visible members, coordinator included, sorted by room name.
    pub members: Vec<Speaker>,
}

impl Group {
    /// The rooms of the group, e.g. « Arc Ultra + One » (SPEC §4).
    pub fn name(&self) -> String {
        let mut rooms: Vec<&str> = self.members.iter().map(|m| m.room.as_str()).collect();
        if rooms.is_empty() {
            rooms.push(&self.coordinator.room);
        }
        rooms.sort_by_key(|r| r.to_lowercase());
        rooms.dedup();
        rooms.join(" + ")
    }
}

/// `CurrentTransportState` of a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportState {
    Playing,
    Transitioning,
    Paused,
    Stopped,
    NoMedia,
    Other(String),
}

impl TransportState {
    /// « En lecture » for the choice of the target (SPEC §1).
    pub fn is_playing(&self) -> bool {
        matches!(self, Self::Playing | Self::Transitioning)
    }
}

/// `HTAudioIn` codes of a TV input without sound (C9). Not documented by
/// Sonos: 0 and 21 (no input) and 22 (silence) were observed by users of
/// the Sonos community (2016); 33554494 by the Arc Ultra of the user, on
/// eARC, TV off (13/12/2026; 33554490 with the TV on and sound). Any other
/// code counts as sound: an unknown code never takes the target from a TV
/// that plays.
pub const SILENT_TV_INPUT: [u32; 4] = [0, 21, 22, 33_554_494];

/// What the group plays, from the `CurrentURI` of `GetMediaInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Nothing loaded.
    None,
    /// The Sonos queue (`x-rincon-queue:`), filled from the Sonos app.
    Queue,
    /// Playback driven by another app (`x-sonos-vli:`): `"spotify"` for
    /// Spotify Connect, `"airplay"`…
    App(String),
    /// TV / HDMI input of a home-theatre speaker (`x-sonos-htastream:`).
    Tv,
    /// Analog line-in (`x-rincon-stream:`).
    LineIn,
    /// The speaker follows another one (`x-rincon:<coordinator uuid>`).
    GroupMember(String),
    /// Anything else: radio, a streaming service started from the Sonos app…
    Stream,
}

impl Source {
    /// Play/Pause, Next and Previous make no sense on a TV or line-in input.
    pub fn supports_transport(&self) -> bool {
        !matches!(self, Self::Tv | Self::LineIn)
    }

    /// Whether Play has something to resume (SPEC §1, rule 7): not when
    /// nothing is loaded, nor on the TV or line-in input, which only relay
    /// what is plugged into them.
    pub fn can_resume(&self) -> bool {
        !matches!(self, Self::None | Self::Tv | Self::LineIn)
    }

    pub fn is_spotify_connect(&self) -> bool {
        matches!(self, Self::App(app) if app == "spotify")
    }
}

/// Current track, from the DIDL metadata of `GetPositionInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub title: String,
    pub artist: Option<String>,
    /// The item's Spotify URI (`spotify:track:…`), from its `res`
    /// (`x-sonos-spotify:spotify:track:…?sid=…`): given for Spotify Connect,
    /// paused included, and for Spotify items of the queue.
    pub uri: Option<String>,
}

impl fmt::Display for Track {
    /// « Titre – Artiste ».
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.artist {
            Some(artist) => write!(f, "{} – {artist}", self.title),
            None => f.write_str(&self.title),
        }
    }
}

/// A fresh read of a group's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupStatus {
    pub transport: TransportState,
    pub source: Source,
    /// `None` when the source gives no metadata (e.g. paused Spotify Connect).
    pub track: Option<Track>,
    /// Position in the track, `None` when the source does not report it.
    pub position: Option<Duration>,
    /// Group volume, 0–100.
    pub volume: u8,
}

/// The command [`Sonos::play_pause`] sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayPause {
    Play,
    Pause,
}

/// What [`Sonos::previous`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Previous {
    /// `Seek` to 0:00:00 (« ⏮ Début du morceau »).
    Restart,
    /// `Previous`: the previous track.
    PreviousTrack,
}

/// The 3 s rule of Previous (SPEC §4): restart the track past 3 s, otherwise
/// go to the previous one. An unknown position goes to the previous track.
pub fn previous_action(position: Option<Duration>) -> Previous {
    match position {
        Some(p) if p > RESTART_THRESHOLD => Previous::Restart,
        _ => Previous::PreviousTrack,
    }
}

/// The repeat half of a group's play mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    Off,
    /// The whole queue (playlist, album).
    All,
    /// The current track.
    One,
}

/// A group's `PlayMode` (`GetTransportSettings`): shuffle and repeat live in
/// one value (SPEC §4 *Couper le son, lecture aléatoire et répétition*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayMode {
    pub shuffle: bool,
    pub repeat: Repeat,
}

impl PlayMode {
    /// `NORMAL`, `REPEAT_ALL`, `REPEAT_ONE`, `SHUFFLE_NOREPEAT`, `SHUFFLE`
    /// (shuffle and repeat all), `SHUFFLE_REPEAT_ONE`.
    pub fn from_upnp(text: &str) -> Option<Self> {
        let (shuffle, repeat) = match text.trim() {
            "NORMAL" => (false, Repeat::Off),
            "REPEAT_ALL" => (false, Repeat::All),
            "REPEAT_ONE" => (false, Repeat::One),
            "SHUFFLE_NOREPEAT" => (true, Repeat::Off),
            "SHUFFLE" => (true, Repeat::All),
            "SHUFFLE_REPEAT_ONE" => (true, Repeat::One),
            _ => return None,
        };
        Some(Self { shuffle, repeat })
    }

    pub fn to_upnp(self) -> &'static str {
        match (self.shuffle, self.repeat) {
            (false, Repeat::Off) => "NORMAL",
            (false, Repeat::All) => "REPEAT_ALL",
            (false, Repeat::One) => "REPEAT_ONE",
            (true, Repeat::Off) => "SHUFFLE_NOREPEAT",
            (true, Repeat::All) => "SHUFFLE",
            (true, Repeat::One) => "SHUFFLE_REPEAT_ONE",
        }
    }

    /// Whether the group repeats, the whole queue or one track.
    pub fn repeats(self) -> bool {
        self.repeat != Repeat::Off
    }

    /// Shuffle switched, repeat kept.
    pub fn with_shuffle_switched(self) -> Self {
        Self { shuffle: !self.shuffle, ..self }
    }

    /// Repeat on or off: off gives « repeat all », any repeat gives off. No
    /// « repeat one »: the Spotify app on the Mac does not know it (choice
    /// of the user, G1).
    pub fn with_repeat_switched(self) -> Self {
        let repeat = if self.repeats() { Repeat::Off } else { Repeat::All };
        Self { repeat, ..self }
    }
}

/// UPnP error of `SetPlayMode` when the source cannot shuffle or repeat
/// (« Play mode not supported »).
const UPNP_PLAY_MODE_NOT_SUPPORTED: u32 = 712;

/// UPnP « Transition not available »: also what a group member answers to a
/// group command, but on a radio, `Seek` and `Previous` (SPEC §4).
const UPNP_TRANSITION_NOT_AVAILABLE: u32 = 701;

#[derive(Debug)]
pub enum SonosError {
    /// No reply within 2 s, connection refused or reset, no route…
    /// `host_unreachable` is set for `EHOSTUNREACH`, see
    /// [`SonosError::may_need_local_network_permission`].
    Unreachable {
        host: String,
        action: &'static str,
        detail: String,
        host_unreachable: bool,
    },
    /// The speaker answered with a UPnP fault.
    Upnp {
        host: String,
        action: &'static str,
        status: u16,
        code: Option<u32>,
        description: Option<String>,
    },
    /// The speaker answered something that is not the expected SOAP reply.
    BadResponse {
        host: String,
        action: &'static str,
        detail: String,
    },
    /// Transport command on a TV or line-in input.
    UnsupportedSource(Source),
    /// The source refused the command: `SetPlayMode` (UPnP 712), or `Seek`
    /// and `Previous` on a radio (UPnP 701).
    Refused {
        action: &'static str,
        code: u32,
        source: Source,
    },
    /// The SSDP request could not be sent.
    Discovery(std::io::Error),
    /// The HTTP client could not be built.
    Init(String),
}

impl SonosError {
    /// Short message for the OSD, in the app's language (SPEC §4 *Sonos*).
    pub fn user_message(&self) -> &'static str {
        match self {
            Self::Unreachable { .. } | Self::Discovery(_) | Self::Init(_) => Text::SonosUnreachable.get(),
            Self::Upnp { .. } | Self::BadResponse { .. } => Text::SonosActionFailed.get(),
            Self::UnsupportedSource(_) | Self::Refused { .. } => Text::SonosUnsupportedSource.get(),
        }
    }

    /// The speaker did not answer: the topology may be stale and a new
    /// discovery is due.
    pub fn is_unreachable(&self) -> bool {
        matches!(self, Self::Unreachable { .. } | Self::Discovery(_))
    }

    /// `EHOSTUNREACH` on the SSDP send or on a connection: on macOS this is
    /// how a missing Local Network permission shows (SPEC §9, step 0), so the
    /// menu can offer « Autoriser Tinydial… ». It is a hint, not a proof.
    pub fn may_need_local_network_permission(&self) -> bool {
        let unreachable = match self {
            Self::Unreachable {
                host_unreachable, ..
            } => *host_unreachable,
            Self::Discovery(e) => e.kind() == std::io::ErrorKind::HostUnreachable,
            _ => false,
        };
        cfg!(target_os = "macos") && unreachable
    }
}

impl fmt::Display for SonosError {
    /// The detail for the log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable { host, action, detail, .. } => {
                write!(f, "{action} on {host}: unreachable ({detail})")
            }
            Self::Upnp {
                host,
                action,
                status,
                code,
                description,
            } => {
                let code = code.map_or("without a code".to_owned(), |c| c.to_string());
                write!(f, "{action} on {host}: UPnP error {code} (HTTP {status})")?;
                if let Some(description) = description {
                    write!(f, ": {description}")?;
                }
                Ok(())
            }
            Self::BadResponse { host, action, detail } => {
                write!(f, "{action} on {host}: bad reply ({detail})")
            }
            Self::UnsupportedSource(source) => {
                write!(f, "transport command on a {source:?} source")
            }
            Self::Refused { action, code, source } => {
                write!(f, "{action} refused (UPnP {code}) on a {source:?} source")
            }
            Self::Discovery(e) => write!(f, "SSDP search failed: {e}"),
            Self::Init(e) => write!(f, "cannot build the HTTP client: {e}"),
        }
    }
}

impl std::error::Error for SonosError {}

/// The Sonos backend: the known groups and the commands. Owned by the
/// command queue's worker thread.
pub struct Sonos {
    soap: soap::Client,
    /// `sonos_hosts` from the config, as `ip:port`.
    manual_hosts: Vec<String>,
    groups: Vec<Group>,
    /// Set when a speaker stopped answering.
    stale: AtomicBool,
}

impl Sonos {
    /// `manual_hosts`: the `sonos_hosts` IPs of the config, tried after SSDP.
    /// No network traffic until [`Sonos::discover`].
    pub fn new(manual_hosts: &[String]) -> Result<Self, SonosError> {
        Ok(Self {
            soap: soap::Client::new(HTTP_TIMEOUT)?,
            manual_hosts: manual_hosts.iter().filter_map(|h| parse::normalize_host(h)).collect(),
            groups: Vec::new(),
            stale: AtomicBool::new(true),
        })
    }

    /// Known groups, sorted by name. Empty before the first discovery.
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    /// True before the first discovery and after a speaker stopped
    /// answering: call [`Sonos::discover`].
    pub fn needs_discovery(&self) -> bool {
        self.stale.load(Ordering::Relaxed)
    }

    /// Finds the household and reads its topology (`GetZoneGroupState` on
    /// the first speaker that answers), asking in turn:
    /// 1. the known speakers, coordinators first: when the network comes
    ///    back, one answers in a few ms (500 ms timeout, as they may be gone);
    /// 2. the speakers that answer an SSDP search;
    /// 3. the `sonos_hosts` of the config.
    ///
    /// Replaces the known groups when a speaker answers. A failure keeps them
    /// (SPEC §4 *Sonos*: they come back with the next discovery that works),
    /// and returns the SSDP error if the search could not even be sent (no
    /// network, or a missing Local Network permission), else the last
    /// speaker's error. Finding no speaker when none was known is not an
    /// error (empty list).
    pub fn discover(&mut self) -> Result<&[Group], SonosError> {
        self.discover_with(|| ssdp::search(SSDP_TIMEOUT, SSDP_GRACE))
    }

    fn discover_with(
        &mut self,
        search: impl FnOnce() -> std::io::Result<Vec<ssdp::Answer>>,
    ) -> Result<&[Group], SonosError> {
        let started = Instant::now();
        let mut tried = Vec::new();
        let mut error = None;
        let mut found = self.first_topology(self.known_speakers(), PROBE_TIMEOUT, &mut tried, &mut error);
        if found.is_none() {
            let mut hosts = Vec::new();
            match search() {
                Ok(answers) => {
                    debug!(
                        "sonos SSDP: {} speaker(s) in {} ms",
                        answers.len(),
                        started.elapsed().as_millis()
                    );
                    hosts.extend(answers.into_iter().map(|a| a.host));
                }
                Err(e) => {
                    debug!("sonos SSDP search failed: {e}");
                    error = Some(SonosError::Discovery(e));
                }
            }
            hosts.extend(self.manual_hosts.iter().cloned());
            // Room unknown until the topology is read.
            let speakers = hosts.into_iter().map(|host| Speaker {
                uuid: String::new(),
                room: String::new(),
                host,
            });
            found = self.first_topology(speakers.collect(), HTTP_TIMEOUT, &mut tried, &mut error);
        }
        // This attempt is the answer to the stale flag, whatever its outcome;
        // the caller retries a failure.
        self.stale.store(false, Ordering::Relaxed);
        match (found, error) {
            (Some(groups), _) => {
                self.set_groups(groups, started);
                Ok(&self.groups)
            }
            (None, Some(e)) => Err(e),
            (None, None) => {
                info!("sonos: no speaker found in {} ms", started.elapsed().as_millis());
                self.groups.clear();
                Ok(&self.groups)
            }
        }
    }

    /// Each known speaker once, the coordinators first.
    fn known_speakers(&self) -> Vec<Speaker> {
        let coordinators = self.groups.iter().map(|g| &g.coordinator);
        let mut speakers: Vec<Speaker> = Vec::new();
        for speaker in coordinators.chain(self.groups.iter().flat_map(|g| &g.members)) {
            if speakers.iter().all(|s| s.host != speaker.host) {
                speakers.push(speaker.clone());
            }
        }
        speakers
    }

    /// The topology from the first of `speakers` that gives it, skipping the
    /// hosts already `tried`. Keeps the error of an SSDP search that could
    /// not be sent (it says that the network is down) over the speakers'.
    fn first_topology(
        &self,
        speakers: Vec<Speaker>,
        timeout: Duration,
        tried: &mut Vec<String>,
        error: &mut Option<SonosError>,
    ) -> Option<Vec<Group>> {
        for speaker in speakers {
            if tried.contains(&speaker.host) {
                continue;
            }
            tried.push(speaker.host.clone());
            match self.topology_from(&speaker, timeout) {
                Ok(groups) => return Some(groups),
                Err(e) => {
                    if !matches!(error, Some(SonosError::Discovery(_))) {
                        *error = Some(e);
                    }
                }
            }
        }
        None
    }

    fn set_groups(&mut self, groups: Vec<Group>, started: Instant) {
        let names: Vec<String> = groups
            .iter()
            .map(|g| format!("{} (coordinator {})", g.name(), g.coordinator.host))
            .collect();
        info!(
            "sonos topology in {} ms: {}",
            started.elapsed().as_millis(),
            if names.is_empty() { "no group".to_owned() } else { names.join(", ") }
        );
        self.groups = groups;
    }

    fn topology_from(&self, speaker: &Speaker, timeout: Duration) -> Result<Vec<Group>, SonosError> {
        let values = self.soap.probe(speaker, Service::ZoneGroupTopology, "GetZoneGroupState", timeout)?;
        let state = required(&values, speaker, "GetZoneGroupState", "ZoneGroupState")?;
        parse::zone_groups(state).map_err(|e| SonosError::BadResponse {
            host: speaker.host.clone(),
            action: "GetZoneGroupState",
            detail: e,
        })
    }

    /// Transport state, source, track, position and volume (4 reads).
    pub fn status(&self, group: &Group) -> Result<GroupStatus, SonosError> {
        let transport = self.transport_state(group)?;
        let source = self.source(group)?;
        let (position, track) = self.position(group)?;
        let volume = self.group_volume(group)?;
        Ok(GroupStatus {
            transport,
            source,
            track,
            position,
            volume,
        })
    }

    /// Fresh `GetTransportInfo` on the coordinator.
    pub fn transport_state(&self, group: &Group) -> Result<TransportState, SonosError> {
        let action = "GetTransportInfo";
        let values = self.call(&group.coordinator, Service::AvTransport, action, &[])?;
        let state = required(&values, &group.coordinator, action, "CurrentTransportState")?;
        Ok(TransportState::from_upnp(state))
    }

    /// Source class, from `GetMediaInfo`.
    pub fn source(&self, group: &Group) -> Result<Source, SonosError> {
        let action = "GetMediaInfo";
        let values = self.call(&group.coordinator, Service::AvTransport, action, &[])?;
        Ok(Source::from_uri(value(&values, "CurrentURI").unwrap_or_default()))
    }

    /// Whether sound comes in on the TV input of the group's coordinator
    /// (`GetZoneInfo`, `HTAudioIn`; C9): the Arc stays `PLAYING` on its
    /// TV input with the TV off.
    pub fn tv_has_sound(&self, group: &Group) -> Result<bool, SonosError> {
        let action = "GetZoneInfo";
        let values = self.call(&group.coordinator, Service::DeviceProperties, action, &[])?;
        let code = value(&values, "HTAudioIn").and_then(|v| v.trim().parse::<u32>().ok());
        tracing::debug!("sonos {}: HTAudioIn {code:?}", group.coordinator.room);
        Ok(code.is_none_or(|code| !SILENT_TV_INPUT.contains(&code)))
    }

    /// Current track (`GetPositionInfo`), `None` when the source gives no
    /// metadata.
    pub fn track(&self, group: &Group) -> Result<Option<Track>, SonosError> {
        self.position(group).map(|(_, track)| track)
    }

    /// Position and track, from `GetPositionInfo`.
    fn position(&self, group: &Group) -> Result<(Option<Duration>, Option<Track>), SonosError> {
        let values = self.call(&group.coordinator, Service::AvTransport, "GetPositionInfo", &[])?;
        let position = value(&values, "RelTime").and_then(parse::parse_rel_time);
        let track = value(&values, "TrackMetaData").and_then(parse::didl_track);
        Ok((position, track))
    }

    /// Group volume, 0–100, like the group slider of the Sonos app.
    pub fn group_volume(&self, group: &Group) -> Result<u8, SonosError> {
        let action = "GetGroupVolume";
        let values = self.call(&group.coordinator, Service::GroupRenderingControl, action, &[])?;
        volume(&values, &group.coordinator, action, "CurrentVolume")
    }

    /// To call before the first relative change of a burst (SPEC §4): without
    /// it, Sonos spreads the change from an old snapshot of the speakers'
    /// volumes and unbalances them.
    pub fn snapshot_group_volume(&self, group: &Group) -> Result<(), SonosError> {
        let action = "SnapshotGroupVolume";
        self.call(&group.coordinator, Service::GroupRenderingControl, action, &[])
            .map(drop)
    }

    /// Changes the group volume by `delta` (clamped to ±100) and returns the
    /// new volume, which becomes the known volume.
    pub fn set_relative_group_volume(&self, group: &Group, delta: i32) -> Result<u8, SonosError> {
        let action = "SetRelativeGroupVolume";
        let delta = delta.clamp(-100, 100).to_string();
        let values = self.call(
            &group.coordinator,
            Service::GroupRenderingControl,
            action,
            &[("Adjustment", &delta)],
        )?;
        volume(&values, &group.coordinator, action, "NewVolume")
    }

    /// Volume of one speaker (`RenderingControl`), not the group's.
    pub fn speaker_volume(&self, speaker: &Speaker) -> Result<u8, SonosError> {
        let action = "GetVolume";
        let values = self.call(
            speaker,
            Service::RenderingControl,
            action,
            &[("Channel", "Master")],
        )?;
        volume(&values, speaker, action, "CurrentVolume")
    }

    /// Whether the group is muted (`GetGroupMute`).
    pub fn group_mute(&self, group: &Group) -> Result<bool, SonosError> {
        let action = "GetGroupMute";
        let values = self.call(&group.coordinator, Service::GroupRenderingControl, action, &[])?;
        flag(&values, &group.coordinator, action, "CurrentMute")
    }

    /// Mutes or unmutes the whole group; its volume is kept (SPEC §4).
    pub fn set_group_mute(&self, group: &Group, mute: bool) -> Result<(), SonosError> {
        let desired = if mute { "1" } else { "0" };
        self.call(&group.coordinator, Service::GroupRenderingControl, "SetGroupMute", &[("DesiredMute", desired)])
            .map(drop)
    }

    /// Shuffle and repeat (`GetTransportSettings`).
    pub fn play_mode(&self, group: &Group) -> Result<PlayMode, SonosError> {
        let action = "GetTransportSettings";
        let values = self.call(&group.coordinator, Service::AvTransport, action, &[])?;
        let text = required(&values, &group.coordinator, action, "PlayMode")?;
        PlayMode::from_upnp(text).ok_or_else(|| SonosError::BadResponse {
            host: group.coordinator.host.clone(),
            action,
            detail: format!("unknown PlayMode {text:?}"),
        })
    }

    /// Reads the play mode, applies `change` and writes the result, which it
    /// returns. Refused without sending on the TV or line-in input; a group
    /// that refuses the mode (UPnP 712, e.g. on some sources) gives the same
    /// error (SPEC §4).
    pub fn change_play_mode(&self, group: &Group, change: impl FnOnce(PlayMode) -> PlayMode) -> Result<PlayMode, SonosError> {
        let source = self.source(group)?;
        if !source.supports_transport() {
            return Err(SonosError::UnsupportedSource(source));
        }
        let mode = change(self.play_mode(group)?);
        let sent = self.call(&group.coordinator, Service::AvTransport, "SetPlayMode", &[("NewPlayMode", mode.to_upnp())]);
        match sent {
            Ok(_) => Ok(mode),
            Err(SonosError::Upnp { action, code: Some(code @ UPNP_PLAY_MODE_NOT_SUPPORTED), .. }) => {
                Err(SonosError::Refused { action, code, source })
            }
            Err(e) => Err(e),
        }
    }

    /// Pause if the group plays (`PLAYING` or `TRANSITIONING`, read fresh),
    /// otherwise Play.
    pub fn play_pause(&self, group: &Group) -> Result<PlayPause, SonosError> {
        self.check_transport_source(group)?;
        let target = &group.coordinator;
        if self.transport_state(group)?.is_playing() {
            self.call(target, Service::AvTransport, "Pause", &[])?;
            Ok(PlayPause::Pause)
        } else {
            self.call(target, Service::AvTransport, "Play", &[("Speed", "1")])?;
            Ok(PlayPause::Play)
        }
    }

    pub fn next(&self, group: &Group) -> Result<(), SonosError> {
        self.check_transport_source(group)?;
        self.call(&group.coordinator, Service::AvTransport, "Next", &[])
            .map(drop)
    }

    /// Restarts the track past 3 s, otherwise goes to the previous track:
    /// Sonos's `Previous` always changes track. A radio has neither (UPnP
    /// 701): the source refuses it, as the TV input does (SPEC §4).
    pub fn previous(&self, group: &Group) -> Result<Previous, SonosError> {
        let source = self.check_transport_source(group)?;
        let (position, _) = self.position(group)?;
        let target = &group.coordinator;
        let outcome = previous_action(position);
        let sent = match outcome {
            Previous::Restart => self.call(
                target,
                Service::AvTransport,
                "Seek",
                &[("Unit", "REL_TIME"), ("Target", "0:00:00")],
            ),
            Previous::PreviousTrack => self.call(target, Service::AvTransport, "Previous", &[]),
        };
        match sent {
            Ok(_) => Ok(outcome),
            Err(SonosError::Upnp { action, code: Some(code @ UPNP_TRANSITION_NOT_AVAILABLE), .. })
                if source == Source::Stream =>
            {
                Err(SonosError::Refused { action, code, source })
            }
            Err(e) => Err(e),
        }
    }

    /// The source, unless it is the TV or line-in input.
    fn check_transport_source(&self, group: &Group) -> Result<Source, SonosError> {
        match self.source(group)? {
            source if source.supports_transport() => Ok(source),
            source => Err(SonosError::UnsupportedSource(source)),
        }
    }

    /// Every SOAP call; marks the topology stale when a speaker is gone.
    fn call(
        &self,
        speaker: &Speaker,
        service: Service,
        action: &'static str,
        args: &[(&str, &str)],
    ) -> Result<Vec<(String, String)>, SonosError> {
        let result = self.soap.call(speaker, service, action, args);
        if matches!(&result, Err(e) if e.is_unreachable()) {
            self.stale.store(true, Ordering::Relaxed);
        }
        result
    }
}

fn required<'a>(
    values: &'a [(String, String)],
    speaker: &Speaker,
    action: &'static str,
    name: &str,
) -> Result<&'a str, SonosError> {
    value(values, name).ok_or_else(|| SonosError::BadResponse {
        host: speaker.host.clone(),
        action,
        detail: format!("no {name} in the reply"),
    })
}

/// A UPnP boolean: `1` or `0` (`true` and `false` accepted too).
fn flag(values: &[(String, String)], speaker: &Speaker, action: &'static str, name: &str) -> Result<bool, SonosError> {
    let text = required(values, speaker, action, name)?;
    match text.trim() {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        other => Err(SonosError::BadResponse {
            host: speaker.host.clone(),
            action,
            detail: format!("{name} is {other:?}"),
        }),
    }
}

fn volume(
    values: &[(String, String)],
    speaker: &Speaker,
    action: &'static str,
    name: &str,
) -> Result<u8, SonosError> {
    let text = required(values, speaker, action, name)?;
    text.trim()
        .parse::<u8>()
        .ok()
        .filter(|v| *v <= 100)
        .ok_or_else(|| SonosError::BadResponse {
            host: speaker.host.clone(),
            action,
            detail: format!("{name} is {text:?}"),
        })
}

#[cfg(test)]
mod fake;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_modes_round_trip() {
        for text in ["NORMAL", "REPEAT_ALL", "REPEAT_ONE", "SHUFFLE_NOREPEAT", "SHUFFLE", "SHUFFLE_REPEAT_ONE"] {
            assert_eq!(PlayMode::from_upnp(text).unwrap().to_upnp(), text);
        }
        assert_eq!(PlayMode::from_upnp(" SHUFFLE "), Some(PlayMode { shuffle: true, repeat: Repeat::All }));
        assert_eq!(PlayMode::from_upnp("PARTY"), None);
    }

    #[test]
    fn shuffle_and_repeat_switch_their_own_half() {
        let mode = |text| PlayMode::from_upnp(text).unwrap();
        let shuffle = |text| mode(text).with_shuffle_switched().to_upnp();
        let repeat = |text| mode(text).with_repeat_switched().to_upnp();
        assert_eq!(shuffle("NORMAL"), "SHUFFLE_NOREPEAT");
        assert_eq!(shuffle("SHUFFLE_NOREPEAT"), "NORMAL");
        assert_eq!(shuffle("REPEAT_ALL"), "SHUFFLE");
        assert_eq!(shuffle("SHUFFLE"), "REPEAT_ALL");
        assert_eq!(shuffle("REPEAT_ONE"), "SHUFFLE_REPEAT_ONE");
        assert_eq!(shuffle("SHUFFLE_REPEAT_ONE"), "REPEAT_ONE");
        // On or off only: repeating one track counts as on, and goes off.
        assert_eq!(repeat("NORMAL"), "REPEAT_ALL");
        assert_eq!(repeat("REPEAT_ALL"), "NORMAL");
        assert_eq!(repeat("REPEAT_ONE"), "NORMAL");
        assert_eq!(repeat("SHUFFLE_NOREPEAT"), "SHUFFLE");
        assert_eq!(repeat("SHUFFLE"), "SHUFFLE_NOREPEAT");
        assert_eq!(repeat("SHUFFLE_REPEAT_ONE"), "SHUFFLE_NOREPEAT");
        assert!(mode("REPEAT_ONE").repeats() && !mode("SHUFFLE_NOREPEAT").repeats());
    }

    #[test]
    fn three_second_rule() {
        assert_eq!(previous_action(None), Previous::PreviousTrack);
        assert_eq!(previous_action(Some(Duration::ZERO)), Previous::PreviousTrack);
        assert_eq!(previous_action(Some(Duration::from_secs(3))), Previous::PreviousTrack);
        assert_eq!(previous_action(Some(Duration::from_millis(3001))), Previous::Restart);
        assert_eq!(previous_action(Some(Duration::from_secs(129))), Previous::Restart);
    }

    #[test]
    fn user_messages() {
        let unreachable = SonosError::Unreachable {
            host: "192.168.1.200:1400".into(),
            action: "Play",
            detail: "timeout".into(),
            host_unreachable: false,
        };
        assert_eq!(unreachable.user_message(), "Sonos injoignable");
        assert!(unreachable.is_unreachable());
        assert!(!unreachable.may_need_local_network_permission());
        assert_eq!(
            unreachable.to_string(),
            "Play on 192.168.1.200:1400: unreachable (timeout)"
        );

        let upnp = SonosError::Upnp {
            host: "192.168.1.79:1400".into(),
            action: "Play",
            status: 500,
            code: Some(701),
            description: None,
        };
        assert_eq!(upnp.user_message(), "Action impossible sur cette enceinte");
        assert!(!upnp.is_unreachable());
        assert_eq!(upnp.to_string(), "Play on 192.168.1.79:1400: UPnP error 701 (HTTP 500)");

        let tv = SonosError::UnsupportedSource(Source::Tv);
        assert_eq!(tv.user_message(), "Action non disponible sur cette source");

        let refused = SonosError::Refused { action: "SetPlayMode", code: 712, source: Source::Stream };
        assert_eq!(refused.user_message(), "Action non disponible sur cette source");
        assert_eq!(refused.to_string(), "SetPlayMode refused (UPnP 712) on a Stream source");
        assert!(!refused.is_unreachable());
    }

    #[test]
    fn local_network_permission_hint() {
        let denied = SonosError::Discovery(std::io::Error::from(std::io::ErrorKind::HostUnreachable));
        assert_eq!(denied.may_need_local_network_permission(), cfg!(target_os = "macos"));
        assert_eq!(denied.user_message(), "Sonos injoignable");
        let other = SonosError::Discovery(std::io::Error::from(std::io::ErrorKind::AddrInUse));
        assert!(!other.may_need_local_network_permission());
        let connect = SonosError::Unreachable {
            host: "192.168.1.200:1400".into(),
            action: "GetVolume",
            detail: "No route to host".into(),
            host_unreachable: true,
        };
        assert_eq!(connect.may_need_local_network_permission(), cfg!(target_os = "macos"));
    }

    #[test]
    fn manual_hosts_are_normalized() {
        let sonos = Sonos::new(&["192.168.1.20".into(), " ".into(), "10.0.0.5:1401".into()]).unwrap();
        assert_eq!(sonos.manual_hosts, ["192.168.1.20:1400", "10.0.0.5:1401"]);
        assert!(sonos.needs_discovery());
        assert!(sonos.groups().is_empty());
    }

    #[test]
    fn unreachable_speaker_marks_the_topology_stale() {
        // Nothing listens on that loopback port.
        let host = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .to_string();
        let speaker = Speaker {
            uuid: "RINCON_X".into(),
            room: "Test".into(),
            host,
        };
        let group = Group {
            id: "RINCON_X:1".into(),
            coordinator: speaker.clone(),
            members: vec![speaker],
        };
        let sonos = Sonos::new(&[]).unwrap();
        sonos.stale.store(false, Ordering::Relaxed);
        let err = sonos.group_volume(&group).unwrap_err();
        assert_eq!(err.user_message(), "Sonos injoignable");
        assert!(sonos.needs_discovery());
    }

    fn speaker_on(host: String) -> Speaker {
        Speaker {
            uuid: "RINCON_X".into(),
            room: "Test".into(),
            host,
        }
    }

    fn ssdp_error(kind: std::io::ErrorKind) -> impl FnOnce() -> std::io::Result<Vec<ssdp::Answer>> {
        move || Err(std::io::Error::from(kind))
    }

    fn no_ssdp() -> std::io::Result<Vec<ssdp::Answer>> {
        panic!("no SSDP search expected")
    }

    fn answer(host: String) -> ssdp::Answer {
        ssdp::Answer {
            host,
            uuid: None,
            household: None,
            after: Duration::ZERO,
        }
    }

    /// A loopback port nothing listens on: connections are refused at once.
    fn dead_host() -> String {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .to_string()
    }

    /// One known group, « Arc Ultra + One », whose speakers are at `hosts`
    /// (coordinator first).
    fn known_group(hosts: [String; 2]) -> Group {
        let [arc, one] = hosts;
        let coordinator = Speaker {
            uuid: "RINCON_ARC".into(),
            room: "Arc Ultra".into(),
            host: arc,
        };
        let member = Speaker {
            uuid: "RINCON_ONE".into(),
            room: "One".into(),
            host: one,
        };
        Group {
            id: "RINCON_ARC:1".into(),
            coordinator: coordinator.clone(),
            members: vec![coordinator, member],
        }
    }

    #[test]
    fn discovery_falls_back_to_manual_hosts() {
        let host = fake::serve_once("200 OK", include_str!("fixtures/zone_group_state.xml"));
        let mut sonos = Sonos::new(&[host]).unwrap();
        let groups = sonos.discover_with(ssdp_error(std::io::ErrorKind::HostUnreachable)).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].name(), "Arc Ultra + One");
        assert!(!sonos.needs_discovery());
    }

    #[test]
    fn discovery_without_any_speaker() {
        let mut sonos = Sonos::new(&[]).unwrap();
        assert!(sonos.discover_with(|| Ok(Vec::new())).unwrap().is_empty());

        let err = sonos.discover_with(ssdp_error(std::io::ErrorKind::HostUnreachable)).unwrap_err();
        assert_eq!(err.user_message(), "Sonos injoignable");
        assert_eq!(err.may_need_local_network_permission(), cfg!(target_os = "macos"));
        assert!(sonos.groups().is_empty());
    }

    #[test]
    fn failed_discovery_keeps_the_known_groups() {
        // Wi-Fi off: the known speakers and SSDP fail at once (ENETUNREACH).
        let mut sonos = Sonos::new(&[]).unwrap();
        let known = known_group([dead_host(), dead_host()]);
        sonos.groups = vec![known.clone()];
        sonos.stale.store(true, Ordering::Relaxed);
        let err = sonos.discover_with(ssdp_error(std::io::ErrorKind::NetworkUnreachable)).unwrap_err();
        assert!(matches!(err, SonosError::Discovery(_)), "the SSDP error tells the network is down: {err:?}");
        assert_eq!(err.user_message(), "Sonos injoignable");
        assert_eq!(sonos.groups(), [known.clone()]);
        assert!(!sonos.needs_discovery(), "the attempt answers the stale flag");

        // The network works but nobody answers SSDP (another network): still
        // an error, the groups are still kept.
        let err = sonos.discover_with(|| Ok(Vec::new())).unwrap_err();
        assert!(matches!(err, SonosError::Unreachable { .. }), "{err:?}");
        assert_eq!(sonos.groups(), [known]);
    }

    #[test]
    fn discovery_asks_the_known_speakers_first() {
        // The coordinator is gone, the other speaker answers: no SSDP.
        let alive = fake::serve_once("200 OK", include_str!("fixtures/zone_group_state.xml"));
        let mut sonos = Sonos::new(&[]).unwrap();
        sonos.groups = vec![known_group([dead_host(), alive])];
        let groups = sonos.discover_with(no_ssdp).unwrap();
        assert_eq!(groups[0].coordinator.host, "192.168.1.200:1400", "the topology read");
    }

    #[test]
    fn discovery_finds_moved_speakers_with_ssdp() {
        // The known speakers do not answer any more; SSDP finds them at a new
        // address.
        let gone = dead_host();
        let alive = fake::serve_once("200 OK", include_str!("fixtures/zone_group_state.xml"));
        let mut sonos = Sonos::new(&[gone.clone()]).unwrap();
        sonos.groups = vec![known_group([gone.clone(), gone.clone()])];
        let groups = sonos.discover_with(|| Ok(vec![answer(gone), answer(alive)])).unwrap();
        assert_eq!(groups[0].name(), "Arc Ultra + One");
    }

    fn envelope(body: &str) -> String {
        format!(
            "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
             s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>{body}</s:Body></s:Envelope>"
        )
    }

    #[test]
    fn reads_the_group_mute_and_the_play_mode() {
        let sonos = Sonos::new(&[]).unwrap();
        let reply = |body: &str| -> &'static str { Box::leak(envelope(body).into_boxed_str()) };
        let mute = reply(
            "<u:GetGroupMuteResponse xmlns:u=\"urn:schemas-upnp-org:service:GroupRenderingControl:1\">\
             <CurrentMute>1</CurrentMute></u:GetGroupMuteResponse>",
        );
        let group = known_group([fake::serve_once("200 OK", mute), dead_host()]);
        assert!(sonos.group_mute(&group).unwrap());

        let settings = reply(
            "<u:GetTransportSettingsResponse xmlns:u=\"urn:schemas-upnp-org:service:AVTransport:1\">\
             <PlayMode>SHUFFLE_NOREPEAT</PlayMode><RecQualityMode>NOT_IMPLEMENTED</RecQualityMode>\
             </u:GetTransportSettingsResponse>",
        );
        let group = known_group([fake::serve_once("200 OK", settings), dead_host()]);
        assert_eq!(sonos.play_mode(&group).unwrap(), PlayMode { shuffle: true, repeat: Repeat::Off });

        let odd = reply(
            "<u:GetGroupMuteResponse xmlns:u=\"urn:schemas-upnp-org:service:GroupRenderingControl:1\">\
             <CurrentMute>maybe</CurrentMute></u:GetGroupMuteResponse>",
        );
        let group = known_group([fake::serve_once("200 OK", odd), dead_host()]);
        assert!(matches!(sonos.group_mute(&group), Err(SonosError::BadResponse { .. })));
    }

    #[test]
    fn discovery_tries_each_answer() {
        // The first answer is gone (nothing listens), the second answers.
        let alive = fake::serve_once("200 OK", include_str!("fixtures/zone_group_state.xml"));
        let mut sonos = Sonos::new(&[]).unwrap();
        let groups = sonos
            .discover_with(|| Ok(vec![answer(dead_host()), answer(alive)]))
            .unwrap();
        assert_eq!(groups[0].coordinator.host, "192.168.1.200:1400");
        assert!(!sonos.needs_discovery());
    }

    #[test]
    fn group_commands_go_to_the_coordinator() {
        let host = fake::serve_once("200 OK", include_str!("fixtures/set_relative_group_volume.xml"));
        let coordinator = speaker_on(host);
        // TEST-NET address: a call to it would time out, not answer.
        let member = speaker_on("192.0.2.1:1400".into());
        let group = Group {
            id: "g".into(),
            coordinator: coordinator.clone(),
            members: vec![member, coordinator],
        };
        let sonos = Sonos::new(&[]).unwrap();
        assert_eq!(sonos.set_relative_group_volume(&group, 5).unwrap(), 24);
    }

    #[test]
    fn transport_commands_refuse_tv_and_line_in() {
        let tv = "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body>\
            <u:GetMediaInfoResponse xmlns:u=\"urn:schemas-upnp-org:service:AVTransport:1\">\
            <CurrentURI>x-sonos-htastream:RINCON_000E58A0000201400:spdif</CurrentURI>\
            </u:GetMediaInfoResponse></s:Body></s:Envelope>";
        let host = fake::serve_once("200 OK", tv);
        let group = Group {
            id: "g".into(),
            coordinator: speaker_on(host.clone()),
            members: vec![speaker_on(host)],
        };
        let sonos = Sonos::new(&[]).unwrap();
        let err = sonos.next(&group).unwrap_err();
        assert!(matches!(err, SonosError::UnsupportedSource(Source::Tv)), "{err:?}");
        assert_eq!(err.user_message(), "Action non disponible sur cette source");
    }

    /// A group on `uri`, whose answers come in turn: `GetMediaInfo`,
    /// `GetPositionInfo` at `rel_time`, then a UPnP 701 fault.
    fn previous_refused(uri: &str, rel_time: &str) -> SonosError {
        let media = envelope(&format!(
            "<u:GetMediaInfoResponse xmlns:u=\"urn:schemas-upnp-org:service:AVTransport:1\">\
             <CurrentURI>{uri}</CurrentURI></u:GetMediaInfoResponse>"
        ));
        let position = envelope(&format!(
            "<u:GetPositionInfoResponse xmlns:u=\"urn:schemas-upnp-org:service:AVTransport:1\">\
             <Track>1</Track><TrackMetaData></TrackMetaData><RelTime>{rel_time}</RelTime>\
             </u:GetPositionInfoResponse>"
        ));
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let host = fake::serve_sequence(vec![
            ("200 OK", leak(media)),
            ("200 OK", leak(position)),
            ("500 Internal Server Error", include_str!("fixtures/fault_701_not_coordinator.xml")),
        ]);
        let group = known_group([host, dead_host()]);
        Sonos::new(&[]).unwrap().previous(&group).unwrap_err()
    }

    #[test]
    fn previous_on_a_radio_is_refused_by_the_source() {
        let radio = "x-sonosapi-radio:sonos%3a154250?sid=303&amp;flags=8296&amp;sn=8";
        let err = previous_refused(radio, "0:01:05");
        assert!(matches!(&err, SonosError::Refused { action: "Seek", code: 701, source: Source::Stream }), "{err:?}");
        assert_eq!(err.user_message(), "Action non disponible sur cette source", "as for the TV input");
        assert_eq!(err.to_string(), "Seek refused (UPnP 701) on a Stream source");
        let err = previous_refused(radio, "0:00:01");
        assert!(matches!(&err, SonosError::Refused { action: "Previous", code: 701, .. }), "{err:?}");

        // The queue: a 701 is what a former coordinator answers, kept as is.
        let err = previous_refused("x-rincon-queue:RINCON_000E58A0000101400#0", "0:01:05");
        assert!(matches!(&err, SonosError::Upnp { code: Some(701), .. }), "{err:?}");
        assert_eq!(err.user_message(), "Action impossible sur cette enceinte");
    }

    #[test]
    fn volume_values() {
        let speaker = Speaker {
            uuid: String::new(),
            room: "One".into(),
            host: "h:1400".into(),
        };
        let values = |v: &str| vec![("CurrentVolume".to_owned(), v.to_owned())];
        assert_eq!(volume(&values("24"), &speaker, "GetVolume", "CurrentVolume").unwrap(), 24);
        assert!(volume(&values("101"), &speaker, "GetVolume", "CurrentVolume").is_err());
        assert!(volume(&values("-1"), &speaker, "GetVolume", "CurrentVolume").is_err());
        assert!(volume(&[], &speaker, "GetVolume", "CurrentVolume").is_err());
    }
}
