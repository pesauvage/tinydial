//! Dev tool: `tinydial --sonos-cli [--host IP]… [--group NAME] COMMAND…` runs
//! the Sonos backend once, without starting Tauri, prints results and
//! timings, and exits. SOAP calls are logged to stderr with their duration.
//!
//! Commands run in order after one discovery, on the target group: the group
//! whose name contains NAME (`--group`, case ignored), else the first playing
//! group, else the first paused group with a source, else the first group by
//! name:
//!   discover        SSDP answers and topology
//!   refresh         discover again: known speakers first, then SSDP
//!   state           status, mute and play mode of every group, and each
//!                   speaker's own volume
//!   vol +N | vol -N SnapshotGroupVolume then SetRelativeGroupVolume
//!   playpause | next | prev
//!   mute            GetGroupMute, then SetGroupMute to the other value
//!   modes           GetGroupMute and GetTransportSettings (shuffle, repeat)
//!   shuffle | repeat  switch it (SetPlayMode), as the shortcut does
//!   wait MS         pause between commands
//!
//! `sonos_hosts` is read from the real `config.toml` (read only); `--host`
//! adds more.

use std::time::{Duration, Instant};

use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::prelude::*;

use super::{ssdp, Group, Sonos, SonosError, SSDP_GRACE, SSDP_TIMEOUT};
use crate::config;

pub const FLAG: &str = "--sonos-cli";

const USAGE: &str = "usage: tinydial --sonos-cli [--host IP]... [--group NAME] COMMAND...
commands: discover | refresh | state | vol +N | vol -N | playpause | next | prev
          mute | modes | shuffle | repeat | wait MS";

/// Runs the CLI and exits if `--sonos-cli` is on the command line; returns
/// otherwise.
pub fn exit_if_requested() {
    let mut args = std::env::args().skip(1).skip_while(|a| a != FLAG);
    if args.next().is_none() {
        return;
    }
    std::process::exit(run(args.collect()));
}

enum Command {
    Discover,
    Refresh,
    State,
    Volume(i32),
    PlayPause,
    Next,
    Previous,
    Mute,
    Modes,
    Shuffle,
    Repeat,
    Wait(Duration),
}

/// The command line: manual hosts, the group asked for, the commands.
struct Parsed {
    hosts: Vec<String>,
    group: Option<String>,
    commands: Vec<Command>,
}

fn parse(args: Vec<String>) -> Result<Parsed, String> {
    let mut hosts = Vec::new();
    let mut group = None;
    let mut commands = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut operand = |what: &str| args.next().ok_or(format!("{arg}: missing {what}"));
        commands.push(match arg.as_str() {
            "--host" => {
                hosts.push(operand("IP")?);
                continue;
            }
            "--group" => {
                group = Some(operand("NAME")?);
                continue;
            }
            "discover" => Command::Discover,
            "refresh" => Command::Refresh,
            "state" => Command::State,
            "vol" => {
                let delta = operand("+N or -N")?;
                Command::Volume(delta.parse().map_err(|_| format!("vol: bad delta {delta:?}"))?)
            }
            "playpause" => Command::PlayPause,
            "next" => Command::Next,
            "prev" => Command::Previous,
            "mute" => Command::Mute,
            "modes" => Command::Modes,
            "shuffle" => Command::Shuffle,
            "repeat" => Command::Repeat,
            "wait" => {
                let ms = operand("MS")?;
                Command::Wait(Duration::from_millis(
                    ms.parse().map_err(|_| format!("wait: bad delay {ms:?}"))?,
                ))
            }
            other => return Err(format!("unknown command {other:?}")),
        });
    }
    if commands.is_empty() {
        return Err("no command".into());
    }
    Ok(Parsed { hosts, group, commands })
}

