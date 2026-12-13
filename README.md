# Tinydial

Control your music from the keyboard on macOS and Windows: volume, play/pause, next and previous,
with global shortcuts, for the **Spotify app** on your Mac/Windows and your **Sonos speakers**.
A small bubble shows what happened.

An optional Spotify API mode, for devices that the Spotify app on your computer
doesn't control (your phone, a Connect speaker), will come in a later version.

<p align="center">
  <img src="docs/bubble.png" width="620" alt="Two bubbles: the volume at 45%, and the track “Les Nuits de juillet” by Camille Arden after Next">
</p>

Tinydial lives in the menu bar on macOS and in the notification area on Windows. Press
your shortcut, and the volume of whatever is playing goes up.

Tinydial is not affiliated with, endorsed by or sponsored by Spotify or Sonos.

## Why

On Windows, I used Toastify to change Spotify's volume with a shortcut. But it only
changes the volume in the Windows volume mixer, so it can't control Spotify when it
plays on another device, like my Sonos speakers. And I couldn't find a light,
cross-platform app that does it.

I wanted a very simple app:

- change Spotify's volume with a shortcut of my choice;
- whatever device is playing: my PC or my Sonos setup;
- simple, efficient and light, using very few resources.

So I built Tinydial.

## Features

- **Your shortcuts**: volume up and down, play/pause, next and previous. By default
  <kbd>⌃</kbd><kbd>⌥</kbd><kbd>⌘</kbd> on macOS and
  <kbd>Ctrl</kbd><kbd>Alt</kbd><kbd>Shift</kbd> on Windows, with the arrows and
  <kbd>Space</kbd>; change them in Settings. On macOS, any combination works, even a
  single key such as F13 (macOS refuses <kbd>⌥</kbd> or <kbd>⌥</kbd><kbd>⇧</kbd> as the
  only modifiers). Hold a volume key to keep going. Mute, shuffle and repeat have no
  shortcut by default: add yours in Settings.
