// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod config;
mod control;
mod dev;
mod logging;
mod media_keys;
mod messages;
mod osd;
mod player;
mod settings;
mod shortcuts;
mod sonos;
#[cfg(any(target_os = "macos", windows))]
mod spotify_cli;
#[cfg(target_os = "macos")]
mod spotify_mac;
#[cfg(windows)]
mod spotify_win;
/// The local Spotify app of this OS (SPEC §4 *App Spotify locale*).
#[cfg(target_os = "macos")]
use spotify_mac as spotify_app;
#[cfg(windows)]
use spotify_win as spotify_app;
mod system;
#[cfg(test)]
mod test_support;
mod tray;
mod updates;
#[cfg(windows)]
mod win_theme;

use std::ffi::OsString;
use std::process::Command;
use std::time::Duration;

use tauri::image::Image;
use tauri::tray::TrayIconBuilder;
use tauri::{App, AppHandle, Manager, RunEvent};
use tracing::{error, info, warn};

use config::ConfigStore;
use media_keys::MediaKeys;
use player::Player;
use shortcuts::{ActionEvent, KeyState, ShortcutManager};
use tray::TrayEvent;
use updates::Updates;

/// Benchmark hook for step 1: `tinydial --bench-settings` opens the settings window
/// after 10 s and closes it 10 s later, so memory can be measured before,
/// during and after the webview's lifetime.
const BENCH_FLAG: &str = "--bench-settings";
/// `tinydial --open-settings` opens the settings window at launch (dev, captures).
const OPEN_SETTINGS_FLAG: &str = "--open-settings";

fn main() {
    sonos::cli::exit_if_requested();
    #[cfg(any(target_os = "macos", windows))]
    spotify_cli::run_if_requested(); // dev tool, exits
    let builder = tauri::Builder::default()
        // A second launch focuses the running instance by opening its settings.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            settings::open(app);
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build());
    // Updates (G3): macOS only until milestone C.
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    builder
        .invoke_handler(tauri::generate_handler![
            texts,
            settings::settings_state,
            settings::settings_set,
            settings::settings_launch_at_login,
            settings::settings_preview,
            settings::settings_capture,
            settings::settings_set_shortcut,
            settings::settings_clear_shortcut,
            settings::settings_default_shortcuts,
            settings::settings_players,
            settings::settings_rescan,
            settings::settings_open,
            settings::settings_reset_and_quit,
            settings::settings_show,
            settings::settings_resize,
            settings::settings_tab,
        ])
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            #[cfg(target_os = "macos")]
            install_edit_menu(app)?;

            init_data(app);
            settings::init(app);

            // The fixed knob until the volume is known (SPEC §6 *Icône*);
            // Windows' own images replace it in `tray::install`.
            let tray_icon = TrayIconBuilder::with_id("main")
                .icon(Image::from_bytes(include_bytes!("../icons/tray-36.png"))?)
                .icon_as_template(true)
                .tooltip("Tinydial")
                .build(app)?;

            let config = app.state::<ConfigStore>().get();
            let player = match player::start(app.handle(), &config) {
                Ok(player) => Some(player),
                Err(e) => {
                    error!("cannot start the player threads, shortcuts are off: {e}");
                    None
                }
            };
            let handle = app.handle().clone();
            let menu_player = player.clone();
            tray::install(&tray_icon, move |event| {
                on_tray_event(&handle, menu_player.as_ref(), event);
            })?;
            if let Some(player) = &player {
                app.manage(player.clone());
                let watcher = player.clone();
                system::watch(move |event| watcher.system(event));
                register_shortcuts(app, player.clone());
                app.manage(MediaKeys::start(player, config.media_keys));
            }
            app.manage(Updates::start(app.handle()));
            dev::start_if_requested(app.handle(), player.as_ref());

            if std::env::args().any(|a| a == BENCH_FLAG) {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(10));
                    let opener = handle.clone();
                    let _ = handle.run_on_main_thread(move || settings::open(&opener));
                    std::thread::sleep(Duration::from_secs(10));
                    if let Some(window) = handle.get_webview_window(settings::LABEL) {
                        let _ = window.destroy();
                    }
                });
            }
            if std::env::args().any(|a| a == OPEN_SETTINGS_FLAG) {
                settings::open(app.handle());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build the Tauri application")
        .run(|_app, event| {
            // Closing the last window must not quit a tray-only app;
            // only an explicit exit (Quitter) carries an exit code.
            if let RunEvent::ExitRequested { api, code, .. } = event {
                if code.is_none() {
                    api.prevent_exit();
                }
            }
        });
}

