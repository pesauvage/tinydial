// Tinydial — spike G2: media keys of the keyboard on macOS.
//
// Built into a small app bundle by spike/media_keys.sh, and launched with
// `open`, so that macOS (TCC) sees it as its own app, not as the terminal.
//
// Usage (arguments after `open … --args`):
//   probe            permissions (preflight only) and the Core Audio processes
//   listen  SECONDS  listen-only event tap + NSEvent global monitor + hot keys
//   active  SECONDS [hid]  active event tap that swallows the media keys
//   pass    SECONDS [hid]  active event tap that lets them through, logs them
//                          (hid: at the HID level instead of the session)
//   dual    SECONDS        HID tap that logs and lets through, then a session
//                          tap that logs and swallows
//   ask-listen       CGRequestListenEventAccess (Input Monitoring prompt)
//   ask-ax           AXIsProcessTrustedWithOptions(prompt) (Accessibility)
//   audio   SECONDS  Core Audio processes that output sound, every second
//
// Logs only the media keys (NX_SYSDEFINED) and the function keys F1–F12,
// never the other keys.

import AppKit
import ApplicationServices
import Carbon
import CoreAudio
import CoreGraphics

// Next to the app bundle: `open` passes no environment.
let logURL = Bundle.main.bundleURL.deletingLastPathComponent().appendingPathComponent("keyspike.log")

let start = Date()
func log(_ text: String) {
    let line = String(format: "%7.3f ", Date().timeIntervalSince(start)) + text + "\n"
    if let handle = try? FileHandle(forWritingTo: logURL) {
        handle.seekToEndOfFile()
        handle.write(line.data(using: .utf8)!)
        try? handle.close()
    } else {
        try? line.data(using: .utf8)!.write(to: logURL)
    }
}

let keyNames: [Int: String] = [
    0: "SOUND_UP", 1: "SOUND_DOWN", 2: "BRIGHTNESS_UP", 3: "BRIGHTNESS_DOWN",
    7: "MUTE", 16: "PLAY", 17: "NEXT", 18: "PREVIOUS", 19: "FAST", 20: "REWIND",
    21: "ILLUMINATION_UP", 22: "ILLUMINATION_DOWN",
]

func describe(_ event: NSEvent) -> String? {
    guard event.type == .systemDefined, event.subtype.rawValue == 8 else { return nil }
    let data1 = event.data1
    let code = (data1 & 0xFFFF_0000) >> 16
    let flags = data1 & 0xFFFF
    let state = (flags & 0xFF00) >> 8
    let isRepeat = flags & 0x1
    let name = keyNames[code] ?? "code \(code)"
    let down = state == 0xA ? "down" : (state == 0xB ? "up" : "state \(state)")
    return "\(name) \(down) repeat=\(isRepeat) mods=0x\(String(event.modifierFlags.rawValue, radix: 16))"
}

func permissions() {
    log("preflight listen (Input Monitoring) = \(CGPreflightListenEventAccess())")
    log("preflight post (Accessibility) = \(CGPreflightPostEventAccess())")
    log("AXIsProcessTrusted = \(AXIsProcessTrusted())")
}

// MARK: Core Audio processes (macOS 14.2+)

