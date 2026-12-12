//! Data folder and `config.toml` (SPEC §7).
//!
//! The file is read once at startup; manual edits apply at the next launch.
//! Missing keys take their default, unknown keys are ignored, and an invalid
//! file is moved aside to `config.toml.bak-YYYYMMDD-HHMMSS` and replaced by
//! the defaults.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Deserializer, Serialize};
use time::OffsetDateTime;
use tracing::{error, info, warn};

use crate::logging::local_now;

pub const CONFIG_FILE: &str = "config.toml";
pub const CURRENT_VERSION: u32 = 1;
pub const VOLUME_STEP_MIN: u8 = 2;
pub const VOLUME_STEP_MAX: u8 = 50;
const DEFAULT_VOLUME_STEP: u8 = 5;
/// Bubble width (SPEC §7): points on macOS, pixels at 100 % on Windows.
pub const OSD_WIDTH_MIN: u16 = 260;
pub const OSD_WIDTH_MAX: u16 = 400;
const DEFAULT_OSD_WIDTH: u16 = 280;
/// Scroll speed of a line too long for the bubble, points per second.
pub const OSD_SCROLL_SPEED_MIN: u16 = 20;
pub const OSD_SCROLL_SPEED_MAX: u16 = 60;
const DEFAULT_OSD_SCROLL_SPEED: u16 = 35;
const DEFAULT_REDIRECT_PORT: u16 = 8765;
const APP_DIR_NAME: &str = "Tinydial";
/// The app was called SCVC before task F0; its data folder is taken over.
const OLD_APP_DIR_NAME: &str = "SCVC";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    /// Volume change per key press, in percent, always within 2–50.
    #[serde(deserialize_with = "deserialize_volume_step")]
    pub volume_step: u8,
    pub osd_enabled: bool,
    /// The player's name above the volume bar.
    pub osd_show_player: bool,
    /// Always within 260–400.
    #[serde(deserialize_with = "deserialize_osd_width")]
    pub osd_width: u16,
    /// Always within 20–60.
    #[serde(deserialize_with = "deserialize_osd_scroll_speed")]
    pub osd_scroll_speed: u16,
    /// `None` until decided: launch at login is turned on after the first
    /// successful action, never at first launch, and the user may turn it off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_at_login: Option<bool>,
    pub sonos_enabled: bool,
    /// Sonos IPs typed by hand, for when discovery fails.
    pub sonos_hosts: Vec<String>,
    /// The keyboard's media keys (G2, SPEC §7): off by default; on macOS
    /// they need the Accessibility permission.
    pub media_keys: bool,
    /// The daily check for updates (G3, SPEC §8 *Releases*): on by default;
    /// off, only the menu's line checks.
    pub update_check: bool,
    pub spotify_api: SpotifyApi,
    pub shortcuts: Shortcuts,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            volume_step: DEFAULT_VOLUME_STEP,
            osd_enabled: true,
            osd_show_player: false,
            osd_width: DEFAULT_OSD_WIDTH,
            osd_scroll_speed: DEFAULT_OSD_SCROLL_SPEED,
            launch_at_login: None,
            sonos_enabled: true,
            sonos_hosts: Vec::new(),
            media_keys: false,
            update_check: true,
            spotify_api: SpotifyApi::default(),
            shortcuts: Shortcuts::default(),
        }
    }
}

/// Spotify Web API mode (SPEC §3), off by default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpotifyApi {
    pub enabled: bool,
    pub client_id: String,
    pub redirect_port: u16,
}

impl Default for SpotifyApi {
    fn default() -> Self {
        Self {
            enabled: false,
            client_id: String::new(),
            redirect_port: DEFAULT_REDIRECT_PORT,
        }
    }
}

