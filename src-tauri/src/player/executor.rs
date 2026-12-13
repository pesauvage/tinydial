//! The worker side of the player pipeline: runs each [`Command`] on the
//! backends, one at a time on the command queue's thread
//! ([`crate::control::queue`]), and posts a [`Done`] back to the controller,
//! tagged with its target.
//!
//! The backends sit behind two small traits, [`SpotifyBackend`] and
//! [`SonosBackend`], so that the mapping from commands to backend calls is
//! tested with fakes; [`super::backends`] has the real ones.

use std::fmt;
use std::time::{Duration, Instant};

use tracing::{debug, info, warn};

use crate::control::queue::Executor;
use crate::control::target::{GroupSource, LocalSpotify, Players, SonosGroup, Target, TrackKey, TransportState};
use crate::control::volume::VolumeWrite;
use crate::messages::Text;
use crate::sonos::{self, Group, PlayMode, PlayPause, Previous, SonosError, Source, Track};

/// The topology is re-read after the next action when older than this:
/// groups change from the Sonos app.
pub const TOPOLOGY_MAX_AGE: Duration = Duration::from_secs(30);
/// A failed discovery or read faster than this never reached the network:
/// no route (Wi-Fi off), or the Local Network permission refused. A slower
/// one means that the request went out and nobody answered (SSDP waits
/// 1.5 s, a speaker times out).
pub const QUICK_FAILURE: Duration = Duration::from_millis(300);

/// How the Sonos answered the last discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// It worked (or none ran yet).
    Answering,
    /// It failed at once ([`QUICK_FAILURE`]): this computer cannot reach the
    /// network. The known groups are kept with an unknown state (rule 4 only,
    /// see `control/target.rs`), and the discovery runs again before each
    /// action's snapshot: it costs a few ms while the network is down, and
    /// brings the groups back as soon as it is up.
    NetworkDown,
    /// It failed slowly: the network works but no speaker answers (another
    /// network, speakers off). The known groups are kept for the recovery but
    /// left out of the choice, and the discovery only runs again in the
    /// background (the controller's retries): it costs up to ~2.5 s.
    NotAnswering,
}

/// Next or Previous.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    Next,
    Previous,
}

/// Shuffle or repeat: on/off switches (SPEC §4 *Couper le son, lecture
/// aléatoire et répétition*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    Shuffle,
    /// Repeat the playlist or album; no « repeat one ».
    Repeat,
}

impl Switch {
    /// Whether `mode` has this switch on.
    pub fn of(self, mode: PlayMode) -> bool {
        match self {
            Switch::Shuffle => mode.shuffle,
            Switch::Repeat => mode.repeats(),
        }
    }
}

/// The volume the app gets back when unmuted without a volume remembered
/// (SPEC §4 *Couper le son*).
pub const UNMUTE_DEFAULT_VOLUME: u8 = 30;

/// Why the players are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotPurpose {
    /// To choose the target of the actions waiting for it.
    Action,
    /// To show the current target in the tray, without piloting anything.
    Header,
}

/// What the controller asks the worker to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Sonos discovery (SSDP, then the topology).
    Discover,
    /// Read what [`crate::control::target::select`] needs.
    Snapshot(SnapshotPurpose),
    /// Re-read the Sonos groups (a discovery that starts with the known
    /// speakers), behind an action.
    RefreshTopology,
    /// Volume ± read, for the volume machine.
    ReadVolume(Target),
    /// Volume ± write, for the volume machine.
    WriteVolume(Target, VolumeWrite),
    /// Volume read for the tray, after another action.
    PollVolume(Target),
    /// What the tray shows of the target: playing or not, title, volume
    /// (SPEC §6 *Rafraîchissement de l'état*).
    Status(Target),
    PlayPause(Target),
    Skip(Target, Skip),
    /// Mute or unmute. The local app has no mute: it goes to 0, and back to
    /// the volume given here (remembered by the controller, or
    /// [`UNMUTE_DEFAULT_VOLUME`]). Sonos mute the group.
    Mute(Target, u8),
    /// Shuffle or repeat, on if off and off if on.
    Switch(Target, Switch),
    /// Current title, while waiting for it to change after Next or
    /// Previous. The number identifies the wait.
    Track(Target, u64),
    /// Sonos control turned on or off in Settings (SPEC §7): off, the
    /// backend is set aside and nothing reaches the network.
    SetSonos(bool),
}

/// A failed command: the text for the OSD and the menu (app's language), and the detail
/// for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    pub message: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// The local Spotify app is not running: nothing was sent.
    SpotifyNotRunning,
    /// The Automation permission for Spotify was refused (`-1743`): the tray
    /// offers « Autoriser le pilotage de Spotify… ».
    SpotifyNotPermitted,
    /// A speaker did not answer (« Sonos injoignable »): the tray's error
    /// line goes away when a discovery works again.
    SonosUnreachable,
    Other,
}

impl Failure {
    pub fn new(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self { kind: FailureKind::Other, message: message.into(), detail: detail.into() }
    }

    fn from_sonos(error: &SonosError) -> Self {
        let kind = if error.is_unreachable() { FailureKind::SonosUnreachable } else { FailureKind::Other };
        Self { kind, message: error.user_message().into(), detail: error.to_string() }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.message, self.detail)
    }
}

/// What play/pause did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggled {
    /// Playback resumed (« Lecture »).
    Playing,
    /// Playback paused (« Pause »).
    Paused,
}

/// What Next or Previous did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// Previous went back to the start of the track (« Début du morceau »).
    pub restarted: bool,
    /// « Titre – Artiste » before the command, to spot the change.
    pub before: Option<String>,
}

/// What Mute did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MuteChange {
    /// Muted now.
    pub muted: bool,
    /// The volume now, if known: 0 for the muted app, the volume restored
    /// when unmuted.
    pub volume: Option<u8>,
    /// The app's volume before it was muted, for the controller to remember.
    pub previous: Option<u8>,
}

/// What the tray shows of a target ([`Command::Status`]). Each `None` is a
/// read that failed or was not made (the rest still counts).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub transport: crate::tray::Transport,
    pub track: Option<Track>,
    pub volume: Option<u8>,
    /// Sonos: the group's mute. Not read for the app, muted at volume 0.
    pub muted: Option<bool>,
    pub shuffle: Option<bool>,
    pub repeat: Option<bool>,
    /// Shuffle and repeat cannot be switched from here: a Spotify Connect
    /// group that the local app does not drive (SPEC §4).
    pub switches_locked: bool,
    /// Shuffle alone cannot: the local app drives it and cannot shuffle
    /// (Spotify on Windows, SPEC §4).
    pub shuffle_locked: bool,
}

/// The players, as read for the choice of the target.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub players: Players,
    /// Sonos group names, by coordinator UUID.
    pub names: Vec<(String, String)>,
    /// Each Sonos group's coordinator address and size, for Settings.
    pub hosts: Vec<GroupHost>,
    /// One line for the log.
    pub summary: String,
    /// The Sonos topology is older than [`TOPOLOGY_MAX_AGE`]: queue a
    /// [`Command::RefreshTopology`] behind the action's commands.
    pub topology_due: bool,
}

/// Where a Sonos group answers, and how many speakers it has (Settings →
/// Players, SPEC §7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupHost {
    pub coordinator: String,
    /// `ip:port` of the coordinator.
    pub host: String,
    pub speakers: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// A Sonos discovery ran: the number of groups found, or why none was
    /// (the known groups are then kept). `asked` for [`Command::Discover`];
    /// otherwise the worker ran it on its own: before a snapshot, as
    /// [`Command::RefreshTopology`], or for a group it did not know.
    /// `permission_hint` when the failure may be a missing Local Network
    /// permission.
    Discovered { result: Result<usize, Failure>, asked: bool, permission_hint: bool },
    /// A speaker stopped answering: a discovery is due (SPEC §4 *Sonos*).
    SonosStale,
    Snapshot(SnapshotPurpose, Snapshot),
    VolumeRead(Target, Result<u8, Failure>),
    /// Sonos gives the new volume; absolute writes give `None`.
    VolumeWritten(Target, Result<Option<u8>, Failure>),
    VolumePolled(Target, Result<u8, Failure>),
    Status(Target, Result<Status, Failure>),
    PlayPaused(Target, Result<Toggled, Failure>),
    Skipped(Target, Skip, Result<Skipped, Failure>),
    Muted(Target, Result<MuteChange, Failure>),
    /// The switch's new value.
    Switched(Target, Switch, Result<bool, Failure>),
    /// The current title and artist (`uri` left out for the local app).
    Track(Target, u64, Result<Option<Track>, Failure>),
    /// [`Command::SetSonos`] applied.
    SonosSet(bool),
}

/// An outcome and how long the worker took over it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub outcome: Outcome,
    pub took: Duration,
}

/// The local Spotify app (`spotify_mac` on macOS).
pub trait SpotifyBackend: Send + 'static {
    /// Sends nothing.
    fn is_running(&mut self) -> bool;
    fn playing(&mut self) -> Result<bool, Failure>;
    fn now_playing(&mut self) -> Result<NowPlaying, Failure>;
    /// The current track's Spotify URI (`spotify:track:…`), if any.
    fn track_id(&mut self) -> Result<Option<String>, Failure>;
    fn volume(&mut self) -> Result<u8, Failure>;
    fn set_volume(&mut self, volume: u8) -> Result<(), Failure>;
    fn play_pause(&mut self) -> Result<(), Failure>;
    fn next(&mut self) -> Result<(), Failure>;
    fn previous(&mut self) -> Result<(), Failure>;
    /// `shuffling` or `repeating`.
    fn switch(&mut self, switch: Switch) -> Result<bool, Failure>;
    fn set_switch(&mut self, switch: Switch, on: bool) -> Result<(), Failure>;
    /// Whether this app can read and change `switch` at all. Spotify on
    /// Windows cannot shuffle through its media session (12/12/2026).
    fn can_switch(&self, _switch: Switch) -> bool {
        true
    }
}

/// Position and track of the local app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NowPlaying {
    pub position: Option<Duration>,
    pub title: Option<String>,
    pub artist: Option<String>,
}

impl NowPlaying {
    /// The title and artist, without URI.
    pub fn track(&self) -> Option<Track> {
        let title = self.title.clone()?;
        Some(Track { title, artist: self.artist.clone(), uri: None })
    }

    /// « Titre – Artiste », like [`Track`].
    pub fn display(&self) -> Option<String> {
        self.track().map(|track| track.to_string())
    }
}

