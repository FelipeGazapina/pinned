// Window state and real mouse and keyboard input for run.sh. The shots job compiles it on the
// runner with swiftc. Each command prints one line of JSON (or a short line) on stdout, and exits
// 1 with a message on stderr when it cannot do its job, so run.sh can read the failure.
//
//   ax state <pid>                                  alive, active, the AX windows and the on-screen windows of the pid
//   ax buttons <pid>                                the close, minimize and fullscreen buttons of the main window
//   ax click <pid> close|minimize|fullscreen        a real click at the centre of that button
//   ax dock <title> [peek]                          the Dock item (a minimised window's first, else the app's); clicked unless peek
//   ax key <keycode> [ctrl] [cmd] [opt] [shift]     a real key press
//   ax fn                                           a tap of fn alone
//   ax type <text>                                  typed text, one character at a time
//   ax move <x> <y>                                 the pointer
//   ax screen                                       the main display and its visible frame, in points
//   ax activate <pid>                               brings the app to the front
//   ax wait <pid> visible|hidden|minimized|fullscreen|windowed <seconds>

import ApplicationServices
import Cocoa

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

func arg(_ index: Int) -> String {
    guard index < CommandLine.arguments.count else { fail("missing argument \(index)") }
    return CommandLine.arguments[index]
}

func pidArgument(_ text: String) -> pid_t {
    guard let pid = Int32(text) else { fail("not a pid: \(text)") }
    return pid
}

func emit(_ value: Any) {
    let data = try! JSONSerialization.data(withJSONObject: value, options: [])
    print(String(decoding: data, as: UTF8.self))
}

func frame(_ rect: CGRect) -> [String: Double] {
    ["x": Double(rect.minX), "y": Double(rect.minY), "w": Double(rect.width), "h": Double(rect.height)]
}

// MARK: Accessibility

func attribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else { return nil }
    return value
}

func flag(_ element: AXUIElement, _ name: String) -> Bool {
    (attribute(element, name) as? Bool) ?? false
}

func pointOf(_ element: AXUIElement, _ name: String) -> CGPoint? {
    guard let raw = attribute(element, name), CFGetTypeID(raw) == AXValueGetTypeID() else { return nil }
    var point = CGPoint.zero
    return AXValueGetValue(raw as! AXValue, .cgPoint, &point) ? point : nil
}

func sizeOf(_ element: AXUIElement, _ name: String) -> CGSize? {
    guard let raw = attribute(element, name), CFGetTypeID(raw) == AXValueGetTypeID() else { return nil }
    var size = CGSize.zero
    return AXValueGetValue(raw as! AXValue, .cgSize, &size) ? size : nil
}

func rectOf(_ element: AXUIElement) -> CGRect? {
    guard let origin = pointOf(element, "AXPosition"), let size = sizeOf(element, "AXSize") else { return nil }
    return CGRect(origin: origin, size: size)
}

func axWindows(_ pid: pid_t) -> [AXUIElement] {
    (attribute(AXUIElementCreateApplication(pid), "AXWindows") as? [AXUIElement]) ?? []
}

func mainWindow(_ pid: pid_t) -> AXUIElement? {
    let windows = axWindows(pid)
    return windows.first(where: { flag($0, "AXMain") }) ?? windows.first
}

func buttonName(_ kind: String) -> String? {
    switch kind {
    case "close": return "AXCloseButton"
    case "minimize": return "AXMinimizeButton"
    case "fullscreen": return "AXFullScreenButton"
    default: return nil
    }
}

func buttonRect(_ window: AXUIElement, _ name: String) -> CGRect? {
    guard let raw = attribute(window, name), CFGetTypeID(raw) == AXUIElementGetTypeID() else { return nil }
    return rectOf(raw as! AXUIElement)
}

// MARK: Windows and processes

func onScreenWindows(_ pid: pid_t) -> [[String: Any]] {
    let all = (CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]) ?? []
    return all.filter { ($0["kCGWindowOwnerPID"] as? NSNumber)?.int32Value == pid }
}

