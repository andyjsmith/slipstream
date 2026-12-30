import AVFAudio
import Observation
import UIKit
import UniformTypeIdentifiers

/// What has to be answered before it goes on.
enum Question: Equatable {
    case trust(fingerprint: String, changed: Bool)
    case login(wrong: String?)
    /// Somebody ended this on purpose.
    case again(String)
    case over(String)
}

struct Moving: Equatable {
    var id: Int64
    var name: String
    var sending: Bool
    var percent: Double
}

/// Something to read once, and files that can be kept.
struct Notice: Equatable {
    var id = UUID()
    var text: String
    var files: [URL] = []
}

/// Takes the news from the Rust part's threads to the main one.
private final class Listener {
    weak var desktop: Desktop?
}

/// A connection and what is known about it. Everything here is for the main thread.
@Observable
final class Desktop {
    let computer: Computer
    private let store: Store
    @ObservationIgnored private var app: OpaquePointer?
    @ObservationIgnored private var listener: Unmanaged<Listener>?
    @ObservationIgnored private var layer: CAMetalLayer?
    @ObservationIgnored private var offered: (user: String, password: String)?
    @ObservationIgnored private var clipSeen = -1
    @ObservationIgnored private var connected = false
    @ObservationIgnored private var takesImages = false
    @ObservationIgnored private var unsent: [URL] = []

    private(set) var status = "Connecting…"
    /// Pictures come.
    private(set) var live = false
    private(set) var question: Question?
    private(set) var moving: Moving?
    var notice: Notice?
    private(set) var takesMicrophone = false
    private(set) var microphone = false
    private(set) var takesFiles = false
    private(set) var touchpad: Bool
    private(set) var fit: Fit
    /// Bits of the keys that wait for the next one.
    private(set) var modifiers: UInt32 = 0

    init(_ computer: Computer, store: Store, shape: Shape, density: Double) {
        self.computer = computer
        self.store = store
        let p = store.prefs
        touchpad = p.touchpad
        fit = store.computers.first { $0.id == computer.id }?.fit ?? p.fit
        Desktop.listen(record: false)
        let l = Listener()
        let held = Unmanaged.passRetained(l)
        listener = held
        app = slip_app_start(held.toOpaque(), { user, kind, flag, number, text, detail, data, size in
            guard let user, let text, let detail else { return }
            let l = Unmanaged<Listener>.fromOpaque(user).takeUnretainedValue()
            let (said, more) = (String(cString: text), String(cString: detail))
            let bytes = size > 0 ? Data(bytes: data!, count: size) : Data()
            DispatchQueue.main.async { l.desktop?.news(kind, flag, number, said, more, bytes) }
        }, computer.address, computer.user, store.password(computer.id) ?? "", Int32(shape.width), Int32(shape.height), Int32(shape.scale), Float(density),
            p.touchpad, p.clipboard, Desktop.settings(p, fit))
        l.desktop = self
        if app == nil { question = .over("Something went wrong inside the app.") }
    }

    private func news(_ kind: Int32, _ flag: Bool, _ number: Int64, _ text: String, _ detail: String, _ data: Data) {
        guard app != nil else { return }
        switch Int(kind) {
        case SLIP_APP_STATUS: status = text
        case SLIP_APP_TRUST: question = .trust(fingerprint: text, changed: flag)
        case SLIP_APP_LOGIN: question = .login(wrong: text.isEmpty ? nil : text)
        case SLIP_APP_CONNECTED:
            question = nil
            connected = true
            live = true
            if let o = offered, var c = store.computers.first(where: { $0.id == computer.id }) {
                c.user = o.user
                store.put(c)
                store.setPassword(c.id, o.password)
            }
            offered = nil
            store.used(computer.id)
            shareClip()
        case SLIP_APP_LOST:
            live = false
            status = "The connection was lost. Trying again…"
        case SLIP_APP_ASK:
            live = false
            question = .again(text)
        case SLIP_APP_ENDED:
            live = false
            question = .over(text)
        case SLIP_APP_CLIPBOARD:
            UIPasteboard.general.string = text
            clipSeen = UIPasteboard.general.changeCount
        case SLIP_APP_ACCEPTS:
            takesMicrophone = flag
            takesImages = number & 1 != 0
            takesFiles = number & 4 != 0
            if takesFiles { send(unsent) }
            unsent = []
            shareClip()
        case SLIP_APP_NOTICE: notice = Notice(text: text)
        case SLIP_APP_COPIED_IMAGE:
            UIPasteboard.general.setData(data, forPasteboardType: UTType.png.identifier)
            clipSeen = UIPasteboard.general.changeCount
        case SLIP_APP_COPIED_FILES:
            let files = text.split(separator: "\n").map { URL(fileURLWithPath: String($0)) }
            notice = Notice(text: "Copied there: " + (files.count == 1 ? files[0].lastPathComponent : "\(files.count) files"), files: files)
        case SLIP_APP_TRANSFER: moving = Moving(id: number, name: text, sending: flag, percent: Double(detail) ?? 0)
        case SLIP_APP_TRANSFER_ENDED:
            moving = nil
            if !detail.isEmpty { notice = Notice(text: "\(text): \(detail)") } else if flag { notice = Notice(text: "Sent: \(text)") }
        case SLIP_APP_BUZZ: UIImpactFeedbackGenerator(style: .medium).impactOccurred()
        default: break
        }
    }

