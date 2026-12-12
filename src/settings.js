// Tinydial Settings (SPEC §7). Rust owns the state: this page shows the view
// it gets (`settings_state`, `settings_players`) and sends each change at
// once (`settings_set`…), then shows the view that comes back. Every text
// comes from messages.rs (`texts`).
"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const TABS = [
  { id: "general", icon: "i-general", text: "SettingsTabGeneral" },
  { id: "shortcuts", icon: "i-shortcuts", text: "SettingsTabShortcuts" },
  { id: "players", icon: "i-players", text: "SettingsTabPlayers" },
  { id: "api", icon: "i-api", text: "SettingsTabApi" },
];
// The Shortcuts tab's rows, in the order of SPEC §7 (G1).
const ACTIONS = [
  ["volume_up", "SettingsVolumeUp"],
  ["volume_down", "SettingsVolumeDown"],
  ["mute", "SettingsMute"],
  ["play_pause", "SettingsPlayPause"],
  ["next_track", "Next"],
  ["prev_track", "Previous"],
  ["shuffle", "Shuffle"],
  ["repeat", "Repeat"],
];
const MODIFIER_CODES = new Set([
  "ShiftLeft", "ShiftRight", "ControlLeft", "ControlRight", "AltLeft", "AltRight",
  "MetaLeft", "MetaRight", "CapsLock", "Fn", "FnLock",
]);
const PLAYERS_POLL_MS = 3000;

let T = {};             // texts, by key
let S = null;           // settings view
let P = null;           // players view
let tab = TABS[0].id;   // the first tab, until one is chosen
let capture = null;     // { action, ctrl, alt, shift, meta } while a field waits
let errors = {};        // action → why the last typed combination was refused
let launchError = null;
let confirmReset = false;
let shown = false;      // settings_show was called
let measured = 0;       // the content's height, from the last drawing
let lastHeight = 0;
let requested = 0;      // the last height asked for, `chrome` included
let chrome = 0;         // what the window keeps of it (macOS: a title bar over the page)
let rendering = false;
let pending = false;    // something changed during a capture: draw after it

// --- Helpers ---------------------------------------------------------------

const t = (key, values) => (T[key] ?? key).replace(/\{(\w+)\}/g, (_, name) => values?.[name] ?? "");
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const icon = (id) => `<svg class="icon" aria-hidden="true"><use href="#${id}"/></svg>`;
const win = () => S.variant === "windows";

function switchButton(id, on, label, { disabled = false } = {}) {
  return `<button type="button" class="switch" role="switch" data-id="${id}" data-switch="${id}" aria-checked="${on}" aria-label="${esc(label)}"${disabled ? " disabled" : ""}></button>`;
}
function label(title, hint, { hintClass = "" } = {}) {
  return `<span class="label">${esc(title)}${hint ? `<small class="${hintClass}">${hint}</small>` : ""}</span>`;
}
function group(title, rows, foot = "") {
  return `<section class="group">${title ? `<div class="group-title">${esc(title)}</div>` : ""}<div class="box">${rows.filter(Boolean).join("")}</div>${foot ? `<div class="foot">${foot}</div>` : ""}</section>`;
}
const row = (content, cls = "") => `<div class="row ${cls}">${content}</div>`;
const button = (id, text, cls = "", disabled = false) =>
  `<button type="button" class="button ${cls}" data-id="${id}" data-button="${id}"${disabled ? " disabled" : ""}>${esc(text)}</button>`;

// --- Shortcuts' text ---------------------------------------------------------

function keysText(keys) {
  if (win()) {
    // Windows' order, as in the tray menu: « Win + Ctrl + Alt + Maj + A ».
    return [keys.meta && "Win", keys.ctrl && "Ctrl", keys.alt && "Alt", keys.shift && t("SettingsKeyShift"), keys.key]
      .filter(Boolean)
      .join(" + ");
  }
  const mods = (keys.ctrl ? "⌃" : "") + (keys.alt ? "⌥" : "") + (keys.shift ? "⇧" : "") + (keys.meta ? "⌘" : "");
  // A key written as a word reads better apart: « ⌃⌘ Espace », « ⌘F5 ».
  const word = keys.key && /\p{L}{2,}/u.test(keys.key);
  return mods + (mods && word ? " " : "") + (keys.key ?? "");
}