/// The Sonos backend ([`sonos::Sonos`]).
pub trait SonosBackend: Send + 'static {
    fn needs_discovery(&self) -> bool;
    /// Returns the number of groups found. A failure keeps the known groups.
    fn discover(&mut self) -> Result<usize, SonosError>;
    fn groups(&self) -> Vec<Group>;
    fn transport_state(&mut self, group: &Group) -> Result<sonos::TransportState, SonosError>;
    fn source(&mut self, group: &Group) -> Result<Source, SonosError>;
    /// Whether sound comes in on the coordinator's TV input (C9).
    fn tv_has_sound(&mut self, group: &Group) -> Result<bool, SonosError>;
    fn track(&mut self, group: &Group) -> Result<Option<Track>, SonosError>;
    fn group_volume(&mut self, group: &Group) -> Result<u8, SonosError>;
    fn snapshot_group_volume(&mut self, group: &Group) -> Result<(), SonosError>;
    fn set_relative_group_volume(&mut self, group: &Group, delta: i32) -> Result<u8, SonosError>;
    fn play_pause(&mut self, group: &Group) -> Result<PlayPause, SonosError>;
    fn next(&mut self, group: &Group) -> Result<(), SonosError>;
    fn previous(&mut self, group: &Group) -> Result<Previous, SonosError>;
    fn group_mute(&mut self, group: &Group) -> Result<bool, SonosError>;
    fn set_group_mute(&mut self, group: &Group, mute: bool) -> Result<(), SonosError>;
    fn play_mode(&mut self, group: &Group) -> Result<PlayMode, SonosError>;
    /// Switches one half of the play mode; returns the new mode. Refused on
    /// the TV or line-in input, and by sources that cannot (UPnP 712).
    fn switch_play_mode(&mut self, group: &Group, switch: Switch) -> Result<PlayMode, SonosError>;
}

/// Runs the commands on the worker thread. See the module docs.
pub struct PlayerExecutor<S, N> {
    spotify: S,
    /// `None` when Sonos control is off in the config.
    sonos: Option<N>,
    /// The backend while Sonos control is off ([`Command::SetSonos`]).
    parked: Option<N>,
    reply: Box<dyn FnMut(Done) + Send>,
    /// When the topology was last read (discovery or refresh).
    topology_at: Option<Instant>,
    reach: Reach,
    /// [`QUICK_FAILURE`], shorter in tests to make every failure slow.
    quick_failure: Duration,
    /// [`Outcome::SonosStale`] was posted and no discovery ran since.
    stale_reported: bool,
}

impl<S: SpotifyBackend, N: SonosBackend> PlayerExecutor<S, N> {
    pub fn new(spotify: S, sonos: Option<N>, reply: impl FnMut(Done) + Send + 'static) -> Self {
        Self {
            spotify,
            sonos,
            parked: None,
            reply: Box::new(reply),
            topology_at: None,
            reach: Reach::Answering,
            quick_failure: QUICK_FAILURE,
            stale_reported: false,
        }
    }

    fn post(&mut self, outcome: Outcome, started: Instant) {
        (self.reply)(Done { outcome, took: started.elapsed() });
    }

    fn run(&mut self, command: Command) -> Outcome {
        match command {
            Command::Discover => self.discover(true),
            Command::Snapshot(purpose) => Outcome::Snapshot(purpose, self.snapshot()),
            Command::RefreshTopology => self.discover(false),
            Command::ReadVolume(target) => {
                let result = self.read_volume(&target);
                Outcome::VolumeRead(target, result)
            }
            Command::WriteVolume(target, write) => {
                let result = self.write_volume(&target, write);
                Outcome::VolumeWritten(target, result)
            }
            Command::PollVolume(target) => {
                let result = self.read_volume(&target);
                Outcome::VolumePolled(target, result)
            }
            Command::Status(target) => {
                let result = self.status(&target);
                Outcome::Status(target, result)
            }
            Command::PlayPause(target) => {
                let result = self.play_pause(&target);
                Outcome::PlayPaused(target, result)
            }
            Command::Skip(target, skip) => {
                let result = self.skip(&target, skip);
                Outcome::Skipped(target, skip, result)
            }
            Command::Mute(target, restore) => {
                let result = self.mute(&target, restore);
                Outcome::Muted(target, result)
            }
            Command::Switch(target, switch) => {
                let result = self.switch(&target, switch);
                Outcome::Switched(target, switch, result)
            }
            Command::Track(target, id) => {
                let result = self.track(&target);
                Outcome::Track(target, id, result)
            }
            Command::SetSonos(enabled) => {
                self.set_sonos(enabled);
                Outcome::SonosSet(enabled)
            }
        }
    }

    /// Turns Sonos control on or off. Off, the backend (and its known
    /// groups) is set aside; on again, it comes back, and the controller
    /// asks for a discovery.
    pub fn set_sonos(&mut self, enabled: bool) {
        if enabled {
            if self.sonos.is_none() {
                self.sonos = self.parked.take();
                self.reach = Reach::Answering;
                self.topology_at = None;
                self.stale_reported = false;
            }
        } else if let Some(sonos) = self.sonos.take() {
            self.parked = Some(sonos);
        }
    }

    /// Runs a discovery and notes how the Sonos answered ([`Reach`]).
    fn discover(&mut self, asked: bool) -> Outcome {
        let Some(sonos) = self.sonos.as_mut() else {
            return Outcome::Discovered { result: Ok(0), asked, permission_hint: false };
        };
        let started = Instant::now();
        let result = sonos.discover();
        let took = started.elapsed();
        self.topology_at = Some(Instant::now());
        self.stale_reported = false;
        self.reach = match &result {
            Ok(_) => Reach::Answering,
            Err(_) if took < self.quick_failure => Reach::NetworkDown,
            Err(_) => Reach::NotAnswering,
        };
        if let Err(e) = &result {
            let kept = sonos.groups().len();
            debug!("sonos discovery failed in {} ms ({:?}, {kept} group(s) kept): {e}", took.as_millis(), self.reach);
        }
        let permission_hint = result
            .as_ref()
            .err()
            .is_some_and(SonosError::may_need_local_network_permission);
        Outcome::Discovered { result: result.map_err(|e| Failure::from_sonos(&e)), asked, permission_hint }
    }

    /// What `select` needs, and nothing more (SPEC §1): each Sonos group's
    /// transport state and its source (for rules 5 and 7 when it is not
    /// playing; for rule 1 when it plays and the local app runs, as a TV or
    /// line-in input gives way to the playing app), then the local app's
    /// player state, unless a Sonos group plays on another source (rule 1
    /// wins whatever the app does). Only when the app is paused and a
    /// paused group is on Spotify Connect, the tracks of both, for the
    /// same-device exception of rules 4 and 5 ([`Self::read_connect_tracks`]).
    /// An old topology is not re-read here, where it would delay the action,
    /// but flagged in `topology_due`.
    ///
    /// After a failed discovery the known groups are not read (they would
    /// fail, or time out): they come with an unknown state while the network
    /// is down, and as not answering otherwise ([`Reach`]). While the network
    /// is down the discovery runs again first, which costs a few ms.
    fn snapshot(&mut self) -> Snapshot {
        let mut snapshot = Snapshot::default();
        let mut parts = Vec::new();
        let due = match self.reach {
            Reach::Answering => self.sonos.as_ref().is_some_and(N::needs_discovery),
            Reach::NetworkDown => true,
            Reach::NotAnswering => false,
        };
        if self.sonos.is_some() && due {
            let started = Instant::now();
            let outcome = self.discover(false);
            self.post(outcome, started);
        }
        let reach = self.reach;
        let quick_failure = self.quick_failure;
        // No speaker known: a refresh would be a full SSDP search, which only
        // runs on the triggers of SPEC §4. Lost speakers: the controller's
        // retries look for them.
        snapshot.topology_due = reach == Reach::Answering
            && self.sonos.as_ref().is_some_and(|s| !s.groups().is_empty())
            && self.topology_at.is_none_or(|at| at.elapsed() > TOPOLOGY_MAX_AGE);
        // Paused groups on Spotify Connect: (index in `players.sonos`, group).
        let mut connect = Vec::new();
        let app_running = self.spotify.is_running();
        if let Some(sonos) = self.sonos.as_mut() {
            for group in sonos.groups() {
                let name = group.name();
                let coordinator = group.coordinator.uuid.clone();
                snapshot.names.push((coordinator.clone(), name.clone()));
                snapshot.hosts.push(GroupHost {
                    coordinator: coordinator.clone(),
                    host: group.coordinator.host.clone(),
                    speakers: group.members.len(),
                });
                let unreachable = |state| SonosGroup { coordinator: coordinator.clone(), name: name.clone(), state, source: None };
                let started = Instant::now();
                let read = match reach {
                    Reach::Answering => sonos.transport_state(&group),
                    Reach::NetworkDown => {
                        parts.push(format!("{name} unknown (network down)"));
                        snapshot.players.sonos.push(unreachable(TransportState::Unknown));
                        continue;
                    }
                    Reach::NotAnswering => {
                        parts.push(format!("{name} not answering"));
                        snapshot.players.sonos.push(unreachable(TransportState::NotAnswering));
                        continue;
                    }
                };
                let state = match read {
                    Ok(state) => state,
                    Err(e) => {
                        // Failed at once: the network may be down, the group
                        // may still be there. Timed out: it is not.
                        let state = if started.elapsed() < quick_failure {
                            TransportState::Unknown
                        } else {
                            TransportState::NotAnswering
                        };
                        warn!("players: cannot read {name}: {e}");
                        parts.push(format!("{name} unreadable ({state:?})"));
                        snapshot.players.sonos.push(unreachable(state));
                        continue;
                    }
                };
                let playing = state.is_playing();
                // Rules 5 and 7 look at the source of groups not playing; rule
                // 1 at that of playing groups: an input gives way to the
                // playing app, and the TV input without sound never plays
                // (C9: the Arc stays PLAYING with the TV off; ~15 ms more).
                let source = sonos.source(&group).ok();
                let silent = playing
                    && matches!(source, Some(Source::Tv))
                    && sonos.tv_has_sound(&group).is_ok_and(|sound| !sound);
                parts.push(match &source {
                    Some(source) if silent => format!("{name} {state:?} ({source:?}, no sound)"),
                    Some(source) => format!("{name} {state:?} ({source:?})"),
                    None => format!("{name} {state:?}"),
                });
                let source = source.as_ref().map(|s| if silent { GroupSource::SilentInput } else { group_source(s) });
                if !playing && matches!(source, Some(GroupSource::SpotifyConnect(_))) {
                    connect.push((snapshot.players.sonos.len(), group.clone()));
                }
                snapshot.players.sonos.push(SonosGroup {
                    coordinator,
                    name,
                    state: transport_state(&state),
                    source,
                });
            }
        }
        // A group playing on the TV or line-in input gives way to the app
        // if it plays: its state must be read.
        let sonos_playing = snapshot
            .players
            .sonos
            .iter()
            .any(|g| g.state.is_playing() && !matches!(g.source, Some(GroupSource::Input | GroupSource::SilentInput)));
        let mut app_paused = false;
        snapshot.players.local_spotify = if !app_running {
            parts.push("Spotify not running".into());
            LocalSpotify::NotRunning
        } else if sonos_playing {
            // Rule 1 decides: the app's state does not matter, skip the read.
            parts.push("Spotify running (state not read)".into());
            LocalSpotify::Running { playing: false, track: None }
        } else {
            match self.spotify.playing() {
                Ok(playing) => {
                    parts.push(format!("Spotify {}", if playing { "playing" } else { "not playing" }));
                    app_paused = !playing;
                    LocalSpotify::Running { playing, track: None }
                }
                Err(f) if f.kind == FailureKind::SpotifyNotRunning => {
                    parts.push("Spotify not running".into());
                    LocalSpotify::NotRunning
                }
                Err(f) => {
                    parts.push(format!("Spotify unreadable ({})", f.detail));
                    LocalSpotify::Running { playing: false, track: None }
                }
            }
        };
        // The same-device exception of rules 4 and 5 can only apply to a
        // paused app (rule 2 wins otherwise) and a paused group on Spotify
        // Connect. The last target is unknown here: rule 4 with another last
        // target does not need these reads, but they cost ~30 ms at most.
        if app_paused && !connect.is_empty() {
            self.read_connect_tracks(&mut snapshot.players, connect, &mut parts);
        }
        snapshot.summary = parts.join(", ");
        snapshot
    }