// A process that exited but was not reaped yet still answers kill(pid, 0), so ask sysctl for its state.
func isAlive(_ pid: pid_t) -> Bool {
    var info = kinfo_proc()
    var size = MemoryLayout<kinfo_proc>.stride
    var name: [Int32] = [1, 14, 1, pid] // CTL_KERN, KERN_PROC, KERN_PROC_PID
    guard sysctl(&name, UInt32(name.count), &info, &size, nil, 0) == 0, size > 0 else { return false }
    return info.kp_proc.p_stat != 5 // SZOMB
}

func state(_ pid: pid_t) -> [String: Any] {
    var windows: [[String: Any]] = []
    for window in axWindows(pid) {
        var item: [String: Any] = [
            "title": (attribute(window, "AXTitle") as? String) ?? "",
            "minimized": flag(window, "AXMinimized"),
            "fullscreen": flag(window, "AXFullScreen"),
        ]
        if let origin = pointOf(window, "AXPosition") {
            item["x"] = Double(origin.x)
            item["y"] = Double(origin.y)
        }
        if let size = sizeOf(window, "AXSize") {
            item["w"] = Double(size.width)
            item["h"] = Double(size.height)
        }
        windows.append(item)
    }
    var onScreen: [[String: Any]] = []
    for window in onScreenWindows(pid) {
        var item: [String: Any] = [
            "layer": (window["kCGWindowLayer"] as? NSNumber)?.intValue ?? -1,
            "name": (window["kCGWindowName"] as? String) ?? "",
        ]
        if let bounds = window["kCGWindowBounds"] as? [String: Any],
           let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary) {
            for (key, value) in frame(rect) {
                item[key] = value
            }
        }
        onScreen.append(item)
    }
    return [
        "alive": isAlive(pid),
        "active": NSRunningApplication(processIdentifier: pid)?.isActive ?? false,
        "frontmost": NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
        "ax": windows,
        "cg": onScreen,
    ]
}

func holds(_ condition: String, _ pid: pid_t) -> Bool {
    guard isAlive(pid) else { return false }
    let windows = axWindows(pid)
    let shown = !onScreenWindows(pid).isEmpty
    let fullscreen = windows.contains(where: { flag($0, "AXFullScreen") })
    let minimized = windows.contains(where: { flag($0, "AXMinimized") })
    switch condition {
    case "visible": return shown
    case "hidden": return !shown
    case "minimized": return minimized && !shown
    case "fullscreen": return fullscreen
    case "windowed": return shown && !fullscreen
    default: fail("unknown condition \(condition)")
    }
}

// The Dock's AX tree: the Dock application, its list, then one AXDockItem per icon.
func dockItem(_ title: String) -> (element: AXUIElement, subrole: String)? {
    guard let dock = NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.dock").first else { return nil }
    var found: [(element: AXUIElement, subrole: String)] = []
    func walk(_ element: AXUIElement, _ depth: Int) {
        if (attribute(element, "AXRole") as? String) == "AXDockItem", (attribute(element, "AXTitle") as? String) == title {
            found.append((element: element, subrole: (attribute(element, "AXSubrole") as? String) ?? ""))
        }
        guard depth < 4 else { return }
        for child in (attribute(element, "AXChildren") as? [AXUIElement]) ?? [] {
            walk(child, depth + 1)
        }
    }
    walk(AXUIElementCreateApplication(dock.processIdentifier), 0)
    // A minimised window comes back from its own Dock item; otherwise the app's item brings it back.
    return found.first(where: { $0.subrole == "AXMinimizedWindowDockItem" })
        ?? found.first(where: { $0.subrole == "AXApplicationDockItem" })
}

// MARK: Real input events

func post(_ kind: CGEventType, _ point: CGPoint) {
    CGEvent(mouseEventSource: CGEventSource(stateID: .hidSystemState), mouseType: kind, mouseCursorPosition: point, mouseButton: .left)?.post(tap: .cghidEventTap)
}

func click(at point: CGPoint) {
    post(.mouseMoved, point)
    usleep(150_000)
    post(.leftMouseDown, point)
    usleep(80_000)
    post(.leftMouseUp, point)
    usleep(100_000)
}

func tapKey(_ code: CGKeyCode, _ flags: CGEventFlags) {
    let source = CGEventSource(stateID: .hidSystemState)
    for keyDown in [true, false] {
        let event = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: keyDown)
        event?.flags = flags
        event?.post(tap: .cghidEventTap)
        usleep(60_000)
    }
}