function fieldText(action, view) {
  if (capture?.action === action) {
    const held = keysText({ ...capture, key: "" });
    return { text: held || t("SettingsShortcutPrompt"), cls: "capturing" };
  }
  if (!view.keys) return { text: t("SettingsShortcutNone"), cls: "empty" };
  return { text: keysText(view.keys), cls: "" };
}

// --- Tabs ----------------------------------------------------------------------

function playersTab() {
  const spotify = P?.spotify ?? { running: null, automation: "none" };
  const running = spotify.running === true
    ? `<span class="value ok">${icon("i-check")}${esc(t("SettingsSpotifyRunning"))}</span>`
    : `<span class="value">${esc(t(spotify.running === false ? "SettingsSpotifyNotRunning" : "SettingsSpotifyUnknown"))}</span>`;
  let automation = "";
  if (spotify.automation !== "none") {
    const path = esc(t("SettingsAutomationPath"));
    const value = {
      granted: `<span class="value ok">${icon("i-check")}${esc(t("SettingsAutomationGranted"))}</span>`,
      denied: `<span class="value bad">${icon("i-warn")}${esc(t("SettingsAutomationDenied"))}</span>${button("allowAutomation", t("SettingsAllow"))}`,
      notAsked: `<span class="value">${esc(t("SettingsAutomationNotAsked"))}</span>`,
      unknown: `<span class="value">${esc(t("SettingsAutomationUnknown"))}</span>`,
    }[spotify.automation];
    automation = row(label(t("SettingsAutomation"), path) + value);
  }
  const spotifyGroup = group(t("SettingsSpotifyGroup"), [row(label(t("SettingsSpotifyState")) + running), automation]);

  const sonos = P?.sonos ?? { enabled: false, searching: false, groups: [], unreachable: false, localNetworkDenied: false };
  const rows = [row(label(t("SettingsSonosEnabled")) + switchButton("sonosEnabled", sonos.enabled, t("SettingsSonosEnabled")))];
  if (sonos.enabled) {
    const states = { playing: "SettingsSonosPlaying", paused: "SettingsSonosPaused", stopped: "SettingsSonosStopped", notAnswering: "SettingsSonosNotAnswering" };
    for (const g of sonos.groups) {
      rows.push(row(label(g.name, esc(t(states[g.state]))) + `<span class="value selectable">${esc(g.address)}</span>`, "child"));
    }
    if (sonos.localNetworkDenied) {
      rows.push(row(`<span class="warn-icon">${icon("i-warn")}</span>` + label(t("SettingsLocalNetworkDenied")) + button("allowLocalNetwork", t("SettingsAllow")), "child"));
    } else if (sonos.unreachable) {
      rows.push(row(`<span class="warn-icon">${icon("i-warn")}</span>` + label(t("SettingsSonosUnreachable")), "child"));
    }
    let summary;
    if (sonos.searching && sonos.groups.length === 0) {
      summary = t("SettingsSonosSearching");
    } else if (sonos.groups.length === 0) {
      summary = t("SettingsSonosNone");
    } else {
      const speakers = sonos.groups.reduce((n, g) => n + g.speakers, 0);
      const count = (one, many, n) => (n === 1 ? t(one) : t(many, { count: n }));
      summary = `${count("SettingsSonosSpeakersOne", "SettingsSonosSpeakersMany", speakers)}, ${count("SettingsSonosGroupsOne", "SettingsSonosGroupsMany", sonos.groups.length)}`;
    }
    rows.push(row(label(summary) + button("rescan", t("SettingsSonosRescan"), "", sonos.searching), "child"));
  }
  const foot = esc(t(win() ? "SettingsSonosFootWindows" : "SettingsSonosFootMac"));
  return spotifyGroup + group(t("SettingsSonosGroup"), rows, foot);
}

function apiTab() {
  return group("", [row(label(t("SettingsApiEnabled"), esc(t("SettingsApiSoon"))) + switchButton("api", false, t("SettingsApiEnabled"), { disabled: true }), "off")])
    + `<div class="warnbox">${icon("i-warn")}<span>${esc(t("SettingsApiWarning"))}</span></div>`;
}