fn run(args: Vec<String>) -> i32 {
    init_logging();
    let Parsed { hosts: extra_hosts, group: wanted, commands } = match parse(args) {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return 2;
        }
    };
    let mut hosts = config_hosts();
    hosts.extend(extra_hosts);
    if !hosts.is_empty() {
        println!("manual hosts: {}", hosts.join(", "));
    }
    let mut sonos = match Sonos::new(&hosts) {
        Ok(sonos) => sonos,
        Err(e) => return fail(&e),
    };

    if matches!(commands.first(), Some(Command::Discover)) {
        print_ssdp();
    }
    let started = Instant::now();
    if let Err(e) = sonos.discover() {
        return fail(&e);
    }
    let groups = sonos.groups().to_vec();
    println!("discovery: {} group(s) in {} ms", groups.len(), started.elapsed().as_millis());
    print_groups(&groups);
    let target = match &wanted {
        Some(name) => match named(&groups, name) {
            Some(group) => Some(group),
            None => {
                eprintln!("no group named like {name:?}");
                return 1;
            }
        },
        None => target(&sonos, &groups),
    };
    let Some(target) = target else {
        println!("no Sonos group");
        return if commands.iter().all(|c| matches!(c, Command::Discover)) { 0 } else { 1 };
    };

    for command in commands {
        let started = Instant::now();
        let ms = || started.elapsed().as_millis();
        let result = match command {
            Command::Discover => Ok(()),
            Command::Refresh => sonos.discover().map(|groups| {
                println!("refresh: {} group(s) in {} ms", groups.len(), ms());
                print_groups(groups);
            }),
            Command::State => {
                state(&sonos, &groups);
                Ok(())
            }
            Command::Wait(delay) => {
                std::thread::sleep(delay);
                Ok(())
            }
            Command::Volume(delta) => volume(&sonos, &target, delta),
            Command::PlayPause => sonos.play_pause(&target).map(|sent| {
                println!("playpause: sent {sent:?} in {} ms", ms());
            }),
            Command::Next => sonos.next(&target).map(|()| {
                println!("next: done in {} ms", ms());
            }),
            Command::Previous => sonos.previous(&target).map(|outcome| {
                println!("prev: {outcome:?} in {} ms", ms());
            }),
            Command::Mute => sonos.group_mute(&target).and_then(|muted| {
                sonos.set_group_mute(&target, !muted)?;
                let after = sonos.group_mute(&target)?;
                println!("mute: {muted} -> {} in {} ms, read back {after}", !muted, ms());
                Ok(())
            }),
            Command::Modes => sonos.group_mute(&target).and_then(|muted| {
                let mode = sonos.play_mode(&target)?;
                println!("modes: muted {muted}, {} ({mode:?}) in {} ms", mode.to_upnp(), ms());
                Ok(())
            }),
            Command::Shuffle => sonos.change_play_mode(&target, |m| m.with_shuffle_switched()).map(|mode| {
                println!("shuffle: now {} ({mode:?}) in {} ms", mode.to_upnp(), ms());
            }),
            Command::Repeat => sonos.change_play_mode(&target, |m| m.with_repeat_switched()).map(|mode| {
                println!("repeat: now {} ({mode:?}) in {} ms", mode.to_upnp(), ms());
            }),
        };
        if let Err(e) = result {
            if sonos.needs_discovery() {
                eprintln!("a speaker stopped answering: discovery due");
            }
            return fail(&e);
        }
    }
    0
}

fn print_groups(groups: &[Group]) {
    for group in groups {
        let members: Vec<String> = group
            .members
            .iter()
            .map(|m| format!("{} ({})", m.room, m.host))
            .collect();
        println!(
            "  « {} » coordinator {} ({}) · members {}",
            group.name(),
            group.coordinator.room,
            group.coordinator.host,
            members.join(", ")
        );
    }
}

/// The group whose name contains `name`, case ignored.
fn named(groups: &[Group], name: &str) -> Option<Group> {
    let name = name.to_lowercase();
    let group = groups.iter().find(|g| g.name().to_lowercase().contains(&name))?;
    println!("target: « {} » (--group)", group.name());
    Some(group.clone())
}

/// Rules 1 and 7 of SPEC §1 restricted to Sonos: the first playing group,
/// else the first paused group with a source, else the first group by name.
fn target(sonos: &Sonos, groups: &[Group]) -> Option<Group> {
    let playing = groups
        .iter()
        .find(|g| sonos.transport_state(g).is_ok_and(|s| s.is_playing()));
    let with_media = || groups.iter().find(|g| sonos.source(g).is_ok_and(|s| s.can_resume()));
    let (target, why) = match playing {
        Some(group) => (group, "playing"),
        None => match with_media() {
            Some(group) => (group, "none playing: first with a source"),
            None => (groups.first()?, "none playing: first by name"),
        },
    };
    println!("target: « {} » ({why})", target.name());
    Some(target.clone())
}