func audioProcesses() -> [(pid: Int32, bundle: String, output: Bool)] {
    var addr = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyProcessObjectList,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain)
    var size: UInt32 = 0
    var status = AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size)
    guard status == noErr else { log("process list size: \(status)"); return [] }
    var ids = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
    status = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &ids)
    guard status == noErr else { log("process list: \(status)"); return [] }
    var result: [(Int32, String, Bool)] = []
    for id in ids {
        var pid: Int32 = 0
        var pidSize = UInt32(MemoryLayout<Int32>.size)
        var pidAddr = AudioObjectPropertyAddress(
            mSelector: kAudioProcessPropertyPID, mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
        AudioObjectGetPropertyData(id, &pidAddr, 0, nil, &pidSize, &pid)
        var bundle: Unmanaged<CFString>?
        var bundleSize = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        var bundleAddr = AudioObjectPropertyAddress(
            mSelector: kAudioProcessPropertyBundleID, mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
        AudioObjectGetPropertyData(id, &bundleAddr, 0, nil, &bundleSize, &bundle)
        var running: UInt32 = 0
        var runningSize = UInt32(MemoryLayout<UInt32>.size)
        var runningAddr = AudioObjectPropertyAddress(
            mSelector: kAudioProcessPropertyIsRunningOutput, mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
        AudioObjectGetPropertyData(id, &runningAddr, 0, nil, &runningSize, &running)
        result.append((pid, (bundle?.takeRetainedValue() as String?) ?? "?", running != 0))
    }
    return result
}

func logAudio(onlySpotify: Bool) {
    let procs = audioProcesses()
    let shown = procs.filter { !onlySpotify || $0.bundle.contains("spotify") || $0.output }
    log("audio processes: \(procs.count); " + shown.map { "\($0.bundle)[\($0.pid)] output=\($0.output)" }.joined(separator: ", "))
}

// MARK: Event taps

// Function keys only (F1–F12 and the volume key codes), never typing keys.
let functionKeys: [Int64: String] = [
    0x7A: "F1", 0x78: "F2", 0x63: "F3", 0x76: "F4", 0x60: "F5", 0x61: "F6",
    0x62: "F7", 0x64: "F8", 0x65: "F9", 0x6D: "F10", 0x67: "F11", 0x6F: "F12",
    0x48: "kVK_VolumeUp", 0x49: "kVK_VolumeDown", 0x4A: "kVK_Mute",
]

// Two taps at most: userInfo 0 is the session tap, 1 the HID tap.
var taps: [CFMachPort?] = [nil, nil]
var swallowAt: [Bool] = [false, false]
let tapNames = ["session", "hid"]

let callback: CGEventTapCallBack = { _, type, event, userInfo in
    let index = Int(bitPattern: userInfo)
    let name = tapNames[index]
    if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
        log("\(name): tap disabled (\(type.rawValue)), enabling again")
        if let tap = taps[index] { CGEvent.tapEnable(tap: tap, enable: true) }
        return Unmanaged.passUnretained(event)
    }
    let sourcePid = event.getIntegerValueField(.eventSourceUnixProcessID)
    let sourceState = event.getIntegerValueField(.eventSourceStateID)
    if type == .keyDown || type == .keyUp {
        let code = event.getIntegerValueField(.keyboardEventKeycode)
        if let key = functionKeys[code] {
            log("\(name): key \(type == .keyDown ? "down" : "up") \(key) source pid \(sourcePid) state \(sourceState)")
        }
        return Unmanaged.passUnretained(event)
    }
    guard type.rawValue == 14, let ns = NSEvent(cgEvent: event) else {
        return Unmanaged.passUnretained(event)
    }
    guard let text = describe(ns) else {
        log("\(name): system-defined subtype \(ns.subtype.rawValue) data1 0x\(String(ns.data1, radix: 16)) source pid \(sourcePid)")
        return Unmanaged.passUnretained(event)
    }
    let swallow = swallowAt[index]
    log("\(name): \(text) source pid \(sourcePid) state \(sourceState)\(swallow ? " (swallowed)" : "")")
    return swallow ? nil : Unmanaged.passUnretained(event)
}

func makeTap(_ options: CGEventTapOptions, hid: Bool, swallow: Bool) {
    let index = hid ? 1 : 0
    swallowAt[index] = swallow
    // NX_SYSDEFINED, plus key down and up for the function keys.
    let mask = CGEventMask(1 << 14) | CGEventMask(1 << 10) | CGEventMask(1 << 11)
    let tap = CGEvent.tapCreate(
        tap: hid ? .cghidEventTap : .cgSessionEventTap, place: .headInsertEventTap, options: options,
        eventsOfInterest: mask, callback: callback, userInfo: UnsafeMutableRawPointer(bitPattern: index))
    log("tapCreate(\(options == .listenOnly ? "listenOnly" : "default"), \(tapNames[index]), swallow \(swallow)) = \(tap == nil ? "nil" : "ok")")
    taps[index] = tap
    if let tap {
        let source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0)
        CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
        CGEvent.tapEnable(tap: tap, enable: true)
    }
}