/// Creates the data folder (or takes over SCVC's), starts logging, then
/// loads the config into the managed state. Logging comes first so config
/// warnings reach the log.
fn init_data(app: &App) {
    let data_dir = config::data_dir();
    let old_dir = config::old_data_dir();
    let taken_over = config::take_over_old_dir(&old_dir, &data_dir);
    let prepared = config::prepare_data_dir(&data_dir);
    let logging = logging::init(&data_dir);

    info!("Tinydial {} starting, data folder {}", env!("CARGO_PKG_VERSION"), data_dir.display());
    let (lang, preferred) = messages::init();
    info!("language: {} (system: {})", lang.code(), preferred.join(", "));
    match taken_over {
        Ok(Some(taken)) => info!(
            "data folder of SCVC taken over from {}; its launch_at_login ({:?}) starts over undecided",
            old_dir.display(),
            taken.launch_at_login
        ),
        Ok(None) => {}
        Err(e) => error!("cannot take over the data folder of SCVC {}: {e}", old_dir.display()),
    }
    match prepared {
        Ok(Some(mode)) => warn!("data folder permissions were {mode:o}, restricted to 700"),
        Ok(None) => {}
        Err(e) => error!("cannot create the data folder: {e}"),
    }
    if let Err(e) = logging {
        error!("cannot open the log file, logging to stderr only: {e}");
    }

    let store = ConfigStore::load(data_dir);
    let config = store.get();
    info!(
        "config: volume_step={} osd={} (width {} pt, scroll {} pt/s, player name {}) sonos={} ({} manual hosts) spotify_api={} media_keys={}",
        config.volume_step,
        config.osd_enabled,
        config.osd_width,
        config.osd_scroll_speed,
        config.osd_show_player,
        config.sonos_enabled,
        config.sonos_hosts.len(),
        config.spotify_api.enabled,
        config.media_keys
    );
    app.manage(store);
}

/// Registers the shortcuts of the config; their presses and repeats go to
/// the player controller. The registered ones show in the tray menu.
fn register_shortcuts(app: &App, player: Player) {
    let shortcuts = ShortcutManager::new(move |event: ActionEvent| {
        if event.state != KeyState::Released {
            player.send(event.action);
        }
    });
    app.manage(shortcuts);
    settings::register_shortcuts(app.handle());
}

/// macOS: a hidden main menu with Edit, so that Cmd+C, Cmd+V, Cmd+A and
/// Cmd+Z work in the Settings webview, and Cmd+W closes it (SPEC §2). An
/// agent app shows no menu bar; only the key equivalents count. No Quit:
/// Cmd+Q in the window must not quit Tinydial.
#[cfg(target_os = "macos")]
fn install_edit_menu(app: &App) -> tauri::Result<()> {
    use tauri::menu::{Menu, PredefinedMenuItem, Submenu};
    let window = Submenu::with_items(app, "Tinydial", true, &[&PredefinedMenuItem::close_window(app, None)?])?;
    let edit = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;
    app.set_menu(Menu::with_items(app, &[&window, &edit])?)?;
    Ok(())
}

/// What the tray menu asks for.
fn on_tray_event(app: &AppHandle, player: Option<&Player>, event: TrayEvent) {
    match event {
        TrayEvent::Opened => {
            if let Some(player) = player {
                player.menu_opened();
            }
            if let Some(keys) = app.try_state::<MediaKeys>() {
                keys.check();
            }
        }
        TrayEvent::Command(action) => {
            info!("{action} from the menu");
            match player {
                Some(player) => player.send(action),
                None => warn!("no player controller, {action} dropped"),
            }
        }
        TrayEvent::Volume(value) => match player {
            Some(player) => player.set_volume(value),
            None => warn!("no player controller, volume {value} dropped"),
        },
        TrayEvent::Settings => settings::open(app),
        TrayEvent::Updates => {
            info!("updates line from the menu");
            if cfg!(target_os = "macos") {
                app.state::<Updates>().clicked();
            } else {
                open_with_default_app(tray::RELEASES_URL.into());
            }
        }
        #[cfg(target_os = "macos")]
        TrayEvent::AllowAutomation => open_with_default_app(tray::AUTOMATION_SETTINGS_URL.into()),
        #[cfg(target_os = "macos")]
        TrayEvent::AllowLocalNetwork => open_with_default_app(tray::LOCAL_NETWORK_SETTINGS_URL.into()),
        #[cfg(target_os = "macos")]
        TrayEvent::AllowMediaKeys => open_with_default_app(tray::ACCESSIBILITY_SETTINGS_URL.into()),
        #[cfg(not(target_os = "macos"))]
        TrayEvent::AllowAutomation | TrayEvent::AllowLocalNetwork | TrayEvent::AllowMediaKeys => {}
        TrayEvent::Quit => {
            info!("quit requested from the menu");
            app.exit(0)
        }
    }
}

/// Opens a file or a URL with the OS default app (Console for `.log` on
/// macOS, the browser, System Settings), off the main thread so the child
/// can be waited for.
pub(crate) fn open_with_default_app(path: OsString) {
    const OPENER: &str = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    std::thread::spawn(move || match Command::new(OPENER).arg(&path).status() {
        // explorer exits with 1 even when it succeeds.
        Ok(status) if status.success() || cfg!(windows) => {}
        Ok(status) => warn!("{OPENER} {} failed: {status}", path.to_string_lossy()),
        Err(e) => warn!("cannot run {OPENER} {}: {e}", path.to_string_lossy()),
    });
}

/// The Settings webview's language and texts (SPEC §1 *Langues*, D3):
/// `invoke("texts")` gives `{ lang: "fr", texts: { NoPlayer: "…", … } }`.
#[tauri::command]
fn texts() -> messages::Texts {
    messages::Texts::current()
}