- **Keyboard media keys** (macOS, optional, off by default): ⏯, ⏭, ⏮, Mute and Volume ±
  control the music when it plays away from your Mac, on a Sonos speaker or through
  Spotify Connect. When it plays on your Mac, or nothing plays, they work as usual. ⏯
  also resumes a speaker that Tinydial paused. Needs a permission: see
  [Permissions](#permissions).
- **The device that is playing**: the Spotify app, even when it plays on a speaker or a
  TV through Spotify Connect, and your Sonos speakers, with their group volume. Tinydial
  changes the player's own volume, never your computer's.
- **No player to choose**: Tinydial controls what is playing, or else the last player
  you controlled, so Play resumes it. The menu shows which one.
- **Feedback**: a small bubble (under the notch on macOS, above the taskbar on Windows;
  can be disabled) shows the new volume or track, and the icon shows the volume.
- **The menu**: Mute, Shuffle and Repeat, with the player's current state, next to
  previous, play/pause and next; on macOS, a volume slider too.
- **Automatic updates**: once a day, Tinydial checks GitHub for a new version,
  downloads it and verifies its signature. Then the menu offers **Install Version … and
  Relaunch**: nothing is installed until you click it. **Check for Updates…** checks at
  once.
- **Light**: about 20 MB of memory on macOS and 10 MB on Windows, and no CPU when idle.
- **Free and private**: open source, no account, no tracking, and no permission over your
  keyboard unless you turn on the media keys. The only thing Tinydial sends over the
  Internet is a daily check for updates on GitHub, which sees your IP address and
  Tinydial's version; turn it off in Settings → General.

**Requirements**: a Mac with Apple silicon and macOS 26 or later, or a PC with
Windows 10 or 11 (64-bit); the Spotify desktop app; and for Sonos, a computer on the
same network as the speakers.

## Install on macOS

1. Download `Tinydial_x.y.z_aarch64.dmg` from the
   [latest release](https://github.com/pesauvage/tinydial/releases/latest).
2. Open it and drag **Tinydial** to **Applications**. Tinydial must be in Applications
   to open at login.
3. Open Tinydial from Applications. Its icon, a small dial, appears in the menu bar; it
   has no Dock icon.

### First launch: “Open Anyway”

Tinydial is signed with its own certificate, not with an Apple Developer ID, and it is
not notarized by Apple. So the first time you open it, macOS refuses and says it cannot
check the app. To open it anyway:

1. Open Tinydial, and close the warning with **Done** (not *Move to Trash*).
2. Go to **System Settings → Privacy & Security**. Near the bottom, a message says
   Tinydial was blocked: click **Open Anyway**, and confirm.

macOS remembers this choice: later launches open directly.

Alternatively, in the Terminal, remove the quarantine flag that macOS puts on
downloaded files:

```sh
xattr -dr com.apple.quarantine /Applications/Tinydial.app
```

## Install on Windows

1. Download `Tinydial_x.y.z_x64-setup.exe` from the
   [latest release](https://github.com/pesauvage/tinydial/releases/latest).
2. Open it. Tinydial isn't signed, so Windows warns about an unknown publisher (or
   SmartScreen says *Windows protected your PC*: click **More info**, then
   **Run anyway**). The installer asks for no administrator rights: it installs
   Tinydial for your account only, in `%LOCALAPPDATA%\Tinydial`, and adds WebView2
   (used by Settings) if Windows doesn't have it.
3. Tinydial starts. Its icon, a small dial, goes to the notification area; Windows often
   hides a new icon behind the **^** arrow: drag it onto the taskbar to keep it in view.

Tinydial updates itself (see *Features*). You can also run a newer installer by hand: it
closes Tinydial and keeps your settings.

## Permissions on macOS

macOS asks for each permission once, the first time Tinydial needs it. Tinydial's
explanation appears in each request.

- **Automation**, to control Spotify: asked the first time Tinydial talks to the
  Spotify app (at launch if Spotify is open). Its request says: *“Tinydial controls the
  Spotify app (volume, playback) with your keyboard shortcuts.”*
- **Local Network**, to find and control the Sonos speakers: asked at the first search
  for speakers, at launch. Its request says: *“Tinydial controls your Sonos speakers on
  the local network.”* If you don't use Sonos, turn off *Control Sonos speakers on the
  local network* in Settings → Players: Tinydial then doesn't search, and macOS doesn't
  ask.
- **Firewall**, only if the macOS firewall is on: macOS may ask whether Tinydial may
  accept incoming network connections. Allow it. The Sonos speakers answer Tinydial's
  search from their own address, and the firewall takes these answers for incoming
  connections. While the request is open, Tinydial finds no speaker; it searches again
  after 5, 15 and 60 seconds.
- **Device Control and Data Access** (called **Accessibility** before macOS 27), only
  if you turn on *Keyboard media keys* in Settings → Shortcuts. It lets Tinydial take
  the media keys before macOS does. Tinydial reads only these six keys, never anything
  else you type. Turning on the switch shows macOS's request and opens
  **Privacy & Security → Device Control and Data Access**: turn on Tinydial there, or
  add it with **+** if it isn't listed.

  Tinydial keeps this permission from one version to the next. A copy **built from
  source** is signed ad hoc, and macOS sees a new app at each build: the permission stops
  working, even though Tinydial still shows as turned on in the list. Settings and the
  menu say so. In the list, remove Tinydial with **−**, then add it again with **+**.

If you denied a permission, the menu says so with an orange warning line,
**Allow Spotify Control…**, **Allow Local Network…** or **Allow Media Keys…**,
which opens the right page of System
Settings: **Privacy & Security → Automation** (turn on Spotify under Tinydial),
**Privacy & Security → Local Network** (turn on Tinydial) or
**Privacy & Security → Device Control and Data Access** (turn on Tinydial).

## Permissions on Windows

Windows asks no permission to control the Spotify app: Tinydial uses Windows' media
controls and the volume mixer. For Sonos, Windows Defender Firewall may ask whether
Tinydial may communicate on your networks: allow it on private networks. The speakers
answer Tinydial's search from their own address; if the firewall blocks these answers,
Tinydial finds no speaker.

## Sonos

- Tinydial finds the speakers by itself, and controls each **group**: the menu shows
  its rooms, such as *Living Room + Kitchen (Sonos)*. The volume is the group's volume.
- It searches again when the Mac wakes up, when the network changes, and when a speaker
  stops responding. Settings → Players lists the speakers found, with **Search Again**.
- On a TV or line-in input, the volume works; Play/Pause, Next and Previous show
  *Action not available for this source*.
- Some networks block the search (guest Wi-Fi, VLANs, some mesh systems). Then quit
  Tinydial and give the speakers' IP addresses in its `config.toml`
  (`~/Library/Application Support/Tinydial/` on macOS, `%APPDATA%\Tinydial\` on
  Windows):

  ```toml
  sonos_hosts = ["192.168.1.20", "192.168.1.21"]
  ```

## Uninstall

On Windows: **Settings → Apps → Installed apps → Tinydial → Uninstall**. This also
removes its settings, its log and its login item.

On macOS:

1. Optional: in Settings → General, **Reset and quit** turns off **Open Tinydial at
   login**, deletes the settings and quits Tinydial. The log stays.
2. Quit Tinydial (menu → **Quit**), and move `Tinydial.app` from Applications to the
   Trash.
3. Delete its files:

   ```sh
   rm -rf ~/Library/Application\ Support/Tinydial \
          ~/Library/WebKit/io.github.pesauvage.tinydial \
          ~/Library/Caches/io.github.pesauvage.tinydial
   ```

4. If Tinydial is still in System Settings → General → Login Items, remove it.
5. If you turned on the media keys, remove Tinydial with **−** from System Settings →
   Privacy & Security → Device Control and Data Access (Accessibility before macOS 27).

## Known limitations

- No Spotify API mode yet: Tinydial controls Spotify through the Spotify app on your
  computer, which must be open. Music started from your phone on a device that this
  app doesn't control is out of reach.
- One player at a time, chosen by Tinydial; no way to pick one by hand.
- Not tested with a Spotify Free account.
- No like, no switching the Spotify device, no grouping of Sonos speakers.
- The Spotify app has no mute: Tinydial sets its volume to 0 and brings back the volume
  it had. Repeat is on or off: the Spotify app can't repeat a single track.
- When Spotify plays its own suggestions after the end of an album or a playlist
  (autoplay), it ignores shuffle and repeat: Tinydial still shows “Shuffle: on”, but
  nothing changes.
- A shortcut that another app or macOS already uses (such as <kbd>⌘</kbd><kbd>Space</kbd>)
  can't be recorded.
- Tinydial relies on the Spotify app's scripting interface and on the Sonos speakers'
  local interface (UPnP). Neither is guaranteed by its maker: an update of the Spotify
  app or of the Sonos firmware could break them.
- On Windows, Tinydial sees the Spotify app through Windows' media controls:
  - Spotify counts as open once it has played something since it started; until
    then, Tinydial says *Spotify isn't responding*.
  - Its volume is Spotify's volume in the Windows volume mixer, not the slider inside
    Spotify.
  - Shuffle can't be read or changed that way: the menu greys it out. Repeat works.

## Build from source

On macOS, you need a Mac with Apple silicon and macOS 26 or later and the Xcode
Command Line Tools; on Windows, the Microsoft C++ Build Tools. On both,
[Rust](https://rustup.rs) and [Node.js](https://nodejs.org) (the release builds use
Node.js 24).

```sh
git clone https://github.com/pesauvage/tinydial.git
cd tinydial
npm ci
npx tauri build
```

On macOS, the app is in `src-tauri/target/release/bundle/macos/Tinydial.app`: move it
to Applications. On Windows, the installer is in
`src-tauri/target/release/bundle/nsis/`.

To work on it: `cd src-tauri && cargo build && cargo test`, and `cargo run` to launch
it. The specification, in French, is in [`SPEC.md`](SPEC.md).

## License

Copyright (C) 2026 pesauvage

Tinydial is free software: you can redistribute it and/or modify it under the terms of
the GNU General Public License as published by the Free Software Foundation, either
version 3 of the License, or (at your option) any later version. It is distributed in
the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied
warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See [`LICENSE`](LICENSE)
for the full text.

Spotify and Sonos are trademarks of their respective owners.
