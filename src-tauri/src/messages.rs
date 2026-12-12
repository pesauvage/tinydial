//! Every text the user sees, in French and in English (SPEC §1 *Langues*):
//! the bubble, the tray menu, the error messages, the Settings window (the
//! webview gets them through [`Texts`]) and macOS's permission prompts
//! (`InfoPlist.strings`, checked against this table by a test). The log
//! stays in English.
//!
//! Tinydial follows the system's language, read once at launch ([`init`]):
//! French if it comes first among the languages Tinydial speaks, English
//! otherwise. On macOS this is the bundle's preferred localization, the one
//! AppKit uses for its own strings (« Espace » / « Space » in the menu's
//! shortcuts), so both always agree.
//!
//! A text is a [`Text`]; [`Text::get`] gives it in the app's language, and
//! [`Text::fill`] replaces its `{placeholders}`. The table below is the
//! only place where texts are written: a text without its English (or its
//! French) does not compile.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Serialize;

/// The languages Tinydial speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Fr,
    En,
}

impl Lang {
    #[cfg_attr(not(test), allow(dead_code))]
    pub const ALL: [Lang; 2] = [Lang::Fr, Lang::En];

    /// The ISO 639-1 code, for the webview's `lang` attribute.
    pub const fn code(self) -> &'static str {
        match self {
            Lang::Fr => "fr",
            Lang::En => "en",
        }
    }

    /// The first language of `preferred` (BCP 47 tags such as `fr-CA`,
    /// `en_GB`, `de`) that Tinydial speaks; English if there is none.
    pub fn first_spoken<S: AsRef<str>>(preferred: &[S]) -> Lang {
        preferred
            .iter()
            .find_map(|tag| {
                let tag = tag.as_ref().trim();
                let primary = tag.split(['-', '_']).next().unwrap_or(tag);
                if primary.eq_ignore_ascii_case("fr") {
                    Some(Lang::Fr)
                } else if primary.eq_ignore_ascii_case("en") {
                    Some(Lang::En)
                } else {
                    None
                }
            })
            .unwrap_or(Lang::En)
    }
}

static LANG: OnceLock<Lang> = OnceLock::new();

/// Reads the system's language (once) and returns it, with the languages
/// it was chosen from, for the log. Called at launch, before the first text.
pub fn init() -> (Lang, Vec<String>) {
    let preferred = system_languages();
    let lang = *LANG.get_or_init(|| Lang::first_spoken(&preferred));
    (lang, preferred)
}

/// The app's language. Unit tests always run in French, whatever the
/// system's language: their expected texts are the French ones.
pub fn lang() -> Lang {
    if cfg!(test) {
        Lang::Fr
    } else {
        *LANG.get_or_init(|| Lang::first_spoken(&system_languages()))
    }
}

/// macOS: the main bundle's preferred localizations, among those declared
/// in `Info.plist` (`CFBundleLocalizations`), as AppKit resolves them
/// against the user's preferred languages (and Tinydial's own language in
/// System Settings → General → Language & Region → Applications).
#[cfg(target_os = "macos")]
fn system_languages() -> Vec<String> {
    objc2_foundation::NSBundle::mainBundle()
        .preferredLocalizations()
        .iter()
        .map(|language| language.to_string())
        .collect()
}

/// Windows: the user's preferred UI languages, the display language first
/// (`GetUserPreferredUILanguages`, as the installer and Windows itself).
#[cfg(windows)]
fn system_languages() -> Vec<String> {
    use windows::core::PWSTR;
    use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};

    let (mut count, mut length) = (0u32, 0u32);
    // SAFETY: no buffer asks for the length (in u16, terminators included).
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut length) }.is_err() {
        return Vec::new();
    }
    let mut buffer = vec![0u16; length as usize];
    // SAFETY: `buffer` holds the `length` u16 asked for above.
    let read = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, Some(PWSTR(buffer.as_mut_ptr())), &mut length)
    };
    if read.is_err() {
        return Vec::new();
    }
    language_names(&buffer)
}

/// Windows' list of language names (`MULTI_SZ`): null-terminated UTF-16
/// names, ended by an empty one.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn language_names(buffer: &[u16]) -> Vec<String> {
    buffer
        .split(|&unit| unit == 0)
        .take_while(|name| !name.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

/// Other systems (out of scope, SPEC §1): the POSIX locale.
#[cfg(not(any(target_os = "macos", windows)))]
fn system_languages() -> Vec<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .filter(|value| !value.is_empty())
        .take(1)
        .collect()
}