function shortcutsTab() {
  const rows = ACTIONS.map(([action, name]) => {
    const view = S.shortcuts.find((s) => s.action === action) ?? { action, keys: null, problem: null };
    const { text, cls } = fieldText(action, view);
    const problem = errors[action] ?? view.problem;
    const clear = `<button type="button" class="clear" data-id="clear-${action}" data-clear="${action}" aria-label="${esc(t("SettingsShortcutClear", { action: t(name) }))}"${view.keys ? "" : " disabled"}>${icon("i-clear")}</button>`;
    const field = `<button type="button" class="field ${cls}${problem ? " bad" : ""}" data-id="field-${action}" data-capture="${action}" aria-label="${esc(t(name))}">${esc(text)}</button>`;
    return row(label(t(name)) + `<div class="shortcut"><div class="shortcut-line">${field}${clear}</div>${problem ? `<div class="problem">${esc(problem)}</div>` : ""}</div>`);
  });
  return group("", rows, esc(t(win() ? "SettingsShortcutsHelpWindows" : "SettingsShortcutsHelpMac")))
    + `<div class="actions">${button("defaultShortcuts", t("SettingsDefaults"), "", S.shortcutsAreDefault)}</div>`
    + mediaKeysGroup();
}

// The keyboard's media keys (G2): a switch, and while it is on, the
// Accessibility permission (« Device Control and Data Access » since macOS
// 27), like the Automation row of the Players tab.
function mediaKeysGroup() {
  const m = S.mediaKeys;
  if (!m) return "";
  const rows = [row(label(t("SettingsMediaKeys"), esc(t("SettingsMediaKeysHint"))) + switchButton("mediaKeys", m.enabled, t("SettingsMediaKeys")))];
  if (m.enabled && m.permission !== "none") {
    const granted = m.permission === "granted";
    const hint = esc(t(m.deviceControl ? "SettingsMediaKeysPathDeviceControl" : "SettingsMediaKeysPath")) + (granted ? "" : `<br>${esc(t("SettingsMediaKeysAdd"))}`);
    const value = granted
      ? `<span class="value ok">${icon("i-check")}${esc(t("SettingsAutomationGranted"))}</span>`
      : `<span class="value bad">${icon("i-warn")}${esc(t("SettingsMediaKeysMissing"))}</span>${button("allowMediaKeys", t("SettingsAllow"))}`;
    rows.push(row(label(t("SettingsMediaKeysPermission"), hint) + value, "child"));
  }
  return group("", rows, esc(t("SettingsMediaKeysFoot")));
}

function slider(id, value, [min, max, step], valueText, lo, hi, name, disabled) {
  const ticks = "<i></i>".repeat(Math.round((max - min) / step) + 1);
  const fill = ((value - min) / (max - min)) * 100;
  return `<div class="slider">
    <div class="slider-top">
      <div class="slider-track">
        <input type="range" data-id="${id}" data-slider="${id}" min="${min}" max="${max}" step="${step}" value="${value}" style="--fill:${fill}%" aria-label="${esc(name)}" aria-valuetext="${esc(valueText(value))}"${disabled ? " disabled" : ""}>
        <div class="ticks">${ticks}</div>
      </div>
      <span class="slider-value" data-value="${id}">${esc(valueText(value))}</span>
    </div>
    <div class="slider-ends"><span>${esc(lo)}</span><span>${esc(hi)}</span></div>
  </div>`;
}

const widthText = (v) => t(win() ? "SettingsPixels" : "SettingsPoints", { value: v });
const speedText = (v) => t(win() ? "SettingsPixelsPerSecond" : "SettingsPointsPerSecond", { value: v });

