//! The player pipeline (SPEC §9, task B4): shortcut → controller → choice of
//! the target → serialized command queue → backends → OSD and tray.
//!
//! # Threads
//! - The **main thread** only forwards shortcut events
//!   ([`Player::send`]): the handler must return at once.
//! - The **controller** thread (`tinydial-controller`, [`controller`]) owns the
//!   state: last target, volume machine, title wait, last error. It never
//!   does I/O: it waits on one channel with `recv_timeout` until its next
//!   deadline (volume debounce, title refresh, discovery retry).
//! - The **worker** thread (`tinydial-commands`, [`crate::control::queue`]) owns
//!   the backends and runs one [`executor::Command`] at a time; each result
//!   goes back to the controller's channel, tagged with its target.
//!
//! # An action
//! 1. The key reaches the controller as [`Msg::Action`].
//! 2. Unless a volume burst holds the target, the controller asks the worker
//!    for a snapshot of the players (each Sonos group's transport state, the
//!    local app's player state: ~15–50 ms) and keeps the actions that come
//!    meanwhile.
//! 3. [`crate::control::target::select`] chooses the target; the actions go
//!    to the volume machine or straight to the queue. A Sonos topology older
//!    than 30 s is re-read behind them, so that the action does not wait.
//! 4. The outcomes come back: OSD, tray header, error line, and after Next or
//!    Previous the title refreshes (~400 ms, 1 s, 2 s).
//!
//! The tray (SPEC §6) shows the target an action would go to, its state,
//! title and volume ([`Command::Status`]): read at startup, after the
//! actions, when the menu opens, and polled every 15 s while it plays, 60 s
//! while it is paused, 5 min without a player; not while the Mac sleeps or
//! the session is locked ([`crate::system`]).
//!
//! The Sonos are discovered at startup on the worker, then again on wake,
//! after a network change and when a speaker stops answering. A failed
//! discovery (network down, speakers not answering, Local Network
//! permission refused) keeps the known groups and runs again after 5 s,
//! 15 s, 60 s, then every minute until one works; when it failed at once
//! (the network is down), also before each action, which then costs a few
//! ms. Meanwhile the groups are not read: an action meant for one says
//! « Sonos injoignable » (SPEC §4 *Sonos*). Besides the tray's polling,
//! nothing runs in the background while the Sonos answer.

mod backends;
mod controller;
mod executor;

use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};
use tracing::error;

use crate::config::{Config, ConfigStore};
use crate::control::queue::CommandQueue;
use crate::media_keys::{Route, RouteCell};
use crate::osd::{self, OsdContent, Shown};
use crate::shortcuts::Action;
use crate::system::SystemEvent;
use crate::tray::{self, TrayView};
use backends::{LazySonos, LocalSpotifyApp};
use controller::{Controller, Port};
pub use controller::{SettingsChange, SonosView};
#[cfg(target_os = "macos")]
pub use controller::{SonosLine, SonosLineState};
use executor::{Command, Done, PlayerExecutor};

/// What the controller's channel carries.
enum Msg {
    Action(Action),
    /// An action of a media key given to Tinydial.
    KeyAction(Action),
    /// The menu's volume slider.
    SetVolume(u8),
    Done(Done),
    MenuOpened,
    System(SystemEvent),
    Settings(SettingsChange),
    /// A media key needs a newer state of the players.
    RouteWanted,
    /// The media keys are on and the Accessibility permission is missing
    /// (macOS: Windows asks for no permission).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    AccessibilityMissing(bool),
}

/// Sends actions to the controller. Cheap to clone.
#[derive(Clone)]
pub struct Player {
    tx: Sender<Msg>,
    ready: Arc<Ready>,
    route: Arc<RouteCell>,
}

impl Player {
    /// Hands an action to the controller; returns at once.
    pub fn send(&self, action: Action) {
        if self.tx.send(Msg::Action(action)).is_err() {
            error!("the player controller is gone, {action} dropped");
        }
    }

    /// The tray menu's volume slider moved to `value` (SPEC §6).
    pub fn set_volume(&self, value: u8) {
        let _ = self.tx.send(Msg::SetVolume(value));
    }

    /// The tray menu is opening: refresh what it shows.
    pub fn menu_opened(&self) {
        let _ = self.tx.send(Msg::MenuOpened);
    }

    /// Sleep, wake, lock, network change.
    pub fn system(&self, event: SystemEvent) {
        let _ = self.tx.send(Msg::System(event));
    }

    /// A change made in Settings (SPEC §7).
    pub fn settings(&self, change: SettingsChange) {
        let _ = self.tx.send(Msg::Settings(change));
    }

    /// What the media keys need to know of the target, as the controller
    /// publishes it.
    pub fn route(&self) -> Arc<RouteCell> {
        Arc::clone(&self.route)
    }

