#!/usr/bin/env python3
"""Tinydial — spike Sonos : pilotage local en UPnP/SOAP (port 1400), stdlib uniquement.

Usage :
  python3 spike/sonos.py discover            liste les Sonos du réseau local
  python3 spike/sonos.py state  [IP]         état, source, titre, volume, groupe
  python3 spike/sonos.py vol    [IP] +5|-5   volume relatif (mesure la latence)
  python3 spike/sonos.py gvol   [IP] +5|-5   volume relatif du groupe (coordinateur)
  python3 spike/sonos.py play|pause|next|prev [IP]
  python3 spike/sonos.py extras [IP]          mute (groupe, enceinte), mode de lecture,
                                              actions permises, source (G1)
  python3 spike/sonos.py gmute  [IP] 0|1      SetGroupMute (coordinateur)
  python3 spike/sonos.py playmode [IP] MODE   SetPlayMode : NORMAL, REPEAT_ALL, REPEAT_ONE,
                                              SHUFFLE_NOREPEAT, SHUFFLE, SHUFFLE_REPEAT_ONE

Sans IP, la première enceinte découverte est utilisée.
"""

import re
import socket
import sys
import time
import urllib.request
from html import unescape
from xml.etree import ElementTree as ET

PORT = 1400
SSDP = ("239.255.255.250", 1900)
SERVICES = {
    "AVTransport": "/MediaRenderer/AVTransport/Control",
    "RenderingControl": "/MediaRenderer/RenderingControl/Control",
    "GroupRenderingControl": "/MediaRenderer/GroupRenderingControl/Control",
    "ZoneGroupTopology": "/ZoneGroupTopology/Control",
}


def discover(timeout=3.0):
    msg = (
        "M-SEARCH * HTTP/1.1\r\n"
        f"HOST: {SSDP[0]}:{SSDP[1]}\r\n"
        'MAN: "ssdp:discover"\r\n'
        "MX: 1\r\n"
        "ST: urn:schemas-upnp-org:device:ZonePlayer:1\r\n\r\n"
    ).encode()
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
    sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 2)
    sock.settimeout(0.5)
    t0 = time.monotonic()
    for _ in range(3):
        sock.sendto(msg, SSDP)
    found = {}
    while time.monotonic() - t0 < timeout:
        try:
            data, (ip, _) = sock.recvfrom(4096)
        except socket.timeout:
            continue
        if ip not in found and b"Sonos" in data:
            found[ip] = (time.monotonic() - t0) * 1000
    sock.close()
    out = []
    for ip, ms in found.items():
        with urllib.request.urlopen(f"http://{ip}:{PORT}/xml/device_description.xml",
                                    timeout=3) as r:
            xml = r.read().decode(errors="replace")
        get = lambda tag: (re.search(f"<{tag}>(.*?)</{tag}>", xml) or [None, "?"])[1]
        out.append((ip, get("roomName"), get("modelName"), get("softwareVersion"), ms))
    return out


def soap(ip, service, action, args=None):
    """Renvoie (dict des valeurs de réponse, statut HTTP, durée ms)."""
    args = {"InstanceID": "0", **(args or {})} if service != "ZoneGroupTopology" \
        else dict(args or {})
    urn = f"urn:schemas-upnp-org:service:{service}:1"
    body = "".join(f"<{k}>{v}</{k}>" for k, v in args.items())
    envelope = (
        '<?xml version="1.0"?>'
        '<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" '
        's:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body>'
        f'<u:{action} xmlns:u="{urn}">{body}</u:{action}>'
        "</s:Body></s:Envelope>"
    ).encode()
    req = urllib.request.Request(
        f"http://{ip}:{PORT}{SERVICES[service]}", data=envelope, method="POST",
        headers={"Content-Type": 'text/xml; charset="utf-8"',
                 "SOAPACTION": f'"{urn}#{action}"'})
    t0 = time.monotonic()
    try:
        with urllib.request.urlopen(req, timeout=5) as r:
            status, raw = r.status, r.read()
    except urllib.error.HTTPError as e:
        status, raw = e.code, e.read()
    ms = (time.monotonic() - t0) * 1000
    values = {}
    try:
        root = ET.fromstring(raw)
        for el in root.iter():
            if el.tag.endswith(f"{action}Response"):
                values = {c.tag: c.text or "" for c in el}
            elif el.tag.endswith("errorCode"):
                values["errorCode"] = el.text
    except ET.ParseError:
        values["raw"] = raw[:200]
    return values, status, ms