function generalTab() {
  const b = S.bubble;
  const [min, max] = S.limits.volumeStep;
  const backup = S.backupPath
    ? `<div class="warnbox">${icon("i-warn")}<span>${esc(t("SettingsBackup"))}<br><code class="selectable">${esc(S.backupPath)}</code></span></div>`
    : "";
  const step = group("", [row(
    label(t("SettingsVolumeStep"), esc(t("SettingsVolumeStepHint")))
      + `<span class="stepper">
          <button type="button" data-id="stepDown" data-step="-1" aria-label="${esc(t("SettingsStepDown"))}"${S.volumeStep <= min ? " disabled" : ""}>−</button>
          <b aria-live="polite">${esc(t("Percent", { volume: S.volumeStep }))}</b>
          <button type="button" data-id="stepUp" data-step="1" aria-label="${esc(t("SettingsStepUp"))}"${S.volumeStep >= max ? " disabled" : ""}>+</button>
        </span>`,
  )]);
  const off = b.enabled ? "" : " off";
  const bubbleFoot = esc(t("SettingsBubbleFoot"))
    + (b.isDefault ? "" : ` <button type="button" class="link" data-id="bubbleDefaults" data-button="bubbleDefaults">${esc(t("SettingsDefaults"))}</button>`);
  const bubble = group(t("SettingsBubbleGroup"), [
    row(label(t("SettingsOsdEnabled"), esc(t("SettingsOsdEnabledHint"))) + switchButton("osdEnabled", b.enabled, t("SettingsOsdEnabled"))),
    row(label(t("SettingsShowPlayer"), esc(t("SettingsShowPlayerHint"))) + switchButton("osdShowPlayer", b.showPlayer, t("SettingsShowPlayer"), { disabled: !b.enabled }), "child" + off),
    row(label(t("SettingsWidth"), esc(t("SettingsWidthHint"))) + slider("osdWidth", b.width, S.limits.width, widthText, t("SettingsNarrow"), t("SettingsWide"), t("SettingsWidth"), !b.enabled), "child" + off),
    row(label(t("SettingsSpeed")) + slider("osdScrollSpeed", b.scrollSpeed, S.limits.scrollSpeed, speedText, t("SettingsSlow"), t("SettingsFast"), t("SettingsSpeed"), !b.enabled), "child" + off),
  ], bubbleFoot);

  const l = S.launch;
  let launchHint = "";
  let hintClass = "";
  if (launchError) { launchHint = esc(launchError); hintClass = "problem-text"; }
  // Unavailable on Windows only for a dev build: no hint to give users.
  else if (!l.available) launchHint = S.platform === "macos" ? esc(t("SettingsLaunchMove")) : "";
  else if (l.undecided) launchHint = esc(t("SettingsLaunchUndecided"));
  const launchRows = [row(
    label(t("SettingsLaunchAtLogin"), launchHint, { hintClass })
      + switchButton("launchAtLogin", l.enabled && l.available, t("SettingsLaunchAtLogin"), { disabled: !l.available }),
    l.available ? "" : "off",
  )];
  // Tinydial updates itself on macOS only until milestone C (G3).
  if (S.platform === "macos") launchRows.push(row(
    label(t("SettingsUpdateCheck"), esc(t("SettingsUpdateCheckHint")))
      + switchButton("updateCheck", S.updateCheck, t("SettingsUpdateCheck")),
  ));
  const launch = group("", launchRows);

  const reset = group("", [confirmReset
    ? row(label(t("SettingsResetConfirm"), esc(t("SettingsResetHint")))
      + `<span class="confirm">${button("resetCancel", t("SettingsCancel"))}${button("resetConfirm", t("SettingsResetConfirmButton"), "danger-fill")}</span>`)
    : row(label(t("SettingsReset"), esc(t("SettingsResetHint"))) + button("reset", t("SettingsResetButton"), "danger"))]);

  const about = `<div class="about"><span>${esc(t("SettingsVersion", { version: S.version }))}</span><span aria-hidden="true">·</span><button type="button" class="link" data-id="openLog" data-button="openLog">${esc(t("OpenLog"))}</button></div>`;
  return backup + step + bubble + launch + reset + about;
}

const BODIES = { players: playersTab, api: apiTab, shortcuts: shortcutsTab, general: generalTab };

// --- Drawing ---------------------------------------------------------------------

function tabButtons() {
  return TABS.map((x) =>
    `<button type="button" class="tab" role="tab" data-id="tab-${x.id}" data-tab="${x.id}" aria-selected="${x.id === tab}">${icon(x.icon)}<span>${esc(t(x.text))}</span></button>`,
  ).join("");
}

function page(which) {
  const name = esc(t(TABS.find((x) => x.id === which).text));
  const body = BODIES[which]();
  const accent = S.accent && S.variant === S.platform
    ? ` style="--accent-light:${S.accent.light};--accent-dark:${S.accent.dark}"`
    : "";
  if (win()) {
    return `<div class="win"${accent}><nav class="pane" role="tablist">${tabButtons()}</nav><main role="tabpanel"><h1>${name}</h1>${body}</main></div>`;
  }
  return `<div class="mac"${accent}>
    <header class="toolbar" data-tauri-drag-region>
      <div class="title">${name}</div>
      <div class="tabs" role="tablist" data-tauri-drag-region>${tabButtons()}</div>
    </header>
    <main role="tabpanel">${body}</main>
  </div>`;
}

