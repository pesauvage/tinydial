#!/usr/bin/env python3
"""Tinydial — spike : pilotage local de l'app Spotify sur macOS (AppleScript), stdlib.

Usage :
  python3 spike/spotify_mac.py state
  python3 spike/spotify_mac.py vol +5|-5
  python3 spike/spotify_mac.py playpause|next|prev|seek0
  python3 spike/spotify_mac.py extras              shuffle, repeat, starred (G1)
  python3 spike/spotify_mac.py shuffle|repeat true|false
  python3 spike/spotify_mac.py star                essaie d'écrire starred (lecture seule ?)

N'envoie rien si Spotify n'est pas lancé : `tell application "Spotify"` le lancerait.
La première commande déclenche la permission macOS « Automatisation ».
"""

import subprocess
import sys
import time

STATE = '''
tell application "Spotify"
  set out to (player state as string) & "|" & (sound volume as string)
  try
    set out to out & "|" & (player position as string)
    set t to current track
    set out to out & "|" & (name of t) & "|" & (artist of t) & "|" & ¬
      ((duration of t) as string) & "|" & (id of t)
  end try
  return out
end tell
'''

COMMANDS = {
    "playpause": 'tell application "Spotify" to playpause',
    "next": 'tell application "Spotify" to next track',
    "prev": 'tell application "Spotify" to previous track',
    "seek0": 'tell application "Spotify" to set player position to 0',
}


def osa(script):
    t0 = time.monotonic()
    r = subprocess.run(["osascript", "-e", script], capture_output=True, text=True)
    ms = (time.monotonic() - t0) * 1000
    return r.returncode, (r.stdout or r.stderr).strip(), ms


def running():
    _, out, _ = osa('application "Spotify" is running')
    return out == "true"


def num(text):
    return float(text.replace(",", "."))  # locale française : « 12,5 »


def state():
    code, out, ms = osa(STATE)
    if code:
        print(f"  Erreur ({ms:.0f} ms) : {out}")
        return None
    parts = out.split("|")
    print(f"  Lecture  : {parts[0]} · volume Spotify {parts[1]} % ({ms:.0f} ms)")
    if len(parts) >= 7:
        pos, dur = num(parts[2]), num(parts[5]) / 1000
        print(f"  Morceau  : {parts[3]} – {parts[4]} · {pos:.1f} s / {dur:.0f} s · {parts[6]}")
    return parts


def volume(delta):
    code, before, _ = osa('tell application "Spotify" to get sound volume')
    target = max(0, min(100, int(before) + delta))
    code, out, ms = osa(f'tell application "Spotify" to set sound volume to {target}')
    _, after, _ = osa('tell application "Spotify" to get sound volume')
    print(f"  set sound volume {before} → {target} : "
          f"{'OK' if code == 0 else out} en {ms:.0f} ms · relu : {after} %")


EXTRAS = {
    "shuffling": 'tell application "Spotify" to get shuffling',
    "repeating": 'tell application "Spotify" to get repeating',
    "shuffling enabled": 'tell application "Spotify" to get shuffling enabled',
    "repeating enabled": 'tell application "Spotify" to get repeating enabled',
    "starred": 'tell application "Spotify" to get starred of current track',
    "sound volume": 'tell application "Spotify" to get sound volume',
    "player state": 'tell application "Spotify" to get player state as string',
    "track": 'tell application "Spotify" to get (name of current track) & " · " & (id of current track)',
}


def extras():
    for name, script in EXTRAS.items():
        code, out, ms = osa(script)
        print(f"  {name:18} : {out if code == 0 else 'ERREUR ' + out} ({ms:.0f} ms)")


def set_flag(prop, value):
    _, before, _ = osa(f'tell application "Spotify" to get {prop}')
    code, out, ms = osa(f'tell application "Spotify" to set {prop} to {value}')
    time.sleep(0.3)
    _, after, _ = osa(f'tell application "Spotify" to get {prop}')
    print(f"  set {prop} {before} → {value} : {'OK' if code == 0 else out} en {ms:.0f} ms"
          f" · relu après 0,3 s : {after}")


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    if not running():
        sys.exit("  Spotify n'est pas lancé : rien n'est envoyé.")
    cmd = sys.argv[1]
    if cmd == "state":
        state()
    elif cmd == "vol":
        volume(int(sys.argv[2]))
    elif cmd == "extras":
        extras()
    elif cmd in ("shuffle", "repeat"):
        set_flag({"shuffle": "shuffling", "repeat": "repeating"}[cmd], sys.argv[2])
    elif cmd == "star":
        code, out, ms = osa('tell application "Spotify" to set starred of current track to true')
        print(f"  set starred : {'OK' if code == 0 else out} en {ms:.0f} ms")
    elif cmd in COMMANDS:
        code, out, ms = osa(COMMANDS[cmd])
        print(f"  {cmd} : {'OK' if code == 0 else out} en {ms:.0f} ms")
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
