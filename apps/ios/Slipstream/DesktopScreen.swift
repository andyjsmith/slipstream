import SwiftUI
import UIKit

struct DesktopScreen: View {
    let desktop: Desktop
    let store: Store
    let leave: () -> Void
    @State private var menu = false
    @State private var typing = false
    @State private var picking = false
    @State private var at = CGSize.zero
    @State private var dragged = CGSize.zero
    @State private var sharing: Shared?

    var body: some View {
        ZStack {
            DesktopView(desktop: desktop, typing: typing).ignoresSafeArea()
            if !desktop.live && desktop.question == nil {
                VStack(spacing: 16) {
                    ProgressView().tint(.white)
                    Text(desktop.status).foregroundStyle(.white).multilineTextAlignment(.center)
                    Button("Cancel", action: leave)
                }.padding(32)
            }
            VStack {
                if desktop.live { controls }
                Spacer()
                if let m = desktop.moving { transfer(m) }
                if let n = desktop.notice { notice(n) }
            }
            .padding(8)
            // The iPad has its own button for windows in the middle of the top, which would take the taps.
            .padding(.top, UIDevice.current.userInterfaceIdiom == .pad ? 32 : 0)
            if store.prefs.stats && desktop.live {
                TimelineView(.periodic(from: .now, by: 0.5)) { _ in
                    Text(desktop.stats()).font(.caption2.monospaced()).foregroundStyle(.white).padding(4).background(.black.opacity(0.6))
                }.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading).allowsHitTesting(false)
            }
        }
        .background(.black)
        .ignoresSafeArea(.keyboard)
        .statusBarHidden()
        .persistentSystemOverlays(.hidden)
        .defersSystemGestures(on: .all)
        .sheet(isPresented: $picking) { FilePicker { desktop.send($0) }.ignoresSafeArea() }
        .sheet(item: $sharing) { ShareSheet(files: $0.files).ignoresSafeArea() }
        .modifier(Questions(desktop: desktop, leave: leave))
    }

    /// A small button that can be moved out of the way, and what is behind it.
    private var controls: some View {
        HStack(spacing: 0) {
            if menu {
                tool("Keyboard", "keyboard") { typing.toggle(); menu = false }
                tool(desktop.touchpad ? "Touchpad. Change to direct touch" : "Direct touch. Change to touchpad", desktop.touchpad ? "cursorarrow" : "hand.tap") { desktop.useTouchpad(!desktop.touchpad) }
                Menu {
                    Picker("Desktop size", selection: Binding(get: { desktop.fit }, set: { desktop.useFit($0); menu = false })) {
                        Text("Automatic size").tag(Fit.automatic)
                        Text("Size of this device").tag(Fit.device)
                        Text("Its own size").tag(Fit.host)
                    }
                } label: { Image(systemName: "aspectratio").frame(width: 43, height: 38) }.accessibilityLabel("Desktop size").foregroundStyle(Color.primary)
                tool("Zoom", "plus.magnifyingglass") { desktop.zoom(); menu = false }
                if desktop.takesFiles { tool("Send files", "square.and.arrow.up") { picking = true; menu = false } }
                if desktop.takesMicrophone { tool(desktop.microphone ? "Stop sharing the microphone" : "Share the microphone", desktop.microphone ? "mic" : "mic.slash") { desktop.useMicrophone(!desktop.microphone) } }
                tool("Disconnect", "rectangle.portrait.and.arrow.right", leave)
                tool("Close the menu", "xmark") { menu = false }
            } else {
                tool("Menu", "ellipsis") { menu = true }
            }
        }
        .background(.regularMaterial, in: Capsule())
        .opacity(menu ? 1 : 0.6)
        .offset(x: at.width + dragged.width, y: at.height + dragged.height)
        .gesture(DragGesture().onChanged { dragged = $0.translation }.onEnded {
            at = CGSize(width: at.width + $0.translation.width, height: max(0, at.height + $0.translation.height))
            dragged = .zero
        })
    }

    private func tool(_ name: String, _ image: String, _ act: @escaping () -> Void) -> some View {
        Button(action: act) { Image(systemName: image).frame(width: 43, height: 38) }.accessibilityLabel(name).foregroundStyle(Color.primary)
    }

    private func transfer(_ m: Moving) -> some View {
        HStack {
            VStack(alignment: .leading) {
                Text("\(m.sending ? "Sending" : "Receiving") \(m.name)").lineLimit(1)
                ProgressView(value: min(100, m.percent), total: 100)
            }
            Button("Stop", systemImage: "xmark") { desktop.cancel(m.id) }.labelStyle(.iconOnly)
        }.padding().frame(maxWidth: 480).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
    }

    private func notice(_ n: Notice) -> some View {
        HStack {
            Text(n.text)
            if !n.files.isEmpty { Button("Save or share") { sharing = Shared(files: n.files); desktop.notice = nil }.bold() }
        }
        .padding().background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
        .task(id: n.id) {
            try? await Task.sleep(for: .seconds(n.files.isEmpty ? 4 : 12))
            if !Task.isCancelled && desktop.notice?.id == n.id { desktop.notice = nil }
        }
    }
}