function render() {
  if (!S) return;
  const app = document.getElementById("app");
  const focused = document.activeElement?.dataset?.id;
  rendering = true;
  // The window takes its content's height: each tab's on macOS, the
  // tallest tab's on Windows (its settings window keeps its size). Each tab
  // is drawn in turn to measure it, before the next paint: nothing shows.
  const drawnHeight = () => Math.ceil(app.firstElementChild.getBoundingClientRect().height);
  let tallest = 0;
  if (win()) {
    for (const x of TABS) {
      app.innerHTML = page(x.id);
      tallest = Math.max(tallest, drawnHeight());
    }
  }
  app.innerHTML = page(tab);
  measured = win() ? tallest : drawnHeight();
  if (focused) app.querySelector(`[data-id="${focused}"]`)?.focus({ preventScroll: true });
  rendering = false;
  pending = false;
  fit();
}

function fit() {
  if (!shown || measured === lastHeight) return;
  lastHeight = measured;
  ask("settings_resize");
}

function ask(command) {
  requested = measured + chrome;
  return invoke(command, { height: requested });
}

// The page gets less than asked when the window counts its title bar in
// the content (Tauri on macOS, titled window): ask again with the difference.
window.addEventListener("resize", () => {
  if (!requested) return;
  const kept = requested - window.innerHeight;
  if (kept !== chrome && kept >= 0 && kept <= 80) {
    chrome = kept;
    ask("settings_resize");
  }
});

/// Changes that arrive during a capture wait for its end, not to redraw
/// the field being typed into.
function redraw() {
  if (capture) pending = true;
  else render();
}

// --- Actions -----------------------------------------------------------------------

async function set(key, value) {
  S = await invoke("settings_set", { change: value === undefined ? { key } : { key, value } });
  render();
}

async function refreshPlayers() {
  try {
    P = await invoke("settings_players");
    if (tab === "players") redraw();
  } catch (e) {
    console.error("settings_players", e);
  }
}

async function refreshState() {
  S = await invoke("settings_state");
  redraw();
}

function showTab(id) {
  if (!TABS.some((x) => x.id === id)) return;
  if (capture) cancelCapture();
  confirmReset = false;
  launchError = null;
  tab = id;
  invoke("settings_tab", { tab: id });
  render();
  if (id === "players") refreshPlayers();
}

function startCapture(action) {
  if (capture?.action === action) return;
  capture = { action, ctrl: false, alt: false, shift: false, meta: false };
  delete errors[action];
  invoke("settings_capture", { active: true });
  render();
  document.querySelector(`[data-capture="${action}"]`)?.focus();
}

function cancelCapture() {
  if (!capture) return;
  capture = null;
  invoke("settings_capture", { active: false });
  render();
}

function showHeld() {
  const field = document.querySelector(`[data-capture="${capture.action}"]`);
  if (field) field.textContent = fieldText(capture.action, {}).text;
}

async function typed(event) {
  const action = capture.action;
  const captured = { code: event.code, ctrl: event.ctrlKey, alt: event.altKey, shift: event.shiftKey, meta: event.metaKey };
  capture = null;
  try {
    const result = await invoke("settings_set_shortcut", { action, captured });
    S = result.view;
    if (result.error) errors[action] = result.error;
    else delete errors[action];
  } catch (e) {
    console.error("settings_set_shortcut", e);
  }
  render();
  document.querySelector(`[data-capture="${action}"]`)?.focus();
}

async function onSwitch(id, element) {
  const on = element.getAttribute("aria-checked") !== "true";
  switch (id) {
    case "sonosEnabled":
      await set("sonosEnabled", on);
      if (P) P.sonos = { ...P.sonos, enabled: on, groups: on ? P.sonos.groups : [], searching: on };
      render();
      refreshPlayers();
      break;
    case "osdEnabled": return set("osdEnabled", on);
    case "mediaKeys": return set("mediaKeys", on);
    case "updateCheck": return set("updateCheck", on);
    case "osdShowPlayer": return set("osdShowPlayer", on);
    case "launchAtLogin":
      try {
        S = await invoke("settings_launch_at_login", { enabled: on });
        launchError = null;
      } catch (e) {
        launchError = String(e);
      }
      render();
      break;
  }
}

async function onButton(id) {
  switch (id) {
    case "allowAutomation": return invoke("settings_open", { what: "automation" });
    case "allowLocalNetwork": return invoke("settings_open", { what: "localNetwork" });
    case "allowMediaKeys": return invoke("settings_open", { what: "accessibility" });
    case "openLog": return invoke("settings_open", { what: "log" });
    case "rescan":
      if (P) P.sonos = { ...P.sonos, searching: true };
      render();
      return invoke("settings_rescan");
    case "defaultShortcuts":
      S = await invoke("settings_default_shortcuts");
      errors = {};
      return render();
    case "bubbleDefaults": return set("bubbleDefaults");
    case "reset": confirmReset = true; render(); return document.querySelector('[data-id="resetCancel"]')?.focus();
    case "resetCancel": confirmReset = false; return render();
    case "resetConfirm": return invoke("settings_reset_and_quit");
  }
}