// fn alone: a flagsChanged event for key code 63 with the fn flag, then without it, 0.15 s apart.
func tapFn() {
    let source = CGEventSource(stateID: .hidSystemState)
    for flags in [CGEventFlags.maskSecondaryFn, CGEventFlags([])] {
        if let event = CGEvent(source: source) {
            event.type = .flagsChanged
            event.setIntegerValueField(.keyboardEventKeycode, value: 63)
            event.flags = flags
            event.post(tap: .cghidEventTap)
        }
        usleep(150_000)
    }
}

func typeText(_ text: String) {
    let source = CGEventSource(stateID: .hidSystemState)
    for unit in text.utf16 {
        var character = unit
        for keyDown in [true, false] {
            let event = CGEvent(keyboardEventSource: source, virtualKey: 0, keyDown: keyDown)
            event?.keyboardSetUnicodeString(stringLength: 1, unicodeString: &character)
            event?.post(tap: .cghidEventTap)
            usleep(20_000)
        }
        usleep(40_000)
    }
}

// MARK: Commands

let commandName = arg(1)
switch commandName {
case "state":
    emit(state(pidArgument(arg(2))))
case "buttons":
    guard let window = mainWindow(pidArgument(arg(2))) else {
        emit(["window": false])
        exit(0)
    }
    var out: [String: Any] = [:]
    for kind in ["close", "minimize", "fullscreen"] {
        if let rect = buttonRect(window, buttonName(kind)!) {
            out[kind] = frame(rect)
        } else {
            out[kind] = NSNull()
        }
    }
    emit(out)
case "click":
    let pid = pidArgument(arg(2))
    guard let name = buttonName(arg(3)) else { fail("usage: ax click <pid> close|minimize|fullscreen") }
    guard let window = mainWindow(pid) else { fail("no window for pid \(pid)") }
    guard let rect = buttonRect(window, name) else { fail("the main window has no \(arg(3)) button") }
    emit(["button": arg(3), "frame": frame(rect)])
    click(at: CGPoint(x: rect.midX, y: rect.midY))
case "dock":
    guard let item = dockItem(arg(2)) else { fail("no Dock item named \(arg(2))") }
    guard let rect = rectOf(item.element) else { fail("the Dock item \(arg(2)) has no position") }
    emit(["title": arg(2), "subrole": item.subrole, "frame": frame(rect)])
    if CommandLine.arguments.count < 4 || CommandLine.arguments[3] != "peek" {
        click(at: CGPoint(x: rect.midX, y: rect.midY))
    }
case "key":
    guard let code = UInt16(arg(2)) else { fail("usage: ax key <keycode> [ctrl] [cmd] [opt] [shift]") }
    var flags: CGEventFlags = []
    for word in CommandLine.arguments.dropFirst(3) {
        switch word {
        case "ctrl": flags.insert(.maskControl)
        case "cmd": flags.insert(.maskCommand)
        case "opt": flags.insert(.maskAlternate)
        case "shift": flags.insert(.maskShift)
        default: fail("unknown modifier \(word)")
        }
    }
    tapKey(code, flags)
case "fn":
    tapFn()
case "type":
    typeText(arg(2))
case "move":
    guard let x = Double(arg(2)), let y = Double(arg(3)) else { fail("usage: ax move <x> <y>") }
    post(.mouseMoved, CGPoint(x: x, y: y))
    usleep(300_000)
case "screen":
    guard let visible = NSScreen.main?.visibleFrame else { fail("no main screen") }
    emit(["display": frame(CGDisplayBounds(CGMainDisplayID())), "visible": frame(visible)])
case "activate":
    guard let app = NSRunningApplication(processIdentifier: pidArgument(arg(2))) else { fail("no app for that pid") }
    app.activate(options: [.activateIgnoringOtherApps])
case "wait":
    let pid = pidArgument(arg(2))
    let condition = arg(3)
    guard let seconds = Double(arg(4)) else { fail("usage: ax wait <pid> <condition> <seconds>") }
    let deadline = Date().addingTimeInterval(seconds)
    while !holds(condition, pid) {
        if Date() >= deadline { fail("timeout after \(Int(seconds)) s: \(condition) not reached") }
        Thread.sleep(forTimeInterval: 0.25)
    }
    print("ok \(condition)")
default:
    fail("unknown command \(commandName)")
}