    /// The same-device exception of rules 4 and 5 (SPEC §1): does the paused
    /// app drive one of these paused Spotify Connect groups? Reads each
    /// group's track (`GetPositionInfo`, ~12 ms), then as little of the
    /// app's as the comparison needs ([`TrackKey::same_as`]): its track URI
    /// (1 Apple Event, ~17 ms), and its title and artist only when a URI is
    /// missing on either side. Nothing is read from the app when no group knows its
    /// track (a session paused before any playback).
    fn read_connect_tracks(
        &mut self,
        players: &mut Players,
        groups: Vec<(usize, Group)>,
        parts: &mut Vec<String>,
    ) {
        let Some(sonos) = self.sonos.as_mut() else {
            return;
        };
        let mut tracks = Vec::new();
        for (index, group) in groups {
            let name = &players.sonos[index].name;
            let track = match sonos.track(&group) {
                Ok(track) => track.map(track_key),
                Err(e) => {
                    debug!("players: cannot read the track of {name}: {e}");
                    None
                }
            };
            parts.push(format!(
                "{name} Connect track {}",
                track.as_ref().map_or_else(|| "unknown".to_owned(), TrackKey::to_string)
            ));
            if let Some(track) = track {
                tracks.push(track.clone());
                players.sonos[index].source = Some(GroupSource::SpotifyConnect(Some(track)));
            }
        }
        if tracks.is_empty() {
            return;
        }
        let app = self.app_track(&tracks);
        parts.push(format!("Spotify track {app}"));
        if let LocalSpotify::Running { track, .. } = &mut players.local_spotify {
            *track = Some(app);
        }
    }

    /// The app's track, read as far as comparing it with `groups` needs
    /// ([`TrackKey::same_as`]): its URI when a group has one, then its title
    /// and artist when a URI is missing on either side.
    fn app_track(&mut self, groups: &[TrackKey]) -> TrackKey {
        let mut app = TrackKey::default();
        if groups.iter().any(|t| t.uri.is_some()) {
            app.uri = self.spotify.track_id().unwrap_or_else(|f| {
                debug!("players: app track id unknown: {}", f.detail);
                None
            });
        }
        if app.uri.is_none() || groups.iter().any(|t| t.uri.is_none()) {
            match self.spotify.now_playing() {
                Ok(now) => (app.title, app.artist) = (now.title, now.artist),
                Err(f) => debug!("players: app track unknown: {}", f.detail),
            }
        }
        app
    }

    /// Does the local app drive this Spotify Connect group, on `track`? The
    /// same test as the same-device exception (SPEC §1): the app shows the
    /// group's track. The app then knows the group's shuffle and repeat,
    /// which the group itself always reports as `NORMAL` (SPEC §4).
    fn app_drives(&mut self, track: Option<Track>) -> bool {
        let Some(group) = track.map(track_key) else {
            debug!("Connect: group track unknown, shuffle and repeat locked");
            return false;
        };
        if !self.spotify.is_running() {
            debug!("Connect: Spotify not running, shuffle and repeat locked");
            return false;
        }
        let app = self.app_track(std::slice::from_ref(&group));
        let drives = app.same_as(&group);
        debug!(
            "Connect: group track {group}, app track {app}: {}",
            if drives { "the app drives the group" } else { "driven elsewhere, shuffle and repeat locked" }
        );
        drives
    }

    /// Shuffle or repeat of the local app, read then written the other way.
    fn switch_app(&mut self, switch: Switch) -> Result<bool, Failure> {
        if !self.spotify.can_switch(switch) {
            return Err(Failure::new(Text::SonosUnsupportedSource.get(), format!("the Spotify app cannot switch {switch:?} here")));
        }
        let on = !self.spotify.switch(switch)?;
        self.spotify.set_switch(switch, on)?;
        Ok(on)
    }

    /// The group whose coordinator is `coordinator`, re-reading the topology
    /// once if it is not known.
    fn group(&mut self, coordinator: &str) -> Result<Group, Failure> {
        let find = |sonos: &N| sonos.groups().into_iter().find(|g| g.coordinator.uuid == coordinator);
        let Some(sonos) = self.sonos.as_ref() else {
            return Err(Failure::new(Text::SonosUnreachable.get(), "Sonos control is off"));
        };
        if let Some(group) = find(sonos) {
            return Ok(group);
        }
        let started = Instant::now();
        let outcome = self.discover(false);
        self.post(outcome, started);
        self.sonos
            .as_ref()
            .and_then(find)
            .ok_or_else(|| Failure::new(Text::SonosUnreachable.get(), format!("no group led by {coordinator} any more")))
    }

    /// Runs a call on the group of `coordinator`, and maps its error.
    fn on_group<T>(
        &mut self,
        coordinator: &str,
        call: impl FnOnce(&mut N, &Group) -> Result<T, SonosError>,
    ) -> Result<T, Failure> {
        let group = self.group(coordinator)?;
        let sonos = self.sonos.as_mut().expect("group() checked that Sonos is on");
        call(sonos, &group).map_err(|e| self.sonos_failure(&e))
    }

    fn sonos_failure(&mut self, error: &SonosError) -> Failure {
        if matches!(error, SonosError::Upnp { .. }) {
            // UPnP 701: the group may have a new coordinator.
            self.topology_at = None;
        }
        Failure::from_sonos(error)
    }

    fn read_volume(&mut self, target: &Target) -> Result<u8, Failure> {
        match target {
            Target::Sonos(id) => self.on_group(id, |s, g| s.group_volume(g)),
            Target::LocalSpotify => self.spotify.volume(),
            Target::SpotifyApi(_) => Err(api_unavailable()),
        }
    }

    /// The target's state for the tray: a Sonos group's transport state,
    /// source (no commands on the TV or line-in input), title, group
    /// volume, mute and play mode (~70 ms), the play mode read from the app
    /// on Spotify Connect ([`Self::app_drives`]); the local app's player
    /// state, title, volume, shuffle and repeat (~100 ms). Only a failure
    /// to read the state fails the whole read.
    fn status(&mut self, target: &Target) -> Result<Status, Failure> {
        use crate::tray::Transport;
        match target {
            Target::Sonos(id) => {
                let (mut status, connect) = self.on_group(id, |s, g| {
                    let state = transport_state(&s.transport_state(g)?);
                    let source = s.source(g);
                    let input = matches!(source, Ok(Source::Tv | Source::LineIn));
                    let connect = source.as_ref().is_ok_and(Source::is_spotify_connect);
                    let transport = match state {
                        _ if input => Transport::NoControls,
                        state if state.is_playing() => Transport::Playing,
                        _ => Transport::Paused,
                    };
                    let track = if input { None } else { s.track(g).unwrap_or(None) };
                    let volume = s.group_volume(g).ok();
                    let muted = s.group_mute(g).ok();
                    // Spotify Connect: the group's play mode is always NORMAL.
                    let mode = if input || connect { None } else { s.play_mode(g).ok() };
                    let shuffle = mode.map(|m| Switch::Shuffle.of(m));
                    let repeat = mode.map(|m| Switch::Repeat.of(m));
                    let status = Status { transport, track, volume, muted, shuffle, repeat, ..Status::default() };
                    Ok((status, connect))
                })?;
                if connect {
                    if self.app_drives(status.track.clone()) {
                        status.shuffle_locked = !self.spotify.can_switch(Switch::Shuffle);
                        if !status.shuffle_locked {
                            status.shuffle = self.spotify.switch(Switch::Shuffle).ok();
                        }
                        status.repeat = self.spotify.switch(Switch::Repeat).ok();
                    } else {
                        status.switches_locked = true;
                    }
                }
                Ok(status)
            }
            Target::LocalSpotify => {
                let playing = self.spotify.playing()?;
                let track = self.spotify.now_playing().ok().and_then(|now| now.track());
                let volume = self.spotify.volume().ok();
                let shuffle_locked = !self.spotify.can_switch(Switch::Shuffle);
                let shuffle = if shuffle_locked { None } else { self.spotify.switch(Switch::Shuffle).ok() };
                let repeat = self.spotify.switch(Switch::Repeat).ok();
                let transport = if playing { Transport::Playing } else { Transport::Paused };
                Ok(Status { transport, track, volume, muted: None, shuffle, repeat, switches_locked: false, shuffle_locked })
            }
            Target::SpotifyApi(_) => Err(api_unavailable()),
        }
    }

    fn write_volume(&mut self, target: &Target, write: VolumeWrite) -> Result<Option<u8>, Failure> {
        match (target, write) {
            (Target::Sonos(id), VolumeWrite::Relative { snapshot, delta }) => self.on_group(id, |s, g| {
                if snapshot {
                    // Volume ± unmutes, from the volume kept (SPEC §4).
                    if s.group_mute(g)? {
                        s.set_group_mute(g, false)?;
                    }
                    s.snapshot_group_volume(g)?;
                }
                s.set_relative_group_volume(g, delta).map(Some)
            }),
            (Target::LocalSpotify, VolumeWrite::Absolute(volume)) => {
                self.spotify.set_volume(volume).map(|()| None)
            }
            (Target::SpotifyApi(_), _) => Err(api_unavailable()),
            (target, write) => Err(Failure::new(
                Text::ActionFailed.get(),
                format!("{write:?} does not fit {target:?}"),
            )),
        }
    }

    fn play_pause(&mut self, target: &Target) -> Result<Toggled, Failure> {
        match target {
            Target::Sonos(id) => self.on_group(id, |s, g| s.play_pause(g)).map(|done| match done {
                PlayPause::Play => Toggled::Playing,
                PlayPause::Pause => Toggled::Paused,
            }),
            Target::LocalSpotify => {
                // `playpause` toggles without telling: read the state first.
                let was_playing = self.spotify.playing()?;
                self.spotify.play_pause()?;
                Ok(if was_playing { Toggled::Paused } else { Toggled::Playing })
            }
            Target::SpotifyApi(_) => Err(api_unavailable()),
        }
    }

    fn skip(&mut self, target: &Target, skip: Skip) -> Result<Skipped, Failure> {
        match target {
            Target::Sonos(id) => {
                let before = match self.on_group(id, |s, g| s.track(g)) {
                    Ok(track) => track.map(|t| t.to_string()),
                    Err(f) => {
                        debug!("title before {skip:?} unknown: {}", f.detail);
                        None
                    }
                };
                let restarted = match skip {
                    Skip::Next => self.on_group(id, |s, g| s.next(g)).map(|()| false)?,
                    Skip::Previous => {
                        self.on_group(id, |s, g| s.previous(g)).map(|p| p == Previous::Restart)?
                    }
                };
                Ok(Skipped { restarted, before })
            }
            Target::LocalSpotify => {
                let now = match self.spotify.now_playing() {
                    Ok(now) => now,
                    Err(f) if f.kind == FailureKind::SpotifyNotRunning => return Err(f),
                    Err(f) => {
                        debug!("title before {skip:?} unknown: {}", f.detail);
                        NowPlaying::default()
                    }
                };
                let restarted = match skip {
                    Skip::Next => {
                        self.spotify.next()?;
                        false
                    }
                    Skip::Previous => {
                        // The app restarts the track itself after ~3 s of
                        // play (SPEC §4): predicted here for the OSD.
                        self.spotify.previous()?;
                        sonos::previous_action(now.position) == Previous::Restart
                    }
                };
                Ok(Skipped { restarted, before: now.display() })
            }
            Target::SpotifyApi(_) => Err(api_unavailable()),
        }
    }