/// Declares the table: `Name { fr: "…", en: "…" }`, each with its doc.
macro_rules! texts {
    ($( $(#[doc = $doc:literal])* $name:ident { fr: $fr:literal, en: $en:literal $(,)? } )*) => {
        /// A text the user sees. Its name is its key for the webview.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Text {
            $( $(#[doc = $doc])* $name, )*
        }

        impl Text {
            /// Every text, in the table's order.
            pub const ALL: &'static [Text] = &[$(Text::$name),*];

            /// The text whose name is `key`.
            #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
            pub fn from_key(key: &str) -> Option<Text> {
                Self::ALL.iter().copied().find(|text| text.key() == key)
            }

            /// The text's name, its key in [`Texts`].
            pub const fn key(self) -> &'static str {
                match self {
                    $( Text::$name => stringify!($name), )*
                }
            }

            /// The text in `lang`.
            pub const fn in_lang(self, lang: Lang) -> &'static str {
                match lang {
                    Lang::Fr => match self { $( Text::$name => $fr, )* },
                    Lang::En => match self { $( Text::$name => $en, )* },
                }
            }
        }
    };
}

texts! {
    // --- The bubble's error messages (SPEC §5, E-1), also on the menu's
    // error line. Each fits on 2 lines at 280 pt and 3 at 260 pt, in both
    // languages (tests of `osd`). Where to act goes in the menu and the log.
    SpotifyNotRunning {
        fr: "Spotify n'est pas lancé",
        en: "Spotify isn't open",
    }
    SpotifyNotResponding {
        fr: "Spotify ne répond pas",
        en: "Spotify isn't responding",
    }
    /// The menu's line « Autoriser le pilotage de Spotify… » opens the right
    /// page of System Settings (D2).
    SpotifyNotPermitted {
        fr: "Tinydial n'est pas autorisé à piloter Spotify : voir son menu",
        en: "Tinydial isn't allowed to control Spotify. See its menu.",
    }
    /// Also the menu's header when a known Sonos group cannot be reached
    /// (SPEC §1, rule 8).
    SonosUnreachable {
        fr: "Sonos injoignable",
        en: "Can't reach Sonos",
    }
    SonosActionFailed {
        fr: "Action impossible sur cette enceinte",
        en: "Action failed on this speaker",
    }
    /// A Sonos group on its TV or line-in input.
    SonosUnsupportedSource {
        fr: "Action non disponible sur cette source",
        en: "Action not available for this source",
    }
    ActionFailed {
        fr: "Action impossible",
        en: "Action failed",
    }
    /// Also the menu's header without a player (SPEC §1, rule 8).
    NoPlayer {
        fr: "Aucun lecteur trouvé",
        en: "No player found",
    }

    // --- The bubble's other texts (SPEC §5).
    /// After Play/Pause, when the target now plays.
    Playing {
        fr: "Lecture",
        en: "Playing",
    }
    /// After Play/Pause, when the target is now paused.
    Paused {
        fr: "Pause",
        en: "Paused",
    }
    /// After Previous, when the player went back to the start of the track
    /// instead of the previous one.
    StartOfTrack {
        fr: "Début du morceau",
        en: "Start of track",
    }
    /// After Mute (G1). Unmuting shows the volume bubble.
    Muted {
        fr: "Son coupé",
        en: "Muted",
    }
    /// After Shuffle (G1).
    ShuffleOn {
        fr: "Aléatoire : oui",
        en: "Shuffle: on",
    }
    ShuffleOff {
        fr: "Aléatoire : non",
        en: "Shuffle: off",
    }
    /// After Repeat (G1): the playlist or album, no « repeat one ».
    RepeatOn {
        fr: "Répétition : oui",
        en: "Repeat: on",
    }
    RepeatOff {
        fr: "Répétition : non",
        en: "Repeat: off",
    }
    /// A volume, in the bubble and the menu's player line. French puts a
    /// narrow no-break space before the sign.
    Percent {
        fr: "{volume}\u{202F}%",
        en: "{volume}%",
    }
    /// The long title of the bubble's preview, in Settings (SPEC §7, A-1).
    PreviewTitle {
        fr: "Concerto pour piano n° 21 en ut majeur, K. 467 : II. Andante",
        en: "Piano Concerto No. 21 in C Major, K. 467: II. Andante",
    }

    // --- The tray menu (SPEC §6). Commands in title case in English, as
    // macOS's menus.
    /// The player line until the players are known.
    Searching {
        fr: "Recherche des lecteurs…",
        en: "Looking for players…",
    }
    /// Under « Aucun lecteur trouvé ».
    NoPlayerHint {
        fr: "Lancez Spotify ou vérifiez le réseau Sonos",
        en: "Open Spotify or check your Sonos network",
    }
    /// The player line when the target is muted (G1).
    HeaderMuted {
        fr: "{player} · son coupé",
        en: "{player} · muted",
    }
    /// The volume slider, for screen readers (G1).
    MenuVolume {
        fr: "Volume",
        en: "Volume",
    }
    /// The check line under the slider (G1).
    MenuMute {
        fr: "Son coupé",
        en: "Mute",
    }
    /// The check line under Next (G1); also the Shortcuts tab's row.
    Shuffle {
        fr: "Lecture aléatoire",
        en: "Shuffle",
    }
    /// The check line under Shuffle (G1); also the Shortcuts tab's row.
    Repeat {
        fr: "Répétition",
        en: "Repeat",
    }
    /// The last error, above the header, until the next success (SPEC §5).
    ErrorLine {
        fr: "Erreur : {message}",
        en: "Error: {message}",
    }
    /// Opens System Settings → Privacy & Security → Automation.
    AllowAutomation {
        fr: "Autoriser le pilotage de Spotify…",
        en: "Allow Spotify Control…",
    }
    /// Opens System Settings → Privacy & Security → Local Network.
    AllowLocalNetwork {
        fr: "Autoriser le réseau local…",
        en: "Allow Local Network…",
    }
    /// The media keys are on, the Accessibility permission is missing (G2):
    /// opens System Settings → Privacy & Security → Accessibility.
    AllowMediaKeys {
        fr: "Autoriser les touches média…",
        en: "Allow Media Keys…",
    }
    /// Also the bubble after Previous.
    Previous {
        fr: "Précédent",
        en: "Previous",
    }
    /// The Play/Pause line when the target is paused (what a click does).
    Play {
        fr: "Lecture",
        en: "Play",
    }
    /// The Play/Pause line when the target plays.
    Pause {
        fr: "Pause",
        en: "Pause",
    }
    /// Also the bubble after Next, until the new title comes.
    Next {
        fr: "Suivant",
        en: "Next",
    }
    Settings {
        fr: "Réglages…",
        en: "Settings…",
    }
    /// The link at the bottom of Settings → General (no longer in the menu, D6).
    OpenLog {
        fr: "Ouvrir le journal",
        en: "Open Log",
    }
    /// Checks for updates now (G3; Windows: opens the Releases page until
    /// milestone C). Short, as it sets the menu's width (G1); the version
    /// is in Settings → General.
    Updates {
        fr: "Mises à jour…",
        en: "Check for Updates…",
    }
    /// The updates line while a check runs (greyed).
    UpdatesChecking {
        fr: "Recherche de mises à jour…",
        en: "Checking for Updates…",
    }
    /// The updates line while a version downloads (greyed).
    UpdatesDownloading {
        fr: "Téléchargement de la version {version}…",
        en: "Downloading Version {version}…",
    }
    /// The updates line once a version is downloaded and verified: a click
    /// installs it and relaunches Tinydial (SPEC §8 *Releases*).
    UpdatesInstall {
        fr: "Installer la version {version} et relancer",
        en: "Install Version {version} and Relaunch",
    }
    /// The updates line while the new version is put in place (greyed).
    UpdatesInstalling {
        fr: "Installation…",
        en: "Installing…",
    }
    /// Bubble after a check asked from the menu: nothing newer.
    UpdatesUpToDate {
        fr: "Tinydial est à jour ({version})",
        en: "Tinydial is up to date ({version})",
    }
    /// Bubble after a check asked from the menu: a version was downloaded.
    UpdatesReady {
        fr: "Version {version} prête : installez-la depuis le menu",
        en: "Version {version} is ready: install it from the menu",
    }
    /// Error bubble: GitHub could not be reached, or answered badly.
    UpdatesCheckFailed {
        fr: "Impossible de vérifier les mises à jour",
        en: "Can't check for updates",
    }
    /// Error bubble: the download does not match its signature.
    UpdatesBadSignature {
        fr: "Mise à jour refusée : signature non valide",
        en: "Update refused: invalid signature",
    }
    /// Error bubble: the new version could not be put in place.
    UpdatesInstallFailed {
        fr: "Impossible d'installer la mise à jour",
        en: "Can't install the update",
    }
    Quit {
        fr: "Quitter",
        en: "Quit",
    }

    // --- The Settings window (SPEC §7, D3). Commands (buttons) in title
    // case in English, labels and help in sentence case, as macOS's
    // settings windows.
    SettingsTitle {
        fr: "Tinydial — Réglages",
        en: "Tinydial — Settings",
    }
    /// The tabs (macOS: toolbar; Windows: navigation pane).
    SettingsTabPlayers {
        fr: "Lecteurs",
        en: "Players",
    }
    SettingsTabApi {
        fr: "Mode API",
        en: "API Mode",
    }
    SettingsTabShortcuts {
        fr: "Raccourcis",
        en: "Shortcuts",
    }
    SettingsTabGeneral {
        fr: "Général",
        en: "General",
    }

    // Players tab.
    SettingsSpotifyGroup {
        fr: "Spotify, l'app de l'ordinateur",
        en: "Spotify app on this computer",
    }
    SettingsSpotifyState {
        fr: "État",
        en: "Status",
    }
    SettingsSpotifyRunning {
        fr: "Lancée",
        en: "Open",
    }
    SettingsSpotifyNotRunning {
        fr: "Fermée",
        en: "Not open",
    }
    /// Windows until milestone C tells.
    SettingsSpotifyUnknown {
        fr: "Inconnu",
        en: "Unknown",
    }
    SettingsAutomation {
        fr: "Autorisation de piloter Spotify",
        en: "Permission to control Spotify",
    }
    SettingsAutomationPath {
        fr: "Réglages Système → Confidentialité et sécurité → Automatisation",
        en: "System Settings → Privacy & Security → Automation",
    }
    SettingsAutomationGranted {
        fr: "Accordée",
        en: "Allowed",
    }
    SettingsAutomationDenied {
        fr: "Refusée",
        en: "Denied",
    }
    SettingsAutomationNotAsked {
        fr: "Demandée au premier raccourci",
        en: "Asked at the first shortcut",
    }
    /// macOS cannot tell while Spotify is not running.
    SettingsAutomationUnknown {
        fr: "Vérifiée quand Spotify est lancé",
        en: "Checked when Spotify is open",
    }
    /// Opens the right page of System Settings.
    SettingsAllow {
        fr: "Autoriser…",
        en: "Allow…",
    }
    /// The Sonos group's title: the brand, in both languages.
    SettingsSonosGroup {
        fr: "Sonos",
        en: "Sonos",
    }
    SettingsSonosEnabled {
        fr: "Piloter les enceintes Sonos du réseau local",
        en: "Control Sonos speakers on the local network",
    }
    SettingsSonosFootMac {
        fr: "Désactivé, Tinydial ne cherche aucune enceinte et macOS ne demande pas l'accès au réseau local.",
        en: "When off, Tinydial doesn't look for speakers and macOS doesn't ask for local network access.",
    }
    SettingsSonosFootWindows {
        fr: "Désactivé, Tinydial ne cherche aucune enceinte.",
        en: "When off, Tinydial doesn't look for speakers.",
    }
    SettingsSonosSearching {
        fr: "Recherche des enceintes…",
        en: "Looking for speakers…",
    }
    SettingsSonosNone {
        fr: "Aucune enceinte trouvée",
        en: "No speakers found",
    }
    SettingsSonosSpeakersOne {
        fr: "1 enceinte trouvée",
        en: "1 speaker found",
    }
    SettingsSonosSpeakersMany {
        fr: "{count} enceintes trouvées",
        en: "{count} speakers found",
    }
    SettingsSonosGroupsOne {
        fr: "1 groupe",
        en: "1 group",
    }
    SettingsSonosGroupsMany {
        fr: "{count} groupes",
        en: "{count} groups",
    }
    SettingsSonosRescan {
        fr: "Rechercher à nouveau",
        en: "Search Again",
    }
    /// The state of a Sonos group.
    SettingsSonosPlaying {
        fr: "En lecture",
        en: "Playing",
    }
    SettingsSonosPaused {
        fr: "En pause",
        en: "Paused",
    }
    SettingsSonosStopped {
        fr: "Arrêté",
        en: "Stopped",
    }
    SettingsSonosNotAnswering {
        fr: "Ne répond pas",
        en: "Not responding",
    }
    /// The discoveries fail: the groups shown are the last known.
    SettingsSonosUnreachable {
        fr: "Les enceintes ne répondent plus : Tinydial les cherche.",
        en: "The speakers stopped responding. Tinydial is looking for them.",
    }
    /// A hint, not a proof (SPEC §6, B3).
    SettingsLocalNetworkDenied {
        fr: "macOS bloque peut-être l'accès au réseau local",
        en: "macOS may be blocking local network access",
    }

    // API mode tab (its content comes with E3).
    SettingsApiEnabled {
        fr: "Mode API Spotify",
        en: "Spotify API mode",
    }
    SettingsApiSoon {
        fr: "Disponible dans une prochaine version",
        en: "Available in a future version",
    }
    /// SPEC §1 *Modes de pilotage*.
    SettingsApiWarning {
        fr: "Mode avancé, sans garantie. Il demande un compte Spotify Premium et la création d'une app Spotify Developer, et il faut se reconnecter tous les 6 mois. Certains appareils le refusent (les Sonos notamment), et Spotify change régulièrement les règles de cette API.",
        en: "Advanced mode, with no guarantee. It requires a Spotify Premium account and a Spotify Developer app, and you need to sign in again every 6 months. Some devices refuse it (Sonos speakers in particular), and Spotify regularly changes the rules of this API.",
    }

    // Shortcuts tab. Next and Previous are the menu's texts.
    SettingsVolumeUp {
        fr: "Volume +",
        en: "Volume Up",
    }
    SettingsVolumeDown {
        fr: "Volume −",
        en: "Volume Down",
    }
    SettingsPlayPause {
        fr: "Lecture / Pause",
        en: "Play/Pause",
    }
    /// G1. Shuffle and Repeat are the menu's texts.
    SettingsMute {
        fr: "Couper le son",
        en: "Mute",
    }
    SettingsShortcutNone {
        fr: "Aucun",
        en: "None",
    }
    SettingsShortcutPrompt {
        fr: "Saisissez le raccourci…",
        en: "Type shortcut…",
    }
    /// The ✕ button, for screen readers.
    SettingsShortcutClear {
        fr: "Effacer le raccourci {action}",
        en: "Clear the {action} shortcut",
    }
    SettingsShortcutsHelpMac {
        fr: "Cliquez sur un champ puis appuyez sur la combinaison, ou sur une touche seule comme F13. Pendant la saisie, les raccourcis de Tinydial sont suspendus. macOS refuse ⌥ et ⌥⇧ sans ⌘ ni ⌃.",
        en: "Click a field, then press the key combination, or a single key such as F13. Tinydial's shortcuts are paused while you type. macOS refuses ⌥ and ⌥⇧ without ⌘ or ⌃.",
    }
    SettingsShortcutsHelpWindows {
        fr: "Cliquez sur un champ puis appuyez sur la combinaison. Pendant la saisie, les raccourcis de Tinydial sont suspendus. La combinaison doit contenir Ctrl, Alt ou Win.",
        en: "Click a field, then press the key combination. Tinydial's shortcuts are paused while you type. The combination must include Ctrl, Alt or Win.",
    }
    /// Shortcuts, and the bubble group: back to the default values.
    SettingsDefaults {
        fr: "Valeurs par défaut",
        en: "Restore Defaults",
    }
    /// macOS 15+ refuses Option, or Option and Shift, as the only modifiers
    /// (SPEC §7).
    SettingsShortcutOptionOnly {
        fr: "macOS refuse ⌥ ou ⌥⇧ seuls : ajoutez ⌘ ou ⌃.",
        en: "macOS refuses ⌥ or ⌥⇧ alone. Add ⌘ or ⌃.",
    }
    /// Windows, until milestone C lifts the rule (SPEC §7).
    SettingsShortcutNeedsModifier {
        fr: "Ajoutez Ctrl, Alt ou Win.",
        en: "Add Ctrl, Alt or Win.",
    }
    SettingsShortcutTaken {
        fr: "Déjà utilisé par « {action} ».",
        en: "Already used by “{action}”.",
    }
    /// `{os}`: macOS or Windows.
    SettingsShortcutRefused {
        fr: "Refusé par {os} : déjà pris par une autre app ou par le système.",
        en: "{os} refused it: another app or the system already uses it.",
    }
    SettingsShortcutUnknownKey {
        fr: "Cette touche ne peut pas servir de raccourci.",
        en: "This key can't be used in a shortcut.",
    }
    /// A media key typed in a field: they have their own switch (G2).
    SettingsShortcutMediaKey {
        fr: "Les touches média ne sont pas des raccourcis : activez « Touches média du clavier » sous la liste.",
        en: "Media keys aren't shortcuts: turn on “Keyboard media keys” below the list.",
    }
    /// Windows, until milestone C brings the media keys there.
    SettingsShortcutMediaKeyWindows {
        fr: "Les touches multimédia ne sont pas prises en charge.",
        en: "Media keys aren't supported.",
    }
    /// The Shortcuts tab's switch, under the list (G2, SPEC §7).
    SettingsMediaKeys {
        fr: "Touches média du clavier",
        en: "Keyboard media keys",
    }
    SettingsMediaKeysHint {
        fr: "⏯, ⏭, ⏮, Couper le son et Volume ± pilotent la musique quand elle ne joue pas sur ce Mac (Sonos, Spotify Connect). Sinon, elles font comme d'habitude.",
        en: "⏯, ⏭, ⏮, Mute and Volume ± control the music when it isn't playing on this Mac (Sonos, Spotify Connect). Otherwise they work as usual.",
    }
    /// Under the group: why macOS asks for the permission.
    SettingsMediaKeysFoot {
        fr: "macOS demande pour cela une autorisation. Tinydial ne lit que ces six touches, jamais le reste de ce que vous tapez.",
        en: "macOS asks for a permission for this. Tinydial reads only these six keys, never anything else you type.",
    }
    SettingsMediaKeysPermission {
        fr: "Autorisation de lire les touches média",
        en: "Permission to read the media keys",
    }
    /// macOS 26: the list's name.
    SettingsMediaKeysPath {
        fr: "Réglages Système → Confidentialité et sécurité → Accessibilité",
        en: "System Settings → Privacy & Security → Accessibility",
    }
    /// macOS 27 renamed the list (same key, `ACCESSIBILITY`, in System
    /// Settings' strings).
    SettingsMediaKeysPathDeviceControl {
        fr: "Réglages Système → Confidentialité et sécurité → Contrôle de l'appareil et accès aux données",
        en: "System Settings → Privacy & Security → Device Control and Data Access",
    }
    /// After the path, while the permission is missing.
    SettingsMediaKeysAdd {
        fr: "Si Tinydial n'est pas dans la liste, ajoutez-le avec +. S'il y est déjà activé (après une mise à jour), retirez-le avec − puis ajoutez-le à nouveau.",
        en: "If Tinydial isn't in the list, add it with +. If it's already turned on there (after an update), remove it with − and add it again.",
    }
    SettingsMediaKeysMissing {
        fr: "Manquante",
        en: "Missing",
    }
    /// Unreadable in `config.toml`.
    SettingsShortcutInvalid {
        fr: "Raccourci illisible dans config.toml.",
        en: "Unreadable shortcut in config.toml.",
    }
    /// Key names, in Settings and in the Windows menu (macOS draws symbols
    /// for the others).
    SettingsKeySpace {
        fr: "Espace",
        en: "Space",
    }
    SettingsKeyNumpad {
        fr: "Pavé num.",
        en: "Keypad",
    }
    /// Windows' names of the modifiers and keys.
    SettingsKeyShift {
        fr: "Maj",
        en: "Shift",
    }
    SettingsKeyEnter {
        fr: "Entrée",
        en: "Enter",
    }
    SettingsKeyBackspace {
        fr: "Retour arrière",
        en: "Backspace",
    }
    SettingsKeyDelete {
        fr: "Suppr",
        en: "Delete",
    }
    SettingsKeyInsert {
        fr: "Inser",
        en: "Insert",
    }
    SettingsKeyEscape {
        fr: "Échap",
        en: "Esc",
    }
    SettingsKeyHome {
        fr: "Origine",
        en: "Home",
    }
    SettingsKeyEnd {
        fr: "Fin",
        en: "End",
    }
    SettingsKeyPageUp {
        fr: "Pg préc",
        en: "Page Up",
    }
    SettingsKeyPageDown {
        fr: "Pg suiv",
        en: "Page Down",
    }

    // General tab.
    SettingsVolumeStep {
        fr: "Pas du volume",
        en: "Volume step",
    }
    SettingsVolumeStepHint {
        fr: "De 2 à 50\u{202F}% par appui",
        en: "From 2 to 50% per press",
    }
    SettingsStepDown {
        fr: "Diminuer le pas",
        en: "Decrease the step",
    }
    SettingsStepUp {
        fr: "Augmenter le pas",
        en: "Increase the step",
    }
    SettingsBubbleGroup {
        fr: "Bulle",
        en: "Bubble",
    }
    SettingsOsdEnabled {
        fr: "Afficher la bulle",
        en: "Show the bubble",
    }
    SettingsOsdEnabledHint {
        fr: "Le volume, la lecture et les erreurs",
        en: "Volume, playback and errors",
    }
    SettingsShowPlayer {
        fr: "Afficher le nom du lecteur",
        en: "Show the player's name",
    }
    SettingsShowPlayerHint {
        fr: "Dans la bulle de volume, au-dessus de la barre",
        en: "In the volume bubble, above the bar",
    }
    SettingsWidth {
        fr: "Largeur de la bulle",
        en: "Bubble width",
    }
    SettingsWidthHint {
        fr: "Un texte plus long défile",
        en: "Longer text scrolls",
    }
    SettingsNarrow {
        fr: "Étroite",
        en: "Narrow",
    }
    SettingsWide {
        fr: "Large",
        en: "Wide",
    }
    SettingsSpeed {
        fr: "Vitesse de défilement",
        en: "Scrolling speed",
    }
    SettingsSlow {
        fr: "Lente",
        en: "Slow",
    }
    SettingsFast {
        fr: "Rapide",
        en: "Fast",
    }
    /// The sliders' values: points on macOS, effective pixels on Windows.
    SettingsPoints {
        fr: "{value}\u{202F}pt",
        en: "{value} pt",
    }
    SettingsPointsPerSecond {
        fr: "{value}\u{202F}pt/s",
        en: "{value} pt/s",
    }
    SettingsPixels {
        fr: "{value}\u{202F}px",
        en: "{value} px",
    }
    SettingsPixelsPerSecond {
        fr: "{value}\u{202F}px/s",
        en: "{value} px/s",
    }
    SettingsBubbleFoot {
        fr: "Bouger un curseur affiche la vraie bulle à l'écran, avec un titre long.",
        en: "Moving a slider shows the real bubble on screen, with a long title.",
    }
    SettingsLaunchAtLogin {
        fr: "Ouvrir Tinydial au démarrage",
        en: "Open Tinydial at login",
    }
    /// SPEC §7 (translocation).
    SettingsLaunchMove {
        fr: "Déplacez Tinydial dans Applications pour activer le lancement au démarrage.",
        en: "Move Tinydial to Applications to open it at login.",
    }
    SettingsLaunchUndecided {
        fr: "Activé tout seul après la première action réussie",
        en: "Turns on by itself after the first successful action",
    }
    /// General tab (G3, SPEC §7): the daily check for updates.
    SettingsUpdateCheck {
        fr: "Rechercher les mises à jour automatiquement",
        en: "Check for updates automatically",
    }
    SettingsUpdateCheckHint {
        fr: "Une fois par jour, sur GitHub. Rien ne s'installe sans votre clic dans le menu.",
        en: "Once a day, on GitHub. Nothing is installed until you click in the menu.",
    }
    SettingsLaunchFailed {
        fr: "Impossible de modifier ce réglage : voir le journal.",
        en: "Couldn't change this setting. See the log.",
    }
    SettingsReset {
        fr: "Réinitialiser et quitter",
        en: "Reset and quit",
    }
    SettingsResetHint {
        fr: "Supprime les réglages, la connexion au mode API et le lancement au démarrage, puis quitte Tinydial.",
        en: "Deletes the settings, the API mode sign-in and the login item, then quits Tinydial.",
    }
    SettingsResetButton {
        fr: "Réinitialiser…",
        en: "Reset…",
    }
    SettingsResetConfirm {
        fr: "Tout supprimer et quitter Tinydial ?",
        en: "Delete everything and quit Tinydial?",
    }
    SettingsResetConfirmButton {
        fr: "Réinitialiser",
        en: "Reset",
    }
    SettingsCancel {
        fr: "Annuler",
        en: "Cancel",
    }
    /// The General tab's last line, before « Ouvrir le journal ».
    SettingsVersion {
        fr: "Tinydial {version}",
        en: "Tinydial {version}",
    }
    /// SPEC §7 *`config.toml`*: an invalid file was set aside at launch.
    SettingsBackup {
        fr: "Le fichier de réglages était illisible : Tinydial est reparti des valeurs par défaut. L'ancien fichier est sauvegardé ici :",
        en: "The settings file couldn't be read, so Tinydial started over with the default values. The old file was saved here:",
    }

    // --- macOS's permission prompts: `Info.plist` holds the English (the
    // development region) and `macos/<lang>.lproj/InfoPlist.strings` each
    // language; a test checks both against this table.
    /// `NSAppleEventsUsageDescription`, the first time Tinydial controls Spotify.
    AppleEventsUsage {
        fr: "Tinydial pilote l'app Spotify (volume, lecture) avec vos raccourcis clavier.",
        en: "Tinydial controls the Spotify app (volume, playback) with your keyboard shortcuts.",
    }
    /// `NSLocalNetworkUsageDescription`, at the first Sonos discovery.
    LocalNetworkUsage {
        fr: "Tinydial pilote vos enceintes Sonos sur le réseau local.",
        en: "Tinydial controls your Sonos speakers on the local network.",
    }
}

impl Text {
    /// The text in the app's language.
    pub fn get(self) -> &'static str {
        self.in_lang(lang())
    }

    /// The text in the app's language, its `{name}` placeholders replaced
    /// by their values.
    pub fn fill(self, values: &[(&str, &str)]) -> String {
        fill(self.get(), values)
    }

    /// The text's `{placeholders}`, in order.
    #[cfg_attr(not(test), allow(dead_code))]
    fn placeholders(self, lang: Lang) -> Vec<&'static str> {
        let mut found = Vec::new();
        let mut rest = self.in_lang(lang);
        while let Some(start) = rest.find('{') {
            let Some(len) = rest[start..].find('}') else { break };
            found.push(&rest[start + 1..start + len]);
            rest = &rest[start + len + 1..];
        }
        found
    }
}

