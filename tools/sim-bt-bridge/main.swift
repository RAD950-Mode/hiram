// Ferrite Sim Bar: one menu-bar item for this Mac's Ferrite simulator and its Bluetooth stand-in.
//
// The sim: whether it runs and which build (target/sim/status.txt, which the sim window writes), Open / Show Sim
// Window, and Quit Sim (target/sim/request.txt: the window closes as Ctrl-Q does, saving its flash). See
// sim/src/simbar.rs for the window's side.
//
// Bluetooth for a phone (one switch): the sim's Bluetooth link (target/sim/bt-link.txt; the sim follows it within a
// second) and this Mac standing in for the radio's BT513 module, so a phone app (Ferrite Pocket) can talk to the sim.
// The module is a transparent UART: what the phone writes on FFE1 goes to the radio's serial side (the sim's
// 127.0.0.1:7301), and what the radio sends comes back as FFE1 notifications. Like the module: advertises as
// "walkie-talkie" with service FFE0; FFE1 takes writes (with or without response) and notifies in 20-byte pieces;
// FF31 (the module's control) answers the speed unlock (3F 3F 3F 3F, a rate byte, 15 more) with "!!!!" and 16 bytes
// on FFE1, as ferrite_link.py's unlock() expects. No radio firmware is involved: the sim runs the firmware's own code.
//
// Build: tools/sim-bt-bridge/build.sh (it notes this checkout's path in the app; FERRITE_REPO overrides it). Log:
// ~/Library/Logs/FerriteSimBar.log; with "Log All Data" on (the menu; off at first, then remembered), every piece
// each way in hex, to decode with tools/ferrite_link.py's framing.

import AppKit
import CoreBluetooth
import Network

let serviceUUID = CBUUID(string: "FFE0")
let dataUUID = CBUUID(string: "FFE1")
let controlUUID = CBUUID(string: "FF31")
let simPort: UInt16 = 7301
let moduleName = "walkie-talkie"
let chunk = 20

let home = FileManager.default.homeDirectoryForCurrentUser
/// The ferrite checkout whose sim this bar follows: FERRITE_REPO, else the one build.sh was run from, else ~/Ferrite.
let repo = URL(fileURLWithPath: ProcessInfo.processInfo.environment["FERRITE_REPO"]
    ?? Bundle.main.object(forInfoDictionaryKey: "FerriteRepo") as? String
    ?? home.appendingPathComponent("Ferrite").path)
let simDir = repo.appendingPathComponent("target/sim")
let simApp = home.appendingPathComponent("Applications/Ferrite Sim.app")
let logURL = home.appendingPathComponent("Library/Logs/FerriteSimBar.log")

func log(_ text: String) {
    let stamp = ISO8601DateFormatter().string(from: Date())
    let line = "\(stamp) \(text)\n"
    print(line, terminator: "")
    if let h = try? FileHandle(forWritingTo: logURL) {
        h.seekToEndOfFile()
        h.write(line.data(using: .utf8)!)
        try? h.close()
    } else {
        try? line.data(using: .utf8)!.write(to: logURL)
    }
}

func hex(_ d: Data, max: Int = 32) -> String {
    let s = d.prefix(max).map { String(format: "%02X", $0) }.joined(separator: " ")
    return d.count > max ? s + " … (\(d.count) bytes)" : s
}

/// Bluetooth for Phone, one switch shared with the sim's Radio ▸ Bluetooth Link item: target/sim/bt-link.txt.
func bluetoothWanted() -> Bool {
    (try? String(contentsOf: simDir.appendingPathComponent("bt-link.txt"), encoding: .utf8))?.trimmingCharacters(in: .whitespacesAndNewlines) == "on"
}

/// "Log All Data": every byte each way goes in the log (off until chosen: the log would grow with every message).
var logData: Bool {
    get { UserDefaults.standard.object(forKey: "logData") as? Bool ?? false }
    set { UserDefaults.standard.set(newValue, forKey: "logData") }
}

// MARK: the sim window, through its files

struct SimStatus {
    var pid: pid_t = 0
    var version = ""
    var link = false
    var running: Bool { pid > 0 }

    /// What target/sim/status.txt says, if that window still runs.
    static func read() -> SimStatus {
        guard let text = try? String(contentsOf: simDir.appendingPathComponent("status.txt"), encoding: .utf8) else { return SimStatus() }
        var s = SimStatus()
        for line in text.split(separator: "\n") {
            let kv = line.split(separator: "=", maxSplits: 1).map(String.init)
            guard kv.count == 2 else { continue }
            switch kv[0] {
            case "pid": s.pid = pid_t(kv[1]) ?? 0
            case "version": s.version = kv[1]
            case "link": s.link = kv[1] == "on"
            default: break
            }
        }
        if s.pid > 0 && kill(s.pid, 0) != 0 { return SimStatus() } // closed without tidying up
        return s
    }
}

