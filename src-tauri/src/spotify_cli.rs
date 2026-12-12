//! Dev tool: `tinydial --spotify-cli COMMAND...` runs the local Spotify app
//! backend (`spotify_mac` or `spotify_win`) without starting Tauri, prints
//! each result with its duration, then exits. Commands run in order in the
//! same process, on a background thread while the main thread waits (as
//! with the app's command queue):
//!
//! ```text
//! cargo run -- --spotify-cli state vol +5 vol -5 playpause wait 1000 playpause next prev
//! cargo run -- --spotify-cli shuffle shuffle off shuffle on repeat
//! ```

use std::time::{Duration, Instant};

use crate::spotify_app::{self as app, PlayerState, Setting, SpotifyError};

const FLAG: &str = "--spotify-cli";

const USAGE: &str = "usage: tinydial --spotify-cli COMMAND...
  running            is Spotify running? (sends nothing)
  state              player state, volume, position, track
  id                 current track's Spotify URI (macOS; none on Windows)
  vol +N | vol -N    change the volume, then re-read it
  vol N              set the volume, then re-read it
  playpause | next | prev
  shuffle | repeat   read shuffling or repeating
  shuffle on|off | repeat on|off   set it, then re-read it
  wait MS            pause between commands
  bench N            N state reads and N volume reads, with timings";

/// Runs the CLI and exits if the flag is on the command line; returns otherwise.
pub fn run_if_requested() {
    let args: Vec<String> = std::env::args().collect();
    let Some(at) = args.iter().position(|arg| arg == FLAG) else { return };
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::DEBUG)
        .without_time()
        .try_init();
    let commands = args[at + 1..].to_vec();
    let code = match std::thread::spawn(move || run(&commands)).join() {
        Ok(Ok(())) => 0,
        Ok(Err(message)) => {
            eprintln!("{message}");
            2
        }
        Err(_) => 101,
    };
    std::process::exit(code);
}

fn run(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err(USAGE.to_owned());
    }
    let mut args = args.iter().map(String::as_str);
    while let Some(command) = args.next() {
        match command {
            "running" => {
                let (running, elapsed) = timed(app::is_running);
                println!("running: {running} ({})", ms(elapsed));
            }
            "state" => {
                let (state, elapsed) = timed(app::state);
                print_result("state", state.map(|s| describe(&s)), elapsed);
            }
            "id" => {
                let (id, elapsed) = timed(app::track_id);
                print_result("id", id.map(|id| id.unwrap_or_else(|| "none".to_owned())), elapsed);
            }
            "vol" => change_volume(args.next().ok_or(USAGE)?)?,
            "playpause" => print_command("playpause", app::play_pause),
            "next" => print_command("next", app::next),
            "prev" => print_command("prev", app::previous),
            "shuffle" | "repeat" => {
                let setting = if command == "shuffle" { Setting::Shuffling } else { Setting::Repeating };
                let mut rest = args.clone();
                match rest.next() {
                    Some(value @ ("on" | "off")) => {
                        args = rest;
                        change_setting(command, setting, value == "on");
                    }
                    _ => {
                        let (on, elapsed) = timed(|| app::setting(setting));
                        print_result(command, on, elapsed);
                    }
                }
            }
            "wait" => std::thread::sleep(Duration::from_millis(number(args.next())?)),
            "bench" => bench(number(args.next())?),
            _ => return Err(format!("unknown command {command:?}\n{USAGE}")),
        }
    }
    Ok(())
}

fn change_volume(arg: &str) -> Result<(), String> {
    let amount: i32 = arg.parse().map_err(|_| format!("bad volume {arg:?}\n{USAGE}"))?;
    let (before, read_time) = timed(app::volume);
    let before = match before {
        Ok(volume) => volume,
        Err(e) => {
            print_result::<String>("vol", Err(e), read_time);
            return Ok(());
        }
    };
    let relative = arg.starts_with(['+', '-']);
    let target = if relative { i32::from(before) + amount } else { amount }.clamp(0, 100) as u8;
    let (written, write_time) = timed(|| app::set_volume(target));
    if let Err(e) = written {
        print_result::<String>("vol", Err(e), write_time);
        return Ok(());
    }
    let (after, reread_time) = timed(app::volume);
    let verdict = match &after {
        Ok(after) if *after == target => "OK".to_owned(),
        Ok(after) => format!("MISMATCH (expected {target}, read {after})"),
        Err(e) => format!("re-read failed: {e}"),
    };
    println!(
        "vol {arg}: {before} -> {target} (sent {}), read {}, write {}, re-read {} incl. the {} ms wait -> {}: {verdict}",
        app::volume_to_send(target),
        ms(read_time),
        ms(write_time),
        ms(reread_time),
        app::REREAD_DELAY.as_millis(),
        after.map_or_else(|_| "?".to_owned(), |v| v.to_string()),
    );
    Ok(())
}