def didl_title(meta):
    if not meta or meta == "NOT_IMPLEMENTED":
        return None
    meta = unescape(meta) if "&lt;" in meta else meta
    title = re.search(r"<dc:title>(.*?)</dc:title>", meta)
    artist = re.search(r"<dc:creator>(.*?)</dc:creator>", meta)
    return " – ".join(unescape(m[1]) for m in (title, artist) if m)


def source_of(uri):
    for prefix, name in [
        ("x-sonos-vli:", "Spotify Connect / AirPlay (lecture pilotée par une app)"),
        ("x-sonos-spotify:", "Spotify via l'app Sonos"),
        ("x-rincon-queue:", "File d'attente Sonos"),
        ("x-sonos-htastream:", "Entrée TV (HDMI)"),
        ("x-rincon:", "Membre d'un groupe (pilotage via le coordinateur)"),
        ("x-sonosapi-", "Service de streaming via l'app Sonos"),
    ]:
        if uri.startswith(prefix):
            return name
    return uri or "(aucune)"


def state(ip):
    t, st, ms = soap(ip, "AVTransport", "GetTransportInfo")
    print(f"  Transport  : {t.get('CurrentTransportState')} ({st}, {ms:.0f} ms)")
    m, _, _ = soap(ip, "AVTransport", "GetMediaInfo")
    uri = m.get("CurrentURI", "")
    print(f"  Source     : {source_of(uri)}")
    print(f"               URI = {uri[:110]}")
    p, _, _ = soap(ip, "AVTransport", "GetPositionInfo")
    print(f"  Morceau    : {didl_title(p.get('TrackMetaData'))} · "
          f"{p.get('RelTime')} / {p.get('TrackDuration')}")
    v, st, ms = soap(ip, "RenderingControl", "GetVolume", {"Channel": "Master"})
    print(f"  Volume     : {v.get('CurrentVolume')} % ({st}, {ms:.0f} ms)")
    g, _, _ = soap(ip, "ZoneGroupTopology", "GetZoneGroupState")
    zgs = unescape(g.get("ZoneGroupState", ""))
    for group in re.findall(r"<ZoneGroup (.*?)</ZoneGroup>", zgs, re.S):
        coord = re.search(r'Coordinator="([^"]+)"', group)[1]
        members = re.findall(r'<ZoneGroupMember [^>]*?Location="http://([\d.]+):'
                             r'[^>]*?ZoneName="([^"]+)"', group)
        names = ", ".join(f"{n} ({i})" for i, n in members)
        print(f"  Groupe     : coordinateur {coord} · {names}")


def volume(ip, delta):
    before, _, _ = soap(ip, "RenderingControl", "GetVolume", {"Channel": "Master"})
    r, st, ms = soap(ip, "RenderingControl", "SetRelativeVolume",
                     {"Channel": "Master", "Adjustment": str(delta)})
    after, _, _ = soap(ip, "RenderingControl", "GetVolume", {"Channel": "Master"})
    print(f"  SetRelativeVolume {delta:+d} : {st} en {ms:.0f} ms · "
          f"{before.get('CurrentVolume')} % → réponse {r.get('NewVolume')} % · "
          f"GetVolume juste après : {after.get('CurrentVolume')} %"
          + (f" · erreur UPnP {r['errorCode']}" if "errorCode" in r else ""))


def group_volume(ip, delta):
    """Volume du groupe (à envoyer au coordinateur), comme le curseur de l'app Sonos."""
    # Sans snapshot, Sonos répartit le changement selon un ancien instantané des
    # volumes relatifs et déséquilibre les enceintes (observé le 28/11/2026).
    soap(ip, "GroupRenderingControl", "SnapshotGroupVolume")
    before, _, _ = soap(ip, "GroupRenderingControl", "GetGroupVolume")
    r, st, ms = soap(ip, "GroupRenderingControl", "SetRelativeGroupVolume",
                     {"Adjustment": str(delta)})
    err = f" · erreur UPnP {r['errorCode']}" if "errorCode" in r else ""
    print(f"  SetRelativeGroupVolume {delta:+d} : {st} en {ms:.0f} ms · groupe "
          f"{before.get('CurrentVolume')} % → {r.get('NewVolume')} %{err}")


