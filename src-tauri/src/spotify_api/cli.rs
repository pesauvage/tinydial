//! Dev tool: `scvc --spotify-auth login|status|refresh|logout` runs the
//! Spotify API authentication without starting Tauri, then exits.
//!
//! `client_id` and `redirect_port` come from the real `config.toml` (read
//! only); the token is the real `token.json` of the data folder. Tokens are
//! never printed.

use std::path::Path;
use std::time::Instant;

use time::OffsetDateTime;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::prelude::*;

use super::token_store::TokenStore;
use super::{login, redirect_uri, validate_client_id, AuthState, TokenManager, TOKEN_FILE};
use crate::config::{self, SpotifyApi};

const FLAG: &str = "--spotify-auth";

const USAGE: &str = "usage: scvc --spotify-auth COMMAND
  status    Client ID check, token.json (permissions, backup exclusion), auth state
  login     opens Spotify's consent page in the browser and waits for the callback (5 min)
            (--no-browser: only print the page's address)
  refresh   refreshes the access token now, and tells whether the refresh token rotated
  logout    deletes token.json";

/// Runs the tool and exits if the flag is on the command line; returns otherwise.
pub fn run_if_requested() {
    let args: Vec<String> = std::env::args().collect();
    let Some(at) = args.iter().position(|arg| arg == FLAG) else { return };
    init_logging();
    let code = match run(&args[at + 1..]) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("{message}");
            2
        }
    };
    std::process::exit(code);
}

fn run(args: &[String]) -> Result<(), String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let dir = config::data_dir();
    let settings = read_config(&dir)?;
    match args[..] {
        ["status"] => status(&dir, &settings),
        ["login"] => login(&dir, &settings, true),
        ["login", "--no-browser"] => login(&dir, &settings, false),
        ["refresh"] => refresh(&dir, &settings),
        ["logout"] => logout(&dir, &settings),
        _ => Err(USAGE.to_owned()),
    }
}