    /// Sonos: the group's mute, switched (its volume is kept). The app:
    /// volume 0, or back to `restore` from 0.
    fn mute(&mut self, target: &Target, restore: u8) -> Result<MuteChange, Failure> {
        match target {
            Target::Sonos(id) => self.on_group(id, |s, g| {
                let muted = !s.group_mute(g)?;
                s.set_group_mute(g, muted)?;
                let volume = if muted { None } else { s.group_volume(g).ok() };
                Ok(MuteChange { muted, volume, previous: None })
            }),
            Target::LocalSpotify => match self.spotify.volume()? {
                0 => {
                    let restore = restore.clamp(1, 100);
                    self.spotify.set_volume(restore)?;
                    Ok(MuteChange { muted: false, volume: Some(restore), previous: None })
                }
                previous => {
                    self.spotify.set_volume(0)?;
                    Ok(MuteChange { muted: true, volume: Some(0), previous: Some(previous) })
                }
            },
            Target::SpotifyApi(_) => Err(api_unavailable()),
        }
    }

    /// Shuffle or repeat, read then written the other way. A Sonos group on
    /// Spotify Connect takes `SetPlayMode` but always reads `NORMAL` (SPEC
    /// §4): the switch goes through the local app when it drives the group,
    /// and is refused otherwise.
    fn switch(&mut self, target: &Target, switch: Switch) -> Result<bool, Failure> {
        match target {
            Target::Sonos(id) => {
                let connect = self.on_group(id, |s, g| {
                    let source = s.source(g)?;
                    Ok(source.is_spotify_connect().then(|| (source, s.track(g).unwrap_or(None))))
                })?;
                let Some((source, track)) = connect else {
                    return self.on_group(id, |s, g| s.switch_play_mode(g, switch)).map(|mode| switch.of(mode));
                };
                if self.app_drives(track) {
                    self.switch_app(switch)
                } else {
                    Err(Failure::from_sonos(&SonosError::UnsupportedSource(source)))
                }
            }
            Target::LocalSpotify => self.switch_app(switch),
            Target::SpotifyApi(_) => Err(api_unavailable()),
        }
    }

    fn track(&mut self, target: &Target) -> Result<Option<Track>, Failure> {
        match target {
            Target::Sonos(id) => self.on_group(id, |s, g| s.track(g)),
            Target::LocalSpotify => self.spotify.now_playing().map(|now| now.track()),
            Target::SpotifyApi(_) => Err(api_unavailable()),
        }
    }

    /// After each command: a speaker that stopped answering asks for a new
    /// discovery, which the controller queues behind its own commands. Not
    /// news after a failed discovery: the controller is already retrying.
    fn report_stale(&mut self) {
        let stale = self.reach == Reach::Answering && self.sonos.as_ref().is_some_and(N::needs_discovery);
        if stale && !self.stale_reported {
            self.stale_reported = true;
            info!("sonos: a speaker stopped answering, discovery due");
            self.post(Outcome::SonosStale, Instant::now());
        }
    }
}

impl<S: SpotifyBackend, N: SonosBackend> Executor for PlayerExecutor<S, N> {
    type Command = Command;

    fn execute(&mut self, command: Command) {
        let started = Instant::now();
        debug!("worker: {command:?}");
        let outcome = self.run(command);
        self.post(outcome, started);
        self.report_stale();
    }
}

/// A group's track, as the same-device exception compares it.
fn track_key(track: Track) -> TrackKey {
    TrackKey { uri: track.uri, title: Some(track.title), artist: track.artist }
}

/// The source as rules 5 and 7 see it.
fn group_source(source: &Source) -> GroupSource {
    match source {
        Source::None => GroupSource::Empty,
        Source::Tv | Source::LineIn => GroupSource::Input,
        source if source.is_spotify_connect() => GroupSource::SpotifyConnect(None),
        _ => GroupSource::Media,
    }
}

fn transport_state(state: &sonos::TransportState) -> TransportState {
    match state {
        sonos::TransportState::Playing => TransportState::Playing,
        sonos::TransportState::Transitioning => TransportState::Transitioning,
        sonos::TransportState::Paused => TransportState::Paused,
        // Nothing to play, or a state we do not know: whether Play can resume
        // it is up to the source (rule 7).
        sonos::TransportState::Stopped
        | sonos::TransportState::NoMedia
        | sonos::TransportState::Other(_) => TransportState::Stopped,
    }
}