fn change_setting(name: &str, setting: Setting, on: bool) {
    let (before, read_time) = timed(|| app::setting(setting));
    let (written, write_time) = timed(|| app::set_setting(setting, on));
    if let Err(e) = written {
        print_result::<String>(name, Err(e), write_time);
        return;
    }
    let (after, reread_time) = timed(|| app::setting(setting));
    let shown = |r: &Result<bool, SpotifyError>| r.as_ref().map_or_else(|e| format!("? ({e})"), bool::to_string);
    let verdict = if after.as_ref().is_ok_and(|after| *after == on) { "OK" } else { "MISMATCH" };
    println!(
        "{name} {}: {} -> {on}, read {}, write {}, re-read {} -> {}: {verdict}",
        if on { "on" } else { "off" },
        shown(&before),
        ms(read_time),
        ms(write_time),
        ms(reread_time),
        shown(&after),
    );
}

fn bench(rounds: u64) {
    let mut states = Vec::new();
    let mut volumes = Vec::new();
    for _ in 0..rounds {
        let (state, elapsed) = timed(app::state);
        if let Err(e) = state {
            print_result::<String>("bench", Err(e), elapsed);
            return;
        }
        states.push(elapsed);
        let (volume, elapsed) = timed(app::volume);
        if let Err(e) = volume {
            print_result::<String>("bench", Err(e), elapsed);
            return;
        }
        volumes.push(elapsed);
    }
    println!("bench state  x{rounds}: {}", stats(&mut states));
    println!("bench volume x{rounds}: {}", stats(&mut volumes));
}

fn stats(times: &mut [Duration]) -> String {
    times.sort();
    match times {
        [] => "no data".to_owned(),
        [first, ..] => format!(
            "min {} / median {} / max {}",
            ms(*first),
            ms(times[times.len() / 2]),
            ms(times[times.len() - 1])
        ),
    }
}

fn describe(state: &PlayerState) -> String {
    let mut text = format!("{:?}, volume {}", state.playback, state.volume);
    if state.volume_settling {
        text.push_str(" (settling)");
    }
    if let Some(position) = state.position {
        text.push_str(&format!(", at {:.1} s", position.as_secs_f64()));
    }
    match (&state.title, &state.artist) {
        (Some(title), Some(artist)) => text.push_str(&format!(", \"{title}\" by {artist}")),
        (Some(title), None) => text.push_str(&format!(", \"{title}\"")),
        _ => text.push_str(", no track"),
    }
    text
}

fn print_command(name: &str, command: fn() -> Result<(), SpotifyError>) {
    let (result, elapsed) = timed(command);
    print_result(name, result.map(|()| "ok"), elapsed);
}

fn print_result<T: std::fmt::Display>(name: &str, result: Result<T, SpotifyError>, elapsed: Duration) {
    match result {
        Ok(value) => println!("{name}: {value} ({})", ms(elapsed)),
        Err(e) => println!("{name}: ERROR {e} -> OSD: \"{}\" ({})", e.user_message(), ms(elapsed)),
    }
}

fn timed<T>(f: impl FnOnce() -> T) -> (T, Duration) {
    let start = Instant::now();
    let value = f();
    (value, start.elapsed())
}

fn ms(duration: Duration) -> String {
    format!("{:.1} ms", duration.as_secs_f64() * 1000.0)
}

fn number(arg: Option<&str>) -> Result<u64, String> {
    arg.and_then(|text| text.parse().ok()).ok_or_else(|| format!("expected a number\n{USAGE}"))
}