/// `text` with its `{name}` placeholders replaced by their values.
pub fn fill(text: &str, values: &[(&str, &str)]) -> String {
    values
        .iter()
        .fold(text.to_owned(), |text, (name, value)| text.replace(&format!("{{{name}}}"), value))
}

/// A volume as Tinydial shows it: « 45 % » in French, « 45% » in English.
pub fn percent(volume: u8) -> String {
    Text::Percent.fill(&[("volume", &volume.to_string())])
}

/// The bubble's error messages: each must fit in the bubble (SPEC §5).
#[cfg_attr(not(test), allow(dead_code))]
pub const BUBBLE_ERRORS: [Text; 8] = [
    Text::SpotifyNotRunning,
    Text::SpotifyNotResponding,
    Text::SpotifyNotPermitted,
    Text::SonosUnreachable,
    Text::SonosActionFailed,
    Text::SonosUnsupportedSource,
    Text::ActionFailed,
    Text::NoPlayer,
];

/// What the Settings webview gets (D3): its language, for `<html lang>`,
/// and every text in it by key, placeholders unfilled.
///
/// ```js
/// const { lang, texts } = await invoke("texts");
/// document.documentElement.lang = lang;
/// const t = (key, values = {}) =>
///   texts[key].replace(/\{(\w+)\}/g, (_, name) => values[name]);
/// ```
#[derive(Debug, Serialize)]
pub struct Texts {
    pub lang: Lang,
    pub texts: BTreeMap<&'static str, &'static str>,
}

