//! Command target choice (SPEC §1 *Cible des commandes*): a pure function of
//! the players visible now and of the last target piloted.
//!
//! Choices the spec leaves open:
//! - Rule 7 (« un groupe Sonos en pause qui a une source ») also takes a
//!   `STOPPED` group with a source: Sonos stops, rather than pauses, radio
//!   streams, and Play resumes them. See [`TransportState::is_resumable`].
//!   The TV and line-in inputs are not a source (SPEC §1).
//! - The same-device exception of rules 4 and 5 (the local app drives a
//!   paused Sonos group over Spotify Connect: that group is the target, over
//!   UPnP) tells « same device » by the current track: its Spotify URI on
//!   both sides (the app's `id of current track`, the Sonos's DIDL `res`),
//!   else title and artist. A stopped group counts as paused, as in rule 7.
//!   See [`TrackKey::same_as`].
//! - Rule 4 keeps a Spotify API device only while it is the active device:
//!   commands carry no `device_id` (§1), so they always reach the active one.
//! - A Sonos group whose state cannot be read (SPEC §4 *Sonos*, « Sonos
//!   injoignable ») is kept in the players with one of two states, so that
//!   losing the network does not make the Sonos vanish:
//!   - [`TransportState::Unknown`]: the network is down (or a read failed at
//!     once). The group may still be there: rule 4 keeps it as the last
//!     target, so that a Play meant for it is not sent to another player;
//!     no other rule picks it (nothing says it plays, nor what Play would
//!     resume);
//!   - [`TransportState::NotAnswering`]: the network works but the group does
//!     not answer (speakers off, another network): no rule picks it, as if
//!     it were gone.
//!
//!   When no rule picks anything and such a group exists, rule 8 says
//!   « Sonos injoignable » rather than « Aucun lecteur trouvé »
//!   ([`no_target_message`]).
//! - Name order is case-insensitive, ties broken by id, so the choice is stable.

use super::volume::VolumeMode;
use crate::messages::Text;

/// Who receives the commands. Identity only: it survives a refresh, a
/// rename or a change of group members.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    /// A Sonos group, by its coordinator's UUID (`RINCON_…`).
    Sonos(String),
    /// The local Spotify app, and the device it plays on in Spotify Connect.
    LocalSpotify,
    /// The Spotify Web API's active device, by device id.
    SpotifyApi(String),
}

impl Target {
    pub fn volume_mode(&self) -> VolumeMode {
        match self {
            Target::Sonos(_) => VolumeMode::Relative,
            Target::LocalSpotify | Target::SpotifyApi(_) => VolumeMode::Absolute,
        }
    }
}

/// A Sonos group's transport state (`GetTransportInfo`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportState {
    Playing,
    Transitioning,
    /// `PAUSED_PLAYBACK`.
    Paused,
    Stopped,
    /// Not read: this computer cannot reach the network, or the read failed
    /// at once. The group may still be there: only rule 4 picks it.
    Unknown,
    /// Not read: the network works but the group does not answer. No rule
    /// picks it.
    NotAnswering,
}

impl TransportState {
    /// Rule 1: « en lecture ».
    pub fn is_playing(self) -> bool {
        matches!(self, TransportState::Playing | TransportState::Transitioning)
    }

    /// Rule 7: not playing, and Play can resume it if it has a source.
    pub fn is_resumable(self) -> bool {
        matches!(self, TransportState::Paused | TransportState::Stopped)
    }

    /// The state could not be read: « Sonos injoignable ».
    pub fn is_unreachable(self) -> bool {
        matches!(self, TransportState::Unknown | TransportState::NotAnswering)
    }
}

/// A track as a player reports it: enough to tell whether the local app and a
/// Sonos group are on the same Spotify Connect session (rules 4 and 5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackKey {
    /// Spotify URI (`spotify:track:…`), when the player gives one.
    pub uri: Option<String>,
    pub title: Option<String>,
    pub artist: Option<String>,
}

impl TrackKey {
    /// The same track: by URI when both sides give one, else by title and
    /// artist when both give both. Unknown is never the same.
    pub fn same_as(&self, other: &TrackKey) -> bool {
        if let (Some(a), Some(b)) = (&self.uri, &other.uri) {
            return a == b;
        }
        matches!((self.names(), other.names()), (Some(a), Some(b)) if a == b)
    }

    /// Title and artist, trimmed, when both are known.
    fn names(&self) -> Option<(&str, &str)> {
        Some((self.title.as_deref()?.trim(), self.artist.as_deref()?.trim()))
    }
}

/// For the log: the URI, else « Titre – Artiste ».
impl std::fmt::Display for TrackKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.uri, &self.title, &self.artist) {
            (Some(uri), _, _) => f.write_str(uri),
            (None, Some(title), Some(artist)) => write!(f, "{title} – {artist}"),
            (None, Some(title), None) => f.write_str(title),
            (None, None, _) => f.write_str("unknown"),
        }
    }
}

