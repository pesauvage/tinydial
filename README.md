# Tinydial

Control your music from the keyboard on macOS and Windows: volume, play/pause, next and previous,
with global shortcuts, for the **Spotify app** on your Mac/Windows and your **Sonos speakers**.
A small bubble shows what happened.

**macOS only for now.** Windows 10/11 and an optional Spotify API mode are in progress.

<p align="center">
  <img src="docs/bubble.png" width="620" alt="Two bubbles: the volume at 45%, and the track “Les Nuits de juillet” by Camille Arden after Next">
</p>

Tinydial lives in the menu bar. Press your shortcut, and the volume of whatever is
playing goes up.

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
  <kbd>⌃</kbd><kbd>⌥</kbd><kbd>⌘</kbd> with the arrows and <kbd>Space</kbd>; change
  them in Settings: any combination, even a single key such as F13 (macOS refuses
  <kbd>⌥</kbd> or <kbd>⌥</kbd><kbd>⇧</kbd> as the only modifiers). Hold a volume key to
  keep going. Mute, shuffle and repeat have no shortcut by default: add yours in
  Settings.
- **Keyboard media keys** (optional, off by default): ⏯, ⏭, ⏮, Mute and Volume ±
  control the music when it plays away from your Mac, on a Sonos speaker or through
  Spotify Connect. When it plays on your Mac, or nothing plays, they work as usual. ⏯
  also resumes a speaker that Tinydial paused. Needs a permission: see
  [Permissions](#permissions).
- **The device that is playing**: the Spotify app, even when it plays on a speaker or a
  TV through Spotify Connect, and your Sonos speakers, with their group volume. Tinydial
  changes the player's own volume, never your Mac's.
- **No player to choose**: Tinydial controls what is playing, or else the last player
  you controlled, so Play resumes it. The menu shows which one.
- **Feedback**: a small bubble under the notch (can be disabled) shows the new volume or
  track, and the menu bar icon shows the volume.
- **The menu**: a volume slider, Mute, Shuffle and Repeat, with the player's current
  state, next to previous, play/pause and next.
- **Light**: about 20 MB of memory and no CPU when idle.
- **Free and private**: open source, no account, no tracking, nothing sent over the
  Internet, and no permission over your keyboard unless you turn on the media keys.

**Requirements**: a Mac with Apple silicon and macOS 26 or later, the Spotify desktop
app, and for Sonos, a Mac on the same network as the speakers.

## Install

1. Download the `.dmg` file from the
   [Releases page](https://github.com/pesauvage/tinydial/releases).
2. Open it and drag **Tinydial** to **Applications**. Tinydial must be in Applications
   to open at login.
3. Open Tinydial from Applications. Its icon, a small dial, appears in the menu bar; it
   has no Dock icon.

### First launch: “Open Anyway”

Tinydial is signed ad hoc: it is neither signed with an Apple Developer ID nor
notarized by Apple. So the first time you open it, macOS refuses and says it cannot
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

## Permissions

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

  **After each update**, macOS sees a new app (Tinydial is signed ad hoc) and the
  permission stops working, even though Tinydial still shows as turned on in the list.
  Settings and the menu say so. In the list, remove Tinydial with **−**, then add it
  again with **+**.

If you denied a permission, the menu says so with an orange warning line,
**Allow Tinydial to Control Spotify…**, **Allow Local Network Access…** or
**Allow Tinydial to Use the Media Keys…**, which opens the right page of System
Settings: **Privacy & Security → Automation** (turn on Spotify under Tinydial),
**Privacy & Security → Local Network** (turn on Tinydial) or
**Privacy & Security → Device Control and Data Access** (turn on Tinydial).

## Sonos

- Tinydial finds the speakers by itself, and controls each **group**: the menu shows
  its rooms, such as *Living Room + Kitchen (Sonos)*. The volume is the group's volume.
- It searches again when the Mac wakes up, when the network changes, and when a speaker
  stops responding. Settings → Players lists the speakers found, with **Search Again**.
- On a TV or line-in input, the volume works; Play/Pause, Next and Previous show
  *Action not available for this source*.
- Some networks block the search (guest Wi-Fi, VLANs, some mesh systems). Then quit
  Tinydial and give the speakers' IP addresses in
  `~/Library/Application Support/Tinydial/config.toml`:

  ```toml
  sonos_hosts = ["192.168.1.20", "192.168.1.21"]
  ```

## Uninstall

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
- No automatic updates: **Check for Updates** in the menu opens the Releases page.

## Build from source

You need a Mac with Apple silicon and macOS 26 or later, the Xcode Command Line Tools,
[Rust](https://rustup.rs) and [Node.js](https://nodejs.org) (the release builds use
Node.js 24).

```sh
git clone https://github.com/pesauvage/tinydial.git
cd tinydial
npm ci
npx tauri build
```

The app is in `src-tauri/target/release/bundle/macos/Tinydial.app`: move it to
Applications.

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