def transport(ip, action):
    name = {"play": "Play", "pause": "Pause", "next": "Next", "prev": "Previous"}[action]
    args = {"Speed": "1"} if name == "Play" else {}
    r, st, ms = soap(ip, "AVTransport", name, args)
    err = f" · erreur UPnP {r['errorCode']}" if "errorCode" in r else ""
    print(f"  {name} : {st} en {ms:.0f} ms{err}")


def err(r):
    return f" · erreur UPnP {r['errorCode']}" if "errorCode" in r else ""


def extras(ip):
    m, _, _ = soap(ip, "AVTransport", "GetMediaInfo")
    print(f"  Source       : {source_of(m.get('CurrentURI', ''))}")
    t, _, _ = soap(ip, "AVTransport", "GetTransportInfo")
    print(f"  Transport    : {t.get('CurrentTransportState')}")
    g, st, ms = soap(ip, "GroupRenderingControl", "GetGroupMute")
    print(f"  GetGroupMute : {g.get('CurrentMute')} ({st}, {ms:.0f} ms){err(g)}")
    v, st, ms = soap(ip, "RenderingControl", "GetMute", {"Channel": "Master"})
    print(f"  GetMute      : {v.get('CurrentMute')} (cette enceinte, {st}, {ms:.0f} ms){err(v)}")
    s, st, ms = soap(ip, "AVTransport", "GetTransportSettings")
    print(f"  PlayMode     : {s.get('PlayMode')} ({st}, {ms:.0f} ms){err(s)}")
    a, st, ms = soap(ip, "AVTransport", "GetCurrentTransportActions")
    print(f"  Actions      : {a.get('Actions')} ({st}, {ms:.0f} ms){err(a)}")


def group_mute(ip, mute):
    before, _, _ = soap(ip, "GroupRenderingControl", "GetGroupMute")
    r, st, ms = soap(ip, "GroupRenderingControl", "SetGroupMute", {"DesiredMute": mute})
    after, _, _ = soap(ip, "GroupRenderingControl", "GetGroupMute")
    print(f"  SetGroupMute {mute} : {st} en {ms:.0f} ms · {before.get('CurrentMute')} → "
          f"relu {after.get('CurrentMute')}{err(r)}")


def play_mode(ip, mode):
    before, _, _ = soap(ip, "AVTransport", "GetTransportSettings")
    r, st, ms = soap(ip, "AVTransport", "SetPlayMode", {"NewPlayMode": mode})
    after, _, _ = soap(ip, "AVTransport", "GetTransportSettings")
    print(f"  SetPlayMode {mode} : {st} en {ms:.0f} ms · {before.get('PlayMode')} → "
          f"relu {after.get('PlayMode')}{err(r)}")


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    cmd, rest = sys.argv[1], sys.argv[2:]
    if cmd == "discover":
        found = discover()
        if not found:
            print("Aucune Sonos trouvée (permission « Réseau local » refusée ?)")
        for ip, room, model, version, ms in found:
            print(f"  {ip} · {room} · {model} · logiciel {version} · "
                  f"réponse SSDP en {ms:.0f} ms")
        return
    ip = rest[0] if rest and re.match(r"\d+\.\d+\.\d+\.\d+$", rest[0]) else None
    if ip:
        rest = rest[1:]
    else:
        found = discover()
        if not found:
            sys.exit("Aucune Sonos trouvée.")
        ip = found[0][0]
        print(f"  (enceinte : {found[0][1]} · {ip})")
    if cmd == "state":
        state(ip)
    elif cmd == "vol":
        volume(ip, int(rest[0]))
    elif cmd == "gvol":
        group_volume(ip, int(rest[0]))
    elif cmd in ("play", "pause", "next", "prev"):
        transport(ip, cmd)
    elif cmd == "extras":
        extras(ip)
    elif cmd == "gmute":
        group_mute(ip, rest[0])
    elif cmd == "playmode":
        play_mode(ip, rest[0])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