func writeSimFile(_ name: String, _ text: String) {
    try? FileManager.default.createDirectory(at: simDir, withIntermediateDirectories: true)
    try? text.write(to: simDir.appendingPathComponent(name), atomically: true, encoding: .utf8)
}

// MARK: Bluetooth, as the radio's BT513 module

final class Bridge: NSObject, CBPeripheralManagerDelegate {
    var manager: CBPeripheralManager?
    var data: CBMutableCharacteristic!
    var control: CBMutableCharacteristic!
    var phones: [CBCentral] = []
    var toPhone = Data()
    var sim: NWConnection?
    var simUp = false
    var enabled = false
    var simNote = ""
    var bluetoothNote = ""
    var bluetoothProblem = false
    var changed: () -> Void = {}

    func setEnabled(_ on: Bool) {
        guard on != enabled else { return }
        enabled = on
        log("Bluetooth for Phone: \(on ? "on" : "off")")
        if on {
            if let m = manager {
                peripheralManagerDidUpdateState(m)
            } else {
                manager = CBPeripheralManager(delegate: self, queue: .main)
            }
            connectSim()
        } else {
            manager?.stopAdvertising()
            manager?.removeAllServices()
            phones.removeAll()
            toPhone.removeAll()
            sim?.cancel()
            sim = nil
            simUp = false
            bluetoothNote = ""
            bluetoothProblem = false
        }
        changed()
    }

    // the sim's Bluetooth serial side (TCP)

