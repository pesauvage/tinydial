//! The controller: owns the player state, chooses the target of each action,
//! drives the volume machine and turns the worker's outcomes into OSD
//! bubbles and tray lines. No I/O and no clock: every input carries `now`,
//! and every output goes through a [`Port`]. [`super::run`] drives it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::Serialize;
use tracing::{debug, info, warn};

use crate::control::target::{no_target_message, select, Rule, Selection, Target};
use crate::control::volume::{Effect, VolumeMachine, VolumeMode, BURST_GAP};
use crate::media_keys::{Place, Route, FRESH};
use crate::messages::{Lang, Text};
use crate::osd::{OsdContent, OsdIcon, Shown};
use crate::shortcuts::Action;

use super::executor::{
    Command, Done, Failure, FailureKind, GroupHost, MuteChange, Outcome, Skip, Skipped, Snapshot, SnapshotPurpose,
    Status, Switch, Toggled, UNMUTE_DEFAULT_VOLUME,
};
use crate::control::target::{SonosGroup, TransportState};
use crate::sonos::Track;
use crate::system::SystemEvent;
use crate::tray::{self, NowPlaying, Transport, TrayView};

/// After Next or Previous, the title is read again this long after the
/// command, until it changes (SPEC §4: ~400 ms, then ~1 s; Sonos can take
/// up to ~2 s).
pub const TRACK_REFRESH: [Duration; 3] =
    [Duration::from_millis(400), Duration::from_millis(1000), Duration::from_millis(2000)];
/// After a failed Sonos discovery (network down, speakers not answering, the
/// Local Network permission refused), it runs again after these delays, then
/// every minute while it fails. The known groups are kept meanwhile; nothing
/// runs while the Sonos answer.
pub const DISCOVERY_RETRY: [Duration; 3] =
    [Duration::from_secs(5), Duration::from_secs(15), Duration::from_secs(60)];
/// After a discovery that works but finds no speaker (the macOS firewall
/// prompt still open, a network without Sonos), it runs again after these
/// delays, then not before the next trigger of SPEC §4 (startup, wake,
/// network change, a known speaker that stopped answering).
/// One that finds speakers ends the series. Only when no group is known: with
/// known groups, a search without answer is a failure (`sonos/mod.rs`).
pub const EMPTY_DISCOVERY_RETRY: [Duration; 3] =
    [Duration::from_secs(5), Duration::from_secs(15), Duration::from_secs(60)];
/// Polling of the tray's state (SPEC §6 *Rafraîchissement de l'état*): the
/// target plays…
pub const POLL_PLAYING: Duration = Duration::from_secs(15);
/// … is paused (an active device)…
pub const POLL_PAUSED: Duration = Duration::from_secs(60);
/// … or there is none.
pub const POLL_IDLE: Duration = Duration::from_secs(5 * 60);
/// A network change comes in bursts (interface down, up, address, router):
/// the discovery waits this long after the last one.
pub const NETWORK_SETTLE: Duration = Duration::from_secs(2);
/// After Spotify's playback changed, a second read (C9).
pub const SPOTIFY_SETTLE: Duration = Duration::from_secs(1);
/// After Spotify started, the only read (C9): before, it gives no volume
/// (Windows: no audio session in the mixer) or a wrong one (macOS: 0 for
/// ~0.6 s), and the icon would flicker.
pub const SPOTIFY_STARTUP: Duration = Duration::from_millis(1500);

/// When to read the tray's state again, after a read (SPEC §6).
pub fn poll_interval(view: &TrayView) -> Duration {
    match (&view.header, view.transport) {
        // A group on the TV or line-in input plays as long as its source
        // does: the TV turned off is seen within 15 s (C9).
        (tray::Header::Target { .. }, Transport::Playing | Transport::NoControls) => POLL_PLAYING,
        (tray::Header::Target { .. }, _) => POLL_PAUSED,
        _ => POLL_IDLE,
    }
}

/// Where the controller's outputs go.
pub trait Port {
    /// Queue a command for the worker.
    fn submit(&mut self, command: Command);
    fn show(&mut self, content: OsdContent) -> Shown;
    /// What the tray shows (SPEC §6): header, title, error line (SPEC §5),
    /// permissions. Called when it changes.
    fn set_tray(&mut self, view: TrayView);
    /// The refresh asked for by the opening menu came back, and its view is
    /// published: the menu can open.
    fn menu_refreshed(&mut self);
    /// The first players are known (startup done): for `--dev-actions`.
    fn ready(&mut self);
    /// An action worked (volume written, Play/Pause, Next, Previous): launch
    /// at login turns on after the first one (SPEC §7).
    fn action_succeeded(&mut self) {}
    /// What Settings → Players shows of the Sonos (SPEC §7). Called when it
    /// changes.
    fn set_sonos(&mut self, _view: SonosView) {}
    /// What the media keys need to know of the target (SPEC §4 *Touches
    /// média du clavier*). Called when it changes.
    fn set_route(&mut self, _route: Route) {}
}

/// A change made in Settings (SPEC §7), applied at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsChange {
    VolumeStep(u8),
    /// Sonos control on or off: off, no discovery and no read.
    Sonos(bool),
    /// « Rechercher à nouveau »: a discovery now.
    Rescan,
    /// The Settings window opened: read the players.
    Refresh,
    /// The OSD was turned on or off: the tray's icon shows errors when it is
    /// off (SPEC §5).
    Republish,
}

/// The Sonos as Settings → Players shows them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SonosView {
    pub enabled: bool,
    /// A discovery is running and no group is known yet.
    pub searching: bool,
    /// The groups, by name.
    pub groups: Vec<SonosLine>,
    /// The discoveries fail: the groups shown are the last known.
    pub unreachable: bool,
    /// The discovery fails as a missing Local Network permission does.
    pub local_network_denied: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SonosLine {
    pub name: String,
    pub state: SonosLineState,
    /// The coordinator's IP address.
    pub address: String,
    pub speakers: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SonosLineState {
    Playing,
    Paused,
    Stopped,
    NotAnswering,
}

impl SonosLineState {
    fn of(state: TransportState) -> Self {
        match state {
            TransportState::Playing | TransportState::Transitioning => Self::Playing,
            TransportState::Paused => Self::Paused,
            TransportState::Stopped => Self::Stopped,
            TransportState::Unknown | TransportState::NotAnswering => Self::NotAnswering,
        }
    }
}

/// The groups of a snapshot, as Settings shows them: sorted by name, the
/// address without its port.
fn sonos_lines(groups: &[SonosGroup], hosts: &[GroupHost]) -> Vec<SonosLine> {
    let mut lines: Vec<SonosLine> = groups
        .iter()
        .map(|group| {
            let host = hosts.iter().find(|h| h.coordinator == group.coordinator);
            let address = host.map(|h| h.host.rsplit_once(':').map_or(h.host.as_str(), |(ip, _)| ip).to_owned());
            SonosLine {
                name: group.name.clone(),
                state: SonosLineState::of(group.state),
                address: address.unwrap_or_default(),
                speakers: host.map_or(1, |h| h.speakers.max(1)),
            }
        })
        .collect();
    lines.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    lines
}

fn rule_text(rule: Rule) -> &'static str {
    match rule {
        Rule::SonosPlaying => "Sonos group playing",
        Rule::LocalSpotifyPlaying => "local app playing",
        Rule::ApiDevicePlaying => "API device playing",
        Rule::LastTarget => "last target",
        Rule::LastTargetOnSonos => "last target: local app, driving this Sonos over Connect",
        Rule::LocalSpotifyRunning => "local app running",
        Rule::LocalSpotifyOnSonos => "local app driving this Sonos over Connect",
        Rule::ApiDeviceActive => "active API device",
        Rule::SonosPaused => "paused Sonos group with a source",
    }
}

enum Header {
    Searching,
    /// Rule 8: « Aucun lecteur trouvé », or « Sonos injoignable ».
    NoTarget(&'static str),
    Target(Target),
}

/// What the tray shows of a target: playing or not, its title, and its
/// mute (Sonos), shuffle and repeat when known, or locked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TargetStatus {
    transport: Transport,
    track: Option<NowPlaying>,
    muted: Option<bool>,
    shuffle: Option<bool>,
    repeat: Option<bool>,
    switches_locked: bool,
    shuffle_locked: bool,
}

/// The series a pending discovery retry belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retry {
    /// The last discovery failed ([`DISCOVERY_RETRY`]).
    Failed,
    /// The last discovery found no speaker ([`EMPTY_DISCOVERY_RETRY`]).
    Empty,
}

/// The volume target and its machine.
struct VolumeTarget {
    target: Target,
    machine: VolumeMachine,
    /// Last Volume ± press, for the burst: during one, the target stays.
    last_press: Option<Instant>,
}

impl VolumeTarget {
    fn new(target: Target) -> Self {
        let machine = VolumeMachine::new(target.volume_mode());
        Self { target, machine, last_press: None }
    }
}

/// Waiting for the title to change after Next or Previous.
struct TrackWatch {
    id: u64,
    target: Target,
    icon: OsdIcon,
    before: Option<String>,
    /// When the command returned.
    since: Instant,
    attempt: usize,
    /// When to read the title next; `None` while a read is in flight.
    due: Option<Instant>,
}

pub struct Controller<P> {
    port: P,
    step: i32,
    sonos_enabled: bool,
    /// The input being handled.
    now: Instant,
    /// Last target piloted (memory only, SPEC §1).
    last: Option<Target>,
    volume: Option<VolumeTarget>,
    /// Sonos group names by coordinator, from the last snapshot.
    names: HashMap<String, String>,
    /// Actions waiting for the snapshot that chooses their target.
    waiting: Vec<Action>,
    /// An action snapshot is in flight.
    choosing: bool,
    watch: Option<TrackWatch>,
    watches: u64,
    /// A [`Command::Discover`] is in flight.
    discovering: bool,
    /// When to run the discovery again, and why.
    discovery_retry: Option<(Instant, Retry)>,
    /// Retries scheduled since the last discovery that worked.
    discovery_retries: usize,
    /// Retries scheduled after empty discoveries since the last discovery
    /// that found speakers or the last trigger: at most
    /// `EMPTY_DISCOVERY_RETRY.len()` per trigger. A failure in between does
    /// not reset it, so that the series ends.
    empty_retries: usize,
    /// Since when the Sonos discoveries fail (the known groups are kept).
    sonos_lost: Option<Instant>,
    header: Header,
    /// What the tray shows of the header's target, and which target that is.
    status: Option<(Target, TargetStatus)>,
    /// A [`Command::Status`] is in flight.
    status_pending: bool,
    /// A [`SnapshotPurpose::Header`] snapshot is in flight.
    refreshing: bool,
    /// Spotify started or quit while the players were being read: read
    /// them again once done.
    refresh_again: bool,
    /// When to read the tray's state again ([`poll_interval`]).
    poll_at: Option<Instant>,
    /// Polling is on (off in the tests of other features).
    polls: bool,
    /// The opening menu waits for the refresh in flight…
    menu_waiting: bool,
    /// … which just ended: tell the port once the view is published.
    menu_ready: bool,
    /// The Mac sleeps, or the session is locked: no polling (SPEC §6).
    /// Asleep, network changes and discovery retries also wait for the wake.
    sleeping: bool,
    locked: bool,
    /// A network change was seen: discovery when it settles.
    network_settle_at: Option<Instant>,
    /// A second read after Spotify started or its playback changed (C9):
    /// the first may come before Spotify is ready (Windows: no audio
    /// session in the mixer yet, so no volume).
    spotify_settle_at: Option<Instant>,
    /// Spotify started and is not read yet: its playback changes wait for
    /// the read at `spotify_settle_at`.
    spotify_starting: bool,
    /// The last read of the players, not an action, chose a target: the
    /// tray keeps its view until the target's status is read.
    refreshed_target: bool,
    automation_denied: bool,
    local_network_denied: bool,
    /// The last log line of a header snapshot, to log it again only when it
    /// changes.
    players_logged: Option<String>,
    view_shown: Option<TrayView>,
    last_error: Option<String>,
    /// The error line says that a speaker could not be reached (a failed
    /// discovery, or « Sonos injoignable » from an action): a discovery that
    /// works clears it.
    error_cleared_by_discovery: bool,
    ready: bool,
    /// When the key of the latest action came, for the latency logs.
    key_at: Option<Instant>,
    /// The Sonos groups of the last snapshot, for Settings.
    sonos_lines: Vec<SonosLine>,
    sonos_shown: Option<SonosView>,
    /// The volume of each target muted by going to 0 (the local app), to
    /// give it back (SPEC §4 *Couper le son*). Memory only; forgotten as soon
    /// as the target's volume is seen above 0.
    mute_memory: HashMap<Target, u8>,
    /// The header's target plays: chosen by rules 1–3 (SPEC §1) at the last
    /// read, then as Play/Pause and the status reads say.
    playing: bool,
    /// When the players were last read (a snapshot), for the media keys.
    read_at: Option<Instant>,
    /// Tinydial paused this player, away from this Mac (a Sonos group, an
    /// API device), at this time: ⏯ resumes it (SPEC §4 *Touches média du
    /// clavier*). Forgotten as soon as anything plays.
    paused_by_tinydial: Option<(Target, Instant)>,
    /// The media keys are on, but the Accessibility permission is missing:
    /// the menu's line (SPEC §6).
    accessibility_missing: bool,
    route_shown: Option<Route>,
    /// The header read in flight was asked by a media key: the key's action
    /// follows, and must not wait behind a status read of the same target.
    key_read: bool,
}

impl<P: Port> Controller<P> {
    pub fn new(port: P, volume_step: u8, sonos_enabled: bool, now: Instant) -> Self {
        Self {
            port,
            step: i32::from(volume_step),
            sonos_enabled,
            now,
            last: None,
            volume: None,
            names: HashMap::new(),
            waiting: Vec::new(),
            choosing: false,
            watch: None,
            watches: 0,
            discovering: false,
            discovery_retry: None,
            discovery_retries: 0,
            empty_retries: 0,
            sonos_lost: None,
            header: Header::Searching,
            status: None,
            status_pending: false,
            refreshing: false,
            refresh_again: false,
            poll_at: None,
            polls: true,
            menu_waiting: false,
            menu_ready: false,
            sleeping: false,
            locked: false,
            network_settle_at: None,
            spotify_settle_at: None,
            spotify_starting: false,
            refreshed_target: false,
            automation_denied: false,
            local_network_denied: false,
            players_logged: None,
            view_shown: None,
            last_error: None,
            error_cleared_by_discovery: false,
            ready: false,
            key_at: None,
            sonos_lines: Vec::new(),
            sonos_shown: None,
            mute_memory: HashMap::new(),
            playing: false,
            read_at: None,
            paused_by_tinydial: None,
            accessibility_missing: false,
            route_shown: None,
            key_read: false,
        }
    }

    #[cfg(test)]
    pub fn port(&mut self) -> &mut P {
        &mut self.port
    }

    /// Discovers the Sonos (if enabled), then reads the players for the tray.
    pub fn start(&mut self, now: Instant) {
        self.now = now;
        self.publish();
        if self.sonos_enabled {
            self.discover_on_trigger();
        } else {
            self.refresh();
        }
        // Settings: the discovery is running.
        self.publish();
    }

