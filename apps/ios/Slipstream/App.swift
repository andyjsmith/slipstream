import SwiftUI

@main
struct SlipstreamApp: App {
    @State private var store = Store()
    @State private var desktop: Desktop?

    var body: some Scene {
        WindowGroup {
            Group {
                if let desktop {
                    DesktopScreen(desktop: desktop, store: store) { close() }.id(ObjectIdentifier(desktop))
                } else {
                    Home(store: store, open: open)
                }
            }
            .onOpenURL(perform: follow)
        }
    }

    private func open(_ c: Computer) {
        close()
        let screen = UIScreen.main
        let p = store.prefs
        desktop = Desktop(c, store: store, shape: p.matchScreen ? Shape(pixels: screen.nativeBounds.size, density: screen.nativeScale, sizes: p.sizes) : Shape(), density: screen.nativeScale)
        UIApplication.shared.isIdleTimerDisabled = true
    }

    private func close() {
        desktop?.close()
        desktop = nil
        UIApplication.shared.isIdleTimerDisabled = false
    }

    /// Opens links such as slip://office. Only the address counts: a web page must not decide more.
    private func follow(_ url: URL) {
        guard url.scheme == "slip", url.user() == nil else { return }
        let address = String(url.absoluteString.dropFirst("slip://".count)).trimmingCharacters(in: ["/"])
        guard !address.isEmpty else { return }
        let known = store.computers.first { $0.bare.trimmingCharacters(in: ["/"]).lowercased() == address.lowercased() }
        open(known ?? Computer(address: address))
    }
}