/// What a Sonos group plays, as far as the choice of the target goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupSource {
    /// Nothing loaded.
    Empty,
    /// The TV or line-in input: not a source for rule 7, Play cannot resume
    /// it (SPEC §1).
    Input,
    /// The TV input with no sound coming in (`HTAudioIn`, C9): the TV is
    /// off. Never playing for rule 1, whatever the group's state.
    SilentInput,
    /// A Spotify Connect session (`x-sonos-vli:…,spotify:…`), with its
    /// current track when it was read (rules 4 and 5).
    SpotifyConnect(Option<TrackKey>),
    /// Anything else Play can resume: the queue, a radio stream, AirPlay…
    Media,
}

impl GroupSource {
    /// Rule 7: « qui a une source ».
    pub fn can_resume(&self) -> bool {
        matches!(self, GroupSource::SpotifyConnect(_) | GroupSource::Media)
    }
}

/// A Sonos group, as seen through its coordinator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SonosGroup {
    /// The coordinator's UUID (`RINCON_…`): the group's identity.
    pub coordinator: String,
    /// The rooms of the group, e.g. « Arc Ultra + One ».
    pub name: String,
    pub state: TransportState,
    /// `None` when not read (a playing group while the local app is not
    /// running: rule 1 then does not look at its source), or a failed read.
    pub source: Option<GroupSource>,
}

impl SonosGroup {
    /// Rule 1: playing, unless on the TV or line-in input while the local
    /// app plays (decision of 12/12/2026: the Arc stays `PLAYING` on the TV
    /// input with the TV off), or on the TV input with no sound coming in
    /// (decision of 13/12/2026, C9). A source that was not read does not
    /// count as an input.
    fn counts_as_playing(&self, app_playing: bool) -> bool {
        self.state.is_playing()
            && match self.source {
                Some(GroupSource::SilentInput) => false,
                Some(GroupSource::Input) => !app_playing,
                _ => true,
            }
    }

    /// Rule 7: paused or stopped, with something Play can resume.
    fn is_resumable(&self) -> bool {
        self.state.is_resumable() && self.source.as_ref().is_some_and(GroupSource::can_resume)
    }

    /// The same-device exception of rules 4 and 5: paused on the Spotify
    /// Connect session that the local app, on `app_track`, drives.
    fn is_driven_by_app(&self, app_track: &TrackKey) -> bool {
        let on_track = |track: &TrackKey| track.same_as(app_track);
        self.state.is_resumable()
            && matches!(&self.source, Some(GroupSource::SpotifyConnect(Some(track))) if on_track(track))
    }
}

/// The local Spotify app.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LocalSpotify {
    #[default]
    NotRunning,
    Running {
        playing: bool,
        /// Its current track, read only when the same-device exception of
        /// rules 4 and 5 may apply (the app paused, a paused Sonos group on
        /// Spotify Connect).
        track: Option<TrackKey>,
    },
}

/// A device seen by the Spotify Web API (API mode only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiDevice {
    /// `device.id`, or its name when Spotify gives no id.
    pub id: String,
    pub name: String,
    pub is_active: bool,
    pub is_playing: bool,
    /// Never a target (§1): a Sonos in Spotify Connect is driven over UPnP.
    pub is_restricted: bool,
}

impl ApiDevice {
    fn usable(&self) -> bool {
        !self.is_restricted
    }
}

/// The players visible now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Players {
    /// Sonos groups (empty when Sonos control is off).
    pub sonos: Vec<SonosGroup>,
    pub local_spotify: LocalSpotify,
    /// Spotify Web API devices (empty when API mode is off).
    pub api_devices: Vec<ApiDevice>,
}

impl Players {
    /// Rule 4: the last target is still there to receive commands. Not a
    /// group on the TV input without sound (C9): the TV is off, Play cannot
    /// resume it, there is nothing to control.
    fn still_has(&self, target: &Target) -> bool {
        match target {
            Target::Sonos(id) => self.sonos.iter().any(|g| {
                &g.coordinator == id
                    && g.state != TransportState::NotAnswering
                    && g.source != Some(GroupSource::SilentInput)
            }),
            Target::LocalSpotify => matches!(self.local_spotify, LocalSpotify::Running { .. }),
            Target::SpotifyApi(id) => self
                .api_devices
                .iter()
                .any(|d| &d.id == id && d.is_active && d.usable()),
        }
    }

    /// The same-device exception of rules 4 and 5: the paused Sonos group
    /// that the local app drives over Spotify Connect, if any (by name if
    /// several, which should not happen).
    fn group_driven_by_app(&self) -> Option<&SonosGroup> {
        let LocalSpotify::Running { track: Some(track), .. } = &self.local_spotify else {
            return None;
        };
        let driven: Vec<&SonosGroup> = self.sonos.iter().filter(|g| g.is_driven_by_app(track)).collect();
        first_by_name(&driven)
    }
}

/// The SPEC §1 rule that chose a target, in priority order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    SonosPlaying,
    LocalSpotifyPlaying,
    ApiDevicePlaying,
    LastTarget,
    /// Rule 4's same-device exception: the last target is the local app,
    /// which drives this paused Sonos group over Spotify Connect, so the
    /// group is driven over UPnP instead.
    LastTargetOnSonos,
    LocalSpotifyRunning,
    /// Rule 5's same-device exception: the local app drives this paused
    /// Sonos group over Spotify Connect, so the group is driven over UPnP
    /// instead.
    LocalSpotifyOnSonos,
    ApiDeviceActive,
    SonosPaused,
}