    /// When [`tick`](Self::tick) is due.
    pub fn deadline(&self) -> Option<Instant> {
        let poll = self.poll_at.filter(|_| !self.sleeping && !self.locked);
        [self.deadline_except_poll(), poll].into_iter().flatten().min()
    }

    /// The deadlines of the actions and of the Sonos discovery.
    fn deadline_except_poll(&self) -> Option<Instant> {
        let volume = self.volume.as_ref().and_then(|v| v.machine.deadline());
        let watch = self.watch.as_ref().and_then(|w| w.due);
        let retry = self.discovery_retry.filter(|_| !self.sleeping).map(|(at, _)| at);
        [volume, watch, retry, self.network_settle_at, self.spotify_settle_at].into_iter().flatten().min()
    }

    /// The menu is opening: read what it shows now (SPEC §6). It opens with
    /// the last state known and changes when the reads come back.
    pub fn on_menu_opened(&mut self, now: Instant) {
        self.now = now;
        debug!("tray menu opened: refresh");
        self.refresh();
        if self.refreshing || self.status_pending {
            self.menu_waiting = true;
        } else {
            // An action's snapshot is in flight: no refresh, no wait.
            self.port.menu_refreshed();
        }
    }

    /// A change made in Settings (SPEC §7).
    pub fn on_settings(&mut self, change: SettingsChange, now: Instant) {
        self.now = now;
        info!("settings: {change:?}");
        match change {
            SettingsChange::VolumeStep(step) => self.step = i32::from(step),
            SettingsChange::Sonos(enabled) if enabled == self.sonos_enabled => {}
            SettingsChange::Sonos(true) => {
                self.sonos_enabled = true;
                self.port.submit(Command::SetSonos(true));
                self.discover_on_trigger();
            }
            SettingsChange::Sonos(false) => {
                self.sonos_enabled = false;
                self.port.submit(Command::SetSonos(false));
                self.discovery_retry = None;
                self.discovery_retries = 0;
                self.empty_retries = 0;
                self.sonos_lost = None;
                self.local_network_denied = false;
                self.sonos_lines.clear();
                if matches!(self.last, Some(Target::Sonos(_))) {
                    self.last = None;
                }
                if self.volume.as_ref().is_some_and(|v| matches!(v.target, Target::Sonos(_))) {
                    self.volume = None;
                }
                if self.error_cleared_by_discovery {
                    self.succeeded();
                }
                self.refresh();
            }
            SettingsChange::Rescan => {
                if self.sonos_enabled {
                    self.discover_on_trigger();
                }
            }
            SettingsChange::Refresh => self.refresh(),
            SettingsChange::Republish => {
                if let Some(view) = self.view_shown.clone() {
                    self.port.set_tray(view);
                }
            }
        }
        self.publish();
    }

    /// A media key found the players' state old: read them again (SPEC §4
    /// *Touches média du clavier*, *État frais*). The key waits for the
    /// route this publishes.
    pub fn on_route_wanted(&mut self, now: Instant) {
        self.now = now;
        debug!("media key: players read again");
        self.key_read = true;
        self.refresh();
    }

    /// A media key given to Tinydial (SPEC §4 *Touches média du clavier*):
    /// it was given for the header's target, as read at most [`FRESH`] ago
    /// (read again for the key if older). The action goes there without a
    /// second read of the players. Otherwise, as a shortcut's.
    pub fn on_key_action(&mut self, action: Action, now: Instant) {
        let fresh = self.read_at.is_some_and(|at| now.saturating_duration_since(at) <= FRESH);
        let target = match &self.header {
            Header::Target(target) if fresh && !self.choosing && self.locked_target(action, now).is_none() => target.clone(),
            _ => return self.on_action(action, now),
        };
        self.now = now;
        self.key_at = Some(now);
        if self.watch.take().is_some() {
            debug!("title wait dropped by {action}");
        }
        let age = self.read_at.map_or(0, |at| now.saturating_duration_since(at).as_millis());
        info!("{action} → {} (media key: the target of the players read {age} ms ago)", self.name(&target));
        self.dispatch(action, target);
    }

    /// The media keys are on and the permission is missing, or not anymore.
    pub fn on_accessibility_missing(&mut self, missing: bool, now: Instant) {
        self.now = now;
        self.accessibility_missing = missing;
        self.publish();
    }

    /// Sleep, wake, session lock and network changes (SPEC §4 *Sonos*, §6).
    pub fn on_system(&mut self, event: SystemEvent, now: Instant) {
        self.now = now;
        info!("system: {event:?}");
        match event {
            SystemEvent::Sleep => {
                self.sleeping = true;
                // Power Nap wakes the Mac for a while without a Wake event:
                // its network changes and the discovery retries wait for the
                // real wake, which runs both (choice of the user, 08/12/2026).
                self.network_settle_at = None;
            }
            SystemEvent::Lock => self.locked = true,
            SystemEvent::Wake => {
                self.sleeping = false;
                if self.sonos_enabled {
                    // This discovery replaces a retry held while asleep.
                    self.discovery_retry = None;
                    self.discover_on_trigger();
                }
                self.refresh();
            }
            SystemEvent::Unlock => {
                self.locked = false;
                self.refresh();
            }
            SystemEvent::NetworkChanged if self.sleeping => debug!("network changed while asleep: left to the wake"),
            SystemEvent::NetworkChanged => self.network_settle_at = Some(now + NETWORK_SETTLE),
            // The wake and the unlock read everything again.
            SystemEvent::SpotifyStarted | SystemEvent::SpotifyQuit | SystemEvent::SpotifyPlaybackChanged
                if self.sleeping || self.locked => {}
            SystemEvent::SpotifyQuit => {
                self.spotify_starting = false;
                self.spotify_settle_at = None;
                self.refresh_after_change();
            }
            SystemEvent::SpotifyStarted => {
                self.spotify_starting = true;
                self.spotify_settle_at = Some(now + SPOTIFY_STARTUP);
            }
            SystemEvent::SpotifyPlaybackChanged if self.spotify_starting => {}
            SystemEvent::SpotifyPlaybackChanged => {
                self.refresh_after_change();
                self.spotify_settle_at = Some(now + SPOTIFY_SETTLE);
            }
        }
    }

    /// The players changed (Spotify started, quit, started or stopped
    /// playing): read them now, or
    /// again once the read in flight is done, as it may have started
    /// before the change.
    fn refresh_after_change(&mut self) {
        if self.refreshing || self.choosing {
            self.refresh_again = true;
        } else {
            self.refresh();
        }
    }

    /// Reads the players for the tray: the header's target, then its state
    /// ([`Command::Status`]). Not while one is in flight, nor while an
    /// action's snapshot is (it reads them too).
    fn refresh(&mut self) {
        if self.refreshing || self.choosing {
            return;
        }
        self.refreshing = true;
        self.poll_at = None;
        self.port.submit(Command::Snapshot(SnapshotPurpose::Header));
    }

    /// The next poll, after a read or an action.
    fn schedule_poll(&mut self) {
        if !self.polls {
            return;
        }
        let view = self.view();
        self.poll_at = Some(self.now + poll_interval(&view));
    }

    /// Runs whatever is due. Safe to call at any time.
    pub fn tick(&mut self, now: Instant) {
        self.now = now;
        if let Some(v) = self.volume.as_mut() {
            if v.machine.deadline().is_some_and(|at| at <= now) {
                let effects = v.machine.tick(now);
                let target = v.target.clone();
                self.apply(&target, effects, None);
            }
        }
        if let Some(w) = self.watch.as_mut() {
            if w.due.is_some_and(|at| at <= now) {
                w.due = None;
                let command = Command::Track(w.target.clone(), w.id);
                self.port.submit(command);
            }
        }
        if !self.sleeping && self.discovery_retry.is_some_and(|(at, _)| at <= now) {
            self.discovery_retry = None;
            // One in flight already: its result schedules the next try.
            if !self.discovering {
                self.discover();
            }
        }
        if self.spotify_settle_at.is_some_and(|at| at <= now) {
            self.spotify_settle_at = None;
            self.spotify_starting = false;
            if !self.sleeping && !self.locked {
                self.refresh_after_change();
            }
        }
        if self.network_settle_at.is_some_and(|at| at <= now) {
            self.network_settle_at = None;
            info!("network changed: discovery and refresh");
            if self.sonos_enabled {
                self.discover_on_trigger();
            }
            self.refresh();
        }
        if !self.sleeping && !self.locked && self.poll_at.is_some_and(|at| at <= now) {
            self.poll_at = None;
            self.refresh();
        }
    }

    /// A shortcut was pressed (or repeated).
    pub fn on_action(&mut self, action: Action, now: Instant) {
        self.now = now;
        self.key_at = Some(now);
        if self.watch.take().is_some() {
            debug!("title wait dropped by {action}");
        }
        if self.choosing {
            self.waiting.push(action);
            return;
        }
        if let Some(target) = self.locked_target(action, now) {
            self.dispatch(action, target);
            return;
        }
        self.waiting.push(action);
        self.choosing = true;
        self.port.submit(Command::Snapshot(SnapshotPurpose::Action));
    }

    /// The menu's volume slider moved (SPEC §6): the target the menu shows
    /// goes to `value`, through the volume machine (OSD, debounce, relative
    /// steps for the Sonos), as Volume ± would. Ignored without a target, and
    /// while the machine is busy with another target.
    pub fn on_set_volume(&mut self, value: u8, now: Instant) {
        self.now = now;
        self.key_at = Some(now);
        let Header::Target(target) = &self.header else {
            debug!("volume slider at {value}: no target");
            return;
        };
        let target = target.clone();
        if self.volume.as_ref().is_some_and(|v| v.target != target && !v.machine.is_idle()) {
            debug!("volume slider at {value}: the volume of another target is busy");
            return;
        }
        let v = self.volume_target(target);
        v.last_press = Some(now);
        let effects = v.machine.press_to(now, value);
        let target = v.target.clone();
        debug!("volume slider at {value} on {}", self.name(&target));
        self.last = Some(target.clone());
        self.apply(&target, effects, None);
    }

    /// The target an action keeps without a new choice: the volume target
    /// while a read or write is in flight, and during a Volume ± burst.
    fn locked_target(&self, action: Action, now: Instant) -> Option<Target> {
        let v = self.volume.as_ref()?;
        let in_burst = action.repeats()
            && v.last_press.is_some_and(|at| now.saturating_duration_since(at) <= BURST_GAP);
        (!v.machine.is_idle() || in_burst).then(|| v.target.clone())
    }

    /// A result from the worker.
    pub fn on_done(&mut self, done: Done, now: Instant) {
        self.now = now;
        let took = done.took.as_millis();
        match done.outcome {
            Outcome::Discovered { result, asked, permission_hint } => {
                self.on_discovered(result, asked, permission_hint);
            }
            Outcome::SonosStale => self.discover_on_trigger(),
            Outcome::Snapshot(purpose, snapshot) => self.on_snapshot(purpose, snapshot, took),
            Outcome::VolumeRead(target, result) => {
                let Some(machine) = self.machine_for(&target) else {
                    return;
                };
                let effects = match &result {
                    Ok(volume) => machine.read_ok(now, *volume),
                    Err(_) => machine.read_failed(now),
                };
                match &result {
                    Ok(volume) => {
                        debug!("volume of {}: read {volume} % in {took} ms", self.name(&target));
                        self.heard_volume(&target, *volume);
                        self.succeeded();
                    }
                    Err(f) => warn!("volume of {}: read failed in {took} ms: {}", self.name(&target), f.detail),
                }
                self.apply(&target, effects, result.err().as_ref());
            }
            Outcome::VolumeWritten(target, result) => {
                let Some(machine) = self.machine_for(&target) else {
                    return;
                };
                let effects = match &result {
                    Ok(volume) => machine.write_ok(now, *volume),
                    Err(_) => machine.write_failed(now),
                };
                let known = machine.known_volume();
                match &result {
                    Ok(_) => {
                        info!("volume of {}: now {} % (write {took} ms)", self.name(&target), percent(known));
                        if let Some(volume) = known {
                            self.heard_volume(&target, volume);
                        }
                        // The first write of a burst unmutes a Sonos group (executor).
                        if let Some((_, status)) = self.status.as_mut().filter(|(t, _)| *t == target) {
                            if target.volume_mode() == VolumeMode::Relative {
                                status.muted = Some(false);
                            }
                        }
                        self.succeeded();
                        self.port.action_succeeded();
                    }
                    Err(f) => warn!("volume of {}: write failed in {took} ms: {}", self.name(&target), f.detail),
                }
                self.apply(&target, effects, result.err().as_ref());
            }
            Outcome::VolumePolled(target, result) => self.on_polled(target, result),
            Outcome::Status(target, result) => self.on_status(target, result, took),
            Outcome::PlayPaused(target, result) => match result {
                Ok(toggled) => {
                    let (icon, text, transport) = match toggled {
                        Toggled::Playing => (OsdIcon::Play, Text::Playing, Transport::Playing),
                        Toggled::Paused => (OsdIcon::Pause, Text::Paused, Transport::Paused),
                    };
                    if let Some((_, status)) = self.status.as_mut().filter(|(t, _)| *t == target) {
                        status.transport = transport;
                    }
                    if matches!(&self.header, Header::Target(t) if *t == target) {
                        self.playing = toggled == Toggled::Playing;
                    }
                    self.paused_by_tinydial = match (toggled, &target) {
                        (Toggled::Paused, Target::Sonos(_) | Target::SpotifyApi(_)) => Some((target.clone(), now)),
                        (Toggled::Paused, Target::LocalSpotify) => self.paused_by_tinydial.take(),
                        (Toggled::Playing, _) => None,
                    };
                    self.schedule_poll();
                    let logged = text.in_lang(Lang::En);
                    info!("play_pause on {}: {logged} in {took} ms{}", self.name(&target), self.since_key());
                    self.show(OsdContent::Message { icon, text: text.get().into() });
                    self.succeeded();
                    self.port.action_succeeded();
                    self.poll_if_unknown(&target);
                }
                Err(f) => self.failed(&format!("play_pause on {} ({took} ms)", self.name(&target)), &f),
            },
            Outcome::Skipped(target, skip, result) => match result {
                Ok(skipped) => self.on_skipped(target, skip, skipped, took),
                Err(f) => self.failed(&format!("{skip:?} on {} ({took} ms)", self.name(&target)), &f),
            },
            Outcome::Muted(target, result) => match result {
                Ok(change) => self.on_muted(target, change, took),
                Err(f) => self.failed(&format!("mute on {} ({took} ms)", self.name(&target)), &f),
            },
            Outcome::Switched(target, switch, result) => match result {
                Ok(on) => self.on_switched(target, switch, on, took),
                Err(f) => self.failed(&format!("{switch:?} on {} ({took} ms)", self.name(&target)), &f),
            },
            Outcome::Track(target, id, result) => self.on_track(target, id, result),
            Outcome::SonosSet(_) => {}
        }
        self.publish();
        if std::mem::take(&mut self.menu_ready) {
            self.port.menu_refreshed();
        }
    }

    fn discover(&mut self) {
        self.discovering = true;
        self.port.submit(Command::Discover);
    }