private struct Shared: Identifiable {
    let id = UUID()
    let files: [URL]
}

private struct ShareSheet: UIViewControllerRepresentable {
    let files: [URL]
    func makeUIViewController(context: Context) -> UIActivityViewController { UIActivityViewController(activityItems: files, applicationActivities: nil) }
    func updateUIViewController(_ c: UIActivityViewController, context: Context) {}
}

/// Chooses files, and makes copies that the app may read.
private struct FilePicker: UIViewControllerRepresentable {
    let picked: ([URL]) -> Void
    func makeCoordinator() -> Chosen { Chosen(picked) }
    func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
        let c = UIDocumentPickerViewController(forOpeningContentTypes: [.item], asCopy: true)
        c.allowsMultipleSelection = true
        c.delegate = context.coordinator
        return c
    }
    func updateUIViewController(_ c: UIDocumentPickerViewController, context: Context) {}

    final class Chosen: NSObject, UIDocumentPickerDelegate {
        let picked: ([URL]) -> Void
        init(_ picked: @escaping ([URL]) -> Void) { self.picked = picked }
        func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) { picked(urls) }
    }
}

private struct Questions: ViewModifier {
    let desktop: Desktop
    let leave: () -> Void
    @State private var user = ""
    @State private var password = ""
    @State private var save = false

    func body(content: Content) -> some View {
        content.sheet(isPresented: .constant(desktop.question != nil)) {
            NavigationStack {
                Group {
                    switch desktop.question {
                    case .trust(let fingerprint, let changed): trust(fingerprint, changed)
                    case .login(let wrong): login(wrong)
                    case .again(let why): ended("Disconnected", why, again: true)
                    case .over(let why): ended("Not connected", why, again: false)
                    case nil: EmptyView()
                    }
                }.navigationBarTitleDisplayMode(.inline)
            }
            .presentationDetents([.medium, .large])
            .interactiveDismissDisabled()
        }
    }

    private func lines(_ fingerprint: String) -> String {
        let parts = fingerprint.split(whereSeparator: \.isWhitespace)
        return stride(from: 0, to: parts.count, by: 4).map { parts[$0..<min($0 + 4, parts.count)].joined(separator: " ") }.joined(separator: "\n")
    }

    private func trust(_ fingerprint: String, _ changed: Bool) -> some View {
        Form {
            Text(changed
                ? "\(desktop.computer.title) identifies itself differently than before. Somebody may have set it up again, or pretends to be it. Only go on if you know why."
                : "You connect to \(desktop.computer.title) for the first time. Compare this with the fingerprint that slip-host --show-key prints on that computer:")
            Text(lines(fingerprint)).font(.callout.monospaced()).textSelection(.enabled)
        }
        .navigationTitle(changed ? "This may be another computer" : "Is this the right computer?")
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Cancel", action: leave) }
            ToolbarItem(placement: .confirmationAction) { Button(changed ? "Trust it" : "Connect", action: desktop.trust) }
        }
    }

    private func login(_ wrong: String?) -> some View {
        Form {
            if let wrong { Text(wrong).foregroundStyle(.red) }
            TextField("User", text: $user).textContentType(.username).plain()
            SecureField("Password", text: $password).textContentType(.password)
            Toggle("Remember on this device", isOn: $save)
        }
        .navigationTitle("Log in to \(desktop.computer.title)")
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Cancel", action: leave) }
            ToolbarItem(placement: .confirmationAction) {
                Button("Log in") {
                    desktop.login(user: user.trimmed, password: password, save: save)
                    password = ""
                }.disabled(user.trimmed.isEmpty)
            }
        }
        .onAppear { if user.isEmpty { user = desktop.computer.user } }
    }

    private func ended(_ title: String, _ why: String, again: Bool) -> some View {
        Form { Text(why) }
            .navigationTitle(title)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Close", action: leave) }
                if again { ToolbarItem(placement: .confirmationAction) { Button("Connect again", action: desktop.again) } }
            }
    }
}