/// Global shortcuts, kept as text here (e.g. `"Ctrl+Alt+Cmd+Up"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shortcuts {
    pub volume_up: String,
    pub volume_down: String,
    pub play_pause: String,
    pub next_track: String,
    pub prev_track: String,
    /// G1 actions: no default shortcut (SPEC §7).
    pub mute: String,
    pub shuffle: String,
    pub repeat: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
}

impl Platform {
    pub const CURRENT: Platform = if cfg!(windows) {
        Platform::Windows
    } else {
        Platform::MacOs
    };
}

impl Shortcuts {
    pub fn defaults_for(platform: Platform) -> Self {
        let modifiers = match platform {
            Platform::MacOs => "Ctrl+Alt+Cmd",
            Platform::Windows => "Ctrl+Alt+Shift",
        };
        let combo = |key: &str| format!("{modifiers}+{key}");
        Self {
            volume_up: combo("Up"),
            volume_down: combo("Down"),
            play_pause: combo("Space"),
            next_track: combo("Right"),
            prev_track: combo("Left"),
            mute: String::new(),
            shuffle: String::new(),
            repeat: String::new(),
        }
    }
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self::defaults_for(Platform::CURRENT)
    }
}

/// Brings a volume step into 2–50, logging a warning when it was out of range.
pub fn clamp_volume_step(raw: i64) -> u8 {
    // In range of u8 after the clamp.
    clamp_setting("volume_step", raw, VOLUME_STEP_MIN.into(), VOLUME_STEP_MAX.into()) as u8
}

/// Brings a bubble width into 260–400.
pub fn clamp_osd_width(raw: i64) -> u16 {
    clamp_setting("osd_width", raw, OSD_WIDTH_MIN.into(), OSD_WIDTH_MAX.into()) as u16
}

/// Brings a scroll speed into 20–60.
pub fn clamp_osd_scroll_speed(raw: i64) -> u16 {
    clamp_setting("osd_scroll_speed", raw, OSD_SCROLL_SPEED_MIN.into(), OSD_SCROLL_SPEED_MAX.into()) as u16
}

/// The nearest bound of `min..=max`, with a warning when `raw` was out of it.
fn clamp_setting(key: &str, raw: i64, min: i64, max: i64) -> i64 {
    let clamped = raw.clamp(min, max);
    if clamped != raw {
        warn!("{key} {raw} is out of range ({min}–{max}), using {clamped}");
    }
    clamped
}

/// These read any integer, so that `0` or `500` is clamped rather than
/// making the whole file invalid.
fn deserialize_volume_step<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    i64::deserialize(deserializer).map(clamp_volume_step)
}

fn deserialize_osd_width<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u16, D::Error> {
    i64::deserialize(deserializer).map(clamp_osd_width)
}

fn deserialize_osd_scroll_speed<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u16, D::Error> {
    i64::deserialize(deserializer).map(clamp_osd_scroll_speed)
}

/// Tinydial's data folder: `~/Library/Application Support/Tinydial` on macOS,
/// `%APPDATA%\Tinydial` on Windows. This is not Tauri's `app_data_dir`, which is
/// named after the bundle identifier.
pub fn data_dir() -> PathBuf {
    base_dir().join(APP_DIR_NAME)
}

/// The data folder of SCVC, the app's name before task F0.
pub fn old_data_dir() -> PathBuf {
    base_dir().join(OLD_APP_DIR_NAME)
}

fn base_dir() -> PathBuf {
    // `dirs` only fails without a home folder; the startup log shows the path used.
    dirs::data_dir().unwrap_or_else(std::env::temp_dir)
}

/// What [`take_over_old_dir`] found in the old folder.
#[derive(Debug, PartialEq, Eq)]
pub struct TakenOver {
    /// SCVC's `launch_at_login`, now forgotten.
    pub launch_at_login: Option<bool>,
}