    /// A discovery for a trigger of SPEC §4 (startup, a known speaker that
    /// stopped answering; wake and network change come with D2): if it finds
    /// no speaker, a new series of retries starts.
    fn discover_on_trigger(&mut self) {
        self.empty_retries = 0;
        if matches!(self.discovery_retry, Some((_, Retry::Empty))) {
            self.discovery_retry = None;
        }
        if !self.discovering {
            self.discover();
        }
    }

    /// Any discovery's result, asked for or run by the worker on its own
    /// (before a snapshot, behind an action). A failure keeps the known
    /// groups and schedules a retry ([`DISCOVERY_RETRY`]); the first one
    /// that works ends these retries and clears the error line. If it finds
    /// no speaker, it is retried a few times ([`EMPTY_DISCOVERY_RETRY`]).
    fn on_discovered(&mut self, result: Result<usize, Failure>, asked: bool, permission_hint: bool) {
        if asked {
            self.discovering = false;
        }
        let was_lost = self.sonos_lost.is_some();
        let was_empty = self.empty_retries > 0;
        let found = matches!(result, Ok(groups) if groups > 0);
        match result {
            Ok(groups) => {
                let lost_for = self.sonos_lost.take().map(|since| self.now.saturating_duration_since(since).as_secs());
                self.discovery_retries = 0;
                if groups == 0 && self.sonos_enabled {
                    self.retry_empty(lost_for);
                } else {
                    self.discovery_retry = None;
                    self.empty_retries = 0;
                    match lost_for {
                        Some(secs) => info!("sonos: answering again after {secs} s, {groups} group(s)"),
                        None if was_empty => info!("sonos: {groups} group(s) found, no more retries"),
                        None => debug!("sonos discovery: {groups} group(s)"),
                    }
                }
                self.local_network_denied = false;
                if self.error_cleared_by_discovery {
                    self.succeeded();
                }
            }
            Err(f) => {
                self.sonos_lost.get_or_insert(self.now);
                let hint = if permission_hint { " (Local Network permission missing?)" } else { "" };
                // A retry already due (an action's discovery failed between
                // two retries) keeps its time; one for an empty discovery
                // gives way to this series.
                if !matches!(self.discovery_retry, Some((_, Retry::Failed))) {
                    let delay = DISCOVERY_RETRY[self.discovery_retries.min(DISCOVERY_RETRY.len() - 1)];
                    self.discovery_retry = Some((self.now + delay, Retry::Failed));
                    self.discovery_retries += 1;
                    if was_lost {
                        debug!("sonos discovery failed again{hint}: {}; next try in {} s", f.detail, delay.as_secs());
                    } else {
                        warn!(
                            "sonos discovery failed{hint}: {}; known groups kept, next try in {} s",
                            f.detail,
                            delay.as_secs()
                        );
                    }
                } else {
                    debug!("sonos discovery failed again{hint}: {}", f.detail);
                }
                // No error line: the header says it when nothing else can
                // be controlled (choice of the user, 07/12/2026).
                if self.local_network_denied != permission_hint {
                    self.local_network_denied = permission_hint;
                    self.publish();
                }
            }
        }
        // For the header: at startup, when the Sonos come or go, and after a
        // discovery asked for that finds speakers (a speaker stopped
        // answering). Not after each empty retry: nothing changed. An action
        // snapshot reads the players anyway.
        let changed = was_lost != self.sonos_lost.is_some() || was_empty != (self.empty_retries > 0);
        if changed || (asked && found) || !self.ready {
            self.refresh();
        }
    }

    /// A discovery that works but finds no speaker: the next of
    /// [`EMPTY_DISCOVERY_RETRY`], unless one is already due (an action's
    /// discovery between two retries) or the series is over. `lost_for`:
    /// the discoveries failed until this one, for that long.
    fn retry_empty(&mut self, lost_for: Option<u64>) {
        let first = self.empty_retries == 0;
        if !matches!(self.discovery_retry, Some((_, Retry::Empty))) {
            self.discovery_retry = EMPTY_DISCOVERY_RETRY
                .get(self.empty_retries)
                .map(|delay| (self.now + *delay, Retry::Empty));
            if self.discovery_retry.is_some() {
                self.empty_retries += 1;
            }
        }
        let lost = lost_for.map(|secs| format!(" (discovery working again after {secs} s)")).unwrap_or_default();
        let next = match self.discovery_retry {
            Some((at, _)) => format!("next try in {} s", at.saturating_duration_since(self.now).as_secs()),
            None => "no more tries before the next trigger (startup, wake, network change)".to_owned(),
        };
        // At info level: the first of the series, and the end of failures
        // (they were a warning).
        if first || lost_for.is_some() {
            info!("sonos: no speaker found{lost}; {next}");
        } else {
            debug!("sonos: still no speaker found{lost}; {next}");
        }
    }

    fn on_snapshot(&mut self, purpose: SnapshotPurpose, snapshot: Snapshot, took: u128) {
        self.names = snapshot.names.into_iter().collect();
        self.sonos_lines = sonos_lines(&snapshot.players.sonos, &snapshot.hosts);
        let selection = select(&snapshot.players, self.last.as_ref());
        let no_target = no_target_message(&snapshot.players);
        self.read_at = Some(self.now);
        self.playing = selection.as_ref().is_some_and(|s| s.rule.number() <= 3);
        if self.playing {
            self.paused_by_tinydial = None;
        }
        match purpose {
            SnapshotPurpose::Header => {
                self.refreshing = false;
                // Polls read the same players every 15 s: log only changes.
                if self.players_logged.as_ref() != Some(&snapshot.summary) {
                    info!("players: {} ({took} ms)", snapshot.summary);
                    self.players_logged = Some(snapshot.summary.clone());
                } else {
                    debug!("players: unchanged ({took} ms)");
                }
                self.header = match &selection {
                    Some(s) => Header::Target(s.target.clone()),
                    None => Header::NoTarget(no_target),
                };
                self.refreshed_target = selection.is_some();
                // Read for a media key: its action comes next. The status of
                // the same target is known already (polls): no read in front
                // of the action's command.
                let key_read = std::mem::take(&mut self.key_read);
                match &selection {
                    Some(s) if key_read && self.status.as_ref().is_some_and(|(t, _)| *t == s.target) => {
                        self.refresh_done();
                    }
                    Some(s) => self.read_status(&s.target),
                    None => {
                        self.status = None;
                        self.refresh_done();
                    }
                }
                if !self.ready {
                    self.ready = true;
                    self.port.ready();
                }
            }
            SnapshotPurpose::Action => {
                self.refreshed_target = false;
                self.choosing = false;
                self.key_read = false;
                if std::mem::take(&mut self.refresh_again) {
                    // Queued after the action's commands.
                    self.refresh();
                } else {
                    self.schedule_poll();
                }
                let waiting = std::mem::take(&mut self.waiting);
                let actions: Vec<String> = waiting.iter().map(Action::to_string).collect();
                let actions = actions.join(" ");
                match selection {
                    None => {
                        info!("{actions}: {no_target}; players: {} (snapshot {took} ms)", snapshot.summary);
                        self.header = Header::NoTarget(no_target);
                        self.show(OsdContent::Error(no_target.into()));
                    }
                    Some(Selection { target, rule }) => {
                        info!(
                            "{actions} → {} by rule {} ({}); players: {} (snapshot {took} ms)",
                            self.name(&target),
                            rule.number(),
                            rule_text(rule),
                            snapshot.summary
                        );
                        for action in waiting {
                            self.dispatch(action, target.clone());
                        }
                    }
                }
                // Behind the action's commands, so that it does not wait.
                if snapshot.topology_due {
                    self.port.submit(Command::RefreshTopology);
                }
            }
        }
    }

    /// Sends one action to its target.
    fn dispatch(&mut self, action: Action, target: Target) {
        let target = match action {
            Action::VolumeUp | Action::VolumeDown => {
                let delta = if action == Action::VolumeUp { self.step } else { -self.step };
                let now = self.now;
                // Muted by going to 0: Volume ± starts from the volume
                // before (45 + 5 = 50, SPEC §4).
                let before_mute = self.mute_memory.get(&target).copied();
                let v = self.volume_target(target.clone());
                if let Some(volume) = before_mute.filter(|_| v.target == target && v.machine.known_volume() == Some(0)) {
                    v.machine.assume(now, volume);
                }
                v.last_press = Some(now);
                let effects = v.machine.press(now, delta);
                let (target, mode) = (v.target.clone(), v.machine.mode());
                debug!("{action} on {} ({mode:?} volume)", self.name(&target));
                self.apply(&target, effects, None);
                target
            }
            Action::PlayPause => {
                self.port.submit(Command::PlayPause(target.clone()));
                target
            }
            Action::NextTrack => {
                self.port.submit(Command::Skip(target.clone(), Skip::Next));
                target
            }
            Action::PrevTrack => {
                self.port.submit(Command::Skip(target.clone(), Skip::Previous));
                target
            }
            Action::Mute => {
                let restore = self.mute_memory.get(&target).copied().unwrap_or(UNMUTE_DEFAULT_VOLUME);
                self.port.submit(Command::Mute(target.clone(), restore));
                target
            }
            Action::Shuffle => {
                self.port.submit(Command::Switch(target.clone(), Switch::Shuffle));
                target
            }
            Action::Repeat => {
                self.port.submit(Command::Switch(target.clone(), Switch::Repeat));
                target
            }
        };
        self.last = Some(target.clone());
        if self.status.as_ref().is_none_or(|(t, _)| *t != target) {
            // Behind the action's command: the menu shows the new target.
            self.read_status(&target);
        }
        self.header = Header::Target(target);
        self.publish();
    }

    /// Reads what the tray shows of `target` ([`Command::Status`]), unless
    /// a read is in flight.
    fn read_status(&mut self, target: &Target) {
        if self.status.as_ref().is_none_or(|(t, _)| t != target) {
            self.status = Some((target.clone(), TargetStatus::default()));
        }
        if !self.status_pending {
            self.status_pending = true;
            self.port.submit(Command::Status(target.clone()));
        }
    }

    fn on_status(&mut self, target: Target, result: Result<Status, Failure>, took: u128) {
        self.status_pending = false;
        self.refreshed_target = false;
        match result {
            Ok(status) => {
                debug!(
                    "status of {}: {:?}, {}, volume {}, muted {}, shuffle {}, repeat {}{} ({took} ms)",
                    self.name(&target),
                    status.transport,
                    status.track.as_ref().map_or_else(|| "no title".to_owned(), Track::to_string),
                    percent(status.volume),
                    flag(status.muted),
                    flag(status.shuffle),
                    flag(status.repeat),
                    if status.switches_locked { " (locked)" } else { "" }
                );
                if target == Target::LocalSpotify {
                    self.automation_denied = false;
                }
                if let Some(volume) = status.volume {
                    self.on_polled(target.clone(), Ok(volume));
                }
                if matches!(&self.header, Header::Target(t) if *t == target) {
                    match status.transport {
                        Transport::Playing => {
                            self.playing = true;
                            self.paused_by_tinydial = None;
                        }
                        Transport::Paused => self.playing = false,
                        Transport::Unknown | Transport::NoControls => {}
                    }
                }
                if let Some((_, shown)) = self.status.as_mut().filter(|(t, _)| *t == target) {
                    shown.transport = status.transport;
                    shown.track = status.track.map(|t| NowPlaying { title: t.title, artist: t.artist });
                    shown.muted = status.muted;
                    shown.shuffle = status.shuffle;
                    shown.repeat = status.repeat;
                    shown.switches_locked = status.switches_locked;
                    shown.shuffle_locked = status.shuffle_locked;
                }
            }
            Err(f) => {
                if f.kind == FailureKind::SpotifyNotPermitted {
                    self.automation_denied = true;
                }
                debug!("status of {}: read failed in {took} ms: {}", self.name(&target), f.detail);
            }
        }
        // The header moved on meanwhile (an action): read the new target.
        if let Header::Target(current) = &self.header {
            if *current != target {
                let current = current.clone();
                self.read_status(&current);
                return;
            }
        }
        self.refresh_done();
    }

    /// A refresh ended: the next poll, and the menu waiting for it can open
    /// once the view is published ([`Self::on_done`]).
    fn refresh_done(&mut self) {
        // An action's read in flight: the flag waits for its end.
        if self.refresh_again && !self.choosing {
            self.refresh_again = false;
            self.refresh();
            return;
        }
        self.schedule_poll();
        if self.menu_waiting && !self.refreshing && !self.status_pending {
            self.menu_waiting = false;
            self.menu_ready = true;
        }
    }

    /// The volume target for `target`: a new machine if the target changed,
    /// unless the current one is busy (it keeps its target until done).
    fn volume_target(&mut self, target: Target) -> &mut VolumeTarget {
        let keep = self
            .volume
            .as_ref()
            .is_some_and(|v| v.target == target || !v.machine.is_idle());
        if !keep {
            self.volume = Some(VolumeTarget::new(target));
        }
        self.volume.as_mut().expect("set above")
    }

    fn machine_for(&mut self, target: &Target) -> Option<&mut VolumeMachine> {
        self.volume.as_mut().filter(|v| v.target == *target).map(|v| &mut v.machine)
    }

    /// Carries out the volume machine's effects (`control/mod.rs`).
    fn apply(&mut self, target: &Target, effects: Vec<Effect>, failure: Option<&Failure>) {
        for effect in effects {
            match effect {
                Effect::ShowVolume(percent) => {
                    let player = self.name(target);
                    self.show(OsdContent::Volume { percent, player })
                }
                // First use: the OSD waits for the read (SPEC §4).
                Effect::ShowWaiting => debug!("volume of {}: waiting for the first read", self.name(target)),
                Effect::ShowError => {
                    let fallback = Failure::new(Text::ActionFailed.get(), "volume failure");
                    let failure = failure.unwrap_or(&fallback).clone();
                    self.report(&failure);
                }
                Effect::Read => self.port.submit(Command::ReadVolume(target.clone())),
                Effect::Write(write) => {
                    debug!("volume of {}: {write:?}{}", self.name(target), self.since_key());
                    self.port.submit(Command::WriteVolume(target.clone(), write));
                }
                // run() waits on deadline().
                Effect::ArmTimer(_) => {}
            }
        }
        self.publish();
    }

    fn on_polled(&mut self, target: Target, result: Result<u8, Failure>) {
        let volume = match result {
            Ok(volume) => volume,
            Err(f) => {
                debug!("volume of {}: poll failed: {}", self.name(&target), f.detail);
                return;
            }
        };
        debug!("volume of {}: {volume} % (poll)", self.name(&target));
        let now = self.now;
        if let Some(machine) = self.idle_machine(&target) {
            if machine.poll(now, volume) {
                self.heard_volume(&target, volume);
            }
        }
    }

    /// The volume machine of `target`, a new one if the current machine is
    /// idle on another target; `None` while it is busy with another target.
    fn idle_machine(&mut self, target: &Target) -> Option<&mut VolumeMachine> {
        match self.volume.as_ref() {
            Some(v) if v.target == *target => {}
            Some(v) if !v.machine.is_idle() => return None,
            _ => self.volume = Some(VolumeTarget::new(target.clone())),
        }
        self.volume.as_mut().map(|v| &mut v.machine)
    }