    func connectSim() {
        guard enabled else { return }
        let c = NWConnection(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: simPort)!, using: .tcp)
        sim = c
        c.stateUpdateHandler = { [weak self] state in
            guard let self, c === sim else { return }
            switch state {
            case .ready:
                simUp = true
                simLog("sim: connected (127.0.0.1:\(simPort))")
                receive(c)
            case .waiting(let e), .failed(let e):
                if simUp { log("sim: connection lost (\(e))") }
                simUp = false
                simLog("sim: not reachable (not running, or its Bluetooth link is off)")
                c.cancel()
                retry()
            default:
                break
            }
        }
        c.start(queue: .main)
    }

    func retry() {
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [weak self] in
            guard let self, enabled, !simUp else { return }
            connectSim()
        }
    }

    func receive(_ c: NWConnection) {
        c.receive(minimumIncompleteLength: 1, maximumLength: 4096) { [weak self] bytes, _, done, error in
            guard let self, c === sim else { return }
            if let bytes, !bytes.isEmpty {
                if logData { log("sim → phone \(bytes.count): \(hex(bytes, max: .max))") }
                toPhone.append(bytes)
                flush()
            }
            if done || error != nil {
                simUp = false
                simLog("sim: closed; waiting for it again")
                c.cancel()
                retry()
            } else {
                receive(c)
            }
        }
    }

    func sendToSim(_ bytes: Data) {
        if logData { log("phone → sim \(bytes.count): \(hex(bytes, max: .max))") }
        guard simUp, let c = sim else {
            log("phone → sim: \(bytes.count) bytes dropped (the sim isn't connected)")
            return
        }
        c.send(content: bytes, completion: .contentProcessed { _ in })
    }

    /// Notifies what waits for the phone, 20 bytes at a time, until the queue is full (then `isReady` resumes).
    func flush() {
        guard let m = manager, !phones.isEmpty else {
            toPhone.removeAll() // nobody listening: as the module, the bytes go nowhere
            return
        }
        while !toPhone.isEmpty {
            let piece = toPhone.prefix(chunk)
            if !m.updateValue(Data(piece), for: data, onSubscribedCentrals: nil) { break }
            toPhone.removeFirst(piece.count)
        }
    }

    func simLog(_ text: String) {
        if text != simNote { log(text) }
        simNote = text
        changed()
    }

    func btNote(_ text: String, problem: Bool) {
        bluetoothNote = text
        bluetoothProblem = problem
        log("bluetooth: \(text)")
        changed()
    }

    func peripheralManagerDidUpdateState(_ p: CBPeripheralManager) {
        guard enabled else { return }
        switch p.state {
        case .poweredOn:
            data = CBMutableCharacteristic(type: dataUUID, properties: [.read, .write, .writeWithoutResponse, .notify], value: nil, permissions: [.readable, .writeable])
            control = CBMutableCharacteristic(type: controlUUID, properties: [.read, .write, .writeWithoutResponse], value: nil, permissions: [.readable, .writeable])
            let service = CBMutableService(type: serviceUUID, primary: true)
            service.characteristics = [data, control]
            p.removeAllServices()
            p.add(service)
        case .unauthorized:
            btNote("not allowed: System Settings ▸ Privacy & Security ▸ Bluetooth", problem: true)
        case .poweredOff:
            btNote("this Mac's Bluetooth is off", problem: true)
        case .unsupported:
            btNote("this Mac can't act as a Bluetooth device", problem: true)
        default:
            break
        }
    }

    func peripheralManager(_ p: CBPeripheralManager, didAdd service: CBService, error: Error?) {
        if let error {
            btNote("service not added (\(error.localizedDescription))", problem: true)
            return
        }
        guard enabled else { return }
        p.startAdvertising([CBAdvertisementDataLocalNameKey: moduleName, CBAdvertisementDataServiceUUIDsKey: [serviceUUID]])
    }

    func peripheralManagerDidStartAdvertising(_ p: CBPeripheralManager, error: Error?) {
        if let error {
            btNote("not advertising (\(error.localizedDescription))", problem: true)
        } else {
            btNote("advertising as \"\(moduleName)\" (FFE0)", problem: false)
        }
    }

    func peripheralManager(_ p: CBPeripheralManager, central: CBCentral, didSubscribeTo c: CBCharacteristic) {
        log("phone \(central.identifier.uuidString.prefix(8)) subscribed to \(c.uuid) (max \(central.maximumUpdateValueLength) bytes a notification)")
        if c.uuid == dataUUID, !phones.contains(where: { $0.identifier == central.identifier }) {
            phones.append(central)
        }
        changed()
    }

    func peripheralManager(_ p: CBPeripheralManager, central: CBCentral, didUnsubscribeFrom c: CBCharacteristic) {
        log("phone \(central.identifier.uuidString.prefix(8)) unsubscribed from \(c.uuid)")
        phones.removeAll { $0.identifier == central.identifier }
        changed()
    }

    func peripheralManager(_ p: CBPeripheralManager, didReceiveRead request: CBATTRequest) {
        log("phone read \(request.characteristic.uuid)")
        request.value = Data()
        p.respond(to: request, withResult: .success)
    }

    func peripheralManager(_ p: CBPeripheralManager, didReceiveWrite requests: [CBATTRequest]) {
        for r in requests {
            let bytes = r.value ?? Data()
            switch r.characteristic.uuid {
            case dataUUID:
                sendToSim(bytes)
            case controlUUID:
                log("phone wrote FF31: \(hex(bytes))")
                if bytes.starts(with: [0x3F, 0x3F, 0x3F, 0x3F]) {
                    // the speed unlock: the module's answer, ahead of anything else waiting
                    toPhone.insert(contentsOf: Data("!!!!".utf8) + Data(count: 16), at: toPhone.startIndex)
                    flush()
                }
            default:
                log("phone wrote \(r.characteristic.uuid): \(hex(bytes))")
            }
        }
        if let first = requests.first {
            p.respond(to: first, withResult: .success)
        }
    }

    func peripheralManagerIsReady(toUpdateSubscribers p: CBPeripheralManager) {
        flush()
    }
}

// MARK: the menu-bar item