    func trust() {
        question = nil
        slip_app_trust(app)
    }
    func login(user: String, password: String, save: Bool) {
        question = nil
        offered = save ? (user, password) : nil
        slip_app_login(app, user, password)
    }
    func again() {
        question = nil
        status = "Connecting…"
        slip_app_again(app)
    }

    /// Ends it. Nothing here does anything after this.
    func close() {
        guard let a = app else { return }
        hide()
        app = nil
        live = false
        let held = listener
        listener = nil
        DispatchQueue.global().async {
            slip_app_stop(a)
            // Only now does nobody use it any longer.
            held?.release()
            DispatchQueue.main.async { try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation) }
        }
    }

    deinit { close() }

    func show(on l: CAMetalLayer, size: CGSize) {
        guard app != nil, size.width >= 1, size.height >= 1 else { return }
        let (w, h) = (UInt32(size.width), UInt32(size.height))
        if layer === l { slip_app_resize(app, w, h) } else { slip_app_layer(app, Unmanaged.passUnretained(l).toOpaque(), w, h) }
        layer = l
    }
    func hide() {
        if layer != nil { slip_app_layer(app, nil, 0, 0) }
        layer = nil
    }

    func covered(_ pixels: Double) { slip_app_covered(app, Float(pixels)) }
    func touch(_ phase: Int32, _ id: Int64, _ at: CGPoint) { slip_app_touch(app, phase, id, Float(at.x), Float(at.y)) }
    func mouse(_ at: CGPoint) { slip_app_mouse(app, Float(at.x), Float(at.y)) }
    func button(_ button: Int32, _ pressed: Bool) { slip_app_button(app, button, pressed) }
    func wheel(_ dx: Double, _ dy: Double) { slip_app_wheel(app, Int32(dx), Int32(dy)) }
    func zoom() { slip_app_zoom(app) }
    func key(_ usage: Int, _ pressed: Bool) { slip_app_key(app, UInt32(usage), pressed) }
    func cancel(_ id: Int64) { slip_app_cancel(app, id) }

    private static func settings(_ p: Prefs, _ fit: Fit) -> slip_app_settings {
        slip_app_settings(fps: Int32(p.fps), quality: Int32(p.quality), mbps: Int32(p.mbps), mode: Int32(p.mode), sound: p.sound, fit: Int32(fit.rawValue))
    }

    /// Remembered for this computer, if it is in the list.
    func useFit(_ to: Fit) {
        fit = to
        if var c = store.computers.first(where: { $0.id == computer.id }) {
            c.fit = to
            store.put(c)
        }
        slip_app_settings_change(app, Desktop.settings(store.prefs, to))
    }

    func useTouchpad(_ on: Bool) {
        touchpad = on
        store.prefs.touchpad = on
        slip_app_touchpad(app, on)
        notice = Notice(text: on ? "Your finger moves the pointer" : "You click what you touch")
    }

    func modifier(_ which: UInt32) { modifiers = slip_app_modifier(app, which) }
    func tap(_ code: UInt16) {
        slip_app_tap(app, code)
        modifiers = 0
    }
    func type(_ text: String) {
        let left = slip_app_text(app, text)
        modifiers = 0
        if left > 0 { notice = Notice(text: "There is no key for “\(text)”. Copy and paste it instead.") }
    }
    func releaseAll() {
        slip_app_release_all(app)
        modifiers = 0
    }

    func stats() -> String {
        var out = [CChar](repeating: 0, count: 200)
        slip_app_stats(app, &out, out.count)
        return String(cString: out)
    }

    // Sound

    /// Plays along with other apps, and also when the device is muted, as films do.
    private static func listen(record: Bool) {
        let s = AVAudioSession.sharedInstance()
        try? s.setCategory(record ? .playAndRecord : .playback, options: record ? [.mixWithOthers, .defaultToSpeaker, .allowBluetoothA2DP] : [.mixWithOthers])
        try? s.setPreferredSampleRate(48000)
        try? s.setPreferredIOBufferDuration(0.01)
        try? s.setActive(true)
    }

    func useMicrophone(_ on: Bool) {
        let use = { [weak self] (on: Bool) in
            guard let self, self.app != nil else { return }
            Desktop.listen(record: on)
            self.microphone = on
            slip_app_microphone(self.app, on)
        }
        guard on else { return use(false) }
        AVAudioApplication.requestRecordPermission { allowed in
            DispatchQueue.main.async {
                if allowed { use(true) } else { self.notice = Notice(text: "Slipstream may not record. The system's settings can change that.") }
            }
        }
    }

    // The clipboard and files

    /// Sends what was copied here since the last time. The system asks people when an app looks, so it only looks at what is new.
    func shareClip() {
        let clip = UIPasteboard.general
        guard connected, app != nil, store.prefs.clipboard, clip.changeCount != clipSeen else { return }
        if clip.hasImages {
            // Whether there may be images is known a moment later.
            guard takesImages else { return }
            clipSeen = clip.changeCount
            if let png = clip.data(forPasteboardType: UTType.png.identifier) ?? clip.image?.pngData() {
                png.withUnsafeBytes { slip_app_copy_image(app, $0.bindMemory(to: UInt8.self).baseAddress, $0.count) }
            }
        } else if clip.hasStrings {
            clipSeen = clip.changeCount
            if let text = clip.string { slip_app_copy_text(app, text) }
        }
    }

    /// Sends copies of chosen files, which are the app's own.
    func send(_ files: [URL]) {
        guard !files.isEmpty else { return }
        if live { slip_app_send_files(app, files.map(\.path).joined(separator: "\n")) } else { unsent += files }
    }
}