/// API mode targets come with milestone E: `select` never picks one before.
fn api_unavailable() -> Failure {
    Failure::new(Text::ActionFailed.get(), "the Spotify API backend is not available yet")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sonos::Speaker;
    use std::collections::VecDeque;
    use std::sync::mpsc::{self, Receiver};
    use std::sync::{Arc, Mutex};

    type Calls = Arc<Mutex<Vec<String>>>;

    fn log(calls: &Calls, call: impl Into<String>) {
        calls.lock().unwrap().push(call.into());
    }

    #[derive(Default)]
    struct FakeSpotify {
        running: bool,
        playing: bool,
        volume: u8,
        now: NowPlaying,
        track_id: Option<String>,
        shuffle: bool,
        repeat: bool,
        /// Shuffle cannot be read or changed (Spotify on Windows).
        no_shuffle: bool,
        /// Failure returned by the next command (not by reads).
        fail_next: Option<Failure>,
        calls: Calls,
    }

    impl FakeSpotify {
        fn check(&mut self, call: &str) -> Result<(), Failure> {
            log(&self.calls, format!("spotify {call}"));
            if !self.running {
                return Err(Failure {
                    kind: FailureKind::SpotifyNotRunning,
                    message: "Spotify n'est pas lancé".into(),
                    detail: "not running".into(),
                });
            }
            Ok(())
        }

        fn command(&mut self, call: &str) -> Result<(), Failure> {
            self.check(call)?;
            self.fail_next.take().map_or(Ok(()), Err)
        }
    }

    impl SpotifyBackend for FakeSpotify {
        fn is_running(&mut self) -> bool {
            self.running
        }
        fn can_switch(&self, switch: Switch) -> bool {
            !(self.no_shuffle && switch == Switch::Shuffle)
        }
        fn playing(&mut self) -> Result<bool, Failure> {
            self.check("playing")?;
            Ok(self.playing)
        }
        fn now_playing(&mut self) -> Result<NowPlaying, Failure> {
            self.check("now_playing")?;
            Ok(self.now.clone())
        }
        fn track_id(&mut self) -> Result<Option<String>, Failure> {
            self.check("track_id")?;
            Ok(self.track_id.clone())
        }
        fn volume(&mut self) -> Result<u8, Failure> {
            self.check("volume")?;
            Ok(self.volume)
        }
        fn set_volume(&mut self, volume: u8) -> Result<(), Failure> {
            self.command(&format!("set_volume {volume}"))?;
            self.volume = volume;
            Ok(())
        }
        fn play_pause(&mut self) -> Result<(), Failure> {
            self.command("play_pause")?;
            self.playing = !self.playing;
            Ok(())
        }
        fn next(&mut self) -> Result<(), Failure> {
            self.command("next")
        }
        fn previous(&mut self) -> Result<(), Failure> {
            self.command("previous")
        }
        fn switch(&mut self, switch: Switch) -> Result<bool, Failure> {
            self.check(&format!("{switch:?}"))?;
            Ok(match switch {
                Switch::Shuffle => self.shuffle,
                Switch::Repeat => self.repeat,
            })
        }
        fn set_switch(&mut self, switch: Switch, on: bool) -> Result<(), Failure> {
            self.command(&format!("set {switch:?} {on}"))?;
            match switch {
                Switch::Shuffle => self.shuffle = on,
                Switch::Repeat => self.repeat = on,
            }
            Ok(())
        }
    }

    struct FakeGroup {
        group: Group,
        state: sonos::TransportState,
        source: Source,
        volume: u8,
        track: Option<Track>,
        position: Option<Duration>,
        muted: bool,
        mode: PlayMode,
        /// The TV input's sound (C9).
        tv_sound: bool,
    }

    #[derive(Default)]
    struct FakeSonos {
        stale: bool,
        /// Result of each discovery, in turn; then the current groups (an
        /// error while `offline`). A failure keeps the groups, as the real one.
        discoveries: VecDeque<Result<(), SonosError>>,
        groups: Vec<FakeGroup>,
        /// Error returned by the next call to a speaker.
        fail_next: Option<SonosError>,
        /// Wi-Fi off: every call and discovery fails (ENETUNREACH).
        offline: bool,
        calls: Calls,
    }

    impl FakeSonos {
        fn call(&mut self, call: String) -> Result<(), SonosError> {
            log(&self.calls, format!("sonos {call}"));
            if self.offline {
                self.stale = true;
                return Err(network_unreachable());
            }
            match self.fail_next.take() {
                Some(e) => {
                    if e.is_unreachable() {
                        self.stale = true;
                    }
                    Err(e)
                }
                None => Ok(()),
            }
        }

        fn get(&mut self, group: &Group, call: &str) -> Result<&mut FakeGroup, SonosError> {
            self.call(format!("{call} {}", group.coordinator.uuid))?;
            let uuid = &group.coordinator.uuid;
            Ok(self.groups.iter_mut().find(|g| &g.group.coordinator.uuid == uuid).expect("known group"))
        }
    }

    impl SonosBackend for FakeSonos {
        fn needs_discovery(&self) -> bool {
            self.stale
        }
        fn discover(&mut self) -> Result<usize, SonosError> {
            log(&self.calls, "sonos discover");
            self.stale = false;
            let offline = || {
                let down = std::io::Error::from(std::io::ErrorKind::NetworkUnreachable);
                Err(SonosError::Discovery(down))
            };
            let result = self.discoveries.pop_front().unwrap_or_else(|| if self.offline { offline() } else { Ok(()) });
            result.map(|()| self.groups.len())
        }
        fn groups(&self) -> Vec<Group> {
            self.groups.iter().map(|g| g.group.clone()).collect()
        }
        fn transport_state(&mut self, group: &Group) -> Result<sonos::TransportState, SonosError> {
            Ok(self.get(group, "transport_state")?.state.clone())
        }
        fn source(&mut self, group: &Group) -> Result<Source, SonosError> {
            Ok(self.get(group, "source")?.source.clone())
        }
        fn tv_has_sound(&mut self, group: &Group) -> Result<bool, SonosError> {
            Ok(self.get(group, "tv_has_sound")?.tv_sound)
        }
        fn track(&mut self, group: &Group) -> Result<Option<Track>, SonosError> {
            Ok(self.get(group, "track")?.track.clone())
        }
        fn group_volume(&mut self, group: &Group) -> Result<u8, SonosError> {
            Ok(self.get(group, "group_volume")?.volume)
        }
        fn snapshot_group_volume(&mut self, group: &Group) -> Result<(), SonosError> {
            self.get(group, "snapshot_group_volume").map(drop)
        }
        fn set_relative_group_volume(&mut self, group: &Group, delta: i32) -> Result<u8, SonosError> {
            let g = self.get(group, &format!("set_relative_group_volume {delta:+}"))?;
            g.volume = (i32::from(g.volume) + delta).clamp(0, 100) as u8;
            Ok(g.volume)
        }
        fn play_pause(&mut self, group: &Group) -> Result<PlayPause, SonosError> {
            let g = self.get(group, "play_pause")?;
            if !g.source.supports_transport() {
                return Err(SonosError::UnsupportedSource(g.source.clone()));
            }
            Ok(if g.state.is_playing() {
                g.state = sonos::TransportState::Paused;
                PlayPause::Pause
            } else {
                g.state = sonos::TransportState::Playing;
                PlayPause::Play
            })
        }
        fn next(&mut self, group: &Group) -> Result<(), SonosError> {
            self.get(group, "next").map(drop)
        }
        fn previous(&mut self, group: &Group) -> Result<Previous, SonosError> {
            let position = self.get(group, "previous")?.position;
            Ok(sonos::previous_action(position))
        }
        fn group_mute(&mut self, group: &Group) -> Result<bool, SonosError> {
            Ok(self.get(group, "group_mute")?.muted)
        }
        fn set_group_mute(&mut self, group: &Group, mute: bool) -> Result<(), SonosError> {
            self.get(group, &format!("set_group_mute {mute}"))?.muted = mute;
            Ok(())
        }
        fn play_mode(&mut self, group: &Group) -> Result<PlayMode, SonosError> {
            Ok(self.get(group, "play_mode")?.mode)
        }
        fn switch_play_mode(&mut self, group: &Group, switch: Switch) -> Result<PlayMode, SonosError> {
            let g = self.get(group, &format!("switch_play_mode {switch:?}"))?;
            if !g.source.supports_transport() {
                return Err(SonosError::UnsupportedSource(g.source.clone()));
            }
            g.mode = match switch {
                Switch::Shuffle => g.mode.with_shuffle_switched(),
                Switch::Repeat => g.mode.with_repeat_switched(),
            };
            Ok(g.mode)
        }
    }

    fn speaker(uuid: &str, room: &str) -> Speaker {
        Speaker { uuid: uuid.into(), room: room.into(), host: format!("{room}:1400") }
    }

    fn group(uuid: &str, rooms: &[&str], state: sonos::TransportState, source: Source) -> FakeGroup {
        let members: Vec<Speaker> = rooms.iter().enumerate().map(|(i, r)| speaker(&format!("{uuid}{i}"), r)).collect();
        let mut coordinator = members[0].clone();
        coordinator.uuid = uuid.into();
        FakeGroup {
            group: Group { id: format!("{uuid}:1"), coordinator, members },
            state,
            source,
            volume: 40,
            track: Some(Track { title: "Clair de lune".into(), artist: Some("Debussy".into()), uri: None }),
            position: Some(Duration::from_secs(10)),
            muted: false,
            mode: PlayMode { shuffle: false, repeat: sonos::Repeat::Off },
            tv_sound: true,
        }
    }

    fn unreachable() -> SonosError {
        SonosError::Unreachable {
            host: "One:1400".into(),
            action: "GetTransportInfo",
            detail: "timed out".into(),
            host_unreachable: false,
        }
    }

    fn network_unreachable() -> SonosError {
        SonosError::Unreachable {
            host: "One:1400".into(),
            action: "GetTransportInfo",
            detail: "Network is unreachable (os error 51)".into(),
            host_unreachable: false,
        }
    }

    struct Harness {
        executor: PlayerExecutor<FakeSpotify, FakeSonos>,
        done: Receiver<Done>,
        calls: Calls,
    }

    impl Harness {
        fn new(spotify: FakeSpotify, sonos: Option<FakeSonos>) -> Self {
            let calls: Calls = Arc::default();
            let spotify = FakeSpotify { calls: calls.clone(), ..spotify };
            let sonos = sonos.map(|s| FakeSonos { calls: calls.clone(), ..s });
            let (tx, done) = mpsc::channel();
            let executor = PlayerExecutor::new(spotify, sonos, move |d| tx.send(d).unwrap());
            Self { executor, done, calls }
        }

        /// Runs a command; returns every outcome it posted, in order.
        fn run(&mut self, command: Command) -> Vec<Outcome> {
            self.calls.lock().unwrap().clear();
            self.executor.execute(command);
            self.done.try_iter().map(|d| d.outcome).collect()
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn sonos(&mut self) -> &mut FakeSonos {
            self.executor.sonos.as_mut().unwrap()
        }
    }

    use sonos::TransportState as Ts;

    const ARC: &str = "RINCON_ARC";

    fn arc_playing() -> FakeSonos {
        FakeSonos { groups: vec![group(ARC, &["One", "Arc Ultra"], Ts::Playing, Source::Queue)], ..FakeSonos::default() }
    }

    fn arc() -> Target {
        Target::Sonos(ARC.into())
    }

    fn only_snapshot(outcomes: Vec<Outcome>) -> Snapshot {
        match outcomes.as_slice() {
            [Outcome::Snapshot(SnapshotPurpose::Action, s)] => s.clone(),
            other => panic!("expected one snapshot, got {other:?}"),
        }
    }

    // ---- Snapshot ----

    #[test]
    fn snapshot_skips_the_app_when_a_sonos_group_plays() {
        let spotify = FakeSpotify { running: true, playing: true, ..FakeSpotify::default() };
        let mut h = Harness::new(spotify, Some(arc_playing()));
        h.executor.topology_at = Some(Instant::now());
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        // The app runs: the source tells whether the group gives way to it.
        assert_eq!(h.calls(), ["sonos transport_state RINCON_ARC", "sonos source RINCON_ARC"]);
        assert_eq!(
            s.players.sonos,
            [SonosGroup {
                coordinator: ARC.into(),
                name: "Arc Ultra + One".into(),
                state: TransportState::Playing,
                source: Some(GroupSource::Media),
            }]
        );
        assert_eq!(s.names, [(ARC.to_owned(), "Arc Ultra + One".to_owned())]);
        assert_eq!(s.players.local_spotify, LocalSpotify::Running { playing: false, track: None });
    }

    /// The source of a playing group is read even without the app: on the
    /// TV input, its sound decides whether it plays (C9).
    #[test]
    fn snapshot_reads_the_source_of_a_playing_group_without_the_app() {
        let mut h = Harness::new(FakeSpotify::default(), Some(arc_playing()));
        h.executor.topology_at = Some(Instant::now());
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        assert_eq!(h.calls(), ["sonos transport_state RINCON_ARC", "sonos source RINCON_ARC"]);
        assert_eq!(s.players.sonos[0].source, Some(GroupSource::Media));
        assert_eq!(s.players.local_spotify, LocalSpotify::NotRunning);
    }

    /// The Arc stays PLAYING on its TV input with the TV off: without sound
    /// it never plays for rule 1 (decision of 13/12/2026, C9), and the paused
    /// app is the target; with sound, it plays as before.
    #[test]
    fn snapshot_reads_the_sound_of_a_playing_tv_input() {
        use crate::control::target::Rule;
        for sound in [false, true] {
            let mut tv = group(ARC, &["Arc Ultra"], Ts::Playing, Source::Tv);
            tv.tv_sound = sound;
            let sonos = FakeSonos { groups: vec![tv], ..FakeSonos::default() };
            let spotify = FakeSpotify { running: true, playing: false, ..FakeSpotify::default() };
            let mut h = Harness::new(spotify, Some(sonos));
            h.executor.topology_at = Some(Instant::now());
            let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
            assert_eq!(
                h.calls(),
                ["sonos transport_state RINCON_ARC", "sonos source RINCON_ARC", "sonos tv_has_sound RINCON_ARC", "spotify playing"]
            );
            let chosen = crate::control::target::select(&s.players, None).unwrap();
            if sound {
                assert_eq!(s.players.sonos[0].source, Some(GroupSource::Input));
                assert_eq!((chosen.target, chosen.rule), (arc(), Rule::SonosPlaying));
            } else {
                assert_eq!(s.players.sonos[0].source, Some(GroupSource::SilentInput));
                assert!(s.summary.contains("(Tv, no sound)"), "{}", s.summary);
                assert_eq!((chosen.target, chosen.rule), (Target::LocalSpotify, Rule::LocalSpotifyRunning));
            }
        }
        // The line-in input has no such reading.
        let sonos = FakeSonos { groups: vec![group(ARC, &["Arc Ultra"], Ts::Playing, Source::LineIn)], ..FakeSonos::default() };
        let mut h = Harness::new(FakeSpotify::default(), Some(sonos));
        h.executor.topology_at = Some(Instant::now());
        h.run(Command::Snapshot(SnapshotPurpose::Action));
        assert_eq!(h.calls(), ["sonos transport_state RINCON_ARC", "sonos source RINCON_ARC"]);
    }

    #[test]
    fn snapshot_reads_the_app_when_only_an_input_plays() {
        use crate::control::target::Rule;
        // The Arc stays PLAYING on the TV input, TV off (decision of 12/12/2026).
        for input in [Source::Tv, Source::LineIn] {
            let tv = input == Source::Tv;
            let sonos = FakeSonos { groups: vec![group(ARC, &["Arc Ultra"], Ts::Playing, input)], ..FakeSonos::default() };
            let spotify = FakeSpotify { running: true, playing: true, ..FakeSpotify::default() };
            let mut h = Harness::new(spotify, Some(sonos));
            h.executor.topology_at = Some(Instant::now());
            let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
            let sound = if tv { vec!["sonos tv_has_sound RINCON_ARC"] } else { vec![] };
            let expected: Vec<&str> = ["sonos transport_state RINCON_ARC", "sonos source RINCON_ARC"]
                .into_iter()
                .chain(sound)
                .chain(["spotify playing"])
                .collect();
            assert_eq!(h.calls(), expected);
            assert_eq!(s.players.sonos[0].source, Some(GroupSource::Input));
            assert_eq!(s.players.local_spotify, LocalSpotify::Running { playing: true, track: None });
            let chosen = crate::control::target::select(&s.players, Some(&arc())).unwrap();
            assert_eq!((chosen.target, chosen.rule), (Target::LocalSpotify, Rule::LocalSpotifyPlaying));
        }
    }

    #[test]
    fn snapshot_reads_the_source_of_paused_groups_and_the_app_state() {
        let mut sonos = FakeSonos::default();
        sonos.groups.push(group("RINCON_A", &["Arc"], Ts::Paused, Source::None));
        sonos.groups.push(group("RINCON_B", &["Bureau"], Ts::Stopped, Source::Stream));
        sonos.groups.push(group("RINCON_C", &["Cinéma"], Ts::Paused, Source::Tv));
        sonos.groups.push(group("RINCON_D", &["Disques"], Ts::Paused, Source::LineIn));
        sonos.groups.push(group("RINCON_E", &["Entrée"], Ts::Paused, spotify_connect()));
        // The app plays: rule 2 wins, the Connect tracks are not read.
        let spotify = FakeSpotify { running: true, playing: true, ..FakeSpotify::default() };
        let mut h = Harness::new(spotify, Some(sonos));
        h.executor.topology_at = Some(Instant::now());
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        let mut expected = Vec::new();
        for id in "ABCDE".chars() {
            expected.push(format!("sonos transport_state RINCON_{id}"));
            expected.push(format!("sonos source RINCON_{id}"));
        }
        expected.push("spotify playing".into());
        assert_eq!(h.calls(), expected);
        let sources: Vec<_> = s.players.sonos.iter().map(|g| g.source.clone()).collect();
        assert_eq!(
            sources,
            [
                Some(GroupSource::Empty),
                Some(GroupSource::Media),
                Some(GroupSource::Input),
                Some(GroupSource::Input),
                Some(GroupSource::SpotifyConnect(None)),
            ]
        );
        assert_eq!(s.players.sonos[1].state, TransportState::Stopped);
        assert_eq!(s.players.local_spotify, LocalSpotify::Running { playing: true, track: None });
    }

    fn spotify_connect() -> Source {
        Source::App("spotify".into())
    }

    const URI: &str = "spotify:track:6b6VMblT0uECqqifTi4o7H";

    /// « Arc Ultra + One » paused on Spotify Connect, on the track `URI`; the
    /// app paused on `app_uri`.
    fn paused_connect(app_uri: Option<&str>) -> Harness {
        let mut arc = group(ARC, &["One", "Arc Ultra"], Ts::Paused, spotify_connect());
        let (title, artist) = (Some("Everflow".to_owned()), Some("PROJECT ACES".to_owned()));
        arc.track = Some(Track { title: "Everflow".into(), artist: artist.clone(), uri: Some(URI.into()) });
        let sonos = FakeSonos { groups: vec![arc], ..FakeSonos::default() };
        let now = NowPlaying { position: None, title, artist };
        let track_id = app_uri.map(Into::into);
        let spotify = FakeSpotify { running: true, track_id, now, ..FakeSpotify::default() };
        let mut h = Harness::new(spotify, Some(sonos));
        h.executor.topology_at = Some(Instant::now());
        h
    }

    #[test]
    fn snapshot_reads_both_tracks_when_the_app_may_drive_a_paused_sonos() {
        let mut h = paused_connect(Some(URI));
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        assert_eq!(
            h.calls(),
            [
                "sonos transport_state RINCON_ARC",
                "sonos source RINCON_ARC",
                "spotify playing",
                "sonos track RINCON_ARC",
                "spotify track_id",
            ],
            "the URIs are enough: no title read from the app"
        );
        let track = TrackKey {
            uri: Some(URI.into()),
            title: Some("Everflow".into()),
            artist: Some("PROJECT ACES".into()),
        };
        assert_eq!(s.players.sonos[0].source, Some(GroupSource::SpotifyConnect(Some(track))));
        let app = TrackKey { uri: Some(URI.into()), ..TrackKey::default() };
        assert_eq!(s.players.local_spotify, LocalSpotify::Running { playing: false, track: Some(app) });
        assert!(s.summary.contains(&format!("Arc Ultra + One Connect track {URI}")), "{}", s.summary);
        assert!(s.summary.contains(&format!("Spotify track {URI}")), "{}", s.summary);
        let chosen = crate::control::target::select(&s.players, None).unwrap();
        assert_eq!((chosen.target, chosen.rule), (arc(), crate::control::target::Rule::LocalSpotifyOnSonos));
    }

    #[test]
    fn snapshot_falls_back_to_title_and_artist_without_an_app_uri() {
        let mut h = paused_connect(None);
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        assert_eq!(&h.calls()[3..], ["sonos track RINCON_ARC", "spotify track_id", "spotify now_playing"]);
        let chosen = crate::control::target::select(&s.players, None).unwrap();
        assert_eq!(chosen.target, arc());

        // No URI on the Sonos side: the app's is not even asked for.
        let mut h = paused_connect(Some(URI));
        h.sonos().groups[0].track.as_mut().unwrap().uri = None;
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        assert_eq!(&h.calls()[3..], ["sonos track RINCON_ARC", "spotify now_playing"]);
        assert_eq!(crate::control::target::select(&s.players, None).unwrap().target, arc());
    }

    #[test]
    fn snapshot_skips_the_tracks_when_they_cannot_matter() {
        let tracks_read = |h: &Harness| h.calls().iter().any(|c| c.contains("track"));
        // The Sonos session has no track yet (paused before any playback):
        // nothing to compare, the app is not asked.
        let mut h = paused_connect(Some(URI));
        h.sonos().groups[0].track = None;
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        assert_eq!(h.calls().last().map(String::as_str), Some("sonos track RINCON_ARC"));
        assert!(matches!(s.players.local_spotify, LocalSpotify::Running { track: None, .. }));
        // The app plays (rule 2), is closed, or a group plays (rule 1).
        let mut h = paused_connect(Some(URI));
        h.executor.spotify.playing = true;
        h.run(Command::Snapshot(SnapshotPurpose::Action));
        assert!(!tracks_read(&h), "{:?}", h.calls());
        let mut h = paused_connect(Some(URI));
        h.executor.spotify.running = false;
        h.run(Command::Snapshot(SnapshotPurpose::Action));
        assert!(!tracks_read(&h), "{:?}", h.calls());
        let mut h = paused_connect(Some(URI));
        h.sonos().groups.push(group("RINCON_BED", &["Bedroom"], Ts::Playing, Source::Queue));
        h.run(Command::Snapshot(SnapshotPurpose::Action));
        assert!(!tracks_read(&h), "{:?}", h.calls());
        // No group on Spotify Connect.
        let mut h = paused_connect(Some(URI));
        h.sonos().groups[0].source = Source::Queue;
        h.run(Command::Snapshot(SnapshotPurpose::Action));
        assert!(!tracks_read(&h), "{:?}", h.calls());
    }

    #[test]
    fn snapshot_without_sonos_nor_spotify() {
        let mut h = Harness::new(FakeSpotify::default(), None);
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        assert!(h.calls().is_empty(), "is_running sends nothing");
        assert_eq!(s.players, Players::default());
        assert_eq!(s.summary, "Spotify not running");
    }

    #[test]
    fn snapshot_flags_an_old_topology_without_reading_it() {
        let mut h = Harness::new(FakeSpotify::default(), Some(arc_playing()));
        h.executor.topology_at = Some(Instant::now() - TOPOLOGY_MAX_AGE - Duration::from_secs(1));
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        assert!(s.topology_due);
        assert_eq!(h.calls(), ["sonos transport_state RINCON_ARC", "sonos source RINCON_ARC"], "no refresh before the action");
        assert_eq!(h.run(Command::RefreshTopology), [discovered(Ok(1), false)]);
        assert_eq!(h.calls(), ["sonos discover"]);
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        assert!(!s.topology_due);

        // No speaker known: no refresh, which would be an SSDP search.
        h.sonos().groups.clear();
        h.executor.topology_at = None;
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        assert!(!s.topology_due);
        assert!(h.calls().is_empty());
    }

    fn discovered(result: Result<usize, Failure>, asked: bool) -> Outcome {
        Outcome::Discovered { result, asked, permission_hint: false }
    }

    fn sonos_states(s: &Snapshot) -> Vec<TransportState> {
        s.players.sonos.iter().map(|g| g.state).collect()
    }

    #[test]
    fn unreadable_group_is_kept_and_a_discovery_is_asked_for() {
        // Failed at once (Wi-Fi just went off): unknown state, so that rule 4
        // can still pick it.
        let mut h = Harness::new(FakeSpotify::default(), Some(arc_playing()));
        h.executor.topology_at = Some(Instant::now());
        h.sonos().fail_next = Some(network_unreachable());
        let outcomes = h.run(Command::Snapshot(SnapshotPurpose::Action));
        match outcomes.as_slice() {
            [Outcome::Snapshot(_, s), Outcome::SonosStale] => {
                assert_eq!(sonos_states(s), [TransportState::Unknown]);
                assert_eq!(s.names, [(ARC.to_owned(), "Arc Ultra + One".to_owned())]);
                let alone = crate::control::target::select(&s.players, None);
                assert_eq!(alone, None);
                assert_eq!(crate::control::target::no_target_message(&s.players), "Sonos injoignable");
                let last = crate::control::target::select(&s.players, Some(&arc())).unwrap();
                assert_eq!(last.target, arc());
            }
            other => panic!("{other:?}"),
        }
        // Reported once until a discovery runs.
        h.sonos().fail_next = Some(unreachable());
        assert_eq!(h.run(Command::ReadVolume(arc())).len(), 1);
        assert!(matches!(h.run(Command::Discover).as_slice(), [Outcome::Discovered { result: Ok(1), .. }]));

        // Timed out: not answering, left out of the choice.
        h.executor.quick_failure = Duration::ZERO;
        h.sonos().fail_next = Some(unreachable());
        let outcomes = h.run(Command::Snapshot(SnapshotPurpose::Action));
        let [Outcome::Snapshot(_, s), Outcome::SonosStale] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!(sonos_states(s), [TransportState::NotAnswering]);
        assert_eq!(crate::control::target::select(&s.players, Some(&arc())), None);
    }

    #[test]
    fn stale_topology_is_rediscovered_before_the_snapshot() {
        let mut sonos = arc_playing();
        sonos.stale = true;
        let mut h = Harness::new(FakeSpotify::default(), Some(sonos));
        let outcomes = h.run(Command::Snapshot(SnapshotPurpose::Action));
        assert_eq!(outcomes[0], discovered(Ok(1), false));
        assert!(matches!(outcomes[1], Outcome::Snapshot(..)));
        assert_eq!(h.calls()[0], "sonos discover");
    }

    #[test]
    fn network_loss_keeps_the_groups_and_says_sonos_injoignable() {
        let mut h = Harness::new(FakeSpotify::default(), Some(arc_playing()));
        h.executor.topology_at = Some(Instant::now());
        h.sonos().offline = true;
        // The worker reads the group, which fails; the controller asks for a
        // discovery, which fails at once: the network is down.
        h.run(Command::Snapshot(SnapshotPurpose::Action));
        let outcomes = h.run(Command::Discover);
        let [Outcome::Discovered { result: Err(f), asked: true, .. }] = outcomes.as_slice() else {
            panic!("{outcomes:?}")
        };
        assert_eq!((f.message.as_str(), f.kind), ("Sonos injoignable", FailureKind::SonosUnreachable));
        assert_eq!(h.sonos().groups.len(), 1, "the known group is kept");

        // Each action: the discovery again (a few ms), then no read of the
        // group, which keeps an unknown state.
        let outcomes = h.run(Command::Snapshot(SnapshotPurpose::Action));
        assert_eq!(h.calls(), ["sonos discover"], "no read of a group that cannot answer");
        let [Outcome::Discovered { result: Err(_), asked: false, .. }, Outcome::Snapshot(_, s)] = outcomes.as_slice()
        else {
            panic!("{outcomes:?}")
        };
        assert_eq!(sonos_states(s), [TransportState::Unknown]);
        assert!(!s.topology_due, "the controller's retries look for it");
        assert_eq!(s.summary, "Arc Ultra + One unknown (network down), Spotify not running");

        // Rule 4 sends the action to it: « Sonos injoignable », fast, and no
        // new stale report (the controller is already retrying).
        let outcomes = h.run(Command::ReadVolume(arc()));
        let [Outcome::VolumeRead(_, Err(f))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!((f.message.as_str(), f.kind), ("Sonos injoignable", FailureKind::SonosUnreachable));

        // Wi-Fi back: the next action's discovery brings the group back,
        // read as usual.
        h.sonos().offline = false;
        let outcomes = h.run(Command::Snapshot(SnapshotPurpose::Action));
        assert_eq!(outcomes[0], discovered(Ok(1), false));
        let Outcome::Snapshot(_, s) = &outcomes[1] else { panic!("{outcomes:?}") };
        assert_eq!(sonos_states(s), [TransportState::Playing]);
        assert_eq!(h.calls(), ["sonos discover", "sonos transport_state RINCON_ARC", "sonos source RINCON_ARC"]);
        // And it is not run again.
        h.run(Command::Snapshot(SnapshotPurpose::Action));
        assert_eq!(h.calls(), ["sonos transport_state RINCON_ARC", "sonos source RINCON_ARC"]);
    }

    #[test]
    fn speakers_not_answering_are_only_looked_for_in_the_background() {
        // The network works but the discovery finds nobody (slow failure):
        // the snapshots neither wait for a discovery nor read the groups.
        let mut sonos = arc_playing();
        sonos.discoveries.push_back(Err(unreachable()));
        let mut h = Harness::new(FakeSpotify::default(), Some(sonos));
        h.executor.quick_failure = Duration::ZERO;
        assert!(matches!(h.run(Command::Discover).as_slice(), [Outcome::Discovered { result: Err(_), .. }]));
        h.executor.topology_at = Some(Instant::now() - TOPOLOGY_MAX_AGE - Duration::from_secs(1));
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        assert!(h.calls().is_empty(), "{:?}", h.calls());
        assert_eq!(sonos_states(&s), [TransportState::NotAnswering]);
        assert!(!s.topology_due);
        // A speaker that stops answering is not news.
        h.sonos().fail_next = Some(unreachable());
        h.sonos().stale = true;
        assert_eq!(h.run(Command::ReadVolume(arc())).len(), 1, "no SonosStale");
        // The controller's retry finds it.
        assert_eq!(h.run(Command::Discover), [discovered(Ok(1), true)]);
        let s = only_snapshot(h.run(Command::Snapshot(SnapshotPurpose::Action)));
        assert_eq!(sonos_states(&s), [TransportState::Playing]);
    }

    #[test]
    fn healthy_sonos_get_no_extra_discovery() {
        let mut h = Harness::new(FakeSpotify::default(), Some(arc_playing()));
        assert_eq!(h.run(Command::Discover), [discovered(Ok(1), true)]);
        for command in [
            Command::Snapshot(SnapshotPurpose::Action),
            Command::ReadVolume(arc()),
            Command::PlayPause(arc()),
            Command::Snapshot(SnapshotPurpose::Header),
        ] {
            h.run(command);
            assert!(!h.calls().contains(&"sonos discover".to_owned()), "{:?}", h.calls());
        }
    }

    #[test]
    fn permission_failure_retries_the_discovery_at_the_next_snapshot() {
        let refused = SonosError::Discovery(std::io::Error::from(std::io::ErrorKind::HostUnreachable));
        let mut sonos = arc_playing();
        sonos.discoveries.push_back(Err(refused));
        let mut h = Harness::new(FakeSpotify::default(), Some(sonos));
        let outcomes = h.run(Command::Discover);
        let Outcome::Discovered { result: Err(f), permission_hint, .. } = &outcomes[0] else {
            panic!("{outcomes:?}");
        };
        assert_eq!(f.message, "Sonos injoignable");
        assert_eq!(*permission_hint, cfg!(target_os = "macos"));
        // Failed at once, like a network down: again before the next
        // snapshot, although `needs_discovery()` was cleared.
        assert!(!h.sonos().stale);
        let outcomes = h.run(Command::Snapshot(SnapshotPurpose::Action));
        assert_eq!(h.calls()[0], "sonos discover");
        assert_eq!(outcomes[0], discovered(Ok(1), false));
        h.run(Command::Snapshot(SnapshotPurpose::Action));
        assert!(!h.calls().contains(&"sonos discover".to_owned()), "once is enough");
    }

    // ---- Volume ----

    #[test]
    fn sonos_volume_is_relative_with_the_snapshot_first() {
        let mut h = Harness::new(FakeSpotify::default(), Some(arc_playing()));
        assert_eq!(h.run(Command::ReadVolume(arc())), [Outcome::VolumeRead(arc(), Ok(40))]);
        let write = VolumeWrite::Relative { snapshot: true, delta: 10 };
        assert_eq!(h.run(Command::WriteVolume(arc(), write)), [Outcome::VolumeWritten(arc(), Ok(Some(50)))]);
        assert_eq!(
            h.calls(),
            [
                "sonos group_mute RINCON_ARC",
                "sonos snapshot_group_volume RINCON_ARC",
                "sonos set_relative_group_volume +10 RINCON_ARC"
            ]
        );
        let write = VolumeWrite::Relative { snapshot: false, delta: -5 };
        assert_eq!(h.run(Command::WriteVolume(arc(), write)), [Outcome::VolumeWritten(arc(), Ok(Some(45)))]);
        assert_eq!(h.calls(), ["sonos set_relative_group_volume -5 RINCON_ARC"]);
    }

    #[test]
    fn sonos_volume_unmutes_the_group_first() {
        let mut sonos = arc_playing();
        sonos.groups[0].muted = true;
        let mut h = Harness::new(FakeSpotify::default(), Some(sonos));
        let write = VolumeWrite::Relative { snapshot: true, delta: 5 };
        assert_eq!(h.run(Command::WriteVolume(arc(), write)), [Outcome::VolumeWritten(arc(), Ok(Some(45)))]);
        assert_eq!(
            h.calls(),
            [
                "sonos group_mute RINCON_ARC",
                "sonos set_group_mute false RINCON_ARC",
                "sonos snapshot_group_volume RINCON_ARC",
                "sonos set_relative_group_volume +5 RINCON_ARC"
            ]
        );
        assert!(!h.sonos().groups[0].muted);
    }

    #[test]
    fn spotify_volume_is_absolute() {
        let spotify = FakeSpotify { running: true, volume: 30, ..FakeSpotify::default() };
        let mut h = Harness::new(spotify, None);
        let t = Target::LocalSpotify;
        assert_eq!(h.run(Command::PollVolume(t.clone())), [Outcome::VolumePolled(t.clone(), Ok(30))]);
        let write = VolumeWrite::Absolute(35);
        assert_eq!(h.run(Command::WriteVolume(t.clone(), write)), [Outcome::VolumeWritten(t, Ok(None))]);
        assert_eq!(h.calls(), ["spotify set_volume 35"]);
    }

    #[test]
    fn mismatched_write_and_gone_group_fail_cleanly() {
        let mut h = Harness::new(FakeSpotify::default(), Some(arc_playing()));
        let outcomes = h.run(Command::WriteVolume(arc(), VolumeWrite::Absolute(10)));
        assert!(matches!(&outcomes[0], Outcome::VolumeWritten(_, Err(_))));
        let gone = Target::Sonos("RINCON_GONE".into());
        let outcomes = h.run(Command::ReadVolume(gone.clone()));
        let [Outcome::Discovered { result: Ok(1), asked: false, .. }, Outcome::VolumeRead(t, Err(f))] =
            outcomes.as_slice()
        else {
            panic!("{outcomes:?}")
        };
        assert_eq!((t, f.message.as_str()), (&gone, "Sonos injoignable"));
        assert_eq!(h.calls(), ["sonos discover"], "the topology is read again first");
    }

    // ---- Play / Pause ----

    #[test]
    fn play_pause_reports_what_it_did() {
        let mut h = Harness::new(FakeSpotify::default(), Some(arc_playing()));
        assert_eq!(h.run(Command::PlayPause(arc())), [Outcome::PlayPaused(arc(), Ok(Toggled::Paused))]);
        assert_eq!(h.run(Command::PlayPause(arc())), [Outcome::PlayPaused(arc(), Ok(Toggled::Playing))]);

        let spotify = FakeSpotify { running: true, playing: false, ..FakeSpotify::default() };
        let mut h = Harness::new(spotify, None);
        let t = Target::LocalSpotify;
        assert_eq!(h.run(Command::PlayPause(t.clone())), [Outcome::PlayPaused(t, Ok(Toggled::Playing))]);
        assert_eq!(h.calls(), ["spotify playing", "spotify play_pause"]);
    }

    #[test]
    fn transport_on_tv_input_is_refused() {
        let mut sonos = FakeSonos::default();
        sonos.groups.push(group(ARC, &["Arc Ultra"], Ts::Playing, Source::Tv));
        let mut h = Harness::new(FakeSpotify::default(), Some(sonos));
        let outcomes = h.run(Command::PlayPause(arc()));
        let [Outcome::PlayPaused(_, Err(f))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!(f.message, "Action non disponible sur cette source");
    }

    #[test]
    fn spotify_closed_is_reported_as_such() {
        let mut h = Harness::new(FakeSpotify::default(), None);
        let t = Target::LocalSpotify;
        for command in [Command::PlayPause(t.clone()), Command::Skip(t.clone(), Skip::Next)] {
            let outcomes = h.run(command);
            let f = match outcomes.as_slice() {
                [Outcome::PlayPaused(_, Err(f))] | [Outcome::Skipped(_, _, Err(f))] => f,
                other => panic!("{other:?}"),
            };
            assert_eq!(f.message, "Spotify n'est pas lancé");
        }
    }

    // ---- Next / Previous / Track ----

    #[test]
    fn skip_reads_the_title_first() {
        let mut h = Harness::new(FakeSpotify::default(), Some(arc_playing()));
        let outcomes = h.run(Command::Skip(arc(), Skip::Next));
        let before = Some("Clair de lune – Debussy".to_owned());
        assert_eq!(outcomes, [Outcome::Skipped(arc(), Skip::Next, Ok(Skipped { restarted: false, before }))]);
        assert_eq!(h.calls(), ["sonos track RINCON_ARC", "sonos next RINCON_ARC"]);

        // At 10 s, Previous restarts the track.
        let outcomes = h.run(Command::Skip(arc(), Skip::Previous));
        assert!(matches!(&outcomes[0], Outcome::Skipped(_, Skip::Previous, Ok(Skipped { restarted: true, .. }))));

        let track = Track { title: "Clair de lune".into(), artist: Some("Debussy".into()), uri: None };
        assert_eq!(h.run(Command::Track(arc(), 6)), [Outcome::Track(arc(), 6, Ok(Some(track)))]);
        h.sonos().groups[0].track = None;
        assert_eq!(h.run(Command::Track(arc(), 7)), [Outcome::Track(arc(), 7, Ok(None))]);
    }

    #[test]
    fn spotify_previous_predicts_the_restart_from_the_position() {
        let now = NowPlaying {
            position: Some(Duration::from_secs(1)),
            title: Some("Intro".into()),
            artist: None,
        };
        let spotify = FakeSpotify { running: true, now, ..FakeSpotify::default() };
        let mut h = Harness::new(spotify, None);
        let t = Target::LocalSpotify;
        let outcomes = h.run(Command::Skip(t.clone(), Skip::Previous));
        let expected = Skipped { restarted: false, before: Some("Intro".into()) };
        assert_eq!(outcomes, [Outcome::Skipped(t.clone(), Skip::Previous, Ok(expected))]);
        assert_eq!(h.calls(), ["spotify now_playing", "spotify previous"]);

        h.executor.spotify.now.position = Some(Duration::from_secs(42));
        let outcomes = h.run(Command::Skip(t, Skip::Previous));
        assert!(matches!(&outcomes[0], Outcome::Skipped(_, _, Ok(Skipped { restarted: true, .. }))));
    }

    #[test]
    fn failed_command_after_the_title_read_is_reported() {
        let spotify = FakeSpotify {
            running: true,
            fail_next: Some(Failure::new("Spotify ne répond pas", "timeout")),
            ..FakeSpotify::default()
        };
        let mut h = Harness::new(spotify, None);
        let outcomes = h.run(Command::Skip(Target::LocalSpotify, Skip::Next));
        let [Outcome::Skipped(_, _, Err(f))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!(f.message, "Spotify ne répond pas");
    }

    // ---- Mute, shuffle, repeat ----

    #[test]
    fn sonos_mute_switches_the_group_mute() {
        let mut h = Harness::new(FakeSpotify::default(), Some(arc_playing()));
        let muted = MuteChange { muted: true, volume: None, previous: None };
        assert_eq!(h.run(Command::Mute(arc(), 30)), [Outcome::Muted(arc(), Ok(muted))]);
        assert_eq!(h.calls(), ["sonos group_mute RINCON_ARC", "sonos set_group_mute true RINCON_ARC"]);
        assert_eq!(h.sonos().groups[0].volume, 40, "the volume is kept");

        let unmuted = MuteChange { muted: false, volume: Some(40), previous: None };
        assert_eq!(h.run(Command::Mute(arc(), 30)), [Outcome::Muted(arc(), Ok(unmuted))]);
        assert_eq!(
            h.calls(),
            ["sonos group_mute RINCON_ARC", "sonos set_group_mute false RINCON_ARC", "sonos group_volume RINCON_ARC"]
        );
    }

    #[test]
    fn app_mute_goes_to_0_and_back_to_the_volume_given() {
        let spotify = FakeSpotify { running: true, volume: 45, ..FakeSpotify::default() };
        let mut h = Harness::new(spotify, None);
        let t = Target::LocalSpotify;
        let muted = MuteChange { muted: true, volume: Some(0), previous: Some(45) };
        assert_eq!(h.run(Command::Mute(t.clone(), 30)), [Outcome::Muted(t.clone(), Ok(muted))]);
        assert_eq!(h.calls(), ["spotify volume", "spotify set_volume 0"]);

        let unmuted = MuteChange { muted: false, volume: Some(45), previous: None };
        assert_eq!(h.run(Command::Mute(t.clone(), 45)), [Outcome::Muted(t.clone(), Ok(unmuted))]);
        assert_eq!(h.calls(), ["spotify volume", "spotify set_volume 45"]);

        // Closed: nothing is sent.
        let mut h = Harness::new(FakeSpotify::default(), None);
        let outcomes = h.run(Command::Mute(t, 30));
        let [Outcome::Muted(_, Err(f))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!(f.kind, FailureKind::SpotifyNotRunning);
        assert_eq!(h.calls(), ["spotify volume"]);
    }

    #[test]
    fn an_app_that_cannot_shuffle_refuses_it_and_says_so() {
        let spotify = FakeSpotify { running: true, no_shuffle: true, repeat: true, ..FakeSpotify::default() };
        let mut h = Harness::new(spotify, None);
        let t = Target::LocalSpotify;
        let outcomes = h.run(Command::Switch(t.clone(), Switch::Shuffle));
        assert!(matches!(&outcomes[..], [Outcome::Switched(_, Switch::Shuffle, Err(_))]), "{outcomes:?}");
        assert!(h.calls().is_empty(), "nothing sent");
        let outcomes = h.run(Command::Status(t));
        let [Outcome::Status(_, Ok(status))] = &outcomes[..] else { panic!("{outcomes:?}") };
        assert!(status.shuffle_locked && status.shuffle.is_none());
        assert_eq!(status.repeat, Some(true));
    }

    #[test]
    fn switches_flip_their_own_setting() {
        let spotify = FakeSpotify { running: true, shuffle: true, ..FakeSpotify::default() };
        let mut h = Harness::new(spotify, None);
        let t = Target::LocalSpotify;
        assert_eq!(
            h.run(Command::Switch(t.clone(), Switch::Shuffle)),
            [Outcome::Switched(t.clone(), Switch::Shuffle, Ok(false))]
        );
        assert_eq!(h.calls(), ["spotify Shuffle", "spotify set Shuffle false"]);
        assert_eq!(
            h.run(Command::Switch(t.clone(), Switch::Repeat)),
            [Outcome::Switched(t, Switch::Repeat, Ok(true))]
        );
        assert!(!h.executor.spotify.shuffle && h.executor.spotify.repeat);

        let mut h = Harness::new(FakeSpotify::default(), Some(arc_playing()));
        h.sonos().groups[0].mode = PlayMode { shuffle: true, repeat: sonos::Repeat::One };
        assert_eq!(
            h.run(Command::Switch(arc(), Switch::Repeat)),
            [Outcome::Switched(arc(), Switch::Repeat, Ok(false))],
            "repeat one counts as on: the switch turns it off"
        );
        assert_eq!(h.sonos().groups[0].mode, PlayMode { shuffle: true, repeat: sonos::Repeat::Off });
    }

    #[test]
    fn switches_on_the_tv_input_are_refused() {
        let mut sonos = FakeSonos::default();
        sonos.groups.push(group(ARC, &["Arc Ultra"], Ts::Playing, Source::Tv));
        let mut h = Harness::new(FakeSpotify::default(), Some(sonos));
        let outcomes = h.run(Command::Switch(arc(), Switch::Shuffle));
        let [Outcome::Switched(_, Switch::Shuffle, Err(f))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!(f.message, "Action non disponible sur cette source");
    }

    #[test]
    fn switches_on_spotify_connect_go_through_the_app_that_drives_the_group() {
        let mut h = paused_connect(Some(URI));
        h.executor.spotify.repeat = true;
        assert_eq!(
            h.run(Command::Switch(arc(), Switch::Shuffle)),
            [Outcome::Switched(arc(), Switch::Shuffle, Ok(true))]
        );
        assert_eq!(
            h.calls(),
            [
                "sonos source RINCON_ARC",
                "sonos track RINCON_ARC",
                "spotify track_id",
                "spotify Shuffle",
                "spotify set Shuffle true",
            ]
        );
        assert_eq!(
            h.run(Command::Switch(arc(), Switch::Repeat)),
            [Outcome::Switched(arc(), Switch::Repeat, Ok(false))],
            "the app's setting, not the group's NORMAL"
        );
        assert!(h.executor.spotify.shuffle && !h.executor.spotify.repeat);
        assert_eq!(h.sonos().groups[0].mode, PlayMode { shuffle: false, repeat: sonos::Repeat::Off });
    }

    #[test]
    fn switches_on_spotify_connect_driven_elsewhere_are_refused() {
        let mut h = paused_connect(Some("spotify:track:0000000000000000000000"));
        let outcomes = h.run(Command::Switch(arc(), Switch::Shuffle));
        let [Outcome::Switched(_, Switch::Shuffle, Err(f))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!(f.message, "Action non disponible sur cette source");
        assert_eq!(h.calls(), ["sonos source RINCON_ARC", "sonos track RINCON_ARC", "spotify track_id"]);
        assert!(!h.executor.spotify.shuffle);

        // Spotify closed: refused without a word to it.
        h.executor.spotify.running = false;
        let outcomes = h.run(Command::Switch(arc(), Switch::Repeat));
        let [Outcome::Switched(_, Switch::Repeat, Err(f))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!(f.message, "Action non disponible sur cette source");
        assert_eq!(h.calls(), ["sonos source RINCON_ARC", "sonos track RINCON_ARC"]);
    }

    #[test]
    fn status_on_spotify_connect_reads_the_switches_from_the_app_or_locks_them() {
        let mut h = paused_connect(Some(URI));
        h.executor.spotify.shuffle = true;
        let outcomes = h.run(Command::Status(arc()));
        let [Outcome::Status(_, Ok(status))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!((status.shuffle, status.repeat, status.switches_locked), (Some(true), Some(false), false));
        assert!(!h.calls().iter().any(|c| c.starts_with("sonos play_mode")), "always NORMAL on Connect: not read");

        h.executor.spotify.track_id = Some("spotify:track:0000000000000000000000".into());
        let outcomes = h.run(Command::Status(arc()));
        let [Outcome::Status(_, Ok(status))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!((status.shuffle, status.repeat, status.switches_locked), (None, None, true));
        assert_eq!(status.track.as_ref().map(|t| t.title.as_str()), Some("Everflow"), "the rest is the group's");
        assert!(!h.calls().iter().any(|c| c == "spotify Shuffle"));
    }

    #[test]
    fn status_reads_mute_shuffle_and_repeat() {
        let mut sonos = arc_playing();
        sonos.groups[0].muted = true;
        sonos.groups[0].mode = PlayMode { shuffle: true, repeat: sonos::Repeat::All };
        let mut h = Harness::new(FakeSpotify::default(), Some(sonos));
        let outcomes = h.run(Command::Status(arc()));
        let [Outcome::Status(_, Ok(status))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!((status.muted, status.shuffle, status.repeat), (Some(true), Some(true), Some(true)));
        assert_eq!(status.volume, Some(40));

        // The TV input has no play mode: not read.
        h.sonos().groups[0].source = Source::Tv;
        let outcomes = h.run(Command::Status(arc()));
        let [Outcome::Status(_, Ok(status))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!((status.muted, status.shuffle, status.repeat), (Some(true), None, None));
        assert!(!h.calls().iter().any(|c| c.starts_with("sonos play_mode")));

        let spotify = FakeSpotify { running: true, volume: 0, repeat: true, ..FakeSpotify::default() };
        let mut h = Harness::new(spotify, None);
        let outcomes = h.run(Command::Status(Target::LocalSpotify));
        let [Outcome::Status(_, Ok(status))] = outcomes.as_slice() else { panic!("{outcomes:?}") };
        assert_eq!(
            (status.volume, status.muted, status.shuffle, status.repeat),
            (Some(0), None, Some(false), Some(true)),
            "the app's mute is its volume 0, for the controller"
        );
    }

    #[test]
    fn now_playing_display() {
        let mut now = NowPlaying { position: None, title: Some("Titre".into()), artist: Some("Artiste".into()) };
        assert_eq!(now.display().as_deref(), Some("Titre – Artiste"));
        now.artist = None;
        assert_eq!(now.display().as_deref(), Some("Titre"));
        now.title = None;
        assert_eq!(now.display(), None);
    }

    #[test]
    fn api_targets_are_not_available_yet() {
        let mut h = Harness::new(FakeSpotify::default(), None);
        let t = Target::SpotifyApi("phone".into());
        let outcomes = h.run(Command::PlayPause(t));
        assert!(matches!(&outcomes[0], Outcome::PlayPaused(_, Err(_))));
    }
}