fn print_ssdp() {
    let started = Instant::now();
    match ssdp::search(SSDP_TIMEOUT, SSDP_GRACE) {
        Ok(answers) => {
            println!(
                "SSDP: {} answer(s), search ended after {} ms",
                answers.len(),
                started.elapsed().as_millis()
            );
            for a in answers {
                println!(
                    "  {} · {} · household {} · after {} ms",
                    a.host,
                    a.uuid.as_deref().unwrap_or("?"),
                    a.household.as_deref().unwrap_or("?"),
                    a.after.as_millis()
                );
            }
        }
        Err(e) => {
            let error = SonosError::Discovery(e);
            println!(
                "SSDP: {error}{}",
                if error.may_need_local_network_permission() {
                    " (Local Network permission missing?)"
                } else {
                    ""
                }
            );
        }
    }
}

fn state(sonos: &Sonos, groups: &[Group]) {
    for group in groups {
        let started = Instant::now();
        match sonos.status(group) {
            Ok(status) => {
                let track = status.track.map_or("—".to_owned(), |t| match &t.uri {
                    Some(uri) => format!("{t} ({uri})"),
                    None => t.to_string(),
                });
                let position = status
                    .position
                    .map_or("—".to_owned(), |p| format!("{:.1} s", p.as_secs_f64()));
                let connect = if status.source.is_spotify_connect() { " (Spotify Connect)" } else { "" };
                println!(
                    "« {} »: {:?} · source {:?}{connect} · track {track} · position {position} · group volume {} % ({} ms)",
                    group.name(),
                    status.transport,
                    status.source,
                    status.volume,
                    started.elapsed().as_millis()
                );
            }
            Err(e) => println!("« {} »: {} ({e})", group.name(), e.user_message()),
        }
        let muted = sonos.group_mute(group).map_or_else(|e| format!("? ({e})"), |m| m.to_string());
        let mode = sonos.play_mode(group).map_or_else(|e| format!("? ({e})"), |m| m.to_upnp().to_owned());
        println!("  group mute {muted} · play mode {mode}");
        println!("  speaker volumes: {}", speaker_volumes(sonos, group));
    }
}

fn speaker_volumes(sonos: &Sonos, group: &Group) -> String {
    group
        .members
        .iter()
        .map(|m| match sonos.speaker_volume(m) {
            Ok(v) => format!("{} {v} %", m.room),
            Err(e) => format!("{} ? ({})", m.room, e.user_message()),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn volume(sonos: &Sonos, group: &Group, delta: i32) -> Result<(), SonosError> {
    let before = sonos.group_volume(group)?;
    println!("vol: group {before} % · speakers {}", speaker_volumes(sonos, group));
    let started = Instant::now();
    sonos.snapshot_group_volume(group)?;
    let new = sonos.set_relative_group_volume(group, delta)?;
    println!(
        "vol {delta:+}: snapshot + set in {} ms · group {before} % → {new} %",
        started.elapsed().as_millis()
    );
    println!("vol: speakers now {}", speaker_volumes(sonos, group));
    Ok(())
}

fn fail(error: &SonosError) -> i32 {
    let hint = if error.may_need_local_network_permission() {
        " · Local Network permission missing?"
    } else {
        ""
    };
    eprintln!("error: {} ({error}){hint}", error.user_message());
    1
}

/// `sonos_hosts` from the user's config, without creating or fixing the file.
fn config_hosts() -> Vec<String> {
    let path = config::data_dir().join(config::CONFIG_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    match toml::from_str::<config::Config>(&text) {
        Ok(config) => config.sonos_hosts,
        Err(e) => {
            eprintln!("ignoring {}: {}", path.display(), e.message());
            Vec::new()
        }
    }
}

/// Tinydial's own events at debug level on stderr, without the log file.
fn init_logging() {
    let filter = Targets::new()
        .with_target("tinydial", LevelFilter::DEBUG)
        .with_default(LevelFilter::WARN);
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .without_time()
                .with_target(false),
        )
        .try_init();
}
