// Window state and real mouse and keyboard input for run.sh. The shots job compiles it on the
// runner with swiftc. Each command prints JSON lines (or a short line) on stdout, and exits 1 with a
// message on stderr when it cannot do its job, so run.sh can read the failure. An input command
// prints the modifiers that were down before and after it. It still sends its events when one was,
// and then exits 3.
//
//   ax state <pid>                                  alive, active, the AX windows and the on-screen windows of the pid
//   ax trace <pid> <seconds>                        the state every half second, one line each, with the time
//   ax windows <pid>                                every window of the pid, on screen or not
//   ax buttons <pid>                                the close, minimize and fullscreen buttons of the main window
//   ax web <pid>                                    what the page in the window holds: web areas, elements, first texts
//   ax web-click <pid> <role> <name>                a real click at the centre of an element of the page
//   ax focused <pid>                                the element that has the keyboard
//   ax click <pid> close|minimize|fullscreen        a real click at the centre of that button
//   ax click-at <x> <y>                             a real click at a point
//   ax drag <x1> <y1> <x2> <y2>                     a real drag with the left button
//   ax dock <title> [peek]                          the Dock item (a minimised window's first, else the app's); clicked unless peek
//   ax key <keycode> [ctrl] [cmd] [opt] [shift]     a real key press, its modifiers pressed and released as keys
//   ax fn                                           a tap of fn alone
//   ax type <text> [cmd]                            typed lower-case text, one key at a time; cmd holds Cmd all along
//   ax clear                                        releases every modifier that is down
//   ax move <x> <y>                                 the pointer
//   ax screen                                       the main display and its visible frame, in points
//   ax image <png>                                  how many colours the image has and how much of it is painted
//   ax activate <pid>                               brings the app to the front
//   ax wait <pid> visible|hidden|minimized|fullscreen|windowed <seconds>
//   ax twin <w> <h> <w2> <h2> plain|tao             a plain AppKit window with none of pinned in it: born w x h, set
//                                                   by code to w2 x h2, put in full screen and taken out. With tao, it
//                                                   then does what tao 0.37.1 does in windowDidExitFullScreen.

import ApplicationServices
import Cocoa

func fail(_ message: String, _ code: Int32 = 1) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(code)
}

func arg(_ index: Int) -> String {
    guard index < CommandLine.arguments.count else { fail("missing argument \(index)") }
    return CommandLine.arguments[index]
}

func pidArgument(_ text: String) -> pid_t {
    guard let pid = Int32(text) else { fail("not a pid: \(text)") }
    return pid
}

func number(_ index: Int) -> Double {
    guard let value = Double(arg(index)) else { fail("not a number: \(arg(index))") }
    return value
}

func emit(_ value: Any) {
    let data = try! JSONSerialization.data(withJSONObject: value, options: [.sortedKeys, .withoutEscapingSlashes])
    print(String(decoding: data, as: UTF8.self))
    fflush(stdout)
}

func frame(_ rect: CGRect) -> [String: Double] {
    ["x": Double(rect.minX), "y": Double(rect.minY), "w": Double(rect.width), "h": Double(rect.height)]
}

func timeOfDay() -> String {
    let format = DateFormatter()
    format.locale = Locale(identifier: "en_US_POSIX")
    format.timeZone = TimeZone(identifier: "UTC")
    format.dateFormat = "HH:mm:ss.SSS"
    return format.string(from: Date())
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

func text(_ element: AXUIElement, _ name: String) -> String {
    (attribute(element, name) as? String) ?? ""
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

// Every element under the windows of the pid, parents first, until visit returns false.
func walkPage(_ pid: pid_t, _ visit: (AXUIElement, String) -> Bool) {
    var queue = axWindows(pid)
    var seen = 0
    while !queue.isEmpty, seen < 6000 {
        let element = queue.removeFirst()
        seen += 1
        if !visit(element, text(element, "AXRole")) { return }
        queue.append(contentsOf: (attribute(element, "AXChildren") as? [AXUIElement]) ?? [])
    }
}

func pageElement(_ pid: pid_t, _ role: String, _ name: String) -> AXUIElement? {
    var found: AXUIElement?
    walkPage(pid) { element, its in
        if its == role, text(element, "AXTitle") == name || text(element, "AXDescription") == name {
            found = element
        }
        return found == nil
    }
    return found
}

// MARK: Windows and processes

func windowList(_ pid: pid_t, _ options: CGWindowListOption) -> [[String: Any]] {
    let all = (CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]]) ?? []
    return all.filter { ($0["kCGWindowOwnerPID"] as? NSNumber)?.int32Value == pid }
}