final class App: NSObject, NSApplicationDelegate, NSMenuDelegate {
    let bridge = Bridge()
    var item: NSStatusItem!
    var sim = SimStatus()
    let simLine = NSMenuItem(title: "", action: nil, keyEquivalent: "")
    let phoneLine = NSMenuItem(title: "", action: nil, keyEquivalent: "")
    let openItem = NSMenuItem(title: "Open Sim", action: #selector(openSim), keyEquivalent: "")
    let btItem = NSMenuItem(title: "Bluetooth for Phone", action: #selector(toggleBluetooth), keyEquivalent: "")
    let quitSimItem = NSMenuItem(title: "Quit Sim", action: #selector(quitSim), keyEquivalent: "")
    let logItem = NSMenuItem(title: "Log All Data", action: #selector(toggleLog), keyEquivalent: "")

    func applicationDidFinishLaunching(_ n: Notification) {
        log("=== started")
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.image = menuBarIcon()
        let menu = NSMenu()
        menu.autoenablesItems = false
        menu.delegate = self
        for l in [simLine, phoneLine] {
            l.isEnabled = false
            menu.addItem(l)
        }
        menu.addItem(.separator())
        for i in [openItem, btItem, quitSimItem] {
            i.target = self
            menu.addItem(i)
        }
        menu.addItem(.separator())
        logItem.target = self
        menu.addItem(logItem)
        menu.addItem(withTitle: "Open Log", action: #selector(openLog), keyEquivalent: "").target = self
        menu.addItem(.separator())
        menu.addItem(withTitle: "Quit Ferrite Sim Bar", action: #selector(quit), keyEquivalent: "q").target = self
        item.menu = menu
        bridge.changed = { [weak self] in self?.refresh() }
        Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in self?.poll() }
        poll()
    }

    /// The ring with the Bluetooth rune, as a template (drawn in the menu bar's own colour).
    func menuBarIcon() -> NSImage {
        let img = NSImage(size: NSSize(width: 18, height: 18), flipped: true) { _ in
            NSColor.black.set()
            let ring = NSBezierPath(ovalIn: NSRect(x: 1.5, y: 1.5, width: 15, height: 15))
            ring.lineWidth = 2.2
            ring.stroke()
            let (cx, cy, h): (CGFloat, CGFloat, CGFloat) = (9, 9, 4.6)
            let w = h * 0.5
            let p = NSBezierPath()
            p.move(to: NSPoint(x: cx - w, y: cy - h / 2))
            p.line(to: NSPoint(x: cx + w, y: cy + h / 2))
            p.line(to: NSPoint(x: cx, y: cy + h))
            p.line(to: NSPoint(x: cx, y: cy - h))
            p.line(to: NSPoint(x: cx + w, y: cy - h / 2))
            p.line(to: NSPoint(x: cx - w, y: cy + h / 2))
            p.lineWidth = 1.4
            p.lineCapStyle = .round
            p.lineJoinStyle = .round
            p.stroke()
            return true
        }
        img.isTemplate = true
        img.accessibilityDescription = "Ferrite Sim Bar"
        return img
    }

    func poll() {
        let now = SimStatus.read()
        if now.running != sim.running {
            log(now.running ? "sim window: open (\(now.version))" : "sim window: closed")
        }
        sim = now
        bridge.setEnabled(bluetoothWanted()) // switched here or in the sim's Radio menu
        refresh()
    }

    func menuWillOpen(_ menu: NSMenu) {
        poll()
    }

    func refresh() {
        item.button?.appearsDisabled = !sim.running
        if sim.running {
            simLine.title = "Sim: running" + (sim.version.isEmpty ? "" : " · \(sim.version)")
        } else {
            simLine.title = "Sim: not running"
        }
        let on = bluetoothWanted()
        if !on {
            phoneLine.title = "Phone: Bluetooth for Phone is off"
        } else if bridge.bluetoothProblem {
            phoneLine.title = "Phone: " + bridge.bluetoothNote
        } else if !bridge.phones.isEmpty {
            phoneLine.title = "Phone: connected"
        } else {
            phoneLine.title = "Phone: not connected (the Mac shows as \"\(moduleName)\")"
        }
        openItem.title = sim.running ? "Show Sim Window" : "Open Sim"
        // Open Sim needs a launcher app (~/Applications/Ferrite Sim.app, not in the repo); without one, start the sim
        // from a terminal (cargo run -p ferrite-sim -- --window).
        openItem.isEnabled = sim.running || FileManager.default.fileExists(atPath: simApp.path)
        btItem.state = on ? .on : .off
        quitSimItem.isEnabled = sim.running
        logItem.state = logData ? .on : .off
    }

    @objc func openSim() {
        if sim.running, let app = NSRunningApplication(processIdentifier: sim.pid) {
            app.activate()
        } else {
            NSWorkspace.shared.openApplication(at: simApp, configuration: NSWorkspace.OpenConfiguration())
        }
    }

    @objc func toggleBluetooth() {
        writeSimFile("bt-link.txt", bluetoothWanted() ? "off\n" : "on\n")
        poll()
    }

    @objc func quitSim() {
        guard sim.running else { return }
        log("Quit Sim: asked the window to close")
        writeSimFile("request.txt", "quit\n")
    }

    @objc func toggleLog() {
        logData.toggle()
        log("Log All Data: \(logData ? "on" : "off")")
        refresh()
    }

    @objc func openLog() {
        NSWorkspace.shared.open(logURL)
    }

    @objc func quit() {
        NSApp.terminate(nil)
    }
}

let app = NSApplication.shared
let delegate = App()
app.delegate = delegate
app.setActivationPolicy(.accessory)
app.run()
