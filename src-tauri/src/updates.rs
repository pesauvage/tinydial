//! Automatic updates (G3, SPEC §8 *Releases*).
//!
//! A thread checks GitHub's `latest.json` one minute after launch, then
//! every 24 hours while the setting is on (`update_check`, SPEC §7), and
//! whenever the menu's updates line is clicked. A newer version is
//! downloaded and its signature verified at once (`tauri-plugin-updater`,
//! with the public key of `tauri.conf.json`); the line then offers to
//! install it. Nothing is installed without that click.
//!
//! - macOS: installing swaps the app bundles, then Tinydial quits and a
//!   shell relaunches it once this process is gone (the single instance
//!   would otherwise hand the new process over to this one).
//! - Windows (C6): the plugin starts the NSIS installer, signed with the
//!   same key, in passive mode (a progress window, no question) and for the
//!   current user (no UAC), then ends this process at once
//!   (`std::process::exit`); the installer puts the new version in place,
//!   keeps the settings (`/UPDATE`, `windows/hooks.nsh`) and starts it
//!   (`/R`). Before the exit, the tray icon is taken away, or a ghost would
//!   stay until the pointer passes over it.
//!
//! A check asked from the menu answers with a bubble (up to date, ready,
//! failed); the daily one only changes the menu line, and logs.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use tauri::AppHandle;

/// The first check, after launch: the players are found first.
pub const FIRST_CHECK: Duration = Duration::from_secs(60);
/// Then one check a day.
pub const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// The longest wait between two looks at the clock. The due time is wall
/// clock time: the monotonic clock stops while the Mac sleeps, and a Mac
/// that sleeps every night would hardly ever reach 24 hours of it.
const CLOCK_LOOK: Duration = Duration::from_secs(10 * 60);

/// What went wrong, for the bubble.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// GitHub could not be reached, or its answer was not a release.
    Check,
    /// The download does not match its signature: refused.
    Signature,
    /// The new version could not be put in place.
    Install,
}

impl Failure {
    pub fn text(self) -> crate::messages::Text {
        use crate::messages::Text;
        match self {
            Failure::Check => Text::UpdatesCheckFailed,
            Failure::Signature => Text::UpdatesBadSignature,
            Failure::Install => Text::UpdatesInstallFailed,
        }
    }
}

/// When the next automatic check is due, given the last one (or the
/// launch, with [`FIRST_CHECK`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    due: SystemTime,
}

impl Schedule {
    pub fn at_launch(now: SystemTime) -> Self {
        Self { due: now + FIRST_CHECK }
    }

    pub fn is_due(&self, now: SystemTime) -> bool {
        now >= self.due
    }

    /// A check just ran (automatic or asked): the next one in 24 hours.
    pub fn checked(&mut self, now: SystemTime) {
        self.due = now + INTERVAL;
    }

    /// How long to wait before looking at the clock again.
    pub fn wait(&self, now: SystemTime) -> Duration {
        self.due.duration_since(now).unwrap_or(Duration::ZERO).min(CLOCK_LOOK)
    }
}

/// The clicks on the menu's updates line, for the updater's thread.
#[derive(Default)]
struct Shared {
    clicked: Mutex<bool>,
    wake: Condvar,
}

/// The updater, managed by Tauri.
pub struct Updates {
    shared: Arc<Shared>,
}

impl Updates {
    /// Starts the updater's thread.
    pub fn start(app: &AppHandle) -> Self {
        let shared = Arc::new(Shared::default());
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = app;
        #[cfg(any(target_os = "macos", windows))]
        let app = app.clone();
        #[cfg(any(target_os = "macos", windows))]
        let thread_shared = shared.clone();
        #[cfg(any(target_os = "macos", windows))]
        if let Err(e) = std::thread::Builder::new()
            .name("updates".into())
            .spawn(move || run::run(&app, &thread_shared))
        {
            tracing::error!("cannot start the updates thread: {e}");
        }
        Self { shared }
    }