/// `[spotify_api]` from the user's config, without creating or fixing the file.
fn read_config(dir: &Path) -> Result<SpotifyApi, String> {
    let path = dir.join(config::CONFIG_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => toml::from_str::<config::Config>(&text)
            .map(|config| config.spotify_api)
            .map_err(|e| format!("invalid {}: {}", path.display(), e.message())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SpotifyApi::default()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// The Client ID from the config, or the Settings message and its reason.
fn client_id(settings: &SpotifyApi) -> Result<&str, String> {
    validate_client_id(&settings.client_id)
        .map_err(|e| format!("{} ({e}: set [spotify_api] client_id in config.toml)", e.user_message()))
}

fn status(dir: &Path, settings: &SpotifyApi) -> Result<(), String> {
    println!("config:        {}", dir.join(config::CONFIG_FILE).display());
    println!("api mode:      {}", if settings.enabled { "enabled" } else { "disabled (enabled = false)" });
    match client_id(settings) {
        Ok(id) => println!("client_id:     {id} (valid)"),
        Err(message) => println!("client_id:     {message}"),
    }
    println!(
        "redirect URI:  {} (to declare as is in the Spotify dashboard)",
        redirect_uri(settings.redirect_port)
    );

    let store = TokenStore::new(dir.to_owned());
    let path = store.path();
    if path.exists() {
        println!("token file:    {}", path.display());
        println!("permissions:   {} (before the startup check)", modes(dir, &path));
        #[cfg(target_os = "macos")]
        println!(
            "backups:       {}",
            match super::token_store::is_excluded_from_backup(&path) {
                Some(true) => "excluded from Time Machine",
                Some(false) => "NOT excluded from Time Machine (fixed by the startup check)",
                None => "unknown",
            }
        );
    } else {
        println!("token file:    none ({})", path.display());
    }

    // Runs the startup check: wider permissions are fixed and logged.
    let manager = TokenManager::new(dir.to_owned(), &settings.client_id);
    if let Some(authorized_at) = manager.authorized_at() {
        let expires_at = super::expires_at(authorized_at);
        println!("authorized:    {}", local(authorized_at));
        println!(
            "expires:       {} (warning from {})",
            local(expires_at),
            local(super::warning_from(expires_at))
        );
    }
    print_state(&manager);
    Ok(())
}

fn login(dir: &Path, settings: &SpotifyApi, open_browser: bool) -> Result<(), String> {
    // Checked before anything is bound or opened.
    let id = client_id(settings)?;
    let manager = TokenManager::new(dir.to_owned(), id);
    let pending =
        login::start(id, settings.redirect_port).map_err(|e| format!("{} ({e})", e.user_message()))?;
    if open_browser {
        println!("opening Spotify's consent page in the browser; if it does not open, visit:");
    } else {
        println!("Spotify's consent page:");
    }
    println!("{}", pending.authorize_url());
    if open_browser {
        if let Err(e) = login::open_browser(pending.authorize_url()) {
            eprintln!("cannot open the browser: {e}");
        }
    }
    println!(
        "waiting for {} (5 min at most, Ctrl-C to give up)…",
        redirect_uri(settings.redirect_port)
    );
    let grant = pending.wait().map_err(|e| format!("{} ({e})", e.user_message()))?;
    manager
        .store_grant(grant)
        .map_err(|e| format!("connected, but cannot save {TOKEN_FILE}: {e}"))?;
    let path = TokenStore::new(dir.to_owned()).path();
    println!("saved:         {} ({})", path.display(), modes(dir, &path));
    print_state(&manager);
    Ok(())
}

fn refresh(dir: &Path, settings: &SpotifyApi) -> Result<(), String> {
    let id = client_id(settings)?;
    let store = TokenStore::new(dir.to_owned());
    let before = store.load().ok().flatten();
    let manager = TokenManager::new(dir.to_owned(), id);
    let started = Instant::now();
    let result = manager.access_token();
    let ms = started.elapsed().as_millis();
    match result {
        Ok(token) => {
            let after = store.load().ok().flatten();
            let rotated = match (&before, &after) {
                (Some(b), Some(a)) if b.refresh_token != a.refresh_token => "yes, token.json updated",
                _ => "no",
            };
            println!("refreshed in {ms} ms: new access token ({} characters, kept in memory only)", token.len());
            println!("refresh token rotated: {rotated}");
            print_state(&manager);
            Ok(())
        }
        Err(e) => {
            print_state(&manager);
            Err(format!("{} ({e}) after {ms} ms", e.user_message()))
        }
    }
}

fn logout(dir: &Path, settings: &SpotifyApi) -> Result<(), String> {
    let path = TokenStore::new(dir.to_owned()).path();
    let existed = path.exists();
    let manager = TokenManager::new(dir.to_owned(), &settings.client_id);
    manager.logout().map_err(|e| format!("cannot delete {}: {e}", path.display()))?;
    if existed {
        println!("deleted {} (the Client ID stays in config.toml)", path.display());
    } else {
        println!("no {} to delete", path.display());
    }
    print_state(&manager);
    Ok(())
}

fn print_state(manager: &TokenManager) {
    let state = manager.state();
    let text = match state {
        AuthState::Disconnected => "disconnected".to_owned(),
        AuthState::Connected { expires_at } => format!("connected until {}", local(expires_at)),
        AuthState::ExpiringSoon { expires_at } => format!(
            "connected until {} — « {} »",
            local(expires_at),
            state.warning().unwrap_or_default()
        ),
        AuthState::ReconnectRequired => "reconnection required (« Reconnexion nécessaire »)".to_owned(),
        AuthState::Offline { expires_at } => format!("offline (« Hors ligne »), token kept until {}", local(expires_at)),
    };
    println!("state:         {text}");
}

/// `YYYY-MM-DD HH:MM` in local time.
fn local(at: OffsetDateTime) -> String {
    let at = at.to_offset(crate::logging::local_now().offset());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute()
    )
}

/// `file 600, folder 700` on unix.
#[cfg(unix)]
fn modes(dir: &Path, file: &Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| {
        std::fs::metadata(path)
            .map(|m| format!("{:o}", m.permissions().mode() & 0o777))
            .unwrap_or_else(|e| e.to_string())
    };
    format!("file {}, folder {}", mode(file), mode(dir))
}

#[cfg(not(unix))]
fn modes(_dir: &Path, _file: &Path) -> String {
    "DPAPI-encrypted".to_owned()
}

/// SCVC's own events at debug level on stderr, without the log file.
fn init_logging() {
    let filter = Targets::new()
        .with_target("scvc", LevelFilter::DEBUG)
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