    /// A volume read or written: above 0, the volume kept for a mute by
    /// going to 0 is forgotten (SPEC §4 *Couper le son*).
    fn heard_volume(&mut self, target: &Target, volume: u8) {
        if volume > 0 && self.mute_memory.remove(target).is_some() {
            debug!("volume of {}: {volume} %, the volume before the mute is forgotten", self.name(target));
        }
    }

    /// Mute or unmute done (SPEC §4 *Couper le son*): « Son coupé », or the
    /// volume bubble at the volume restored.
    fn on_muted(&mut self, target: Target, change: MuteChange, took: u128) {
        let now = self.now;
        if let Some(previous) = change.previous {
            self.mute_memory.insert(target.clone(), previous);
        } else if !change.muted {
            self.mute_memory.remove(&target);
        }
        if let Some((_, status)) = self.status.as_mut().filter(|(t, _)| *t == target) {
            status.muted = Some(change.muted);
        }
        if let Some(machine) = self.idle_machine(&target) {
            match (machine.mode(), change.volume) {
                (VolumeMode::Absolute, Some(volume)) => machine.assume(now, volume),
                (VolumeMode::Relative, Some(volume)) => {
                    machine.poll(now, volume);
                }
                _ => {}
            }
        }
        if change.muted {
            // Sonos: the next Volume ± unmutes first, even within a burst.
            if let Some(v) = self.volume.as_mut().filter(|v| v.target == target) {
                v.machine.restart_burst();
            }
        }
        let volume = change.volume.or_else(|| self.known_volume(&target));
        info!(
            "mute on {}: {} in {took} ms{}{}",
            self.name(&target),
            if change.muted { "muted" } else { "unmuted" },
            change.previous.map(|v| format!(" (volume before: {v} %)")).unwrap_or_default(),
            self.since_key()
        );
        if change.muted {
            self.show(OsdContent::Message { icon: OsdIcon::Muted, text: Text::Muted.get().into() });
        } else if let Some(percent) = volume {
            let player = self.name(&target);
            self.show(OsdContent::Volume { percent, player });
        }
        self.schedule_poll();
        self.succeeded();
        self.port.action_succeeded();
    }

    /// Shuffle or repeat switched: « Aléatoire : oui », « Répétition : non »…
    fn on_switched(&mut self, target: Target, switch: Switch, on: bool, took: u128) {
        if let Some((_, status)) = self.status.as_mut().filter(|(t, _)| *t == target) {
            match switch {
                Switch::Shuffle => status.shuffle = Some(on),
                Switch::Repeat => status.repeat = Some(on),
            }
        }
        let (icon, text) = match (switch, on) {
            (Switch::Shuffle, true) => (OsdIcon::Shuffle, Text::ShuffleOn),
            (Switch::Shuffle, false) => (OsdIcon::Shuffle, Text::ShuffleOff),
            (Switch::Repeat, true) => (OsdIcon::Repeat, Text::RepeatOn),
            (Switch::Repeat, false) => (OsdIcon::Repeat, Text::RepeatOff),
        };
        info!("{switch:?} on {}: {} in {took} ms{}", self.name(&target), text.in_lang(Lang::En), self.since_key());
        self.show(OsdContent::Message { icon, text: text.get().into() });
        self.schedule_poll();
        self.succeeded();
        self.port.action_succeeded();
        self.poll_if_unknown(&target);
    }

    /// For the tray: read the target's volume if it is not known, unless
    /// its status read (which brings it) is in flight.
    fn poll_if_unknown(&mut self, target: &Target) {
        let status_coming = self.status_pending && self.status.as_ref().is_some_and(|(t, _)| t == target);
        if self.known_volume(target).is_none() && !status_coming {
            self.port.submit(Command::PollVolume(target.clone()));
        }
    }

    fn on_skipped(&mut self, target: Target, skip: Skip, skipped: Skipped, took: u128) {
        let (icon, text) = match (skip, skipped.restarted) {
            (Skip::Next, _) => (OsdIcon::Next, Text::Next),
            (Skip::Previous, true) => (OsdIcon::Previous, Text::StartOfTrack),
            (Skip::Previous, false) => (OsdIcon::Previous, Text::Previous),
        };
        info!(
            "{skip:?} on {}: {} in {took} ms{} (title before: {})",
            self.name(&target),
            text.in_lang(Lang::En),
            self.since_key(),
            skipped.before.as_deref().unwrap_or("none")
        );
        self.show(OsdContent::Message { icon, text: text.get().into() });
        self.succeeded();
        self.port.action_succeeded();
        if !skipped.restarted {
            self.watches += 1;
            self.watch = Some(TrackWatch {
                id: self.watches,
                target: target.clone(),
                icon,
                before: skipped.before,
                since: self.now,
                attempt: 0,
                due: Some(self.now + TRACK_REFRESH[0]),
            });
        }
        self.poll_if_unknown(&target);
    }

    fn on_track(&mut self, target: Target, id: u64, result: Result<Option<Track>, Failure>) {
        let now = self.now;
        let Some(w) = self.watch.as_mut().filter(|w| w.id == id) else {
            return;
        };
        let after = now.saturating_duration_since(w.since).as_millis();
        match result {
            Ok(Some(track)) if w.before.as_ref() != Some(&track.to_string()) => {
                let icon = w.icon;
                self.watch = None;
                info!("new title on {} after {after} ms: {track}", self.name(&target));
                if let Some((_, status)) = self.status.as_mut().filter(|(t, _)| *t == target) {
                    status.track = Some(NowPlaying { title: track.title.clone(), artist: track.artist.clone() });
                }
                self.show(OsdContent::Track { icon, title: track.title, artist: track.artist });
            }
            Ok(_) => {
                w.attempt += 1;
                match TRACK_REFRESH.get(w.attempt) {
                    Some(delay) => w.due = Some((w.since + *delay).max(now)),
                    None => {
                        self.watch = None;
                        info!("title on {} unchanged after {after} ms", self.name(&target));
                    }
                }
            }
            Err(f) => {
                self.watch = None;
                debug!("title on {}: read failed: {}", self.name(&target), f.detail);
            }
        }
    }

    fn failed(&mut self, what: &str, failure: &Failure) {
        warn!("{what} failed{}: {}", self.since_key(), failure.detail);
        if failure.kind == FailureKind::SpotifyNotPermitted {
            self.automation_denied = true;
        }
        self.report(failure);
    }

    /// Error OSD, and the error line of the tray until the next success.
    fn report(&mut self, failure: &Failure) {
        self.show(OsdContent::Error(failure.message.clone()));
        self.set_error(&failure.message, failure.kind == FailureKind::SonosUnreachable);
    }

    fn set_error(&mut self, message: &str, cleared_by_discovery: bool) {
        self.error_cleared_by_discovery = cleared_by_discovery;
        if self.last_error.as_deref() != Some(message) {
            debug!("tray error line: {message}");
            self.last_error = Some(message.to_owned());
            self.publish();
        }
    }

    fn succeeded(&mut self) {
        self.error_cleared_by_discovery = false;
        if self.last_error.take().is_some() {
            debug!("tray error line removed");
            self.publish();
        }
    }

    fn show(&mut self, content: OsdContent) {
        let shown = self.port.show(content.clone());
        debug!("osd {content:?}{}{}", self.since_key(), if shown == Shown::Suppressed { " (OSD off)" } else { "" });
    }

    fn known_volume(&self, target: &Target) -> Option<u8> {
        self.volume
            .as_ref()
            .filter(|v| v.target == *target)
            .and_then(|v| v.machine.known_volume())
    }

    /// Whether the target is muted: a Sonos group's mute; the app (and the
    /// API, E2), muted at volume 0 (SPEC §4 *Couper le son*).
    fn muted(&self, target: &Target) -> bool {
        match target.volume_mode() {
            VolumeMode::Absolute => self.known_volume(target) == Some(0),
            VolumeMode::Relative => self
                .status
                .as_ref()
                .filter(|(t, _)| t == target)
                .and_then(|(_, s)| s.muted)
                .unwrap_or(false),
        }
    }

    /// The target's name for the tray and the log.
    fn name(&self, target: &Target) -> String {
        match target {
            Target::Sonos(id) => match self.names.get(id) {
                Some(name) => format!("{name} (Sonos)"),
                None => "Sonos".into(),
            },
            // API device names come with milestone E.
            Target::LocalSpotify | Target::SpotifyApi(_) => "Spotify".into(),
        }
    }

    /// What the tray shows now.
    fn view(&self) -> TrayView {
        let header = match &self.header {
            Header::Searching => tray::Header::Searching,
            Header::NoTarget(message) => tray::Header::NoTarget(message),
            Header::Target(target) => tray::Header::Target {
                name: self.name(target),
                volume: self.known_volume(target),
                muted: self.muted(target),
            },
        };
        let status = match &self.header {
            Header::Target(target) => self.status.as_ref().filter(|(t, _)| t == target).map(|(_, s)| s.clone()),
            _ => None,
        }
        .unwrap_or_default();
        TrayView {
            header,
            track: status.track,
            transport: status.transport,
            shuffle: status.shuffle,
            repeat: status.repeat,
            switches_locked: status.switches_locked,
            shuffle_locked: status.shuffle_locked,
            error: self.last_error.clone(),
            automation_denied: self.automation_denied,
            local_network_denied: self.local_network_denied,
            accessibility_missing: self.accessibility_missing,
        }
    }

    /// What the media keys need to know of the header's target.
    fn route(&self) -> Route {
        let target = match &self.header {
            Header::Target(target) => Some(target),
            Header::Searching | Header::NoTarget(_) => None,
        };
        let place = target.map(|t| match t {
            Target::LocalSpotify => Place::SpotifyApp,
            Target::Sonos(_) | Target::SpotifyApi(_) => Place::Away,
        });
        let paused_by_tinydial = self
            .paused_by_tinydial
            .as_ref()
            .filter(|(paused, _)| Some(paused) == target && !self.playing)
            .map(|(_, at)| *at);
        Route { place, playing: target.is_some() && self.playing, paused_by_tinydial, read_at: self.read_at }
    }

    /// What Settings shows of the Sonos.
    fn sonos_view(&self) -> SonosView {
        SonosView {
            enabled: self.sonos_enabled,
            searching: self.sonos_enabled && self.discovering && self.sonos_lines.is_empty(),
            groups: if self.sonos_enabled { self.sonos_lines.clone() } else { Vec::new() },
            unreachable: self.sonos_enabled && self.sonos_lost.is_some(),
            local_network_denied: self.sonos_enabled && self.local_network_denied,
        }
    }

    /// Sends the tray's view to the port when it changed, and Settings' view
    /// of the Sonos.
    fn publish(&mut self) {
        let route = self.route();
        if self.route_shown != Some(route) {
            self.route_shown = Some(route);
            self.port.set_route(route);
        }
        let sonos = self.sonos_view();
        if self.sonos_shown.as_ref() != Some(&sonos) {
            self.sonos_shown = Some(sonos.clone());
            self.port.set_sonos(sonos);
        }
        let view = self.view();
        // A new target whose volume is being read: the icon would show « no
        // volume » for 50–150 ms, then the volume. Keep the shown view until
        // the read is back (C9).
        let reading_new_target = self.status_pending
            && self.refreshed_target
            && match (&view.header, self.view_shown.as_ref().map(|shown| &shown.header)) {
                (tray::Header::Target { name, volume: None, .. }, Some(tray::Header::Target { name: shown, .. })) => {
                    name != shown
                }
                _ => false,
            };
        if reading_new_target {
            return;
        }
        if self.view_shown.as_ref() != Some(&view) {
            if self.view_shown.as_ref().is_none_or(|shown| shown.header != view.header) {
                debug!("tray header: {}", view.header_line());
            }
            self.view_shown = Some(view.clone());
            self.port.set_tray(view);
        }
    }

    /// « , 73 ms after the key », for the log.
    fn since_key(&self) -> String {
        self.key_at
            .map(|at| format!(", {} ms after the key", self.now.saturating_duration_since(at).as_millis()))
            .unwrap_or_default()
    }
}

fn percent(volume: Option<u8>) -> String {
    volume.map_or("?".into(), |v| v.to_string())
}