// --- Events --------------------------------------------------------------------------

document.addEventListener("click", (event) => {
  const target = event.target.closest("button");
  if (!target || target.disabled) return;
  const d = target.dataset;
  if (d.tab) return showTab(d.tab);
  if (d.capture) return startCapture(d.capture);
  if (d.clear) {
    return invoke("settings_clear_shortcut", { action: d.clear }).then((view) => {
      S = view;
      delete errors[d.clear];
      render();
    });
  }
  if (d.switch) return onSwitch(d.switch, target);
  if (d.step) return set("volumeStep", S.volumeStep + Number(d.step));
  if (d.button) return onButton(d.button);
});

// A click outside the field ends the capture (the field's blur does too).
document.addEventListener("mousedown", (event) => {
  if (capture && !event.target.closest(`[data-capture="${capture.action}"]`)) cancelCapture();
});
document.addEventListener("focusout", (event) => {
  if (capture && !rendering && event.target.dataset?.capture === capture.action) cancelCapture();
});
window.addEventListener("blur", () => cancelCapture());

// The capture reads physical keys (`code`), before anything else gets them:
// the hidden Edit menu's ⌘W, the webview's own shortcuts.
window.addEventListener("keydown", (event) => {
  if (!capture) return;
  event.preventDefault();
  event.stopPropagation();
  if (event.repeat) return;
  capture.ctrl = event.ctrlKey;
  capture.alt = event.altKey;
  capture.shift = event.shiftKey;
  capture.meta = event.metaKey;
  if (MODIFIER_CODES.has(event.code) || !event.code) return showHeld();
  const bare = !(event.ctrlKey || event.altKey || event.shiftKey || event.metaKey);
  if (event.code === "Escape" && bare) return cancelCapture();
  typed(event);
}, true);
window.addEventListener("keyup", (event) => {
  if (!capture) return;
  event.preventDefault();
  capture.ctrl = event.ctrlKey;
  capture.alt = event.altKey;
  capture.shift = event.shiftKey;
  capture.meta = event.metaKey;
  showHeld();
}, true);

// Sliders: each notch replays the real bubble (A-1); the value is saved
// when the slider is let go.
document.addEventListener("input", (event) => {
  const input = event.target;
  if (!input.dataset.slider) return;
  const [min, max] = [Number(input.min), Number(input.max)];
  const value = Number(input.value);
  input.style.setProperty("--fill", `${((value - min) / (max - min)) * 100}%`);
  const text = input.dataset.slider === "osdWidth" ? widthText(value) : speedText(value);
  input.setAttribute("aria-valuetext", text);
  document.querySelector(`[data-value="${input.dataset.slider}"]`).textContent = text;
  const width = Number(document.querySelector('[data-slider="osdWidth"]').value);
  const speed = Number(document.querySelector('[data-slider="osdScrollSpeed"]').value);
  invoke("settings_preview", { width, speed });
});
document.addEventListener("change", (event) => {
  const input = event.target;
  if (input.dataset.slider) set(input.dataset.slider, Number(input.value));
});

document.addEventListener("contextmenu", (event) => {
  if (!event.target.closest(".selectable")) event.preventDefault();
});

window.addEventListener("focus", () => {
  refreshState();
  refreshPlayers();
});

// --- Start ---------------------------------------------------------------------------------

async function start() {
  const texts = await invoke("texts");
  T = texts.texts;
  document.documentElement.lang = texts.lang;
  document.title = t("SettingsTitle");
  [S, P] = await Promise.all([invoke("settings_state"), invoke("settings_players")]);
  if (TABS.some((x) => x.id === S.tab)) tab = S.tab;
  render();
  lastHeight = measured;
  shown = true;
  await ask("settings_show");

  await listen("sonos", (event) => {
    if (!P) return;
    P = { ...P, sonos: event.payload };
    if (tab === "players") redraw();
  });
  await listen("changed", () => refreshState());
  await listen("tab", (event) => showTab(event.payload));
  setInterval(() => {
    if (tab === "players" && !capture && document.hasFocus()) refreshPlayers();
  }, PLAYERS_POLL_MS);
}

start().catch((e) => console.error("settings", e));