/// Takes over the data folder of SCVC (task F0): when `old` is a folder and
/// `new` doesn't exist, `old` is renamed to `new` and its log files take the
/// new name. Launch at login starts over undecided, as at a first install
/// (choice of the user, F0): the login item belonged to the old app. An
/// existing `new` is never touched. Runs before logging, so it returns what
/// it did rather than log it.
pub fn take_over_old_dir(old: &Path, new: &Path) -> io::Result<Option<TakenOver>> {
    if new.exists() || !old.is_dir() {
        return Ok(None);
    }
    fs::rename(old, new)?;
    // The folder is taken over: what follows is best effort.
    crate::logging::take_over_old_logs(&new.join(crate::logging::LOG_DIR));
    let launch_at_login = match fs::read(new.join(CONFIG_FILE)).map(|bytes| parse(&bytes)) {
        Ok(Ok(mut config)) => {
            let old_value = config.launch_at_login.take();
            if old_value.is_some() {
                save(new, &config)?;
            }
            old_value
        }
        // Missing or invalid: `load` deals with it as usual.
        _ => None,
    };
    Ok(Some(TakenOver { launch_at_login }))
}

/// Creates the data folder if needed and restricts it to its owner (0700 on
/// unix, SPEC §3). Returns the previous mode when an existing folder was more
/// open than that, so the caller can log it once logging is up.
pub fn prepare_data_dir(dir: &Path) -> io::Result<Option<u32>> {
    let existed = dir.is_dir();
    fs::create_dir_all(dir)?;
    restrict_permissions(dir, existed)
}

#[cfg(unix)]
fn restrict_permissions(dir: &Path, existed: bool) -> io::Result<Option<u32>> {
    use std::os::unix::fs::PermissionsExt;

    let mode = fs::metadata(dir)?.permissions().mode() & 0o777;
    if mode & 0o077 == 0 {
        return Ok(None);
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    Ok(existed.then_some(mode))
}

#[cfg(not(unix))]
fn restrict_permissions(_dir: &Path, _existed: bool) -> io::Result<Option<u32>> {
    Ok(None)
}

/// Result of [`load`].
#[derive(Debug)]
pub struct Loaded {
    pub config: Config,
    /// Where an invalid `config.toml` was moved; the Settings window shows an
    /// alert with this path.
    pub backup_path: Option<PathBuf>,
}

/// Loads `config.toml` from `dir`. Never fails: problems are logged and the
/// app runs on the defaults.
/// - absent: the defaults are written;
/// - valid: loaded as is, the file is not rewritten;
/// - invalid (syntax, type or encoding): moved to `config.toml.bak-…`, then
///   the defaults are written;
/// - unreadable: left untouched, the defaults are used without saving.
pub fn load(dir: &Path) -> Loaded {
    let path = dir.join(CONFIG_FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            info!("no config file, writing the defaults to {}", path.display());
            return Loaded {
                config: save_defaults(dir),
                backup_path: None,
            };
        }
        Err(e) => {
            error!("cannot read {}, using the defaults: {e}", path.display());
            return Loaded {
                config: Config::default(),
                backup_path: None,
            };
        }
    };

    let reason = match parse(&bytes) {
        Ok(config) => {
            info!("config loaded from {}", path.display());
            return Loaded {
                config,
                backup_path: None,
            };
        }
        Err(reason) => reason,
    };

    let backup = backup_path(dir, local_now());
    if let Err(e) = fs::rename(&path, &backup) {
        // Keep the user's file rather than overwrite it.
        error!(
            "invalid config ({reason}) and cannot move it to {}: {e}; using the defaults without saving",
            backup.display()
        );
        return Loaded {
            config: Config::default(),
            backup_path: None,
        };
    }
    warn!(
        "invalid config, moved to {} and replaced by the defaults: {reason}",
        backup.display()
    );
    Loaded {
        config: save_defaults(dir),
        backup_path: Some(backup),
    }
}