impl Texts {
    pub fn current() -> Self {
        Self::of(lang())
    }

    fn of(lang: Lang) -> Self {
        Self { lang, texts: Text::ALL.iter().map(|text| (text.key(), text.in_lang(lang))).collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_is_written_in_both_languages() {
        for text in Text::ALL {
            for lang in Lang::ALL {
                let written = text.in_lang(lang);
                assert!(!written.trim().is_empty(), "{text:?} is empty in {lang:?}");
                assert_eq!(written, written.trim(), "{text:?} has surrounding spaces in {lang:?}");
                assert!(!written.contains("..."), "{text:?}: use « … », not three dots ({lang:?})");
            }
        }
    }

    #[test]
    fn both_languages_have_the_same_placeholders() {
        for text in Text::ALL {
            let mut fr = text.placeholders(Lang::Fr);
            let mut en = text.placeholders(Lang::En);
            fr.sort_unstable();
            en.sort_unstable();
            assert_eq!(fr, en, "{text:?}");
        }
    }

    #[test]
    fn keys_are_unique() {
        let keys: std::collections::BTreeSet<_> = Text::ALL.iter().map(|t| t.key()).collect();
        assert_eq!(keys.len(), Text::ALL.len());
        assert_eq!(Text::NoPlayer.key(), "NoPlayer");
    }

    #[test]
    fn the_first_spoken_language_wins() {
        assert_eq!(Lang::first_spoken(&["fr"]), Lang::Fr);
        assert_eq!(Lang::first_spoken(&["fr-CA", "en-US"]), Lang::Fr);
        assert_eq!(Lang::first_spoken(&["fr_CH"]), Lang::Fr);
        assert_eq!(Lang::first_spoken(&["FR-fr"]), Lang::Fr);
        assert_eq!(Lang::first_spoken(&["en-GB", "fr-FR"]), Lang::En);
        assert_eq!(Lang::first_spoken(&["de-DE", "fr-FR"]), Lang::Fr, "as macOS: the first Tinydial speaks");
        assert_eq!(Lang::first_spoken(&["de-DE", "it"]), Lang::En, "English otherwise");
        assert_eq!(Lang::first_spoken::<&str>(&[]), Lang::En);
        assert_eq!(Lang::first_spoken(&["fry", "frr"]), Lang::En, "Frisian is not French");
    }

    #[test]
    fn windows_language_names() {
        let buffer: Vec<u16> = "fr-FR\0en-US\0\0".encode_utf16().collect();
        assert_eq!(language_names(&buffer), ["fr-FR", "en-US"]);
        assert_eq!(Lang::first_spoken(&language_names(&buffer)), Lang::Fr);
        assert!(language_names(&[0, 0]).is_empty());
        assert!(language_names(&[]).is_empty());
    }

    #[test]
    fn tests_run_in_french() {
        assert_eq!(lang(), Lang::Fr);
        assert_eq!(Text::NoPlayer.get(), "Aucun lecteur trouvé");
    }

    #[test]
    fn placeholders_are_filled() {
        assert_eq!(Text::ErrorLine.fill(&[("message", "Sonos injoignable")]), "Erreur : Sonos injoignable");
        assert_eq!(fill(Text::ErrorLine.in_lang(Lang::En), &[("message", "Can't reach Sonos")]), "Error: Can't reach Sonos");
        assert_eq!(percent(45), "45\u{202F}%");
        assert_eq!(fill(Text::Percent.in_lang(Lang::En), &[("volume", "45")]), "45%");
    }

    #[test]
    fn the_webview_gets_every_text_of_its_language() {
        let texts = Texts::of(Lang::En);
        assert_eq!(texts.texts.len(), Text::ALL.len());
        assert_eq!(texts.texts["SettingsTitle"], "Tinydial — Settings");
        // Serialized as the webview gets it (Tauri sends JSON; TOML shows the same shape).
        let serialized = toml::to_string(&texts).unwrap();
        assert!(serialized.starts_with("lang = \"en\"\n"), "{serialized}");
        assert!(serialized.contains("NoPlayer = \"No player found\"\n"), "{serialized}");
    }

    /// The permission prompts: English in `Info.plist` (the development
    /// region), each language in its `InfoPlist.strings`, as in the table.
    #[test]
    fn permission_prompts_match_the_table() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        // Git on Windows checks the files out with CRLF line endings.
        let read = |path: &std::path::Path| std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
        let plist = read(&dir.join("Info.plist"));
        let keys = [
            ("NSAppleEventsUsageDescription", Text::AppleEventsUsage),
            ("NSLocalNetworkUsageDescription", Text::LocalNetworkUsage),
        ];
        for (key, text) in keys {
            let base = format!("<key>{key}</key>\n  <string>{}</string>", text.in_lang(Lang::En));
            assert!(plist.contains(&base), "Info.plist: {key} must be the English of {text:?}");
        }
        assert!(plist.contains("<key>CFBundleDevelopmentRegion</key>\n  <string>en</string>"));
        for lang in Lang::ALL {
            let path = dir.join(format!("macos/{}.lproj/InfoPlist.strings", lang.code()));
            let strings = read(&path);
            for (key, text) in keys {
                let line = format!("\"{key}\" = \"{}\";", text.in_lang(lang).replace('"', "\\\""));
                assert!(strings.contains(&line), "{}: expected {line}", path.display());
            }
        }
    }
}