/// Safety: an active tap left running after Accessibility is revoked can
/// freeze the system's input (Apple forums 844416). Drop the taps as soon as
/// the permission goes, on the system's notification and every second.
func guardPermission() {
    let drop = { (why: String) in
        guard AXIsProcessTrusted() == false, taps.contains(where: { $0 != nil }) else { return }
        for case let tap? in taps { CGEvent.tapEnable(tap: tap, enable: false); CFMachPortInvalidate(tap) }
        taps = [nil, nil]
        log("permission gone (\(why)): taps removed")
    }
    DistributedNotificationCenter.default().addObserver(
        forName: NSNotification.Name("com.apple.accessibility.api"), object: nil, queue: .main
    ) { _ in
        log("notification com.apple.accessibility.api, trusted = \(AXIsProcessTrusted())")
        drop("notification")
    }
    Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in drop("timer") }
}

// MARK: Hot keys on the volume key codes (kVK_VolumeUp 0x48, kVK_VolumeDown 0x49, kVK_Mute 0x4A)

func registerVolumeHotKeys() {
    var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
    InstallEventHandler(GetApplicationEventTarget(), { _, event, _ in
        var id = EventHotKeyID()
        GetEventParameter(event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID),
                          nil, MemoryLayout<EventHotKeyID>.size, nil, &id)
        log("hot key fired: id \(id.id)")
        return noErr
    }, 1, &spec, nil, nil)
    for (index, code) in [0x48, 0x49, 0x4A].enumerated() {
        var ref: EventHotKeyRef?
        let status = RegisterEventHotKey(UInt32(code), 0, EventHotKeyID(signature: 0x4B53_5059, id: UInt32(index)),
                                         GetApplicationEventTarget(), 0, &ref)
        log("RegisterEventHotKey(0x\(String(code, radix: 16))) = \(status)")
    }
}

// MARK: Main

let args = Array(CommandLine.arguments.dropFirst())
let mode = args.first ?? "probe"
let seconds = args.count > 1 ? Double(args[1]) ?? 30 : 30
let atHid = args.count > 2 && args[2] == "hid"
log("--- mode \(mode), \(seconds) s, pid \(getpid()), bundle \(Bundle.main.bundleIdentifier ?? "none")")
permissions()

let app = NSApplication.shared
app.setActivationPolicy(.accessory)

func quit(after: Double) {
    DispatchQueue.main.asyncAfter(deadline: .now() + after) {
        log("done")
        permissions()
        exit(0)
    }
}

switch mode {
case "probe":
    logAudio(onlySpotify: false)
    exit(0)
case "listen":
    makeTap(.listenOnly, hid: atHid, swallow: false)
    let monitor = NSEvent.addGlobalMonitorForEvents(matching: .systemDefined) { event in
        if let text = describe(event) { log("global monitor: \(text)") }
    }
    log("global monitor = \(monitor == nil ? "nil" : "ok")")
    registerVolumeHotKeys()
    quit(after: seconds)
case "active":
    guardPermission()
    makeTap(.defaultTap, hid: atHid, swallow: true)
    quit(after: seconds)
case "pass":
    guardPermission()
    makeTap(.defaultTap, hid: atHid, swallow: false)
    quit(after: seconds)
case "dual":
    // The HID tap sees the keys first and lets them through; the session
    // tap swallows them, so nothing reaches the system if it sees them.
    guardPermission()
    makeTap(.defaultTap, hid: true, swallow: false)
    makeTap(.defaultTap, hid: false, swallow: true)
    quit(after: seconds)
case "ask-listen":
    log("CGRequestListenEventAccess = \(CGRequestListenEventAccess())")
    quit(after: seconds)
case "ask-ax":
    let options = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
    log("AXIsProcessTrustedWithOptions(prompt) = \(AXIsProcessTrustedWithOptions(options))")
    quit(after: seconds)
case "audio":
    var left = Int(seconds)
    Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in
        logAudio(onlySpotify: true)
        left -= 1
        if left <= 0 { exit(0) }
    }
default:
    log("unknown mode")
    exit(1)
}
app.run()