fn parse(bytes: &[u8]) -> Result<Config, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("not UTF-8: {e}"))?;
    // One line for the log, rather than the multi-line snippet of `Display`.
    let config: Config = toml::from_str(text).map_err(|e: toml::de::Error| match e.span() {
        Some(span) => {
            let before = &text.as_bytes()[..span.start.min(text.len())];
            let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
            format!("{} (line {line})", e.message().trim_end())
        }
        None => e.message().trim_end().to_owned(),
    })?;
    if config.version > CURRENT_VERSION {
        warn!(
            "config version {} is newer than this app ({CURRENT_VERSION}); unknown keys are ignored",
            config.version
        );
    }
    Ok(config)
}

fn save_defaults(dir: &Path) -> Config {
    let config = Config::default();
    if let Err(e) = save(dir, &config) {
        error!("cannot write the default config in {}: {e}", dir.display());
    }
    config
}

/// `config.toml.bak-YYYYMMDD-HHMMSS`, with a `-N` suffix if that name is taken.
fn backup_path(dir: &Path, now: OffsetDateTime) -> PathBuf {
    let name = format!(
        "{CONFIG_FILE}.bak-{:04}{:02}{:02}-{:02}{:02}{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    );
    let mut candidate = dir.join(&name);
    let mut n = 1;
    while candidate.exists() {
        candidate = dir.join(format!("{name}-{n}"));
        n += 1;
    }
    candidate
}

/// Writes `config` to `dir/config.toml` atomically: a temporary file in the
/// same folder, then a rename over the old file.
pub fn save(dir: &Path, config: &Config) -> io::Result<()> {
    let text = toml::to_string(config).map_err(io::Error::other)?;
    let tmp = dir.join(format!("{CONFIG_FILE}.tmp"));
    let written = (|| {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, dir.join(CONFIG_FILE))
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// The config shared through Tauri's managed state.
pub struct ConfigStore {
    dir: PathBuf,
    config: Mutex<Config>,
    backup_path: Option<PathBuf>,
}

impl ConfigStore {
    pub fn load(dir: PathBuf) -> Self {
        let Loaded {
            config,
            backup_path,
        } = load(&dir);
        Self {
            dir,
            config: Mutex::new(config),
            backup_path,
        }
    }

    pub fn get(&self) -> Config {
        self.lock().clone()
    }

    /// Set when the file was invalid at startup: Settings show an alert.
    pub fn backup_path(&self) -> Option<&Path> {
        self.backup_path.as_deref()
    }

    /// The data folder, where `config.toml` lives.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Applies `change` and saves the file at once (SPEC §7): Settings, and
    /// launch at login after the first successful action.
    pub fn update(&self, change: impl FnOnce(&mut Config)) -> io::Result<()> {
        let mut config = self.lock();
        change(&mut config);
        config.volume_step = clamp_volume_step(config.volume_step.into());
        config.osd_width = clamp_osd_width(config.osd_width.into());
        config.osd_scroll_speed = clamp_osd_scroll_speed(config.osd_scroll_speed.into());
        save(&self.dir, &config)
    }

    fn lock(&self) -> MutexGuard<'_, Config> {
        self.config.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use time::{Date, Month};

    fn write_config(dir: &Path, text: &str) {
        fs::write(dir.join(CONFIG_FILE), text).unwrap();
    }

    fn read_config(dir: &Path) -> String {
        fs::read_to_string(dir.join(CONFIG_FILE)).unwrap()
    }

    fn file_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// `config.toml.bak-` followed by `YYYYMMDD-HHMMSS`.
    fn is_backup_name(name: &str) -> bool {
        let Some(stamp) = name.strip_prefix("config.toml.bak-") else {
            return false;
        };
        let bytes = stamp.as_bytes();
        bytes.len() == 15
            && bytes[8] == b'-'
            && bytes
                .iter()
                .enumerate()
                .all(|(i, b)| i == 8 || b.is_ascii_digit())
    }

    #[test]
    fn defaults_match_the_spec() {
        let config = Config::default();
        assert_eq!(config.version, 1);
        assert_eq!(config.volume_step, 5);
        assert!(config.osd_enabled);
        assert!(!config.osd_show_player);
        assert_eq!(config.osd_width, 280);
        assert_eq!(config.osd_scroll_speed, 35);
        assert_eq!(config.launch_at_login, None);
        assert!(config.sonos_enabled);
        assert!(config.sonos_hosts.is_empty());
        assert!(!config.spotify_api.enabled);
        assert_eq!(config.spotify_api.client_id, "");
        assert_eq!(config.spotify_api.redirect_port, 8765);
        assert!(!config.media_keys);
        assert!(config.update_check);
        assert_eq!(config.shortcuts, Shortcuts::defaults_for(Platform::CURRENT));
    }

    #[test]
    fn shortcut_defaults_per_os() {
        let mac = Shortcuts::defaults_for(Platform::MacOs);
        assert_eq!(mac.volume_up, "Ctrl+Alt+Cmd+Up");
        assert_eq!(mac.volume_down, "Ctrl+Alt+Cmd+Down");
        assert_eq!(mac.play_pause, "Ctrl+Alt+Cmd+Space");
        assert_eq!(mac.next_track, "Ctrl+Alt+Cmd+Right");
        assert_eq!(mac.prev_track, "Ctrl+Alt+Cmd+Left");
        assert_eq!((mac.mute.as_str(), mac.shuffle.as_str(), mac.repeat.as_str()), ("", "", ""));

        let windows = Shortcuts::defaults_for(Platform::Windows);
        assert_eq!(windows.volume_up, "Ctrl+Alt+Shift+Up");
        assert_eq!(windows.volume_down, "Ctrl+Alt+Shift+Down");
        assert_eq!(windows.play_pause, "Ctrl+Alt+Shift+Space");
        assert_eq!(windows.next_track, "Ctrl+Alt+Shift+Right");
        assert_eq!(windows.prev_track, "Ctrl+Alt+Shift+Left");
        assert_eq!((windows.mute.as_str(), windows.shuffle.as_str(), windows.repeat.as_str()), ("", "", ""));

        let expected = if cfg!(windows) { Platform::Windows } else { Platform::MacOs };
        assert_eq!(Platform::CURRENT, expected);
    }

    #[test]
    fn first_launch_writes_the_defaults() {
        let dir = TempDir::new();
        let loaded = load(dir.path());
        assert_eq!(loaded.config, Config::default());
        assert_eq!(loaded.backup_path, None);
        assert_eq!(file_names(dir.path()), ["config.toml"]);

        let text = read_config(dir.path());
        assert!(text.starts_with("version = 1\n"), "{text}");
        assert!(text.contains("[spotify_api]") && text.contains("[shortcuts]"), "{text}");
        assert!(!text.contains("launch_at_login"), "{text}");
        assert_eq!(parse(text.as_bytes()).unwrap(), Config::default());
    }

    #[test]
    fn partial_file_takes_defaults_and_is_not_rewritten() {
        let dir = TempDir::new();
        let text = "volume_step = 10\n\n[spotify_api]\nclient_id = \"abc\"\n\n[shortcuts]\nplay_pause = \"Ctrl+P\"\n";
        write_config(dir.path(), text);

        let loaded = load(dir.path());
        let expected = Config {
            volume_step: 10,
            spotify_api: SpotifyApi {
                client_id: "abc".into(),
                ..SpotifyApi::default()
            },
            shortcuts: Shortcuts {
                play_pause: "Ctrl+P".into(),
                ..Shortcuts::default()
            },
            ..Config::default()
        };
        assert_eq!(loaded.config, expected);
        assert_eq!(loaded.backup_path, None);
        assert_eq!(read_config(dir.path()), text);
    }

    #[test]
    fn missing_version_means_1() {
        assert_eq!(parse(b"osd_enabled = false").unwrap().version, 1);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let dir = TempDir::new();
        write_config(
            dir.path(),
            "future_key = 1\nosd_enabled = false\n\n[spotify_api]\ncolor = \"red\"\n\n[new_table]\nx = 1\n",
        );
        let loaded = load(dir.path());
        assert!(!loaded.config.osd_enabled);
        assert_eq!(loaded.backup_path, None);
        assert_eq!(file_names(dir.path()), ["config.toml"]);
    }

    #[test]
    fn out_of_range_volume_step_is_clamped() {
        for (raw, expected) in [(-3, 2), (0, 2), (1, 2), (2, 2), (5, 5), (50, 50), (51, 50), (100_000, 50)] {
            let config = parse(format!("volume_step = {raw}").as_bytes()).unwrap();
            assert_eq!(config.volume_step, expected, "volume_step = {raw}");
        }
    }

    #[test]
    fn out_of_range_bubble_settings_are_clamped() {
        for (raw, expected) in [(-1, 260), (0, 260), (259, 260), (260, 260), (290, 290), (400, 400), (401, 400)] {
            let config = parse(format!("osd_width = {raw}").as_bytes()).unwrap();
            assert_eq!(config.osd_width, expected, "osd_width = {raw}");
        }
        for (raw, expected) in [(0, 20), (19, 20), (20, 20), (35, 35), (60, 60), (61, 60), (100_000, 60)] {
            let config = parse(format!("osd_scroll_speed = {raw}").as_bytes()).unwrap();
            assert_eq!(config.osd_scroll_speed, expected, "osd_scroll_speed = {raw}");
        }
        let config = parse(b"osd_show_player = true").unwrap();
        assert!(config.osd_show_player);
        assert_eq!((config.osd_width, config.osd_scroll_speed), (280, 35));
    }

    #[test]
    fn launch_at_login_absent_or_set() {
        assert_eq!(parse(b"").unwrap().launch_at_login, None);
        assert_eq!(parse(b"launch_at_login = true").unwrap().launch_at_login, Some(true));
        assert_eq!(parse(b"launch_at_login = false").unwrap().launch_at_login, Some(false));

        let dir = TempDir::new();
        let config = Config {
            launch_at_login: Some(false),
            ..Config::default()
        };
        save(dir.path(), &config).unwrap();
        assert!(read_config(dir.path()).contains("launch_at_login = false\n"));
        assert_eq!(load(dir.path()).config, config);
    }

    fn assert_invalid_file_is_replaced(text: &str) {
        let dir = TempDir::new();
        write_config(dir.path(), text);

        let loaded = load(dir.path());
        assert_eq!(loaded.config, Config::default());
        let backup = loaded.backup_path.expect("a backup path");
        assert_eq!(backup.parent(), Some(dir.path()));
        let backup_name = backup.file_name().unwrap().to_str().unwrap();
        assert!(is_backup_name(backup_name), "{backup_name}");
        assert_eq!(fs::read_to_string(&backup).unwrap(), text);

        assert_eq!(parse(read_config(dir.path()).as_bytes()).unwrap(), Config::default());
        assert_eq!(file_names(dir.path()), ["config.toml", backup_name]);
    }

    #[test]
    fn syntax_error_is_backed_up_and_replaced() {
        assert_invalid_file_is_replaced("volume_step = = 3\n");
    }

    #[test]
    fn type_error_is_backed_up_and_replaced() {
        assert_invalid_file_is_replaced("volume_step = \"x\"\n");
        assert_invalid_file_is_replaced("[shortcuts]\nvolume_up = 5\n");
        assert_invalid_file_is_replaced("sonos_hosts = \"192.168.1.20\"\n");
    }

    #[test]
    fn parse_error_is_one_line_with_its_line_number() {
        let reason = parse(b"osd_enabled = true\nvolume_step = \"x\"\n").unwrap_err();
        assert!(reason.ends_with("(line 2)") && !reason.contains('\n'), "{reason}");
        let reason = parse(b"# comment\n\nvolume_step = = 3\n").unwrap_err();
        assert!(reason.ends_with("(line 3)") && !reason.contains('\n'), "{reason}");
    }

    #[test]
    fn non_utf8_file_is_backed_up_and_replaced() {
        let dir = TempDir::new();
        fs::write(dir.path().join(CONFIG_FILE), b"osd_enabled = \xff\n").unwrap();
        let loaded = load(dir.path());
        assert!(loaded.backup_path.is_some());
        assert_eq!(loaded.config, Config::default());
    }

    #[test]
    fn backup_name_uses_the_timestamp_and_never_overwrites() {
        let dir = TempDir::new();
        let now = Date::from_calendar_date(2026, Month::November, 8)
            .unwrap()
            .with_hms(9, 5, 7)
            .unwrap()
            .assume_utc();
        let first = backup_path(dir.path(), now);
        assert_eq!(first, dir.path().join("config.toml.bak-20261108-090507"));

        fs::write(&first, "").unwrap();
        assert_eq!(
            backup_path(dir.path(), now),
            dir.path().join("config.toml.bak-20261108-090507-1")
        );
    }

    #[test]
    fn save_is_atomic_and_round_trips() {
        let dir = TempDir::new();
        let config = Config {
            volume_step: 7,
            osd_enabled: false,
            osd_show_player: true,
            osd_width: 340,
            osd_scroll_speed: 50,
            launch_at_login: Some(true),
            sonos_enabled: false,
            sonos_hosts: vec!["192.168.1.20".into(), "192.168.1.21".into()],
            spotify_api: SpotifyApi {
                enabled: true,
                client_id: "0123456789abcdef".into(),
                redirect_port: 9000,
            },
            media_keys: true,
            update_check: false,
            shortcuts: Shortcuts {
                volume_up: String::new(),
                mute: "Ctrl+Alt+Shift+M".into(),
                ..Shortcuts::defaults_for(Platform::Windows)
            },
            ..Config::default()
        };
        save(dir.path(), &Config::default()).unwrap();
        save(dir.path(), &config).unwrap();

        assert_eq!(file_names(dir.path()), ["config.toml"]);
        let loaded = load(dir.path());
        assert_eq!(loaded.config, config);
        assert_eq!(loaded.backup_path, None);
    }

    #[test]
    fn store_update_saves_at_once() {
        let dir = TempDir::new();
        let store = ConfigStore::load(dir.path().to_owned());
        assert_eq!(store.backup_path(), None);

        store
            .update(|config| {
                config.launch_at_login = Some(true);
                config.volume_step = 90;
                config.osd_width = 100;
                config.osd_scroll_speed = 1000;
            })
            .unwrap();
        let expected = Config {
            launch_at_login: Some(true),
            volume_step: 50,
            osd_width: 260,
            osd_scroll_speed: 60,
            ..Config::default()
        };
        assert_eq!(store.get(), expected);
        assert_eq!(load(dir.path()).config, expected);
    }

    #[cfg(unix)]
    #[test]
    fn data_dir_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;

        let root = TempDir::new();
        let fresh = root.path().join("fresh");
        assert_eq!(prepare_data_dir(&fresh).unwrap(), None);
        assert_eq!(mode(&fresh), 0o700);

        let open = root.path().join("open");
        fs::create_dir(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(prepare_data_dir(&open).unwrap(), Some(0o755));
        assert_eq!(mode(&open), 0o700);
        assert_eq!(prepare_data_dir(&open).unwrap(), None);
    }

    /// SCVC's folder as the old app left it.
    fn old_folder(root: &Path, config: &str) -> PathBuf {
        let old = root.join("SCVC");
        fs::create_dir_all(old.join("logs")).unwrap();
        write_config(&old, config);
        fs::write(old.join("token.json"), "{}").unwrap();
        fs::write(old.join("logs").join("scvc.log"), "today\n").unwrap();
        fs::write(old.join("logs").join("scvc.log.1"), "yesterday\n").unwrap();
        old
    }

    #[test]
    fn the_old_folder_is_taken_over() {
        let root = TempDir::new();
        let old = old_folder(root.path(), "volume_step = 7\nlaunch_at_login = true\n");
        let new = root.path().join("Tinydial");

        let taken = take_over_old_dir(&old, &new).unwrap();
        assert_eq!(taken, Some(TakenOver { launch_at_login: Some(true) }));
        assert!(!old.exists());
        assert_eq!(file_names(&new), ["config.toml", "logs", "token.json"]);
        assert_eq!(file_names(&new.join("logs")), ["tinydial.log", "tinydial.log.1"]);
        assert_eq!(fs::read_to_string(new.join("logs").join("tinydial.log.1")).unwrap(), "yesterday\n");

        let loaded = load(&new);
        assert_eq!(loaded.config.volume_step, 7, "the settings are kept");
        assert_eq!(loaded.config.launch_at_login, None, "decided again, as at a first install");
        assert!(loaded.backup_path.is_none());
    }

    #[test]
    fn launch_at_login_off_starts_over_too() {
        let root = TempDir::new();
        let old = old_folder(root.path(), "launch_at_login = false\n");
        let new = root.path().join("Tinydial");
        assert_eq!(take_over_old_dir(&old, &new).unwrap(), Some(TakenOver { launch_at_login: Some(false) }));
        assert!(!read_config(&new).contains("launch_at_login"));
    }

    #[test]
    fn an_undecided_config_is_not_rewritten() {
        let root = TempDir::new();
        let text = "# by hand\nvolume_step = 7\n";
        let old = old_folder(root.path(), text);
        let new = root.path().join("Tinydial");
        assert_eq!(take_over_old_dir(&old, &new).unwrap(), Some(TakenOver { launch_at_login: None }));
        assert_eq!(read_config(&new), text);
    }

    #[test]
    fn an_invalid_old_config_is_left_to_load() {
        let root = TempDir::new();
        let old = old_folder(root.path(), "launch_at_login = = true\n");
        let new = root.path().join("Tinydial");
        assert_eq!(take_over_old_dir(&old, &new).unwrap(), Some(TakenOver { launch_at_login: None }));
        assert_eq!(read_config(&new), "launch_at_login = = true\n");
        assert!(load(&new).backup_path.is_some(), "backed up at load, as usual");
    }

    #[test]
    fn an_existing_folder_is_never_replaced() {
        let root = TempDir::new();
        let old = old_folder(root.path(), "volume_step = 7\n");
        let new = root.path().join("Tinydial");
        fs::create_dir(&new).unwrap();
        write_config(&new, "volume_step = 9\n");

        assert_eq!(take_over_old_dir(&old, &new).unwrap(), None);
        assert_eq!(read_config(&new), "volume_step = 9\n");
        assert_eq!(read_config(&old), "volume_step = 7\n", "the old folder stays");
    }

    #[test]
    fn without_an_old_folder_nothing_happens() {
        let root = TempDir::new();
        let new = root.path().join("Tinydial");
        assert_eq!(take_over_old_dir(&root.path().join("SCVC"), &new).unwrap(), None);
        assert!(!new.exists(), "created later by prepare_data_dir");

        fs::write(root.path().join("SCVC"), "a file").unwrap();
        assert_eq!(take_over_old_dir(&root.path().join("SCVC"), &new).unwrap(), None);
    }

    #[test]
    fn the_folders_have_the_new_and_the_old_name() {
        assert_eq!(data_dir().file_name().unwrap(), "Tinydial");
        assert_eq!(old_data_dir().file_name().unwrap(), "SCVC");
        assert_eq!(data_dir().parent(), old_data_dir().parent());
    }
}