func onScreenWindows(_ pid: pid_t) -> [[String: Any]] {
    windowList(pid, [.optionOnScreenOnly, .excludeDesktopElements])
}

func facts(_ window: [String: Any]) -> [String: Any] {
    var item: [String: Any] = [
        "id": (window["kCGWindowNumber"] as? NSNumber)?.intValue ?? -1,
        "layer": (window["kCGWindowLayer"] as? NSNumber)?.intValue ?? -1,
        "alpha": (window["kCGWindowAlpha"] as? NSNumber)?.doubleValue ?? -1,
        "name": (window["kCGWindowName"] as? String) ?? "",
    ]
    if let bounds = window["kCGWindowBounds"] as? [String: Any],
       let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary) {
        item.merge(frame(rect)) { _, new in new }
    }
    return item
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
            "title": text(window, "AXTitle"),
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
    return [
        "alive": isAlive(pid),
        "active": NSRunningApplication(processIdentifier: pid)?.isActive ?? false,
        "frontmost": NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
        "ax": windows,
        "cg": onScreenWindows(pid).map(facts),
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
        if text(element, "AXRole") == "AXDockItem", text(element, "AXTitle") == title {
            found.append((element: element, subrole: text(element, "AXSubrole")))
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

let source = CGEventSource(stateID: .hidSystemState)

let modifierKeys: [(name: String, flag: CGEventFlags, code: CGKeyCode)] = [
    ("ctrl", .maskControl, 59), ("cmd", .maskCommand, 55), ("opt", .maskAlternate, 58),
    ("shift", .maskShift, 56), ("fn", .maskSecondaryFn, 63),
]

func heldModifiers() -> [String] {
    let flags = CGEventSource.flagsState(.hidSystemState).union(CGEventSource.flagsState(.combinedSessionState))
    return modifierKeys.filter { flags.contains($0.flag) }.map { $0.name }
}

// A modifier key going down or up: flagsChanged, with the modifiers that are down after it.
func postModifier(_ code: CGKeyCode, down: Bool, _ after: CGEventFlags) {
    let event = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: down)
    event?.type = .flagsChanged
    event?.flags = after
    event?.post(tap: .cghidEventTap)
    usleep(40_000)
}

func releaseModifiers() {
    for _ in 0..<10 {
        usleep(50_000)
        let held = heldModifiers()
        if held.isEmpty { return }
        for key in modifierKeys where held.contains(key.name) {
            postModifier(key.code, down: false, [])
        }
    }
}

// Runs an input with a look at the modifiers before and after it, and reports both.
func input(_ report: [String: Any], _ send: () -> Void) {
    let before = heldModifiers()
    send()
    releaseModifiers()
    let after = heldModifiers()
    emit(report.merging(["modifiersBefore": before, "modifiersAfter": after]) { old, _ in old })
    if !before.isEmpty { fail("a modifier was still down before this input: \(before.joined(separator: " "))", 3) }
    if !after.isEmpty { fail("a modifier is still down after this input: \(after.joined(separator: " "))", 3) }
}

func post(_ kind: CGEventType, _ point: CGPoint) {
    let event = CGEvent(mouseEventSource: source, mouseType: kind, mouseCursorPosition: point, mouseButton: .left)
    event?.flags = []
    event?.post(tap: .cghidEventTap)
}

func click(at point: CGPoint) {
    post(.mouseMoved, point)
    usleep(150_000)
    post(.leftMouseDown, point)
    usleep(80_000)
    post(.leftMouseUp, point)
    usleep(100_000)
}

func drag(from start: CGPoint, to end: CGPoint) {
    post(.mouseMoved, start)
    usleep(300_000)
    post(.leftMouseDown, start)
    usleep(200_000)
    let steps = 30
    for step in 1...steps {
        let part = CGFloat(step) / CGFloat(steps)
        post(.leftMouseDragged, CGPoint(x: start.x + (end.x - start.x) * part, y: start.y + (end.y - start.y) * part))
        usleep(25_000)
    }
    usleep(200_000)
    post(.leftMouseUp, end)
    usleep(200_000)
}

func postKey(_ code: CGKeyCode, down: Bool, _ flags: CGEventFlags) {
    let event = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: down)
    event?.flags = flags
    event?.post(tap: .cghidEventTap)
}