    /// The menu's updates line was clicked: check now, or install the
    /// version downloaded.
    pub fn clicked(&self) {
        *self.shared.clicked.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.shared.wake.notify_all();
    }
}

impl Shared {
    /// Waits at most `timeout` for a click; returns whether there was one,
    /// and forgets it.
    fn wait_click(&self, timeout: Duration) -> bool {
        let clicked = self.clicked.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut clicked, _) = self
            .wake
            .wait_timeout_while(clicked, timeout, |clicked| !*clicked)
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *clicked)
    }
}

/// `Tinydial-0.1.2-updater-uyrmL5`: a folder the updater made for an
/// installer (`tauri-plugin-updater`: `{app}-{version}-updater-{random}`).
#[cfg_attr(not(windows), allow(dead_code))]
fn is_installer_folder(name: &str, app_name: &str) -> bool {
    name.strip_prefix(app_name)
        .and_then(|rest| rest.strip_prefix('-'))
        .and_then(|rest| rest.split_once("-updater-"))
        .is_some_and(|(version, random)| {
            !random.is_empty() && version.split('.').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
}

#[cfg(any(target_os = "macos", windows))]
mod run {
    use std::time::{Duration, Instant, SystemTime};

    use tauri::{AppHandle, Manager};
    use tauri_plugin_updater::{Error, Update, UpdaterExt};
    use tracing::{debug, error, info, warn};

    use super::{Failure, Schedule, Shared};
    use crate::config::ConfigStore;
    use crate::messages::Text;
    use crate::osd::{self, OsdContent, OsdIcon};
    use crate::tray::{self, UpdatesLine};

    /// A check or a download that takes longer has failed.
    const TIMEOUT: Duration = Duration::from_secs(120);

    /// A version downloaded and verified, waiting for the click.
    struct Ready {
        update: Update,
        bytes: Vec<u8>,
    }

    pub(super) fn run(app: &AppHandle, shared: &Shared) {
        #[cfg(windows)]
        remove_old_installers(&app.package_info().name);
        let mut schedule = Schedule::at_launch(SystemTime::now());
        let mut ready: Option<Ready> = None;
        loop {
            let clicked = shared.wait_click(schedule.wait(SystemTime::now()));
            let now = SystemTime::now();
            if clicked {
                match ready.take() {
                    Some(downloaded) => ready = install(app, downloaded),
                    None => {
                        schedule.checked(now);
                        ready = check(app, true);
                    }
                }
            } else if schedule.is_due(now) {
                schedule.checked(now);
                if ready.is_some() {
                    continue;
                }
                if !app.state::<ConfigStore>().get().update_check {
                    debug!("update check skipped: turned off in Settings");
                    continue;
                }
                ready = check(app, false);
            }
        }
    }

    /// Checks GitHub, and downloads a newer version. `asked`: from the menu,
    /// answered with a bubble.
    fn check(app: &AppHandle, asked: bool) -> Option<Ready> {
        let current = app.package_info().version.to_string();
        tray::set_updates_line(app, UpdatesLine::Checking);
        let started = Instant::now();
        let result = tauri::async_runtime::block_on(async {
            let updater = app
                .updater_builder()
                .timeout(TIMEOUT)
                // Windows: the plugin ends the process once the installer
                // is started.
                .on_before_exit({
                    let app = app.clone();
                    move || before_exit(&app)
                })
                // GitHub sees Tinydial's version, not the plugin's (README).
                .configure_client({
                    let agent = format!("Tinydial/{current}");
                    move |client| client.user_agent(agent.clone())
                })
                .build()?;
            let Some(update) = updater.check().await? else {
                return Ok(None);
            };
            info!("update check: version {} available ({} ms)", update.version, started.elapsed().as_millis());
            tray::set_updates_line(app, UpdatesLine::Downloading(update.version.clone()));
            let started = Instant::now();
            let bytes = update.download(|_, _| {}, || {}).await?;
            info!(
                "update {}: downloaded and verified, {} bytes in {} ms",
                update.version,
                bytes.len(),
                started.elapsed().as_millis()
            );
            Ok::<_, Error>(Some(Ready { update, bytes }))
        });
        match result {
            Ok(None) => {
                info!("update check: {current} is the latest ({} ms)", started.elapsed().as_millis());
                tray::set_updates_line(app, UpdatesLine::Check);
                if asked {
                    bubble(app, Text::UpdatesUpToDate.fill(&[("version", &current)]));
                }
                None
            }
            Ok(Some(ready)) => {
                let version = ready.update.version.clone();
                tray::set_updates_line(app, UpdatesLine::Install(version.clone()));
                if asked {
                    bubble(app, Text::UpdatesReady.fill(&[("version", &version)]));
                }
                Some(ready)
            }
            Err(e) => {
                let failure = failure(&e);
                warn!("update check failed ({failure:?}): {e}");
                tray::set_updates_line(app, UpdatesLine::Check);
                if asked {
                    error_bubble(app, failure);
                }
                None
            }
        }
    }

    /// Puts the downloaded version in place and relaunches Tinydial. On
    /// failure, the version stays offered.
    fn install(app: &AppHandle, ready: Ready) -> Option<Ready> {
        let version = ready.update.version.clone();
        tray::set_updates_line(app, UpdatesLine::Installing);
        let started = Instant::now();
        #[cfg(windows)]
        info!("update {version}: starting its installer, which relaunches Tinydial");
        match ready.update.install(&ready.bytes) {
            Ok(()) => {
                info!("update {version} installed in {} ms, relaunching", started.elapsed().as_millis());
                relaunch(app);
                None
            }
            Err(e) => {
                error!("update {version} not installed: {e}");
                tray::set_updates_line(app, UpdatesLine::Install(version));
                error_bubble(app, if is_signature(&e) { Failure::Signature } else { Failure::Install });
                Some(ready)
            }
        }
    }

    /// Windows: the installer is started, this process ends now. Takes the
    /// tray icon away first (on the main thread, which owns it), waiting
    /// at most a second.
    fn before_exit(app: &AppHandle) {
        info!("update: installer started, Tinydial quits");
        let (done, wait) = std::sync::mpsc::channel();
        let handle = app.clone();
        let asked = app.run_on_main_thread(move || {
            if let Some(tray) = handle.tray_by_id("main") {
                let _ = tray.set_visible(false);
            }
            let _ = done.send(());
        });
        if asked.is_ok() {
            let _ = wait.recv_timeout(Duration::from_secs(1));
        }
    }

    /// Windows: the folder where the plugin put the last installer stays
    /// (`%TEMP%\Tinydial-0.1.2-updater-…`, 2.3 MB): the process ended while
    /// the installer ran. Removed at the next launch.
    #[cfg(windows)]
    fn remove_old_installers(app_name: &str) {
        let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if super::is_installer_folder(&name.to_string_lossy(), app_name) {
                match std::fs::remove_dir_all(entry.path()) {
                    Ok(()) => info!("update: old installer folder {} removed", name.to_string_lossy()),
                    Err(e) => warn!("update: cannot remove {}: {e}", entry.path().display()),
                }
            }
        }
    }

    /// Windows: never reached, the plugin ends the process.
    #[cfg(windows)]
    fn relaunch(app: &AppHandle) {
        app.exit(0);
    }

    /// Quits, and has a shell open the app again once this process is gone.
    #[cfg(target_os = "macos")]
    fn relaunch(app: &AppHandle) {
        use std::process::Command;
        let bundle = std::env::current_exe().ok().and_then(|exe| bundle_of(&exe));
        match bundle {
            Some(bundle) => {
                let spawned = Command::new("/bin/sh")
                    .arg("-c")
                    .arg(r#"while /bin/kill -0 "$1" 2>/dev/null; do /bin/sleep 0.1; done; exec /usr/bin/open "$2""#)
                    .arg("sh")
                    .arg(std::process::id().to_string())
                    .arg(&bundle)
                    .spawn();
                if let Err(e) = spawned {
                    error!("cannot relaunch {}: {e}", bundle.display());
                }
            }
            None => warn!("not in an app bundle: quitting without relaunch"),
        }
        app.exit(0);
    }

    /// `/Applications/Tinydial.app` for its `Contents/MacOS/tinydial`.
    #[cfg(target_os = "macos")]
    pub(super) fn bundle_of(exe: &std::path::Path) -> Option<std::path::PathBuf> {
        let macos = exe.parent()?;
        let contents = macos.parent()?;
        let bundle = contents.parent()?;
        (macos.file_name()? == "MacOS"
            && contents.file_name()? == "Contents"
            && bundle.extension().is_some_and(|e| e == "app"))
        .then(|| bundle.to_path_buf())
    }

    fn is_signature(e: &Error) -> bool {
        matches!(
            e,
            Error::Minisign(_)
                | Error::Base64(_)
                | Error::SignatureUtf8(_)
                | Error::SignedVersionMismatch { .. }
                | Error::MissingSignedVersion
        )
    }

    fn failure(e: &Error) -> Failure {
        if is_signature(e) {
            Failure::Signature
        } else {
            Failure::Check
        }
    }

    fn bubble(app: &AppHandle, text: String) {
        let _ = osd::show(app, OsdContent::Message { icon: OsdIcon::Update, text });
    }

    fn error_bubble(app: &AppHandle, failure: Failure) {
        let _ = osd::show(app, OsdContent::Error(failure.text().get().to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
    }

    #[test]
    fn the_first_check_comes_a_minute_after_launch_then_daily() {
        let mut schedule = Schedule::at_launch(at(0));
        assert!(!schedule.is_due(at(59)));
        assert!(schedule.is_due(at(60)));
        schedule.checked(at(61));
        assert!(!schedule.is_due(at(61 + 24 * 3600 - 1)));
        assert!(schedule.is_due(at(61 + 24 * 3600)));
    }

    #[test]
    fn the_clock_is_read_again_at_least_every_ten_minutes() {
        let mut schedule = Schedule::at_launch(at(0));
        assert_eq!(schedule.wait(at(0)), FIRST_CHECK);
        assert_eq!(schedule.wait(at(90)), Duration::ZERO, "overdue: at once");
        schedule.checked(at(100));
        assert_eq!(schedule.wait(at(100)), CLOCK_LOOK, "a sleeping Mac does not count the hours");
    }

    #[test]
    fn a_click_wakes_the_thread_once() {
        let shared = Arc::new(Shared::default());
        let updates = Updates { shared: shared.clone() };
        updates.clicked();
        assert!(shared.wait_click(Duration::from_secs(5)));
        assert!(!shared.wait_click(Duration::from_millis(10)), "forgotten once seen");
    }

    #[test]
    fn each_failure_has_its_text() {
        assert_eq!(Failure::Check.text().get(), "Impossible de vérifier les mises à jour");
        assert_eq!(Failure::Signature.text().get(), "Mise à jour refusée : signature non valide");
        assert_eq!(Failure::Install.text().get(), "Impossible d'installer la mise à jour");
    }

    #[test]
    fn only_the_updaters_folders_are_removed() {
        assert!(is_installer_folder("Tinydial-0.1.2-updater-uyrmL5", "Tinydial"));
        assert!(!is_installer_folder("Tinydial-0.1.2-updater-", "Tinydial"));
        assert!(!is_installer_folder("Tinydial-notes-updater-x", "Tinydial"));
        assert!(!is_installer_folder("Tinydialx-0.1.2-updater-abc", "Tinydial"));
        assert!(!is_installer_folder("Other-0.1.2-updater-abc", "Tinydial"));
        assert!(!is_installer_folder("Tinydial", "Tinydial"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_bundle_is_found_from_the_binary() {
        use std::path::Path;
        assert_eq!(
            run::bundle_of(Path::new("/Applications/Tinydial.app/Contents/MacOS/tinydial")).as_deref(),
            Some(Path::new("/Applications/Tinydial.app"))
        );
        assert_eq!(run::bundle_of(Path::new("/Users/me/tinydial/target/debug/tinydial")), None);
    }
}