fn flag(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "on",
        Some(false) => "off",
        None => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::target::{GroupSource, LocalSpotify, Players, SonosGroup, TransportState};
    use crate::control::volume::{VolumeWrite, DEBOUNCE};

    #[derive(Default)]
    struct FakePort {
        commands: Vec<Command>,
        shown: Vec<OsdContent>,
        header: Option<String>,
        error: Option<String>,
        error_changes: usize,
        view: Option<TrayView>,
        menu_refreshed: usize,
        ready: usize,
        osd_off: bool,
        sonos: Option<SonosView>,
        successes: usize,
        route: Option<Route>,
    }

    impl Port for FakePort {
        fn submit(&mut self, command: Command) {
            self.commands.push(command);
        }
        fn show(&mut self, content: OsdContent) -> Shown {
            self.shown.push(content);
            if self.osd_off {
                Shown::Suppressed
            } else {
                Shown::Displayed
            }
        }
        fn menu_refreshed(&mut self) {
            self.menu_refreshed += 1;
        }
        fn set_tray(&mut self, view: TrayView) {
            self.header = Some(view.header_line());
            if self.error != view.error {
                self.error = view.error.clone();
                self.error_changes += 1;
            }
            self.view = Some(view);
        }
        fn ready(&mut self) {
            self.ready += 1;
        }
        fn action_succeeded(&mut self) {
            self.successes += 1;
        }
        fn set_sonos(&mut self, view: SonosView) {
            self.sonos = Some(view);
        }
        fn set_route(&mut self, route: Route) {
            self.route = Some(route);
        }
    }

    const ARC: &str = "RINCON_ARC";

    fn arc() -> Target {
        Target::Sonos(ARC.into())
    }

    /// The volume bubble of the Arc, with the name the tray shows.
    fn arc_volume(percent: u8) -> OsdContent {
        OsdContent::Volume { percent, player: "Arc Ultra + One (Sonos)".into() }
    }

    fn track(title: &str, artist: &str) -> Track {
        Track { title: title.into(), artist: Some(artist.into()), uri: None }
    }

    fn players(state: TransportState, spotify: LocalSpotify) -> Snapshot {
        Snapshot {
            players: Players {
                sonos: vec![SonosGroup {
                    coordinator: ARC.into(),
                    name: "Arc Ultra + One".into(),
                    state,
                    source: Some(GroupSource::Media),
                }],
                local_spotify: spotify,
                api_devices: vec![],
            },
            names: vec![(ARC.into(), "Arc Ultra + One".into())],
            hosts: vec![GroupHost { coordinator: ARC.into(), host: "192.168.1.24:1400".into(), speakers: 2 }],
            summary: String::new(),
            topology_due: false,
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn done(outcome: Outcome) -> Done {
        Done { outcome, took: ms(15) }
    }

    struct T {
        c: Controller<FakePort>,
        t0: Instant,
    }

    impl T {
        fn new(sonos: bool) -> Self {
            let t0 = Instant::now();
            Self { c: Controller::new(FakePort::default(), 5, sonos, t0), t0 }
        }

        fn at(&self, n: u64) -> Instant {
            self.t0 + ms(n)
        }

        fn press(&mut self, action: Action, at: u64) {
            self.c.on_action(action, self.at(at));
        }

        fn done(&mut self, outcome: Outcome, at: u64) {
            self.c.on_done(done(outcome), self.at(at));
        }

        fn tick(&mut self, at: u64) {
            self.c.tick(self.at(at));
        }

        /// Takes the commands submitted so far.
        fn commands(&mut self) -> Vec<Command> {
            std::mem::take(&mut self.c.port().commands)
        }

        fn shown(&mut self) -> Vec<OsdContent> {
            std::mem::take(&mut self.c.port().shown)
        }

        fn header(&mut self) -> String {
            self.c.port().header.clone().unwrap_or_default()
        }
    }

    const ACTION: Command = Command::Snapshot(SnapshotPurpose::Action);

    /// The Arc's state, as [`Command::Status`] reads it.
    fn arc_status(transport: Transport, volume: Option<u8>) -> Outcome {
        let track = Some(track("Les Nuits de juillet", "Camille Arden"));
        Outcome::Status(arc(), Ok(Status { transport, track, volume, ..Status::default() }))
    }

    #[test]
    fn startup_discovers_then_shows_the_target_and_its_volume() {
        let mut t = T::new(true);
        t.c.start(t.t0);
        assert_eq!(t.header(), Text::Searching.get());
        assert_eq!(t.commands(), [Command::Discover]);
        t.done(Outcome::Discovered { result: Ok(1), asked: true, permission_hint: false }, 500);
        assert_eq!(t.commands(), [Command::Snapshot(SnapshotPurpose::Header)]);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 520);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos)");
        assert_eq!(t.c.port().ready, 1);
        assert_eq!(t.commands(), [Command::Status(arc())]);
        t.done(arc_status(Transport::Playing, Some(45)), 540);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos) · 45\u{202F}%");
        let view = t.c.port().view.clone().unwrap();
        assert_eq!(view.transport, Transport::Playing);
        assert_eq!(view.track.map(|t| t.title).as_deref(), Some("Les Nuits de juillet"));
        assert!(t.shown().is_empty(), "nothing on screen without an action");
        assert!(t.c.last.is_none(), "the header does not set the last target");
    }

    fn route(t: &mut T) -> Route {
        t.c.port().route.expect("a route is published")
    }

    #[test]
    fn media_keys_see_where_the_target_plays() {
        let mut t = T::new(true);
        t.c.start(t.t0);
        assert_eq!(route(&mut t), Route::default(), "searching: no player yet");
        t.done(Outcome::Discovered { result: Ok(1), asked: true, permission_hint: false }, 500);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 520);
        let r = route(&mut t);
        assert_eq!((r.place, r.playing, r.read_at), (Some(Place::Away), true, Some(t.at(520))));
        // Paused from a phone: the status read says so.
        t.done(arc_status(Transport::Paused, Some(45)), 540);
        assert!(!route(&mut t).playing);
        // The local app plays: where, Core Audio tells at the key press.
        let local = players(TransportState::Paused, LocalSpotify::Running { playing: true, track: None });
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, local), 20_000);
        let r = route(&mut t);
        assert_eq!((r.place, r.playing, r.read_at), (Some(Place::SpotifyApp), true, Some(t.at(20_000))));
        // No player: the keys stay with the system.
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, Snapshot::default()), 40_000);
        assert_eq!(route(&mut t).place, None);
    }

    #[test]
    fn a_pause_made_by_tinydial_lets_play_pause_resume_it() {
        let mut t = T::new(true);
        t.c.start(t.t0);
        t.done(Outcome::Discovered { result: Ok(1), asked: true, permission_hint: false }, 500);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 520);
        t.done(arc_status(Transport::Playing, Some(45)), 540);
        t.press(Action::PlayPause, 1_000);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 1_015);
        t.done(Outcome::PlayPaused(arc(), Ok(Toggled::Paused)), 1_060);
        let r = route(&mut t);
        assert_eq!((r.playing, r.paused_by_tinydial), (false, Some(t.at(1_060))));
        // Still paused at the next read: kept.
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Paused, LocalSpotify::NotRunning)), 20_000);
        assert_eq!(route(&mut t).paused_by_tinydial, Some(t.at(1_060)));
        // Started again from a phone: forgotten.
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 40_000);
        let r = route(&mut t);
        assert_eq!((r.playing, r.paused_by_tinydial), (true, None));
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Paused, LocalSpotify::NotRunning)), 60_000);
        assert_eq!(route(&mut t).paused_by_tinydial, None);
    }

    #[test]
    fn a_pause_of_the_local_app_is_no_exception() {
        // It may play on this Mac: ⏯ stays with the system, which sends it
        // to Spotify anyway.
        let mut t = T::new(false);
        t.c.start(t.t0);
        let local = |playing| players(TransportState::Paused, LocalSpotify::Running { playing, track: None });
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, local(true)), 20);
        t.press(Action::PlayPause, 1_000);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, local(true)), 1_015);
        t.done(Outcome::PlayPaused(Target::LocalSpotify, Ok(Toggled::Paused)), 1_400);
        let r = route(&mut t);
        assert_eq!((r.place, r.playing, r.paused_by_tinydial), (Some(Place::SpotifyApp), false, None));
    }

    #[test]
    fn a_media_key_reads_the_players_again() {
        let mut t = T::new(false);
        t.c.start(t.t0);
        assert_eq!(t.commands(), [Command::Snapshot(SnapshotPurpose::Header)]);
        t.c.on_route_wanted(t.at(10));
        assert!(t.commands().is_empty(), "the read in flight answers");
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, Snapshot::default()), 20);
        t.commands();
        t.c.on_route_wanted(t.at(5_000));
        assert_eq!(t.commands(), [Command::Snapshot(SnapshotPurpose::Header)]);
    }

    /// The Arc plays, read at 520 ms, its status at 540 ms.
    fn arc_playing() -> T {
        let mut t = T::new(true);
        t.c.start(t.t0);
        t.done(Outcome::Discovered { result: Ok(1), asked: true, permission_hint: false }, 500);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 520);
        t.done(arc_status(Transport::Playing, Some(45)), 540);
        t.commands();
        t
    }

    #[test]
    fn a_media_key_drives_the_target_it_was_given_for() {
        let mut t = arc_playing();
        // Read 480 ms ago: no second read.
        t.c.on_key_action(Action::PlayPause, t.at(1_000));
        assert_eq!(t.commands(), [Command::PlayPause(arc())]);
        // An older read: chosen again, as for a shortcut.
        t.c.on_key_action(Action::NextTrack, t.at(5_000));
        assert_eq!(t.commands(), [ACTION]);
    }

    #[test]
    fn a_read_for_a_media_key_does_not_delay_its_command() {
        let mut t = arc_playing();
        t.c.on_route_wanted(t.at(10_000));
        assert_eq!(t.commands(), [Command::Snapshot(SnapshotPurpose::Header)]);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 10_015);
        assert!(t.commands().is_empty(), "the Arc's status is known: not read in front of the key's command");
        t.c.on_key_action(Action::PlayPause, t.at(10_020));
        assert_eq!(t.commands(), [Command::PlayPause(arc())]);
        // Another target: its status is read, for the menu.
        t.c.on_route_wanted(t.at(20_000));
        t.commands();
        let local = players(TransportState::Paused, LocalSpotify::Running { playing: true, track: None });
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, local), 20_015);
        assert_eq!(t.commands(), [Command::Status(Target::LocalSpotify)]);
    }

    #[test]
    fn the_menu_asks_for_the_media_keys_permission() {
        let mut t = T::new(false);
        t.c.start(t.t0);
        t.c.on_accessibility_missing(true, t.at(10));
        assert!(t.c.port().view.as_ref().unwrap().accessibility_missing);
        t.c.on_accessibility_missing(false, t.at(20));
        assert!(!t.c.port().view.as_ref().unwrap().accessibility_missing);
    }

    #[test]
    fn settings_see_the_sonos_groups_with_their_address() {
        let mut t = T::new(true);
        t.c.start(t.t0);
        let searching = t.c.port().sonos.clone().unwrap();
        assert!(searching.enabled && searching.searching && searching.groups.is_empty());
        t.done(Outcome::Discovered { result: Ok(1), asked: true, permission_hint: false }, 500);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Paused, LocalSpotify::NotRunning)), 520);
        let view = t.c.port().sonos.clone().unwrap();
        assert!(!view.searching);
        assert_eq!(
            view.groups,
            [SonosLine { name: "Arc Ultra + One".into(), state: SonosLineState::Paused, address: "192.168.1.24".into(), speakers: 2 }]
        );
    }

    #[test]
    fn sonos_turn_off_and_on_from_settings_without_a_restart() {
        let mut t = T::new(true);
        t.c.start(t.t0);
        t.done(Outcome::Discovered { result: Ok(1), asked: true, permission_hint: false }, 500);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 520);
        t.done(arc_status(Transport::Playing, Some(45)), 540);
        t.commands();
        t.c.on_settings(SettingsChange::Sonos(false), t.at(1000));
        assert_eq!(t.commands(), [Command::SetSonos(false), Command::Snapshot(SnapshotPurpose::Header)]);
        let off = t.c.port().sonos.clone().unwrap();
        assert!(!off.enabled && off.groups.is_empty());
        t.c.on_settings(SettingsChange::Sonos(false), t.at(1100));
        assert!(t.commands().is_empty(), "already off");
        t.c.on_settings(SettingsChange::Rescan, t.at(1200));
        assert!(t.commands().is_empty(), "no discovery while off");
        t.c.on_settings(SettingsChange::Sonos(true), t.at(2000));
        assert_eq!(t.commands(), [Command::SetSonos(true), Command::Discover]);
        let on = t.c.port().sonos.clone().unwrap();
        assert!(on.enabled && on.searching);
    }

    #[test]
    fn a_successful_action_is_reported_for_launch_at_login() {
        let mut t = T::new(true);
        t.press(Action::PlayPause, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 15);
        assert_eq!(t.c.port().successes, 0);
        t.done(Outcome::PlayPaused(arc(), Ok(Toggled::Paused)), 60);
        assert_eq!(t.c.port().successes, 1);
        t.c.on_settings(SettingsChange::VolumeStep(10), t.at(100));
        assert_eq!(t.c.step, 10);
    }

    #[test]
    fn startup_without_sonos_reads_the_players_at_once() {
        let mut t = T::new(false);
        t.c.start(t.t0);
        assert_eq!(t.commands(), [Command::Snapshot(SnapshotPurpose::Header)]);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, Snapshot::default()), 20);
        assert_eq!(t.header(), Text::NoPlayer.get());
        assert!(t.commands().is_empty());
    }

    #[test]
    fn first_volume_presses_wait_for_the_target_then_for_the_read() {
        let mut t = T::new(true);
        t.press(Action::VolumeUp, 0);
        t.press(Action::VolumeUp, 10); // while the target is chosen
        assert_eq!(t.commands(), [ACTION], "one snapshot for both");
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 20);
        assert_eq!(t.commands(), [Command::ReadVolume(arc()), Command::Status(arc())]);
        assert!(t.shown().is_empty(), "no volume known yet: the OSD waits");
        t.done(Outcome::VolumeRead(arc(), Ok(40)), 35);
        assert_eq!(t.shown(), [arc_volume(50)]);
        // Debounce from the last press (dispatched at 20 ms).
        let due = t.c.deadline_except_poll().unwrap();
        assert_eq!(due, t.at(20) + DEBOUNCE);
        t.tick(170);
        assert_eq!(
            t.commands(),
            [Command::WriteVolume(arc(), VolumeWrite::Relative { snapshot: true, delta: 10 })]
        );
        t.done(Outcome::VolumeWritten(arc(), Ok(Some(50))), 210);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos) · 50\u{202F}%");
        assert_eq!(t.c.last, Some(arc()));
    }

    #[test]
    fn a_burst_keeps_its_target_without_a_new_snapshot() {
        let mut t = T::new(true);
        t.press(Action::VolumeDown, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 15);
        t.done(Outcome::VolumeRead(arc(), Ok(40)), 30);
        t.tick(165);
        t.done(Outcome::VolumeWritten(arc(), Ok(Some(35))), 200);
        t.commands();
        t.shown();
        // Idle again, but 1 s later is the same burst: no snapshot.
        t.press(Action::VolumeDown, 1200);
        assert!(t.commands().is_empty());
        assert_eq!(t.shown(), [arc_volume(30)]);
        // While a press is pending, Play/Pause goes to the same target.
        t.press(Action::PlayPause, 1250);
        assert_eq!(t.commands(), [Command::PlayPause(arc())]);
        t.tick(1350);
        assert_eq!(
            t.commands(),
            [Command::WriteVolume(arc(), VolumeWrite::Relative { snapshot: false, delta: -5 })]
        );
        t.done(Outcome::VolumeWritten(arc(), Ok(Some(30))), 1380);
        // Idle: Play/Pause is not part of the burst, it reads the players.
        t.press(Action::PlayPause, 1400);
        assert_eq!(t.commands(), [ACTION]);
    }

    #[test]
    fn a_press_after_the_burst_reads_the_players_again() {
        let mut t = T::new(true);
        t.press(Action::VolumeUp, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 15);
        t.done(Outcome::VolumeRead(arc(), Ok(40)), 30);
        t.tick(165);
        t.done(Outcome::VolumeWritten(arc(), Ok(Some(45))), 200);
        t.commands();
        t.shown();
        t.press(Action::VolumeUp, 5000);
        assert_eq!(t.commands(), [ACTION]);
        // Now the local app plays and the Sonos is paused: rule 2.
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Paused, LocalSpotify::Running { playing: true, track: None })), 5020);
        assert_eq!(t.commands(), [Command::ReadVolume(Target::LocalSpotify)]);
        assert_eq!(t.header(), "Spotify");
        t.done(Outcome::VolumeRead(Target::LocalSpotify, Ok(30)), 5040);
        assert_eq!(t.shown(), [OsdContent::Volume { percent: 35, player: "Spotify".into() }]);
        t.tick(5170);
        assert_eq!(t.commands(), [Command::WriteVolume(Target::LocalSpotify, VolumeWrite::Absolute(35))]);
        t.done(Outcome::VolumeWritten(Target::LocalSpotify, Ok(None)), 5190);
        assert_eq!(t.header(), "Spotify · 35\u{202F}%");
    }

    #[test]
    fn play_pause_then_play_again_goes_back_to_the_paused_sonos() {
        let mut t = T::new(true);
        t.press(Action::PlayPause, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::Running { playing: false, track: None })), 15);
        assert_eq!(t.commands(), [ACTION, Command::PlayPause(arc()), Command::Status(arc())]);
        t.done(Outcome::PlayPaused(arc(), Ok(Toggled::Paused)), 60);
        assert_eq!(t.shown(), [OsdContent::Message { icon: OsdIcon::Pause, text: "Pause".into() }]);
        assert!(t.commands().is_empty(), "the status read in flight brings the volume");
        // Sonos paused, the local app open: rule 4 (last target) beats rule 5.
        t.press(Action::PlayPause, 3000);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Paused, LocalSpotify::Running { playing: false, track: None })), 3015);
        assert_eq!(t.commands(), [ACTION, Command::PlayPause(arc())]);
        t.done(Outcome::PlayPaused(arc(), Ok(Toggled::Playing)), 3060);
        assert_eq!(t.shown(), [OsdContent::Message { icon: OsdIcon::Play, text: "Lecture".into() }]);
    }

    #[test]
    fn no_player_shows_it_and_sends_nothing() {
        let mut t = T::new(false);
        t.press(Action::NextTrack, 0);
        t.press(Action::PrevTrack, 5);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, Snapshot::default()), 10);
        assert_eq!(t.commands(), [ACTION]);
        assert_eq!(t.shown(), [OsdContent::Error(Text::NoPlayer.get().into())], "once for both");
        assert_eq!(t.header(), Text::NoPlayer.get());
        assert!(t.c.last.is_none());
    }

    #[test]
    fn next_shows_the_action_then_the_new_title() {
        let mut t = T::new(true);
        t.press(Action::NextTrack, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 15);
        assert_eq!(t.commands(), [ACTION, Command::Skip(arc(), Skip::Next), Command::Status(arc())]);
        let before = Some("A – X".to_owned());
        t.done(Outcome::Skipped(arc(), Skip::Next, Ok(Skipped { restarted: false, before })), 50);
        assert_eq!(t.shown(), [OsdContent::Message { icon: OsdIcon::Next, text: "Suivant".into() }]);
        t.commands();
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(450)));
        t.tick(450);
        assert_eq!(t.commands(), [Command::Track(arc(), 1)]);
        assert_eq!(t.c.deadline_except_poll(), None, "nothing due while the read is in flight");
        // Not changed yet: again at 1 s after the command.
        t.done(Outcome::Track(arc(), 1, Ok(Some(track("A", "X")))), 470);
        assert!(t.shown().is_empty());
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(1050)));
        t.tick(1050);
        t.done(Outcome::Track(arc(), 1, Ok(Some(track("B", "Y")))), 1070);
        let title = OsdContent::Track { icon: OsdIcon::Next, title: "B".into(), artist: Some("Y".into()) };
        assert_eq!(t.shown(), [title]);
        assert_eq!(t.c.deadline_except_poll(), None);
    }

    #[test]
    fn title_wait_gives_up_after_the_last_refresh() {
        let mut t = T::new(true);
        t.press(Action::PrevTrack, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 15);
        t.done(Outcome::Skipped(arc(), Skip::Previous, Ok(Skipped { restarted: false, before: None })), 50);
        assert_eq!(t.shown(), [OsdContent::Message { icon: OsdIcon::Previous, text: "Précédent".into() }]);
        for at in [450, 1050, 2050] {
            t.tick(at);
            t.done(Outcome::Track(arc(), 1, Ok(None)), at + 10);
        }
        assert!(t.shown().is_empty());
        assert!(t.c.watch.is_none());
    }

    #[test]
    fn previous_that_restarts_shows_it_without_a_title_wait() {
        let mut t = T::new(true);
        t.press(Action::PrevTrack, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 15);
        t.done(Outcome::Skipped(arc(), Skip::Previous, Ok(Skipped { restarted: true, before: None })), 50);
        assert_eq!(t.shown(), [OsdContent::Message { icon: OsdIcon::Previous, text: "Début du morceau".into() }]);
        assert!(t.c.watch.is_none());
    }

    #[test]
    fn a_new_action_ends_the_title_wait() {
        let mut t = T::new(true);
        t.press(Action::NextTrack, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 15);
        t.done(Outcome::Skipped(arc(), Skip::Next, Ok(Skipped { restarted: false, before: None })), 50);
        t.tick(450);
        t.shown();
        t.press(Action::VolumeUp, 460);
        t.done(Outcome::Track(arc(), 1, Ok(Some(track("B", "Y")))), 470);
        assert!(t.shown().is_empty(), "the late title does not cover the volume");
    }

    #[test]
    fn errors_go_to_the_osd_and_the_menu_until_the_next_success() {
        let mut t = T::new(true);
        t.c.port().osd_off = true;
        t.press(Action::PlayPause, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 15);
        let f = Failure::new("Sonos injoignable", "timed out");
        t.done(Outcome::PlayPaused(arc(), Err(f)), 2015);
        assert_eq!(t.shown(), [OsdContent::Error("Sonos injoignable".into())]);
        assert_eq!(t.c.port().error.as_deref(), Some("Sonos injoignable"));
        t.press(Action::PlayPause, 3000);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 3015);
        t.done(Outcome::PlayPaused(arc(), Ok(Toggled::Paused)), 3060);
        assert_eq!(t.c.port().error, None);
        assert_eq!(t.c.port().error_changes, 2);
    }

    #[test]
    fn volume_failure_shows_the_backend_message() {
        let mut t = T::new(false);
        t.press(Action::VolumeUp, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Paused, LocalSpotify::Running { playing: true, track: None })), 15);
        let f = Failure::new("Spotify ne répond pas", "timeout");
        t.done(Outcome::VolumeRead(Target::LocalSpotify, Err(f)), 3015);
        assert_eq!(t.shown(), [OsdContent::Error("Spotify ne répond pas".into())]);
        assert_eq!(t.c.port().error.as_deref(), Some("Spotify ne répond pas"));
        assert!(t.c.volume.as_ref().unwrap().machine.is_idle());
    }

    #[test]
    fn stale_sonos_queues_one_discovery_behind_the_commands() {
        let mut t = T::new(true);
        t.press(Action::PlayPause, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 15);
        t.done(Outcome::SonosStale, 15);
        t.done(Outcome::SonosStale, 16);
        assert_eq!(t.commands(), [ACTION, Command::PlayPause(arc()), Command::Status(arc()), Command::Discover]);
        t.done(Outcome::Discovered { result: Ok(1), asked: true, permission_hint: false }, 600);
        assert_eq!(t.commands(), [Command::Snapshot(SnapshotPurpose::Header)]);
    }

    #[test]
    fn an_old_topology_is_refreshed_after_the_action() {
        let mut t = T::new(true);
        t.press(Action::PlayPause, 0);
        let mut snapshot = players(TransportState::Playing, LocalSpotify::NotRunning);
        snapshot.topology_due = true;
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, snapshot), 15);
        assert_eq!(t.commands(), [ACTION, Command::PlayPause(arc()), Command::Status(arc()), Command::RefreshTopology]);
    }

    #[test]
    fn background_failures_leave_no_error_line() {
        let mut t = T::new(true);
        t.done(Outcome::Discovered { result: lost(), asked: true, permission_hint: false }, 0);
        assert_eq!(t.c.port().error, None, "the header says it (choice of the user, 07/12/2026)");
        // An action that cannot reach the Sonos: its error line goes with
        // the next discovery that works.
        t.press(Action::PlayPause, 200);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 215);
        let Err(f) = lost() else { unreachable!() };
        t.done(Outcome::PlayPaused(arc(), Err(f)), 260);
        assert_eq!(t.c.port().error.as_deref(), Some("Sonos injoignable"));
        t.done(Outcome::Discovered { result: Ok(1), asked: true, permission_hint: false }, 900);
        assert_eq!(t.c.port().error, None);
        // Another action's error stays until an action succeeds.
        t.press(Action::PlayPause, 1000);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 1015);
        let f = Failure::new("Action impossible sur cette enceinte", "UPnP 701");
        t.done(Outcome::PlayPaused(arc(), Err(f)), 1060);
        t.done(Outcome::Discovered { result: Ok(1), asked: true, permission_hint: false }, 1900);
        assert_eq!(t.c.port().error.as_deref(), Some("Action impossible sur cette enceinte"));
    }

    #[test]
    fn possible_permission_refusal_retries_the_discovery() {
        let mut t = T::new(true);
        t.c.start(t.t0);
        t.commands();
        let f = Failure::new("Sonos injoignable", "SSDP search failed: No route to host");
        t.done(Outcome::Discovered { result: Err(f.clone()), asked: true, permission_hint: true }, 10);
        assert_eq!(t.c.port().error, None);
        assert!(t.c.port().view.as_ref().is_some_and(|v| v.local_network_denied), "the permission line stays");
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(10) + DISCOVERY_RETRY[0]));
        assert_eq!(t.commands(), [Command::Snapshot(SnapshotPurpose::Header)]);
        t.tick(5010);
        assert_eq!(t.commands(), [Command::Discover]);
        t.done(Outcome::Discovered { result: Err(f), asked: true, permission_hint: true }, 5020);
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(5020) + DISCOVERY_RETRY[1]));
        // Granted meanwhile: no more retries.
        t.tick(20020);
        t.done(Outcome::Discovered { result: Ok(1), asked: true, permission_hint: false }, 20500);
        assert_eq!(t.c.deadline_except_poll(), None);
    }

    fn discovered(result: Result<usize, Failure>, asked: bool) -> Outcome {
        Outcome::Discovered { result, asked, permission_hint: false }
    }

    fn lost() -> Result<usize, Failure> {
        let f = Failure::new("Sonos injoignable", "SSDP search failed: Network is unreachable (os error 51)");
        Err(Failure { kind: FailureKind::SonosUnreachable, ..f })
    }

    /// The Sonos group kept, unread: the network is down.
    fn unknown_arc() -> Snapshot {
        let mut snapshot = players(TransportState::Unknown, LocalSpotify::NotRunning);
        snapshot.players.sonos[0].source = None;
        snapshot
    }

    /// Started, the Sonos group playing and its volume known; then Play/Pause
    /// paused it, so it is the last target.
    fn started_then_paused() -> T {
        let mut t = T::new(true);
        t.c.start(t.t0);
        t.done(discovered(Ok(1), true), 500);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 520);
        t.done(arc_status(Transport::Playing, Some(45)), 540);
        // These tests are about the actions and the discovery.
        t.c.polls = false;
        t.c.poll_at = None;
        t.press(Action::PlayPause, 1000);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 1015);
        t.done(Outcome::PlayPaused(arc(), Ok(Toggled::Paused)), 1060);
        t.commands();
        t.shown();
        t
    }

    #[test]
    fn network_loss_says_sonos_injoignable_and_retries_until_the_sonos_answer() {
        let mut t = started_then_paused();
        assert_eq!(t.c.deadline_except_poll(), None);
        // Wi-Fi off, Volume +: the worker's discovery fails at once, the
        // group is kept with an unknown state, and rule 4 picks it.
        t.press(Action::VolumeUp, 10_000);
        assert_eq!(t.commands(), [ACTION]);
        t.done(discovered(lost(), false), 10_002);
        assert!(t.commands().is_empty(), "the action snapshot reads the players anyway");
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(15_002)), "first retry in 5 s");
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, unknown_arc()), 10_003);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos) · 45\u{202F}%");
        assert_eq!(t.shown(), [arc_volume(50)], "the known volume, at once");
        assert_eq!(t.commands(), [Command::ReadVolume(arc())]);
        let Err(f) = lost() else { unreachable!() };
        t.done(Outcome::VolumeRead(arc(), Err(f)), 10_004);
        assert_eq!(t.shown(), [OsdContent::Error("Sonos injoignable".into())]);
        assert_eq!(t.c.port().error.as_deref(), Some("Sonos injoignable"));

        // Background retries: 5 s, 15 s, 60 s, then every 60 s; a failed
        // action discovery between two keeps the schedule.
        let mut at = 15_002;
        for delay in [15_000, 60_000, 60_000, 60_000] {
            t.tick(at);
            assert_eq!(t.commands(), [Command::Discover]);
            t.done(discovered(lost(), true), at + 1);
            assert!(t.commands().is_empty(), "no header read while still lost");
            assert_eq!(t.c.deadline_except_poll(), Some(t.at(at + 1 + delay)));
            at += 1 + delay;
        }
        t.done(discovered(lost(), false), at - 10_000);
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(at)));
        assert_eq!(t.c.port().error.as_deref(), Some("Sonos injoignable"));

        // Wi-Fi back: the next retry works. No more retries, the error line
        // goes, and the header is read again.
        t.tick(at);
        assert_eq!(t.commands(), [Command::Discover]);
        t.done(discovered(Ok(1), true), at + 300);
        assert_eq!(t.c.deadline_except_poll(), None);
        assert_eq!(t.c.port().error, None);
        assert_eq!(t.commands(), [Command::Snapshot(SnapshotPurpose::Header)]);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Paused, LocalSpotify::NotRunning)), at + 320);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos)");
        assert_eq!(t.commands(), [Command::Status(arc())], "the failed read forgot the volume");
        t.done(arc_status(Transport::Paused, Some(45)), at + 340);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos) · 45\u{202F}%");

        // Lost again later: the backoff starts over at 5 s.
        t.done(discovered(lost(), false), at + 100_000);
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(at + 105_000)));
    }

    #[test]
    fn recovery_by_an_action_clears_the_error_and_the_retries() {
        let mut t = started_then_paused();
        t.press(Action::PlayPause, 10_000);
        t.done(discovered(lost(), false), 10_002);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, unknown_arc()), 10_003);
        assert_eq!(t.commands(), [ACTION, Command::PlayPause(arc())], "rule 4: the paused Sonos");
        let Err(f) = lost() else { unreachable!() };
        t.done(Outcome::PlayPaused(arc(), Err(f)), 10_004);
        assert_eq!(t.c.port().error.as_deref(), Some("Sonos injoignable"));
        // Wi-Fi back before the first retry: the next action's discovery
        // works, before its snapshot.
        t.press(Action::PlayPause, 12_000);
        t.done(discovered(Ok(1), false), 12_015);
        assert_eq!(t.c.deadline_except_poll(), None);
        assert_eq!(t.c.port().error, None, "the action's « Sonos injoignable » is cleared too");
        assert_eq!(t.commands(), [ACTION], "no header read: the action snapshot comes");
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Paused, LocalSpotify::NotRunning)), 12_030);
        assert_eq!(t.commands(), [Command::PlayPause(arc())]);
    }

    #[test]
    fn no_target_with_an_unreachable_sonos_says_sonos_injoignable() {
        // Spotify closed, no last target, the only Sonos unreadable: nothing
        // is sent, but the message says why.
        let mut t = T::new(true);
        t.press(Action::NextTrack, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, unknown_arc()), 10);
        assert_eq!(t.commands(), [ACTION]);
        assert_eq!(t.shown(), [OsdContent::Error("Sonos injoignable".into())]);
        assert_eq!(t.header(), "Sonos injoignable");
        let mut gone = unknown_arc();
        gone.players.sonos[0].state = TransportState::NotAnswering;
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, gone), 20);
        assert_eq!(t.header(), "Sonos injoignable");
    }

    #[test]
    fn healthy_sonos_get_no_discovery_after_startup() {
        let mut t = started_then_paused();
        // A topology refresh behind an action that works: no retry, no
        // header read.
        t.done(discovered(Ok(1), false), 2000);
        assert!(t.commands().is_empty());
        assert_eq!(t.c.deadline_except_poll(), None);
        // A refresh that fails: the Sonos are lost, the header is read again
        // and the retries start.
        t.done(discovered(lost(), false), 3000);
        assert_eq!(t.commands(), [Command::Snapshot(SnapshotPurpose::Header)]);
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(8000)));
        assert_eq!(t.c.port().error, None, "no error line: the header says it");
    }

    const HEADER: Command = Command::Snapshot(SnapshotPurpose::Header);

    /// Started with the macOS firewall prompt still open (B5): the discovery
    /// works but no speaker answers, and the header says so.
    fn started_without_speakers() -> T {
        let mut t = T::new(true);
        t.c.start(t.t0);
        assert_eq!(t.commands(), [Command::Discover]);
        t.done(discovered(Ok(0), true), 2_500);
        assert_eq!(t.commands(), [HEADER]);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, Snapshot::default()), 2_520);
        assert_eq!(t.header(), Text::NoPlayer.get());
        assert_eq!(t.c.port().ready, 1);
        t
    }

    #[test]
    fn an_empty_discovery_is_retried_after_5_15_and_60_s_then_not_any_more() {
        let mut t = started_without_speakers();
        let mut at = 2_500;
        for delay in [5_000, 15_000, 60_000] {
            assert_eq!(t.c.deadline_except_poll(), Some(t.at(at + delay)));
            at += delay;
            t.tick(at);
            assert_eq!(t.commands(), [Command::Discover]);
            at += 2_500; // SSDP waits for answers
            t.done(discovered(Ok(0), true), at);
            assert!(t.commands().is_empty(), "nothing changed: no header read");
        }
        assert_eq!(t.c.deadline_except_poll(), None, "no more tries before the next trigger");
        assert!(t.shown().is_empty(), "the retries are silent");
        assert_eq!(t.c.port().error, None);
        assert_eq!(t.header(), Text::NoPlayer.get());

        // A trigger of SPEC §4 (here a speaker that stopped answering; wake
        // and network change come with D2) starts a new series.
        t.done(Outcome::SonosStale, at + 100_000);
        assert_eq!(t.commands(), [Command::Discover]);
        t.done(discovered(Ok(0), true), at + 102_500);
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(at + 107_500)));
    }

    #[test]
    fn a_retry_that_finds_the_sonos_ends_the_series_and_shows_them() {
        let mut t = started_without_speakers();
        t.tick(7_500);
        assert_eq!(t.commands(), [Command::Discover]);
        t.done(discovered(Ok(0), true), 10_000);
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(25_000)));
        // The user answered the firewall prompt meanwhile.
        t.tick(25_000);
        assert_eq!(t.commands(), [Command::Discover]);
        t.done(discovered(Ok(1), true), 25_465);
        assert_eq!(t.c.deadline_except_poll(), None, "no more retries");
        assert_eq!(t.commands(), [HEADER]);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 25_480);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos)");
        assert_eq!(t.commands(), [Command::Status(arc())]);
        t.done(arc_status(Transport::Playing, Some(45)), 25_500);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos) · 45\u{202F}%");
        assert_eq!(t.c.port().ready, 1);
        assert!(t.shown().is_empty());
    }

    #[test]
    fn an_action_discovery_during_the_series_keeps_its_schedule() {
        let mut t = started_without_speakers();
        // The worker's discovery before an action's snapshot finds nothing
        // either: the next retry keeps its time.
        t.press(Action::PlayPause, 3_000);
        assert_eq!(t.commands(), [ACTION]);
        t.done(discovered(Ok(0), false), 3_010);
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(7_500)));
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, Snapshot::default()), 3_020);
        assert_eq!(t.shown(), [OsdContent::Error(Text::NoPlayer.get().into())]);
        assert!(t.commands().is_empty());
        t.tick(7_500);
        t.done(discovered(Ok(0), true), 10_000);
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(25_000)), "the second retry, not the first again");
        t.commands();
        // The next action's discovery finds them: the series ends, and the
        // action goes to the Sonos.
        t.press(Action::PlayPause, 12_000);
        t.done(discovered(Ok(1), false), 12_465);
        assert_eq!(t.c.deadline_except_poll(), None);
        assert_eq!(t.commands(), [ACTION], "no header read: the action snapshot comes");
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Paused, LocalSpotify::NotRunning)), 12_480);
        assert_eq!(t.commands(), [Command::PlayPause(arc()), Command::Status(arc())]);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos)");
    }

    #[test]
    fn failures_keep_their_own_series_around_empty_discoveries() {
        // Local Network prompt open at startup: the discovery fails at once.
        let mut t = T::new(true);
        t.c.start(t.t0);
        let Err(f) = lost() else { unreachable!() };
        t.done(Outcome::Discovered { result: Err(f.clone()), asked: true, permission_hint: true }, 10);
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(5_010)));
        t.tick(5_010);
        t.done(Outcome::Discovered { result: Err(f), asked: true, permission_hint: true }, 5_020);
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(20_020)));
        // Allowed, but the firewall prompt is still open: the discovery works
        // and finds nothing (the B5 log). The empty series starts.
        t.tick(20_020);
        t.done(discovered(Ok(0), true), 22_520);
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(27_520)));
        // Wi-Fi off: the failures' series again, every minute in the end,
        // whatever is left of the empty one.
        let mut at = 27_520;
        for delay in [5_000, 15_000, 60_000, 60_000, 60_000] {
            t.tick(at);
            t.done(discovered(lost(), true), at + 1);
            assert_eq!(t.c.deadline_except_poll(), Some(t.at(at + 1 + delay)));
            at += 1 + delay;
        }
        assert_eq!(t.c.port().error, None, "background failures: no error line");
        // Wi-Fi back, still no speaker: the empty series goes on (15 s, then
        // 60 s) and ends.
        for delay in [Some(15_000), Some(60_000), None] {
            t.tick(at);
            at += 2_500;
            t.done(discovered(Ok(0), true), at);
            assert_eq!(t.c.deadline_except_poll(), delay.map(|d| t.at(at + d)));
            at += delay.unwrap_or(0);
        }
        assert!(t.shown().is_empty(), "discoveries never show a bubble");
    }

    #[test]
    fn no_empty_retry_without_sonos() {
        let mut t = T::new(false);
        t.c.start(t.t0);
        assert_eq!(t.commands(), [HEADER]);
        // What the worker answers to a discovery when Sonos control is off.
        t.done(discovered(Ok(0), true), 10);
        assert_eq!(t.c.deadline_except_poll(), None);
    }

    #[test]
    fn results_for_a_previous_volume_target_are_dropped() {
        let mut t = T::new(true);
        t.press(Action::VolumeUp, 0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 15);
        t.shown();
        t.done(Outcome::VolumeRead(Target::LocalSpotify, Ok(10)), 30);
        assert!(t.shown().is_empty());
        assert!(!t.c.volume.as_ref().unwrap().machine.is_idle(), "still waiting for its own read");
    }

    /// Started with the Arc playing at 45 %, its state read at 540 ms.
    fn started_playing() -> T {
        let mut t = T::new(true);
        t.c.start(t.t0);
        t.done(discovered(Ok(1), true), 500);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 520);
        t.done(arc_status(Transport::Playing, Some(45)), 540);
        t.commands();
        t
    }

    fn view(t: &mut T) -> TrayView {
        t.c.port().view.clone().expect("a view was published")
    }

    #[test]
    fn polling_cadence_follows_the_target() {
        let playing = TrayView {
            header: tray::Header::Target { name: "Spotify".into(), volume: Some(30), muted: false },
            transport: Transport::Playing,
            ..TrayView::default()
        };
        assert_eq!(poll_interval(&playing), Duration::from_secs(15));
        let input = TrayView { transport: Transport::NoControls, ..playing.clone() };
        assert_eq!(poll_interval(&input), Duration::from_secs(15), "a TV input: the TV may go off (C9)");
        for transport in [Transport::Paused, Transport::Unknown] {
            assert_eq!(poll_interval(&TrayView { transport, ..playing.clone() }), Duration::from_secs(60), "{transport:?}");
        }
        assert_eq!(poll_interval(&TrayView::default()), Duration::from_secs(300), "searching");
        let none = TrayView { header: tray::Header::NoTarget(Text::NoPlayer.get()), ..TrayView::default() };
        assert_eq!(poll_interval(&none), Duration::from_secs(300));
    }

    #[test]
    fn a_playing_target_is_read_again_every_15_s() {
        let mut t = started_playing();
        assert_eq!(t.c.deadline(), Some(t.at(540 + 15_000)));
        t.tick(15_540);
        assert_eq!(t.commands(), [HEADER]);
        t.tick(15_600);
        assert!(t.commands().is_empty(), "one read at a time");
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Paused, LocalSpotify::NotRunning)), 15_560);
        assert_eq!(t.commands(), [Command::Status(arc())]);
        t.done(arc_status(Transport::Paused, Some(30)), 15_580);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos) · 30\u{202F}%");
        assert_eq!(view(&mut t).transport, Transport::Paused);
        assert_eq!(t.c.deadline(), Some(t.at(15_580 + 60_000)), "paused: every minute");
    }

    #[test]
    fn no_player_is_read_again_every_5_min() {
        let mut t = T::new(false);
        t.c.start(t.t0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, Snapshot::default()), 20);
        assert_eq!(t.c.deadline(), Some(t.at(20 + 300_000)));
    }

    #[test]
    fn the_opening_menu_waits_for_its_refresh() {
        let mut t = started_playing();
        t.c.on_menu_opened(t.at(2000));
        assert_eq!(t.commands(), [HEADER]);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 2030);
        assert_eq!(t.commands(), [Command::Status(arc())]);
        assert_eq!(t.c.port().menu_refreshed, 0, "the target's state comes next");
        t.done(arc_status(Transport::Playing, Some(50)), 2080);
        assert_eq!(t.c.port().menu_refreshed, 1);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos) · 50\u{202F}%", "published before the menu opens");
        // A poll later does not tell the menu.
        t.tick(2080 + 15_000);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 17_100);
        t.done(arc_status(Transport::Playing, Some(50)), 17_150);
        assert_eq!(t.c.port().menu_refreshed, 1);
    }

    #[test]
    fn the_menu_does_not_wait_without_a_player_nor_behind_an_action() {
        let mut t = T::new(false);
        t.c.start(t.t0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, Snapshot::default()), 20);
        t.c.on_menu_opened(t.at(1000));
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, Snapshot::default()), 1002);
        assert_eq!(t.c.port().menu_refreshed, 1, "no target: the players are enough");
        t.press(Action::PlayPause, 2000);
        t.c.on_menu_opened(t.at(2001));
        assert_eq!(t.c.port().menu_refreshed, 2, "an action's snapshot is in flight: open at once");
    }

    #[test]
    fn opening_the_menu_reads_the_state_once() {
        let mut t = started_playing();
        t.c.on_menu_opened(t.at(2000));
        assert_eq!(t.commands(), [HEADER]);
        t.c.on_menu_opened(t.at(2010));
        assert!(t.commands().is_empty(), "a read is in flight");
        t.press(Action::NextTrack, 2020);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 2030);
        assert_eq!(t.commands(), [ACTION, Command::Status(arc())]);
    }

    #[test]
    fn sleep_and_lock_stop_the_polling_and_wake_reads_everything_again() {
        let mut t = started_playing();
        t.c.on_system(SystemEvent::Sleep, t.at(1000));
        assert_eq!(t.c.deadline(), None, "nothing runs while asleep");
        t.tick(60_000);
        assert!(t.commands().is_empty());
        t.c.on_system(SystemEvent::Wake, t.at(3_600_000));
        assert_eq!(t.commands(), [Command::Discover, HEADER], "a discovery trigger (SPEC §4), and the tray at once");

        let mut t = started_playing();
        t.c.on_system(SystemEvent::Lock, t.at(1000));
        assert_eq!(t.c.deadline(), None);
        t.c.on_system(SystemEvent::Unlock, t.at(120_000));
        assert_eq!(t.commands(), [HEADER], "no discovery on unlock");
    }

    /// C8: Spotify starting or quitting reads the players at once, not at
    /// the next poll (up to 60 s in pause).
    #[test]
    fn spotify_starting_or_quitting_reads_the_players_at_once() {
        let mut t = started_playing();
        t.c.on_system(SystemEvent::SpotifyQuit, t.at(1000));
        assert_eq!(t.commands(), [HEADER]);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 1010);
        t.done(arc_status(Transport::Playing, Some(45)), 1020);
        t.commands();
        // Started: one read once Spotify is ready; its playback changes
        // until then do not read (C9: the icon flickered).
        t.c.on_system(SystemEvent::SpotifyStarted, t.at(2000));
        t.c.on_system(SystemEvent::SpotifyPlaybackChanged, t.at(2100));
        assert!(t.commands().is_empty());
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(2000) + SPOTIFY_STARTUP));
        t.tick(2000 + 1500);
        assert_eq!(t.commands(), [HEADER]);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 2510);
        t.done(arc_status(Transport::Playing, Some(45)), 2520);
        t.commands();
        // C9: Spotify starts playing: the target may change at once, and
        // a second read a second later (Windows: its volume comes late).
        t.c.on_system(SystemEvent::SpotifyPlaybackChanged, t.at(3000));
        assert_eq!(t.commands(), [HEADER]);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 3010);
        t.done(arc_status(Transport::Playing, Some(45)), 3020);
        t.commands();
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(3000) + SPOTIFY_SETTLE));
        t.tick(4000);
        assert_eq!(t.commands(), [HEADER]);
        assert_eq!(t.c.deadline_except_poll(), None);

        // Asleep or locked: the wake and the unlock read everything.
        let mut t = started_playing();
        t.c.on_system(SystemEvent::Lock, t.at(1000));
        t.c.on_system(SystemEvent::SpotifyQuit, t.at(1500));
        assert!(t.commands().is_empty());
    }

    /// C9: a read of the players that changes the target keeps the tray's
    /// view until the new target's volume is read: no « no volume » icon
    /// in between.
    #[test]
    fn a_new_target_shows_with_its_volume() {
        let mut t = started_playing();
        let before = t.header();
        t.c.on_system(SystemEvent::SpotifyQuit, t.at(1000));
        assert_eq!(t.commands(), [HEADER]);
        let app = LocalSpotify::Running { playing: true, track: None };
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Paused, app)), 1010);
        assert_eq!(t.commands(), [Command::Status(Target::LocalSpotify)]);
        assert_eq!(t.header(), before, "kept until the volume is read");
        let status = Status { transport: Transport::Playing, volume: Some(30), ..Status::default() };
        t.done(Outcome::Status(Target::LocalSpotify, Ok(status)), 1030);
        assert_eq!(t.header(), "Spotify · 30\u{202F}%");
        // A failed read shows the target without its volume.
        t.c.on_system(SystemEvent::SpotifyQuit, t.at(2000));
        t.commands();
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 2010);
        assert_eq!(t.header(), "Spotify · 30\u{202F}%");
        t.done(Outcome::Status(arc(), Err(Failure::new("Sonos injoignable", "test"))), 2030);
        assert!(t.header().starts_with("Arc Ultra + One (Sonos)"), "{}", t.header());
    }

    /// A read in flight may have started before Spotify quit: once it is
    /// done, the players are read again, once.
    #[test]
    fn a_change_during_a_read_reads_again_after_it() {
        let mut t = started_playing();
        t.c.on_menu_opened(t.at(1000));
        assert_eq!(t.commands(), [HEADER]);
        t.c.on_system(SystemEvent::SpotifyQuit, t.at(1005));
        t.c.on_system(SystemEvent::SpotifyQuit, t.at(1006));
        assert!(t.commands().is_empty(), "one read at a time");
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 1010);
        assert_eq!(t.commands(), [Command::Status(arc())]);
        t.done(arc_status(Transport::Playing, Some(45)), 1020);
        assert_eq!(t.commands(), [HEADER], "read again");
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 1030);
        assert_eq!(t.commands(), [Command::Status(arc())]);
        t.done(arc_status(Transport::Playing, Some(45)), 1040);
        assert!(t.commands().is_empty(), "once");

        // During an action's read: after the action's command.
        let mut t = started_playing();
        t.press(Action::NextTrack, 2000);
        assert_eq!(t.commands(), [ACTION]);
        t.c.on_system(SystemEvent::SpotifyQuit, t.at(2005));
        assert!(t.commands().is_empty());
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 2015);
        let commands = t.commands();
        assert!(commands.contains(&HEADER), "{commands:?}");
    }

    #[test]
    fn a_network_change_runs_the_discovery_once_it_settles() {
        let mut t = started_playing();
        t.c.on_system(SystemEvent::NetworkChanged, t.at(1000));
        t.c.on_system(SystemEvent::NetworkChanged, t.at(1500));
        assert!(t.commands().is_empty());
        assert_eq!(t.c.deadline(), Some(t.at(1500) + NETWORK_SETTLE));
        t.tick(3500);
        assert_eq!(t.commands(), [Command::Discover, HEADER]);
        assert_eq!(t.c.deadline_except_poll(), None);
    }

    #[test]
    fn a_network_change_without_sonos_only_reads_the_tray() {
        let mut t = T::new(false);
        t.c.start(t.t0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, Snapshot::default()), 20);
        t.commands();
        t.c.on_system(SystemEvent::NetworkChanged, t.at(1000));
        t.tick(3000);
        assert_eq!(t.commands(), [HEADER]);
    }

    #[test]
    fn asleep_network_changes_and_discovery_retries_wait_for_the_wake() {
        // A network change just before the sleep, then those of Power Nap.
        let mut t = started_playing();
        t.c.on_system(SystemEvent::NetworkChanged, t.at(1000));
        t.c.on_system(SystemEvent::Sleep, t.at(1500));
        t.c.on_system(SystemEvent::NetworkChanged, t.at(20_000));
        assert_eq!(t.c.deadline(), None, "nothing runs while asleep");
        t.tick(30_000);
        assert!(t.commands().is_empty());
        t.c.on_system(SystemEvent::Wake, t.at(600_000));
        assert_eq!(t.commands(), [Command::Discover, HEADER]);
        t.c.on_system(SystemEvent::NetworkChanged, t.at(600_500));
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(600_500) + NETWORK_SETTLE), "awake: a network change counts again");

        // A discovery retry held while asleep: the wake's discovery replaces it.
        let mut t = started_playing();
        t.c.on_system(SystemEvent::NetworkChanged, t.at(1000));
        t.tick(3000);
        assert_eq!(t.commands(), [Command::Discover, HEADER]);
        let f = Failure::new("Sonos injoignable", "SSDP search failed: Network is unreachable");
        t.done(discovered(Err(f), true), 3010);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 3020);
        t.done(arc_status(Transport::Playing, Some(45)), 3040);
        t.commands();
        assert_eq!(t.c.deadline_except_poll(), Some(t.at(3010) + DISCOVERY_RETRY[0]));
        t.c.on_system(SystemEvent::Sleep, t.at(4000));
        assert_eq!(t.c.deadline(), None);
        t.tick(60_000);
        assert!(t.commands().is_empty());
        t.c.on_system(SystemEvent::Wake, t.at(600_000));
        assert_eq!(t.commands(), [Command::Discover, HEADER]);
        t.tick(600_010);
        assert!(t.commands().is_empty(), "no second discovery for the held retry");
    }

    #[test]
    fn play_pause_switches_the_menu_line_at_once() {
        let mut t = started_playing();
        t.press(Action::PlayPause, 2000);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 2015);
        assert_eq!(t.commands(), [ACTION, Command::PlayPause(arc())], "same target: no new read");
        t.done(Outcome::PlayPaused(arc(), Ok(Toggled::Paused)), 2060);
        assert_eq!(view(&mut t).transport, Transport::Paused);
        assert_eq!(t.c.deadline(), Some(t.at(2060 + 60_000)));
    }

    #[test]
    fn a_new_title_shows_in_the_menu() {
        let mut t = started_playing();
        t.press(Action::NextTrack, 2000);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 2015);
        let before = Some("Les Nuits de juillet – Camille Arden".to_owned());
        t.done(Outcome::Skipped(arc(), Skip::Next, Ok(Skipped { restarted: false, before })), 2050);
        t.tick(2450);
        let id = t.c.watch.as_ref().unwrap().id;
        t.done(Outcome::Track(arc(), id, Ok(Some(track("Autre titre", "Autre artiste")))), 2460);
        assert_eq!(view(&mut t).track.map(|t| t.title).as_deref(), Some("Autre titre"));
    }

    #[test]
    fn the_automation_refusal_shows_until_spotify_answers() {
        let mut t = T::new(false);
        t.c.start(t.t0);
        let app = Snapshot {
            players: Players { local_spotify: LocalSpotify::Running { playing: false, track: None }, ..Players::default() },
            ..Snapshot::default()
        };
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, app.clone()), 20);
        assert_eq!(t.commands(), [HEADER, Command::Status(Target::LocalSpotify)]);
        let refused = Failure {
            kind: FailureKind::SpotifyNotPermitted,
            message: Text::SpotifyNotPermitted.get().into(),
            detail: "Apple Event error -1743".into(),
        };
        t.done(Outcome::Status(Target::LocalSpotify, Err(refused)), 40);
        assert!(view(&mut t).automation_denied);
        assert_eq!(t.header(), "Spotify");
        t.c.on_menu_opened(t.at(5000));
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, app), 5020);
        let status = Status { transport: Transport::Paused, track: None, volume: Some(30), ..Status::default() };
        t.done(Outcome::Status(Target::LocalSpotify, Ok(status)), 5040);
        assert!(!view(&mut t).automation_denied);
        assert_eq!(t.header(), "Spotify · 30\u{202F}%");
    }

    // ---- Mute, shuffle, repeat and the menu's slider (G1) ----

    fn app_players(playing: bool) -> Snapshot {
        Snapshot {
            players: Players { local_spotify: LocalSpotify::Running { playing, track: None }, ..Players::default() },
            ..Snapshot::default()
        }
    }

    /// The local app as the header's target, playing at `volume`.
    fn app_started(volume: u8) -> T {
        let mut t = T::new(false);
        t.c.start(t.t0);
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, app_players(true)), 20);
        let status = Status {
            transport: Transport::Playing,
            volume: Some(volume),
            shuffle: Some(false),
            repeat: Some(true),
            ..Status::default()
        };
        t.done(Outcome::Status(Target::LocalSpotify, Ok(status)), 40);
        t.commands();
        t.shown();
        t
    }

    /// Presses `action` at `at`; the app is the target.
    fn press_on_app(t: &mut T, action: Action, at: u64) -> Vec<Command> {
        t.press(action, at);
        assert_eq!(t.commands(), [ACTION]);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, app_players(true)), at + 15);
        t.commands()
    }

    fn muted_app(previous: u8) -> Outcome {
        Outcome::Muted(Target::LocalSpotify, Ok(MuteChange { muted: true, volume: Some(0), previous: Some(previous) }))
    }

    #[test]
    fn the_app_mutes_at_0_and_comes_back_to_its_volume() {
        let mut t = app_started(45);
        let app = Target::LocalSpotify;
        // No volume remembered: 30 % if the app is at 0 already.
        assert_eq!(press_on_app(&mut t, Action::Mute, 1000), [Command::Mute(app.clone(), UNMUTE_DEFAULT_VOLUME)]);
        t.done(muted_app(45), 1060);
        assert_eq!(t.shown(), [OsdContent::Message { icon: OsdIcon::Muted, text: "Son coupé".into() }]);
        assert_eq!(t.header(), "Spotify · son coupé");
        let spec = tray::menu_spec(&view(&mut t));
        assert!(spec.muted && spec.volume == 0);
        assert_eq!(tray::icon_choice(&view(&mut t), true).step, Some(0));

        // The volume before the mute comes back.
        assert_eq!(press_on_app(&mut t, Action::Mute, 3000), [Command::Mute(app.clone(), 45)]);
        let unmuted = MuteChange { muted: false, volume: Some(45), previous: None };
        t.done(Outcome::Muted(app, Ok(unmuted)), 3060);
        assert_eq!(t.shown(), [OsdContent::Volume { percent: 45, player: "Spotify".into() }]);
        assert_eq!(t.header(), "Spotify · 45\u{202F}%");
        assert!(t.c.mute_memory.is_empty());
    }

    #[test]
    fn volume_up_on_the_muted_app_starts_from_the_volume_before() {
        let mut t = app_started(45);
        press_on_app(&mut t, Action::Mute, 1000);
        t.done(muted_app(45), 1060);
        t.shown();
        assert!(press_on_app(&mut t, Action::VolumeUp, 2000).is_empty(), "known: no read");
        assert_eq!(t.shown(), [OsdContent::Volume { percent: 50, player: "Spotify".into() }]);
        t.tick(2015 + 150);
        assert_eq!(t.commands(), [Command::WriteVolume(Target::LocalSpotify, VolumeWrite::Absolute(50))]);
        t.done(Outcome::VolumeWritten(Target::LocalSpotify, Ok(None)), 2200);
        assert_eq!(t.header(), "Spotify · 50\u{202F}%");
        assert!(t.c.mute_memory.is_empty(), "the volume is above 0: forgotten");
    }

    #[test]
    fn a_volume_seen_above_0_forgets_the_mute() {
        let mut t = app_started(45);
        press_on_app(&mut t, Action::Mute, 1000);
        t.done(muted_app(45), 1060);
        // Raised from the app itself: the next mute mutes, from 60.
        t.c.on_menu_opened(t.at(10_000));
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, app_players(true)), 10_020);
        let status = Status { transport: Transport::Playing, volume: Some(60), ..Status::default() };
        t.done(Outcome::Status(Target::LocalSpotify, Ok(status)), 10_040);
        assert_eq!(t.header(), "Spotify · 60\u{202F}%");
        assert!(t.c.mute_memory.is_empty());
    }

    #[test]
    fn a_muted_sonos_group_keeps_its_volume_and_volume_up_unmutes_it() {
        let mut t = started_playing();
        t.press(Action::Mute, 1000);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 1015);
        assert_eq!(t.commands(), [ACTION, Command::Mute(arc(), UNMUTE_DEFAULT_VOLUME)]);
        t.done(Outcome::Muted(arc(), Ok(MuteChange { muted: true, volume: None, previous: None })), 1040);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos) · son coupé");
        assert!(t.c.mute_memory.is_empty(), "Sonos have a real mute");
        assert_eq!(tray::menu_spec(&view(&mut t)).volume, 0);
        t.shown();

        // From the group volume kept, 45 + 5; the write unmutes (executor).
        t.press(Action::VolumeUp, 1500);
        t.done(Outcome::Snapshot(SnapshotPurpose::Action, players(TransportState::Playing, LocalSpotify::NotRunning)), 1515);
        assert_eq!(t.shown(), [arc_volume(50)]);
        t.tick(1515 + 150);
        let commands = t.commands();
        assert!(commands.contains(&Command::WriteVolume(arc(), VolumeWrite::Relative { snapshot: true, delta: 5 })), "{commands:?}");
        t.done(Outcome::VolumeWritten(arc(), Ok(Some(50))), 1700);
        assert_eq!(t.header(), "Arc Ultra + One (Sonos) · 50\u{202F}%");
    }

    #[test]
    fn the_status_brings_the_sonos_mute_and_the_switches() {
        let mut t = started_playing();
        let status = Status {
            transport: Transport::Playing,
            volume: Some(45),
            muted: Some(true),
            shuffle: Some(true),
            repeat: Some(false),
            ..Status::default()
        };
        t.c.on_menu_opened(t.at(5000));
        t.done(Outcome::Snapshot(SnapshotPurpose::Header, players(TransportState::Playing, LocalSpotify::NotRunning)), 5020);
        t.done(Outcome::Status(arc(), Ok(status)), 5040);
        let v = view(&mut t);
        assert_eq!(v.header_line(), "Arc Ultra + One (Sonos) · son coupé");
        assert_eq!((v.shuffle, v.repeat), (Some(true), Some(false)));
    }

    #[test]
    fn switches_show_their_new_value() {
        let mut t = app_started(45);
        let app = Target::LocalSpotify;
        assert_eq!(press_on_app(&mut t, Action::Shuffle, 1000), [Command::Switch(app.clone(), Switch::Shuffle)]);
        t.done(Outcome::Switched(app.clone(), Switch::Shuffle, Ok(true)), 1030);
        assert_eq!(t.shown(), [OsdContent::Message { icon: OsdIcon::Shuffle, text: "Aléatoire : oui".into() }]);
        assert_eq!(view(&mut t).shuffle, Some(true));

        assert_eq!(press_on_app(&mut t, Action::Repeat, 2000), [Command::Switch(app.clone(), Switch::Repeat)]);
        t.done(Outcome::Switched(app.clone(), Switch::Repeat, Ok(false)), 2030);
        assert_eq!(t.shown(), [OsdContent::Message { icon: OsdIcon::Repeat, text: "Répétition : non".into() }]);
        assert_eq!(view(&mut t).repeat, Some(false));
        assert_eq!(t.c.port().successes, 2);

        // Refused (the TV input, a source that cannot): the error bubble.
        press_on_app(&mut t, Action::Shuffle, 3000);
        let refused = Failure::new(Text::SonosUnsupportedSource.get(), "UPnP 712");
        t.done(Outcome::Switched(app, Switch::Shuffle, Err(refused)), 3030);
        assert_eq!(t.shown(), [OsdContent::Error("Action non disponible sur cette source".into())]);
        assert_eq!(view(&mut t).shuffle, Some(true), "unchanged");
    }

    #[test]
    fn the_slider_drives_the_header_target_through_the_volume_machine() {
        let mut t = app_started(45);
        t.c.on_set_volume(20, t.at(1000));
        t.c.on_set_volume(22, t.at(1040));
        assert!(t.commands().is_empty(), "no snapshot: the menu's target");
        assert_eq!(
            t.shown(),
            [
                OsdContent::Volume { percent: 20, player: "Spotify".into() },
                OsdContent::Volume { percent: 22, player: "Spotify".into() }
            ]
        );
        t.tick(1040 + 150);
        assert_eq!(t.commands(), [Command::WriteVolume(Target::LocalSpotify, VolumeWrite::Absolute(22))]);
        assert_eq!(t.c.last, Some(Target::LocalSpotify));

        // Without a target, nothing.
        let mut t = T::new(false);
        t.c.on_set_volume(20, t.at(0));
        assert!(t.commands().is_empty() && t.shown().is_empty());
    }

    #[test]
    fn a_local_network_refusal_shows_until_a_discovery_works() {
        let mut t = T::new(true);
        t.c.start(t.t0);
        let refused = Failure::new(Text::SonosUnreachable.get(), "EHOSTUNREACH");
        t.done(Outcome::Discovered { result: Err(refused), asked: true, permission_hint: true }, 10);
        assert!(view(&mut t).local_network_denied);
        t.done(discovered(Ok(1), true), 5020);
        assert!(!view(&mut t).local_network_denied);
    }
}