    /// A media key given to Tinydial: its action goes to the target the
    /// key was given for, without a second read when that one is fresh.
    pub fn send_key(&self, action: Action) {
        if self.tx.send(Msg::KeyAction(action)).is_err() {
            error!("the player controller is gone, {action} dropped");
        }
    }

    /// A media key found the route old: read the players again.
    pub fn refresh_route(&self) {
        let _ = self.tx.send(Msg::RouteWanted);
    }

    /// The media keys are on, but the permission is missing (the menu's
    /// line), or not anymore. macOS only.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn media_keys_blocked(&self, missing: bool) {
        let _ = self.tx.send(Msg::AccessibilityMissing(missing));
    }

    /// Waits until the first players are known (startup discovery done), at
    /// most `timeout`. Returns whether they are.
    pub fn wait_ready(&self, timeout: Duration) -> bool {
        let done = self.ready.done.lock().unwrap_or_else(PoisonError::into_inner);
        let (done, _) = self
            .ready
            .wake
            .wait_timeout_while(done, timeout, |done| !*done)
            .unwrap_or_else(PoisonError::into_inner);
        *done
    }
}

#[derive(Default)]
struct Ready {
    done: Mutex<bool>,
    wake: Condvar,
}

/// Starts the worker and the controller threads.
pub fn start(app: &AppHandle, config: &Config) -> io::Result<Player> {
    let (tx, rx) = mpsc::channel();
    let reply = tx.clone();
    // Lazy: nothing reaches the network before the first discovery, and
    // none runs while Sonos control is off (SPEC §7).
    let sonos = LazySonos::new(config.sonos_hosts.clone());
    let mut executor = PlayerExecutor::new(LocalSpotifyApp, Some(sonos), move |done| {
        let _ = reply.send(Msg::Done(done));
    });
    executor.set_sonos(config.sonos_enabled);
    let (queue, _worker) = CommandQueue::spawn(executor)?;
    let ready = Arc::new(Ready::default());
    let route = Arc::new(RouteCell::default());
    let port = AppPort { app: app.clone(), queue, ready: Arc::clone(&ready), route: Arc::clone(&route) };
    let controller = Controller::new(port, config.volume_step, config.sonos_enabled, Instant::now());
    thread::Builder::new()
        .name("tinydial-controller".into())
        .spawn(move || run(controller, rx))?;
    Ok(Player { tx, ready, route })
}

/// The controller's loop (`control/mod.rs`): messages, and ticks at the
/// deadlines.
fn run<P: Port>(mut controller: Controller<P>, inbox: Receiver<Msg>) {
    controller.start(Instant::now());
    loop {
        let msg = match controller.deadline() {
            Some(at) => inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match msg {
            Ok(Msg::Action(action)) => controller.on_action(action, Instant::now()),
            Ok(Msg::KeyAction(action)) => controller.on_key_action(action, Instant::now()),
            Ok(Msg::SetVolume(value)) => controller.on_set_volume(value, Instant::now()),
            Ok(Msg::Done(done)) => controller.on_done(done, Instant::now()),
            Ok(Msg::MenuOpened) => controller.on_menu_opened(Instant::now()),
            Ok(Msg::System(event)) => controller.on_system(event, Instant::now()),
            Ok(Msg::Settings(change)) => controller.on_settings(change, Instant::now()),
            Ok(Msg::RouteWanted) => controller.on_route_wanted(Instant::now()),
            Ok(Msg::AccessibilityMissing(missing)) => controller.on_accessibility_missing(missing, Instant::now()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // Also under a stream of messages, so a held key cannot starve it.
        let now = Instant::now();
        if controller.deadline().is_some_and(|at| at <= now) {
            controller.tick(now);
        }
    }
}

/// The real outputs: the worker's queue, the OSD and the tray.
struct AppPort {
    app: AppHandle,
    queue: CommandQueue<Command>,
    ready: Arc<Ready>,
    route: Arc<RouteCell>,
}

impl Port for AppPort {
    fn submit(&mut self, command: Command) {
        if !self.queue.submit(command) {
            error!("the command worker is gone");
        }
    }

    fn show(&mut self, content: OsdContent) -> Shown {
        osd::show(&self.app, content)
    }

    fn set_tray(&mut self, view: TrayView) {
        // Read at each change: the Settings can turn the OSD off (SPEC §5).
        let osd_enabled = self.app.state::<ConfigStore>().get().osd_enabled;
        tray::update(&self.app, &view, osd_enabled);
    }

    fn menu_refreshed(&mut self) {
        tray::menu_refreshed();
    }

    fn ready(&mut self) {
        *self.ready.done.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.ready.wake.notify_all();
    }

    fn action_succeeded(&mut self) {
        crate::settings::action_succeeded(&self.app);
    }

    fn set_sonos(&mut self, view: SonosView) {
        crate::settings::sonos_changed(&self.app, view);
    }

    fn set_route(&mut self, route: Route) {
        self.route.set(route);
    }
}