// Presses the modifiers as keys, runs the body with their flags, and releases them in reverse.
func holding(_ names: [String], _ body: (CGEventFlags) -> Void) {
    let keys = modifierKeys.filter { names.contains($0.name) }
    var flags: CGEventFlags = []
    for key in keys {
        flags.insert(key.flag)
        postModifier(key.code, down: true, flags)
    }
    body(flags)
    for key in keys.reversed() {
        flags.remove(key.flag)
        postModifier(key.code, down: false, flags)
    }
}

func tapKey(_ code: CGKeyCode, _ flags: CGEventFlags) {
    for down in [true, false] {
        postKey(code, down: down, flags)
        usleep(60_000)
    }
}

// fn alone: a flagsChanged event for key code 63 with the fn flag, then without it, 0.15 s apart.
func tapFn() {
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

// Where each character is on the US layout, which the runner has.
let usKeys: [Character: CGKeyCode] = [
    "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9, "b": 11, "q": 12, "w": 13,
    "e": 14, "r": 15, "y": 16, "t": 17, "o": 31, "u": 32, "i": 34, "p": 35, "l": 37, "j": 38, "k": 40, "n": 45, "m": 46,
    "1": 18, "2": 19, "3": 20, "4": 21, "6": 22, "5": 23, "9": 25, "7": 26, "8": 28, "0": 29, " ": 49,
]

func typeText(_ text: String, _ flags: CGEventFlags) {
    for character in text {
        guard let code = usKeys[character] else { fail("no key for \(character)") }
        postKey(code, down: true, flags)
        usleep(20_000)
        postKey(code, down: false, flags)
        usleep(60_000)
    }
}

// MARK: Images

// The colours of a picture, sampled every 4 pixels, and the part of it that is not transparent. A
// window that draws nothing has no colour at all; a page has many.
func measure(_ path: String) -> [String: Any] {
    guard let file = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
          let image = CGImageSourceCreateImageAtIndex(file, 0, nil) else { fail("no image at \(path)") }
    let width = image.width
    let height = image.height
    var pixels = [UInt32](repeating: 0, count: width * height)
    pixels.withUnsafeMutableBytes { buffer in
        guard let context = CGContext(data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
                                      bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { fail("cannot read \(path)") }
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
    }
    var counts: [UInt32: Int] = [:]
    var sampled = 0
    var painted = 0
    for y in stride(from: 0, to: height, by: 4) {
        for x in stride(from: 0, to: width, by: 4) {
            sampled += 1
            let pixel = pixels[y * width + x]
            if pixel >> 24 < 26 { continue } // alpha is the last byte, so the high one here
            painted += 1
            counts[pixel, default: 0] += 1
        }
    }
    let top = Double(counts.values.max() ?? 0) / Double(max(painted, 1))
    return ["w": width, "h": height, "colours": counts.count, "painted": Double(painted) / Double(max(sampled, 1)), "mostCommon": top]
}

// MARK: The twin window

final class Twin: NSObject, NSApplicationDelegate, NSWindowDelegate {
    let born: NSSize
    let set: NSSize
    let likeTao: Bool
    let began = Date()
    var zoomedBefore = false
    var window: NSWindow!

    init(born: NSSize, set: NSSize, likeTao: Bool) {
        self.born = born
        self.set = set
        self.likeTao = likeTao
    }

    func log(_ event: String) {
        emit(["event": event, "ms": Int(Date().timeIntervalSince(began) * 1000), "isZoomed": window.isZoomed,
              "fullscreen": window.styleMask.contains(.fullScreen), "frame": frame(window.frame)])
    }

    func after(_ seconds: Double, _ run: @escaping () -> Void) {
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: run)
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let top = NSScreen.screens[0].frame.height
        window = NSWindow(contentRect: NSRect(x: 40, y: top - 60 - born.height, width: born.width, height: born.height),
                          styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isReleasedWhenClosed = false
        window.delegate = self
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        log("born")
        after(1) {
            self.window.setContentSize(self.set)
            self.log("size set by code")
        }
        after(2.5) {
            self.log("before full screen")
            self.window.toggleFullScreen(nil)
        }
        after(25) {
            self.log("timeout")
            exit(1)
        }
    }

    func windowWillEnterFullScreen(_ notification: Notification) {
        zoomedBefore = window.isZoomed
        log("will enter")
    }

    func windowDidEnterFullScreen(_ notification: Notification) {
        log("did enter")
        after(2) { self.window.toggleFullScreen(nil) }
    }

    func windowDidExitFullScreen(_ notification: Notification) {
        log("did exit")
        if likeTao {
            let mask = window.styleMask
            DispatchQueue.main.async { self.window.styleMask = mask }
            if window.isZoomed != zoomedBefore {
                DispatchQueue.main.async {
                    self.log("zoom(nil), since isZoomed is not what it was before full screen")
                    self.window.zoom(nil)
                }
            }
        }
        after(3) {
            self.log("end")
            exit(0)
        }
    }

    func windowDidFailToEnterFullScreen(_ window: NSWindow) {
        log("failed to enter")
        exit(1)
    }
}

// MARK: Commands

let commandName = arg(1)
let flags = Array(CommandLine.arguments.dropFirst(3))
var twin: Twin?

switch commandName {
case "state":
    emit(state(pidArgument(arg(2))))
case "trace":
    let pid = pidArgument(arg(2))
    let end = Date().addingTimeInterval(number(3))
    while Date() < end {
        emit(state(pid).merging(["at": timeOfDay()]) { old, _ in old })
        Thread.sleep(forTimeInterval: 0.5)
    }
case "windows":
    emit(windowList(pidArgument(arg(2)), [.optionAll]).map { window in
        facts(window).merging(["onScreen": (window["kCGWindowIsOnscreen"] as? NSNumber)?.boolValue ?? false,
                               "sharing": (window["kCGWindowSharingState"] as? NSNumber)?.intValue ?? -1]) { old, _ in old }
    })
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
case "web":
    // WebKit builds the tree of a page when it is first asked for, so a page is asked twice.
    let pid = pidArgument(arg(2))
    var out: [String: Any] = [:]
    for _ in 0..<2 {
        var areas: [[String: Double]] = []
        var elements = 0
        var texts: [String] = []
        walkPage(pid) { element, role in
            if role == "AXWebArea" { areas.append(frame(rectOf(element) ?? .zero)) }
            if !areas.isEmpty { elements += 1 }
            if role == "AXStaticText", texts.count < 14 { texts.append(String(text(element, "AXValue").prefix(40))) }
            return true
        }
        out = ["webAreas": areas, "elements": elements, "texts": texts]
        if elements > 1 { break }
        Thread.sleep(forTimeInterval: 1.5)
    }
    emit(out)
case "web-click":
    let pid = pidArgument(arg(2))
    var found: AXUIElement?
    for _ in 0..<8 {
        found = pageElement(pid, arg(3), arg(4))
        if found != nil { break }
        Thread.sleep(forTimeInterval: 1)
    }
    guard let element = found else { fail("the page has no \(arg(3)) named \(arg(4))") }
    guard let rect = rectOf(element), rect.width > 3, rect.height > 3 else { fail("the \(arg(3)) named \(arg(4)) has no place on screen") }
    let value = (attribute(element, "AXValue") as? NSNumber)?.intValue
    input(["role": arg(3), "name": arg(4), "frame": frame(rect), "value": value.map { $0 as Any } ?? NSNull()]) {
        click(at: CGPoint(x: rect.midX, y: rect.midY))
    }
case "focused":
    guard let raw = attribute(AXUIElementCreateApplication(pidArgument(arg(2))), "AXFocusedUIElement"),
          CFGetTypeID(raw) == AXUIElementGetTypeID() else { fail("nothing has the keyboard") }
    let element = raw as! AXUIElement
    emit(["role": text(element, "AXRole"), "title": text(element, "AXTitle"), "description": text(element, "AXDescription"),
          "frame": frame(rectOf(element) ?? .zero)])
case "click":
    let pid = pidArgument(arg(2))
    guard let name = buttonName(arg(3)) else { fail("usage: ax click <pid> close|minimize|fullscreen") }
    guard let window = mainWindow(pid) else { fail("no window for pid \(pid)") }
    guard let rect = buttonRect(window, name) else { fail("the main window has no \(arg(3)) button") }
    input(["button": arg(3), "frame": frame(rect)]) { click(at: CGPoint(x: rect.midX, y: rect.midY)) }
case "click-at":
    let point = CGPoint(x: number(2), y: number(3))
    input(["x": Double(point.x), "y": Double(point.y)]) { click(at: point) }
case "drag":
    let start = CGPoint(x: number(2), y: number(3))
    let end = CGPoint(x: number(4), y: number(5))
    input(["from": [Double(start.x), Double(start.y)], "to": [Double(end.x), Double(end.y)]]) { drag(from: start, to: end) }
case "dock":
    guard let item = dockItem(arg(2)) else { fail("no Dock item named \(arg(2))") }
    guard let rect = rectOf(item.element) else { fail("the Dock item \(arg(2)) has no position") }
    let report: [String: Any] = ["title": arg(2), "subrole": item.subrole, "frame": frame(rect)]
    if flags.first == "peek" {
        emit(report)
    } else {
        input(report) { click(at: CGPoint(x: rect.midX, y: rect.midY)) }
    }
case "key":
    guard let code = UInt16(arg(2)) else { fail("usage: ax key <keycode> [ctrl] [cmd] [opt] [shift]") }
    if let unknown = flags.first(where: { word in !modifierKeys.contains { $0.name == word } }) { fail("unknown modifier \(unknown)") }
    input(["key": Int(code), "with": flags]) { holding(flags) { tapKey(code, $0) } }
case "fn":
    input(["key": "fn"]) { tapFn() }
case "type":
    input(["text": arg(2), "with": flags]) { holding(flags) { typeText(arg(2), $0) } }
case "clear":
    let before = heldModifiers()
    releaseModifiers()
    let after = heldModifiers()
    emit(["modifiersBefore": before, "modifiersAfter": after])
    if !after.isEmpty { fail("a modifier stays down: \(after.joined(separator: " "))", 3) }
case "move":
    post(.mouseMoved, CGPoint(x: number(2), y: number(3)))
    usleep(300_000)
case "screen":
    guard let visible = NSScreen.main?.visibleFrame else { fail("no main screen") }
    emit(["display": frame(CGDisplayBounds(CGMainDisplayID())), "visible": frame(visible)])
case "image":
    emit(measure(arg(2)))
case "activate":
    guard let app = NSRunningApplication(processIdentifier: pidArgument(arg(2))) else { fail("no app for that pid") }
    app.activate(options: [.activateIgnoringOtherApps])
case "wait":
    let pid = pidArgument(arg(2))
    let condition = arg(3)
    let seconds = number(4)
    let deadline = Date().addingTimeInterval(seconds)
    while !holds(condition, pid) {
        if Date() >= deadline { fail("timeout after \(Int(seconds)) s: \(condition) not reached") }
        Thread.sleep(forTimeInterval: 0.25)
    }
    print("ok \(condition)")
case "twin":
    let app = NSApplication.shared
    app.setActivationPolicy(.regular)
    twin = Twin(born: NSSize(width: number(2), height: number(3)), set: NSSize(width: number(4), height: number(5)), likeTao: arg(6) == "tao")
    app.delegate = twin
    app.run()
default:
    fail("unknown command \(commandName)")
}