impl Rule {
    /// Its number in SPEC §1.
    pub fn number(self) -> u8 {
        match self {
            Rule::SonosPlaying => 1,
            Rule::LocalSpotifyPlaying => 2,
            Rule::ApiDevicePlaying => 3,
            Rule::LastTarget | Rule::LastTargetOnSonos => 4,
            Rule::LocalSpotifyRunning | Rule::LocalSpotifyOnSonos => 5,
            Rule::ApiDeviceActive => 6,
            Rule::SonosPaused => 7,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub target: Target,
    /// Why, for the log.
    pub rule: Rule,
}

/// What to show when [`select`] finds nothing: « Sonos injoignable » if a
/// known Sonos group could not be read (it is the player the user is likely
/// after), else « Aucun lecteur trouvé ».
pub fn no_target_message(players: &Players) -> &'static str {
    if players.sonos.iter().any(|g| g.state.is_unreachable()) {
        Text::SonosUnreachable.get()
    } else {
        Text::NoPlayer.get()
    }
}

/// Chooses the target of the next command (SPEC §1), or `None` for rule 8
/// (« Aucun lecteur trouvé », [`Text::NoPlayer`]). `last` is the last target
/// piloted, kept in memory only.
pub fn select(players: &Players, last: Option<&Target>) -> Option<Selection> {
    let pick = |target, rule| Some(Selection { target, rule });

    // 1. A playing Sonos group: the last piloted, else by name. It also wins
    //    when the local app plays on it in Spotify Connect (UPnP is faster).
    //    A group on the TV or line-in input does not count while the local
    //    app plays.
    let app_playing = matches!(players.local_spotify, LocalSpotify::Running { playing: true, .. });
    let playing: Vec<&SonosGroup> =
        players.sonos.iter().filter(|g| g.counts_as_playing(app_playing)).collect();
    let last_playing = playing
        .iter()
        .copied()
        .find(|g| matches!(last, Some(Target::Sonos(id)) if *id == g.coordinator));
    if let Some(group) = last_playing.or_else(|| first_by_name(&playing)) {
        return pick(Target::Sonos(group.coordinator.clone()), Rule::SonosPlaying);
    }

    // 2. The local Spotify app, playing.
    if app_playing {
        return pick(Target::LocalSpotify, Rule::LocalSpotifyPlaying);
    }

    // 3. A playing, unrestricted API device.
    if let Some(device) = first_api_device(players, |d| d.is_playing) {
        return pick(Target::SpotifyApi(device.id.clone()), Rule::ApiDevicePlaying);
    }

    // 4. The last target, if still there: Play resumes what was just paused.
    //    If it is the local app and the app drives a paused Sonos group over
    //    Spotify Connect: that group, over UPnP (same device, balanced group
    //    volume, faster).
    if let Some(last) = last.filter(|t| players.still_has(t)) {
        if *last == Target::LocalSpotify {
            if let Some(group) = players.group_driven_by_app() {
                return pick(Target::Sonos(group.coordinator.clone()), Rule::LastTargetOnSonos);
            }
        }
        return pick(last.clone(), Rule::LastTarget);
    }

    // 5. The local Spotify app, running. Same exception as rule 4.
    if let LocalSpotify::Running { .. } = players.local_spotify {
        if let Some(group) = players.group_driven_by_app() {
            return pick(Target::Sonos(group.coordinator.clone()), Rule::LocalSpotifyOnSonos);
        }
        return pick(Target::LocalSpotify, Rule::LocalSpotifyRunning);
    }

    // 6. The active, unrestricted API device.
    if let Some(device) = first_api_device(players, |d| d.is_active) {
        return pick(Target::SpotifyApi(device.id.clone()), Rule::ApiDeviceActive);
    }

    // 7. A paused Sonos group with a source (not the TV or line-in input), by
    //    name.
    let paused: Vec<&SonosGroup> = players.sonos.iter().filter(|g| g.is_resumable()).collect();
    if let Some(group) = first_by_name(&paused) {
        return pick(Target::Sonos(group.coordinator.clone()), Rule::SonosPaused);
    }

    // 8. « Aucun lecteur trouvé ».
    None
}

fn first_by_name<'a>(groups: &[&'a SonosGroup]) -> Option<&'a SonosGroup> {
    groups
        .iter()
        .copied()
        .min_by_key(|g| (g.name.to_lowercase(), g.coordinator.clone()))
}

