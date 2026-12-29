import SwiftUI
import UIKit

/// Shows the desktop, and takes fingers, mice, and keyboards.
final class DesktopUIView: UIView, UIKeyInput, UIPointerInteractionDelegate {
    override class var layerClass: AnyClass { CAMetalLayer.self }
    private let desktop: Desktop
    private var ids: [ObjectIdentifier: Int64] = [:]
    private var lastId: Int64 = 0
    private var buttons: UIEvent.ButtonMask = []
    private var wheel = CGPoint.zero
    private lazy var row = KeyRow(desktop)

    init(_ desktop: Desktop) {
        self.desktop = desktop
        super.init(frame: .zero)
        backgroundColor = .black
        isMultipleTouchEnabled = true
        isAccessibilityElement = true
        accessibilityIdentifier = "desktop"
        accessibilityLabel = "Remote desktop"
        accessibilityTraits = .allowsDirectInteraction
        addGestureRecognizer(UIHoverGestureRecognizer(target: self, action: #selector(hovered)))
        let scroll = UIPanGestureRecognizer(target: self, action: #selector(scrolled))
        scroll.allowedScrollTypesMask = .all
        // Only wheels and touchpads. Fingers are for the Rust part.
        scroll.allowedTouchTypes = []
        addGestureRecognizer(scroll)
        addInteraction(UIPointerInteraction(delegate: self))
        let center = NotificationCenter.default
        center.addObserver(self, selector: #selector(leave), name: UIApplication.didEnterBackgroundNotification, object: nil)
        center.addObserver(self, selector: #selector(enter), name: UIApplication.willEnterForegroundNotification, object: nil)
        center.addObserver(self, selector: #selector(active), name: UIApplication.didBecomeActiveNotification, object: nil)
        center.addObserver(self, selector: #selector(inactive), name: UIApplication.willResignActiveNotification, object: nil)
        center.addObserver(self, selector: #selector(keyboard), name: UIResponder.keyboardWillChangeFrameNotification, object: nil)
        center.addObserver(self, selector: #selector(copied), name: UIPasteboard.changedNotification, object: nil)
    }
    required init?(coder: NSCoder) { fatalError("made in code only") }

    private var scale: CGFloat { window?.screen.nativeScale ?? traitCollection.displayScale }

    override func layoutSubviews() {
        super.layoutSubviews()
        enter()
    }
    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil { desktop.hide() } else { becomeFirstResponder() }
    }

    // Nothing may be drawn while the app is in the background.
    @objc private func leave() { desktop.hide() }
    @objc private func enter() {
        guard window != nil, let l = layer as? CAMetalLayer else { return }
        l.contentsScale = scale
        desktop.show(on: l, size: CGSize(width: bounds.width * scale, height: bounds.height * scale))
    }
    @objc private func active() { desktop.shareClip() }
    @objc private func inactive() { desktop.releaseAll() }
    @objc private func copied() { desktop.shareClip() }

    // Fingers and mice

    private func place(_ p: CGPoint) -> CGPoint { CGPoint(x: p.x * scale, y: p.y * scale) }

    private func pass(_ touches: Set<UITouch>, _ phase: Int32, _ event: UIEvent?) {
        for t in touches {
            let at = place(t.preciseLocation(in: self))
            if t.type == .indirectPointer {
                desktop.mouse(at)
                press(phase >= 2 ? [] : event?.buttonMask ?? .primary)
                continue
            }
            let key = ObjectIdentifier(t)
            if phase == 0 {
                lastId += 1
                ids[key] = lastId
            }
            guard let id = ids[key] else { continue }
            desktop.touch(phase, id, at)
            if phase >= 2 { ids[key] = nil }
        }
    }
    private func press(_ now: UIEvent.ButtonMask) {
        for (i, b) in [UIEvent.ButtonMask.primary, .secondary, .button(3), .button(4), .button(5)].enumerated() where now.contains(b) != buttons.contains(b) {
            desktop.button(Int32(i), now.contains(b))
        }
        buttons = now
    }
    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) { pass(touches, 0, event) }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) { pass(touches, 1, event) }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) { pass(touches, 2, event) }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) { pass(touches, 3, event) }

    @objc private func hovered(_ g: UIHoverGestureRecognizer) {
        if g.state == .began || g.state == .changed { desktop.mouse(place(g.location(in: self))) }
    }
    @objc private func scrolled(_ g: UIPanGestureRecognizer) {
        let t = g.translation(in: self)
        g.setTranslation(.zero, in: self)
        // The content goes with the fingers. 120 units are one notch, about 50 points.
        wheel.x -= t.x * 2.4
        wheel.y -= t.y * 2.4
        let whole = CGPoint(x: wheel.x.rounded(.towardZero), y: wheel.y.rounded(.towardZero))
        wheel.x -= whole.x
        wheel.y -= whole.y
        if whole != .zero { desktop.wheel(whole.x, whole.y) }
    }
    /// The desktop's own pointer is drawn instead.
    func pointerInteraction(_ interaction: UIPointerInteraction, styleFor region: UIPointerRegion) -> UIPointerStyle? { .hidden() }

    // Keyboards

    /// Whether the keyboard on the screen is wanted. Real ones always work.
    var typing = false {
        didSet {
            if typing != oldValue { reloadInputViews() }
            if typing { becomeFirstResponder() }
        }
    }
    override var canBecomeFirstResponder: Bool { true }
    override var inputView: UIView? { typing ? nil : UIView(frame: .zero) }
    override var inputAccessoryView: UIView? { typing ? row : nil }

    var hasText: Bool { true }
    func insertText(_ text: String) { desktop.type(text) }
    func deleteBackward() { desktop.tap(14) }
    var autocorrectionType: UITextAutocorrectionType { get { .no } set {} }
    var autocapitalizationType: UITextAutocapitalizationType { get { .none } set {} }
    var spellCheckingType: UITextSpellCheckingType { get { .no } set {} }
    var smartQuotesType: UITextSmartQuotesType { get { .no } set {} }
    var smartDashesType: UITextSmartDashesType { get { .no } set {} }
    var smartInsertDeleteType: UITextSmartInsertDeleteType { get { .no } set {} }
    var keyboardType: UIKeyboardType { get { .asciiCapable } set {} }

    private func pass(_ presses: Set<UIPress>, _ pressed: Bool) -> Bool {
        let keys = presses.compactMap(\.key)
        keys.forEach { desktop.key($0.keyCode.rawValue, pressed) }
        return !keys.isEmpty
    }
    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) { if !pass(presses, true) { super.pressesBegan(presses, with: event) } }
    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) { if !pass(presses, false) { super.pressesEnded(presses, with: event) } }
    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) { if !pass(presses, false) { super.pressesCancelled(presses, with: event) } }

    @objc private func keyboard(_ n: Notification) {
        guard let frame = n.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect, let window else { return }
        let here = convert(window.convert(frame, from: window.screen.coordinateSpace), from: window)
        let covered = typing ? max(0, bounds.maxY - here.minY) : 0
        desktop.covered(covered * scale)
    }
}

/// Keys that keyboards on phones do not have.
final class KeyRow: UIInputView {
    init(_ desktop: Desktop) {
        super.init(frame: CGRect(x: 0, y: 0, width: 0, height: 46), inputViewStyle: .keyboard)
        let host = UIHostingController(rootView: KeyButtons(desktop: desktop))
        // Otherwise the keys move up by the space for the line at the bottom of the screen, which is not here.
        host.safeAreaRegions = []
        host.view.backgroundColor = .clear
        host.view.frame = bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        addSubview(host.view)
        self.host = host
    }
    required init?(coder: NSCoder) { fatalError("made in code only") }
    private var host: UIViewController?
}

private struct KeyButtons: View {
    let desktop: Desktop
    private static let moves: [(String, UInt16)] = [
        ("←", 105), ("↓", 108), ("↑", 103), ("→", 106), ("Del", 111), ("Home", 102), ("End", 107), ("PgUp", 104), ("PgDn", 109), ("Ins", 110),
    ]
    private static let functions: [(String, UInt16)] = (1...12).map { (n: Int) -> (String, UInt16) in ("F\(n)", UInt16(n <= 10 ? 58 + n : 76 + n)) }
    private static let keys = moves + functions

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                key("Esc") { desktop.tap(1) }
                key("Tab") { desktop.tap(15) }
                ForEach(Array(["Ctrl", "Alt", "Shift", "Win"].enumerated()), id: \.offset) { i, name in
                    key(name, held: desktop.modifiers & (1 << UInt32(i)) != 0) { desktop.modifier(UInt32(i)) }
                }
                ForEach(Self.keys, id: \.0) { name, code in key(name) { desktop.tap(code) } }
            }.padding(.horizontal, 6)
        }
    }

    private func key(_ name: String, held: Bool = false, press: @escaping () -> Void) -> some View {
        Button(action: press) {
            Text(name).frame(minWidth: 40, minHeight: 36).padding(.horizontal, 6)
                .background(held ? Color.accentColor : Color(.systemBackground).opacity(0.6), in: RoundedRectangle(cornerRadius: 7))
                .foregroundStyle(held ? Color.white : Color.primary)
        }
    }
}

struct DesktopView: UIViewRepresentable {
    let desktop: Desktop
    let typing: Bool

    func makeUIView(context: Context) -> DesktopUIView { DesktopUIView(desktop) }
    func updateUIView(_ view: DesktopUIView, context: Context) { view.typing = typing }
}