/// The unrestricted device matching `wanted`; the active one first if
/// several do, then by name.
fn first_api_device(players: &Players, wanted: impl Fn(&ApiDevice) -> bool) -> Option<&ApiDevice> {
    players
        .api_devices
        .iter()
        .filter(|d| d.usable() && wanted(d))
        .min_by_key(|d| (!d.is_active, d.name.to_lowercase(), d.id.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use TransportState::*;

    fn sonos(id: &str, name: &str, state: TransportState, has_source: bool) -> SonosGroup {
        let source = if has_source { GroupSource::Media } else { GroupSource::Empty };
        sonos_on(id, name, state, source)
    }

    fn sonos_on(id: &str, name: &str, state: TransportState, source: GroupSource) -> SonosGroup {
        SonosGroup { coordinator: id.into(), name: name.into(), state, source: Some(source) }
    }

    fn api(id: &str, active: bool, playing: bool, restricted: bool) -> ApiDevice {
        ApiDevice {
            id: id.into(),
            name: id.into(),
            is_active: active,
            is_playing: playing,
            is_restricted: restricted,
        }
    }

    const RUNNING: LocalSpotify = LocalSpotify::Running { playing: false, track: None };
    const PLAYING: LocalSpotify = LocalSpotify::Running { playing: true, track: None };

    fn chosen(players: &Players, last: Option<&Target>) -> (Target, Rule) {
        let s = select(players, last).expect("a target");
        (s.target, s.rule)
    }

    fn s(id: &str) -> Target {
        Target::Sonos(id.into())
    }

    fn a(id: &str) -> Target {
        Target::SpotifyApi(id.into())
    }

    // ---- One scenario per rule ----

    #[test]
    fn rule_1_playing_sonos_group() {
        for state in [Playing, Transitioning] {
            let players = Players {
                sonos: vec![sonos("R_ARC", "Arc Ultra + One", state, true)],
                local_spotify: RUNNING,
                api_devices: vec![api("phone", true, false, false)],
            };
            assert_eq!(chosen(&players, Some(&Target::LocalSpotify)), (s("R_ARC"), Rule::SonosPlaying));
        }
    }

    #[test]
    fn rule_2_local_app_playing() {
        let players = Players {
            sonos: vec![sonos("R_ARC", "Arc", Paused, true)],
            local_spotify: PLAYING,
            api_devices: vec![api("phone", true, false, false)],
        };
        assert_eq!(chosen(&players, Some(&s("R_ARC"))), (Target::LocalSpotify, Rule::LocalSpotifyPlaying));
    }

    #[test]
    fn rule_3_api_device_playing() {
        let players = Players {
            sonos: vec![sonos("R_ARC", "Arc", Paused, true)],
            local_spotify: RUNNING,
            api_devices: vec![api("pc", false, false, false), api("phone", true, true, false)],
        };
        assert_eq!(chosen(&players, Some(&s("R_ARC"))), (a("phone"), Rule::ApiDevicePlaying));
    }

    #[test]
    fn rule_4_last_target_lets_play_resume_a_just_paused_player() {
        // The Sonos was just paused from Tinydial while the local app is open:
        // Play must go back to the Sonos, not to the app (rule 5).
        let players = Players {
            sonos: vec![sonos("R_ARC", "Arc", Paused, true)],
            local_spotify: RUNNING,
            api_devices: vec![],
        };
        assert_eq!(chosen(&players, Some(&s("R_ARC"))), (s("R_ARC"), Rule::LastTarget));
        // Same for an API device paused, with the local app open.
        let players = Players {
            local_spotify: RUNNING,
            api_devices: vec![api("phone", true, false, false)],
            ..Players::default()
        };
        assert_eq!(chosen(&players, Some(&a("phone"))), (a("phone"), Rule::LastTarget));
        // And the local app, paused, with a paused Sonos around.
        let players = Players {
            sonos: vec![sonos("R_ARC", "Arc", Paused, true)],
            local_spotify: RUNNING,
            ..Players::default()
        };
        assert_eq!(
            chosen(&players, Some(&Target::LocalSpotify)),
            (Target::LocalSpotify, Rule::LastTarget)
        );
    }

    #[test]
    fn rule_5_local_app_running() {
        let players = Players {
            sonos: vec![sonos("R_ARC", "Arc", Paused, true)],
            local_spotify: RUNNING,
            api_devices: vec![api("phone", true, false, false)],
        };
        assert_eq!(chosen(&players, None), (Target::LocalSpotify, Rule::LocalSpotifyRunning));
    }

    #[test]
    fn rule_6_active_api_device() {
        let players = Players {
            sonos: vec![sonos("R_ARC", "Arc", Paused, true)],
            local_spotify: LocalSpotify::NotRunning,
            api_devices: vec![api("pc", false, false, false), api("phone", true, false, false)],
        };
        assert_eq!(chosen(&players, None), (a("phone"), Rule::ApiDeviceActive));
    }

    #[test]
    fn rule_7_paused_sonos_group_with_a_source() {
        let players = Players {
            sonos: vec![
                sonos("R_EMPTY", "Arc", Paused, false),
                sonos("R_ONE", "One", Paused, true),
                sonos("R_BAR", "Bureau", Stopped, true),
            ],
            ..Players::default()
        };
        // « Arc » has nothing to play; « Bureau » (stopped stream) comes before « One ».
        assert_eq!(chosen(&players, None), (s("R_BAR"), Rule::SonosPaused));
    }

    #[test]
    fn rule_7_tv_and_line_in_inputs_are_not_a_source() {
        let inputs = Players {
            sonos: vec![
                sonos_on("R_ARC", "Arc Ultra", Paused, GroupSource::Input),
                sonos_on("R_LINE", "Atelier", Stopped, GroupSource::Input),
            ],
            ..Players::default()
        };
        assert_eq!(select(&inputs, None), None);
        // A group with a source comes first, even after them by name; a source
        // that could not be read is not one.
        let mut players = inputs.clone();
        players.sonos.push(SonosGroup { source: None, ..sonos("R_BAR", "Bureau", Paused, true) });
        players.sonos.push(sonos_on("R_ONE", "One", Paused, GroupSource::SpotifyConnect(None)));
        assert_eq!(chosen(&players, None), (s("R_ONE"), Rule::SonosPaused));
        // Rule 4 still applies to such a group, when it was the last target…
        assert_eq!(chosen(&inputs, Some(&s("R_ARC"))), (s("R_ARC"), Rule::LastTarget));
        // … and rule 1 when it plays (its source is not even read).
        let playing = Players {
            sonos: vec![SonosGroup { source: None, ..sonos("R_ARC", "Arc Ultra", Playing, false) }],
            ..Players::default()
        };
        assert_eq!(chosen(&playing, None), (s("R_ARC"), Rule::SonosPlaying));
    }

    #[test]
    fn rule_1_tv_and_line_in_inputs_give_way_to_the_playing_app() {
        let tv = |state| sonos_on("R_ARC", "Arc Ultra", state, GroupSource::Input);
        let line = |state| sonos_on("R_LINE", "Atelier", state, GroupSource::Input);
        // The Arc stays PLAYING on the TV input, TV off: the playing app wins,
        // even when the Arc was the last target.
        for state in [Playing, Transitioning] {
            let players = Players { sonos: vec![tv(state), line(state)], local_spotify: PLAYING, ..Players::default() };
            assert_eq!(chosen(&players, None), (Target::LocalSpotify, Rule::LocalSpotifyPlaying));
            assert_eq!(chosen(&players, Some(&s("R_ARC"))), (Target::LocalSpotify, Rule::LocalSpotifyPlaying));
        }
        // The app not playing, or not running: the input still counts.
        for app in [RUNNING, LocalSpotify::NotRunning] {
            let players = Players { sonos: vec![tv(Playing)], local_spotify: app, ..Players::default() };
            assert_eq!(chosen(&players, None), (s("R_ARC"), Rule::SonosPlaying));
        }
        // Another playing group with a real source still wins over the app…
        for source in [GroupSource::Media, GroupSource::SpotifyConnect(None)] {
            let players = Players {
                sonos: vec![tv(Playing), sonos_on("R_ONE", "One", Playing, source)],
                local_spotify: PLAYING,
                ..Players::default()
            };
            assert_eq!(chosen(&players, Some(&s("R_ARC"))), (s("R_ONE"), Rule::SonosPlaying));
        }
        // … and so does a playing group whose source could not be read.
        let unread = SonosGroup { source: None, ..tv(Playing) };
        let players = Players { sonos: vec![unread], local_spotify: PLAYING, ..Players::default() };
        assert_eq!(chosen(&players, None), (s("R_ARC"), Rule::SonosPlaying));
        // The TV input without sound (TV off, C9): never playing, whatever
        // the app does; the paused app is the target (rule 5), or nothing.
        let silent = sonos_on("R_ARC", "Arc Ultra", Playing, GroupSource::SilentInput);
        let players = Players { sonos: vec![silent.clone()], local_spotify: RUNNING, ..Players::default() };
        assert_eq!(chosen(&players, None), (Target::LocalSpotify, Rule::LocalSpotifyRunning));
        let players = Players { sonos: vec![silent.clone()], ..Players::default() };
        assert_eq!(select(&players, None), None);
        // … not even when it was the last target (rule 4): TV off, nothing
        // to control.
        assert_eq!(select(&players, Some(&s("R_ARC"))), None);
        let players = Players { sonos: vec![silent.clone()], local_spotify: RUNNING, ..Players::default() };
        assert_eq!(chosen(&players, Some(&s("R_ARC"))), (Target::LocalSpotify, Rule::LocalSpotifyRunning));
        // With API mode, a playing API device does not change rule 2.
        let players = Players {
            sonos: vec![tv(Playing)],
            local_spotify: PLAYING,
            api_devices: vec![api("phone", true, true, false)],
        };
        assert_eq!(chosen(&players, None), (Target::LocalSpotify, Rule::LocalSpotifyPlaying));
    }

    #[test]
    fn rule_8_no_player() {
        assert_eq!(select(&Players::default(), None), None);
        assert_eq!(select(&Players::default(), Some(&Target::LocalSpotify)), None);
        let players = Players {
            sonos: vec![sonos("R_ARC", "Arc", Stopped, false)],
            local_spotify: LocalSpotify::NotRunning,
            api_devices: vec![api("phone", false, false, false)],
        };
        assert_eq!(select(&players, None), None);
        assert_eq!(Text::NoPlayer.get(), "Aucun lecteur trouvé");
        assert_eq!(no_target_message(&players), Text::NoPlayer.get());
    }

    // ---- Sonos groups that cannot be read (network loss) ----

    fn unreadable(id: &str, name: &str, state: TransportState) -> SonosGroup {
        SonosGroup { coordinator: id.into(), name: name.into(), state, source: None }
    }

    #[test]
    fn unknown_group_stays_the_last_target_and_nothing_else() {
        let players = Players {
            sonos: vec![unreadable("R_ARC", "Arc Ultra + One", Unknown)],
            local_spotify: RUNNING,
            api_devices: vec![],
        };
        // Rule 4: a Play meant for the Sonos does not go to the app.
        assert_eq!(chosen(&players, Some(&s("R_ARC"))), (s("R_ARC"), Rule::LastTarget));
        // Otherwise the app (rule 5): an unknown state is not « playing ».
        assert_eq!(chosen(&players, None), (Target::LocalSpotify, Rule::LocalSpotifyRunning));
        // Alone, not a rule 7 candidate (nothing says what Play would
        // resume): « Sonos injoignable ».
        let alone = Players { sonos: players.sonos.clone(), ..Players::default() };
        assert_eq!(select(&alone, None), None);
        assert_eq!(no_target_message(&alone), Text::SonosUnreachable.get());
        assert_eq!(chosen(&alone, Some(&s("R_ARC"))), (s("R_ARC"), Rule::LastTarget));
        // A readable paused group with a source still wins rule 7.
        let mut both = alone.clone();
        both.sonos.push(sonos("R_BED", "Bedroom", Paused, true));
        assert_eq!(chosen(&both, None), (s("R_BED"), Rule::SonosPaused));
        assert_eq!(chosen(&both, Some(&s("R_ARC"))), (s("R_ARC"), Rule::LastTarget));
    }

    #[test]
    fn group_not_answering_is_left_out_of_every_rule() {
        // The network works but the Sonos does not answer (another network):
        // the app open on this computer is not held back by rule 4.
        let players = Players {
            sonos: vec![unreadable("R_ARC", "Arc Ultra + One", NotAnswering)],
            local_spotify: RUNNING,
            api_devices: vec![],
        };
        assert_eq!(
            chosen(&players, Some(&s("R_ARC"))),
            (Target::LocalSpotify, Rule::LocalSpotifyRunning)
        );
        let alone = Players { sonos: players.sonos.clone(), ..Players::default() };
        assert_eq!(select(&alone, Some(&s("R_ARC"))), None);
        assert_eq!(no_target_message(&alone), Text::SonosUnreachable.get());
    }

    #[test]
    fn unreachable_states() {
        for state in [Unknown, NotAnswering] {
            assert!(state.is_unreachable());
            assert!(!state.is_playing());
            assert!(!state.is_resumable());
        }
        for state in [Playing, Transitioning, Paused, Stopped] {
            assert!(!state.is_unreachable());
        }
        // The same-device exception needs a readable paused group.
        let mut players = connect_scene(by_uri(URI), Paused, connect(by_uri(URI)));
        players.sonos[1].state = Unknown;
        assert_eq!(chosen(&players, None), (Target::LocalSpotify, Rule::LocalSpotifyRunning));
    }

    // ---- Same-device exception of rules 4 and 5: the app drives a paused Sonos ----

    const URI: &str = "spotify:track:6b6VMblT0uECqqifTi4o7H";

    fn by_uri(uri: &str) -> TrackKey {
        TrackKey { uri: Some(uri.into()), ..TrackKey::default() }
    }

    fn by_name(title: &str, artist: &str) -> TrackKey {
        TrackKey { uri: None, title: Some(title.into()), artist: Some(artist.into()) }
    }

    fn app_on(track: TrackKey) -> LocalSpotify {
        LocalSpotify::Running { playing: false, track: Some(track) }
    }

    fn connect(track: TrackKey) -> GroupSource {
        GroupSource::SpotifyConnect(Some(track))
    }

    /// The app paused on `app`; « Bedroom » paused on its queue; « Arc Ultra +
    /// One » paused (or stopped) on a Spotify Connect session.
    fn connect_scene(app: TrackKey, arc_state: TransportState, arc: GroupSource) -> Players {
        Players {
            sonos: vec![
                sonos("R_BED", "Bedroom", Paused, true),
                sonos_on("R_ARC", "Arc Ultra + One", arc_state, arc),
            ],
            local_spotify: app_on(app),
            api_devices: vec![],
        }
    }

    #[test]
    fn rule_5_picks_the_sonos_the_app_drives_over_connect() {
        let players = connect_scene(by_uri(URI), Paused, connect(by_uri(URI)));
        assert_eq!(chosen(&players, None), (s("R_ARC"), Rule::LocalSpotifyOnSonos));
        assert_eq!(Rule::LocalSpotifyOnSonos.number(), 5);
        assert_eq!(Rule::LocalSpotifyRunning.number(), 5);
        // A stopped session counts as paused, as in rule 7.
        let players = connect_scene(by_uri(URI), Stopped, connect(by_uri(URI)));
        assert_eq!(chosen(&players, None), (s("R_ARC"), Rule::LocalSpotifyOnSonos));
        // Without a URI on one side: title and artist.
        let named = by_name("Everflow", "PROJECT ACES");
        let players = connect_scene(named.clone(), Paused, connect(TrackKey { uri: Some(URI.into()), ..named }));
        assert_eq!(chosen(&players, None), (s("R_ARC"), Rule::LocalSpotifyOnSonos));
    }

    #[test]
    fn rule_5_keeps_the_app_when_the_sonos_session_is_not_its_own() {
        let app = |players: &Players| chosen(players, None);
        let expected = (Target::LocalSpotify, Rule::LocalSpotifyRunning);
        // Another track: the Sonos session comes from another device.
        let players = connect_scene(by_uri(URI), Paused, connect(by_uri("spotify:track:other")));
        assert_eq!(app(&players), expected);
        // Same title, another artist.
        let players = connect_scene(
            by_name("Everflow", "PROJECT ACES"),
            Paused,
            connect(by_name("Everflow", "Someone else")),
        );
        assert_eq!(app(&players), expected);
        // The session's track is unknown (paused before any playback) or the
        // app's was not read.
        let players = connect_scene(by_uri(URI), Paused, GroupSource::SpotifyConnect(None));
        assert_eq!(app(&players), expected);
        let mut players = connect_scene(by_uri(URI), Paused, connect(by_uri(URI)));
        players.local_spotify = RUNNING;
        assert_eq!(app(&players), expected);
        // The same track on a queue is not the app's session.
        let players = connect_scene(by_uri(URI), Paused, GroupSource::Media);
        assert_eq!(app(&players), expected);
    }

    #[test]
    fn rule_4_last_target_app_picks_the_sonos_it_drives_over_connect() {
        let app = Some(&Target::LocalSpotify);
        let players = connect_scene(by_uri(URI), Paused, connect(by_uri(URI)));
        assert_eq!(chosen(&players, app), (s("R_ARC"), Rule::LastTargetOnSonos));
        assert_eq!(Rule::LastTargetOnSonos.number(), 4);
        // Stopped, and by title and artist, as for rule 5.
        let players = connect_scene(by_uri(URI), Stopped, connect(by_uri(URI)));
        assert_eq!(chosen(&players, app), (s("R_ARC"), Rule::LastTargetOnSonos));
        let named = by_name("Everflow", "PROJECT ACES");
        let players = connect_scene(named.clone(), Paused, connect(TrackKey { uri: Some(URI.into()), ..named }));
        assert_eq!(chosen(&players, app), (s("R_ARC"), Rule::LastTargetOnSonos));
        // Then the Sonos is the last target: plain rule 4.
        assert_eq!(chosen(&players, Some(&s("R_ARC"))), (s("R_ARC"), Rule::LastTarget));
    }

    #[test]
    fn rule_4_keeps_the_last_target_when_the_sonos_session_is_not_the_apps() {
        let app = Some(&Target::LocalSpotify);
        let expected = (Target::LocalSpotify, Rule::LastTarget);
        let players = connect_scene(by_uri(URI), Paused, connect(by_uri("spotify:track:other")));
        assert_eq!(chosen(&players, app), expected);
        let players = connect_scene(by_uri(URI), Paused, GroupSource::SpotifyConnect(None));
        assert_eq!(chosen(&players, app), expected);
        let mut players = connect_scene(by_uri(URI), Paused, connect(by_uri(URI)));
        players.local_spotify = RUNNING;
        assert_eq!(chosen(&players, app), expected);
        // Another last target is kept, even if the app drives a Sonos.
        let players = connect_scene(by_uri(URI), Paused, connect(by_uri(URI)));
        assert_eq!(chosen(&players, Some(&s("R_BED"))), (s("R_BED"), Rule::LastTarget));
    }

    #[test]
    fn same_device_exception_comes_after_rules_1_to_3() {
        // Rule 2: the app plays, so not on that paused Sonos.
        let mut players = connect_scene(by_uri(URI), Paused, connect(by_uri(URI)));
        players.local_spotify = LocalSpotify::Running { playing: true, track: Some(by_uri(URI)) };
        assert_eq!(chosen(&players, None), (Target::LocalSpotify, Rule::LocalSpotifyPlaying));
        assert_eq!(
            chosen(&players, Some(&Target::LocalSpotify)),
            (Target::LocalSpotify, Rule::LocalSpotifyPlaying)
        );
        // Rule 1: another group plays.
        let mut players = connect_scene(by_uri(URI), Paused, connect(by_uri(URI)));
        players.sonos[0].state = Playing;
        assert_eq!(chosen(&players, Some(&Target::LocalSpotify)), (s("R_BED"), Rule::SonosPlaying));
    }

    #[test]
    fn same_track_by_uri_else_by_title_and_artist() {
        let named = by_name("Everflow", "PROJECT ACES");
        let full = TrackKey { uri: Some(URI.into()), ..named.clone() };
        assert!(full.same_as(&by_uri(URI)));
        // Both URIs known: they decide, even when the names match.
        let other = TrackKey { uri: Some("spotify:track:other".into()), ..named.clone() };
        assert!(!full.same_as(&other));
        // A URI missing on one side: title and artist, trimmed.
        assert!(full.same_as(&by_name(" Everflow ", "PROJECT ACES")));
        assert!(by_name("Everflow", "PROJECT ACES").same_as(&full));
        assert!(!full.same_as(&by_name("Everflow", "project aces x")));
        // Missing artist, or nothing known: never the same.
        let no_artist = TrackKey { artist: None, ..named.clone() };
        assert!(!no_artist.same_as(&no_artist.clone()));
        assert!(!by_uri(URI).same_as(&named));
        assert!(!TrackKey::default().same_as(&TrackKey::default()));

        assert_eq!(full.to_string(), URI);
        assert_eq!(named.to_string(), "Everflow – PROJECT ACES");
        assert_eq!(no_artist.to_string(), "Everflow");
        assert_eq!(TrackKey::default().to_string(), "unknown");
    }

    // ---- Special cases of §1 ----

    #[test]
    fn spotify_connect_on_sonos_picks_the_sonos() {
        // The local app plays on the Sonos: both are playing, and the API
        // sees the Sonos as a restricted active device.
        let players = Players {
            sonos: vec![sonos("R_ARC", "Arc Ultra + One", Playing, true)],
            local_spotify: PLAYING,
            api_devices: vec![ApiDevice {
                id: "Arc Ultra".into(),
                name: "Arc Ultra".into(),
                is_active: true,
                is_playing: true,
                is_restricted: true,
            }],
        };
        assert_eq!(chosen(&players, None), (s("R_ARC"), Rule::SonosPlaying));
        assert_eq!(chosen(&players, Some(&Target::LocalSpotify)), (s("R_ARC"), Rule::SonosPlaying));
    }

    #[test]
    fn several_playing_groups_prefer_the_last_piloted() {
        let players = Players {
            sonos: vec![
                sonos("R_SALON", "Salon", Playing, true),
                sonos("R_CUISINE", "Cuisine", Playing, true),
            ],
            ..Players::default()
        };
        assert_eq!(chosen(&players, Some(&s("R_SALON"))), (s("R_SALON"), Rule::SonosPlaying));
    }

    #[test]
    fn several_playing_groups_fall_back_to_name_order() {
        let players = Players {
            sonos: vec![
                sonos("R_1", "salon", Playing, true),
                sonos("R_2", "Cuisine", Transitioning, true),
                sonos("R_3", "Bureau", Paused, true),
            ],
            ..Players::default()
        };
        // Case-insensitive, and only among the playing groups.
        assert_eq!(chosen(&players, None), (s("R_2"), Rule::SonosPlaying));
        // A last target that is not playing does not break the tie.
        assert_eq!(chosen(&players, Some(&s("R_3"))), (s("R_2"), Rule::SonosPlaying));
        assert_eq!(chosen(&players, Some(&Target::LocalSpotify)), (s("R_2"), Rule::SonosPlaying));
    }

    #[test]
    fn same_names_are_ordered_by_id() {
        let players = Players {
            sonos: vec![sonos("R_B", "One", Playing, true), sonos("R_A", "One", Playing, true)],
            ..Players::default()
        };
        assert_eq!(chosen(&players, None).0, s("R_A"));
    }

    #[test]
    fn last_target_that_disappeared_is_skipped() {
        // The last Sonos group is gone (unplugged): rule 5 applies.
        let players = Players {
            sonos: vec![sonos("R_OTHER", "One", Paused, true)],
            local_spotify: RUNNING,
            api_devices: vec![],
        };
        assert_eq!(chosen(&players, Some(&s("R_GONE"))), (Target::LocalSpotify, Rule::LocalSpotifyRunning));
        // The local app was quit: rule 7 applies.
        let players = Players {
            sonos: vec![sonos("R_OTHER", "One", Paused, true)],
            ..Players::default()
        };
        assert_eq!(chosen(&players, Some(&Target::LocalSpotify)), (s("R_OTHER"), Rule::SonosPaused));
    }

    #[test]
    fn last_api_device_counts_only_while_active() {
        // The phone is still listed but another device took over: commands
        // without device_id would reach the PC, so the phone is not chosen.
        let players = Players {
            api_devices: vec![api("phone", false, false, false), api("pc", true, false, false)],
            ..Players::default()
        };
        assert_eq!(chosen(&players, Some(&a("phone"))), (a("pc"), Rule::ApiDeviceActive));
    }

    #[test]
    fn restricted_api_devices_are_never_chosen() {
        // Playing (rule 3), active (rule 6) and last target (rule 4): all skipped.
        let restricted = api("sonos-connect", true, true, true);
        let players = Players { api_devices: vec![restricted], ..Players::default() };
        assert_eq!(select(&players, None), None);
        assert_eq!(select(&players, Some(&a("sonos-connect"))), None);

        let players = Players {
            api_devices: vec![api("sonos-connect", true, true, true), api("pc", false, false, false)],
            local_spotify: RUNNING,
            ..Players::default()
        };
        assert_eq!(chosen(&players, None), (Target::LocalSpotify, Rule::LocalSpotifyRunning));
    }

    #[test]
    fn target_identity_survives_a_refresh() {
        let before = Players {
            sonos: vec![sonos("R_ARC", "Arc Ultra", Paused, true), sonos("R_BED", "Bedroom", Paused, true)],
            ..Players::default()
        };
        let last = chosen(&before, None).0;
        assert_eq!(last, s("R_ARC"), "first by name before the refresh");
        // After a refresh a room joined the group, which changed its name and
        // its place in name order: it is still the last target, by
        // coordinator id.
        let after = Players {
            sonos: vec![
                sonos("R_BED", "Bedroom", Paused, true),
                sonos("R_ARC", "Salon + Arc Ultra", Paused, true),
            ],
            ..Players::default()
        };
        assert_eq!(chosen(&after, None).0, s("R_BED"));
        assert_eq!(chosen(&after, Some(&last)), (s("R_ARC"), Rule::LastTarget));
    }

    #[test]
    fn volume_mode_follows_the_target() {
        assert_eq!(s("R").volume_mode(), VolumeMode::Relative);
        assert_eq!(Target::LocalSpotify.volume_mode(), VolumeMode::Absolute);
        assert_eq!(a("pc").volume_mode(), VolumeMode::Absolute);
    }
}
