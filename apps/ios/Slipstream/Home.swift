import SwiftUI

struct Home: View {
    let store: Store
    let open: (Computer) -> Void
    @State private var editing: Computer?
    @State private var settings = false

    var body: some View {
        NavigationStack {
            List {
                ForEach(store.computers) { c in
                    Button { open(c) } label: {
                        HStack(spacing: 14) {
                            Image(systemName: "desktopcomputer").font(.title2).foregroundStyle(.tint)
                            VStack(alignment: .leading) {
                                Text(c.title).font(.headline).foregroundStyle(Color.primary)
                                let under = [c.user, c.name.isEmpty ? "" : c.bare].filter { !$0.isEmpty }.joined(separator: " on ")
                                if !under.isEmpty { Text(under).font(.subheadline).foregroundStyle(Color.secondary) }
                            }
                        }
                    }
                    .swipeActions {
                        Button("Remove", role: .destructive) { store.remove(c) }
                        Button("Edit") { editing = c }
                    }
                    .contextMenu {
                        Button("Edit") { editing = c }
                        Button("Remove", role: .destructive) { store.remove(c) }
                    }
                }
            }
            .overlay {
                if store.computers.isEmpty {
                    ContentUnavailableView("No computers yet", systemImage: "desktopcomputer", description: Text("Add one that runs slip-host, by its name or address."))
                }
            }
            .navigationTitle("Slipstream")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) { Button("Settings", systemImage: "gearshape") { settings = true } }
                ToolbarItem(placement: .topBarTrailing) { Button("Add", systemImage: "plus") { editing = Computer() } }
            }
            .sheet(item: $editing) { Edit(store: store, computer: $0) }
            .sheet(isPresented: $settings) { SettingsView(store: store) }
        }
    }
}

private struct Edit: View {
    let store: Store
    @State var computer: Computer
    @State private var password = ""
    @State private var saved = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                TextField("Address, such as office or 192.168.1.20", text: $computer.address).keyboardType(.URL).plain()
                TextField("Name (optional)", text: $computer.name)
                TextField("User (optional)", text: $computer.user).plain()
                Section {
                    SecureField("Password (optional)", text: $password)
                } footer: {
                    Text(saved ? "One is saved. Type to replace it." : "Without one, you are asked each time.")
                }
                if saved { Button("Forget the password", role: .destructive) { store.setPassword(computer.id, nil); saved = false } }
            }
            .navigationTitle(store.computers.contains { $0.id == computer.id } ? "Edit" : "Add a computer")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        store.put(Computer(id: computer.id, name: computer.name.trimmed, address: computer.address.trimmed, user: computer.user.trimmed))
                        if !password.isEmpty { store.setPassword(computer.id, password) }
                        dismiss()
                    }.disabled(computer.address.trimmed.isEmpty)
                }
            }
            .onAppear { saved = store.password(computer.id) != nil }
        }
    }
}

private struct SettingsView: View {
    @Bindable var store: Store
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Picker("Touch", selection: $store.prefs.touchpad) {
                        Text("Touchpad").tag(true)
                        Text("Direct").tag(false)
                    }.pickerStyle(.segmented)
                } header: { Text("Touch") } footer: {
                    Text(store.prefs.touchpad ? "Your finger moves the pointer from wherever you touch." : "You click what you touch.")
                }
                Section {
                    Picker("Desktop size", selection: $store.prefs.fit) { ForEach(Fit.allCases, id: \.self) { Text($0.title) } }
                    if store.prefs.fit != .host {
                        Picker("Size of text and windows", selection: $store.prefs.sizes) { ForEach(Sizes.allCases, id: \.self) { Text($0.title) } }
                    }
                    Picker("What matters most", selection: $store.prefs.mode) {
                        Text("Speed").tag(0)
                        Text("Less work for the host").tag(1)
                        Text("Little data").tag(2)
                    }
                    Picker("Frame rate limit", selection: $store.prefs.fps) { ForEach([0, 30, 60, 120], id: \.self) { Text($0 == 0 ? "The host's" : "\($0) FPS") } }
                    Picker("Bandwidth limit", selection: $store.prefs.mbps) { ForEach([0, 5, 20, 50], id: \.self) { Text($0 == 0 ? "Automatic" : "\($0) Mbps") } }
                    VStack(alignment: .leading) {
                        Text("Sharpness of moving pictures: \(Int(store.prefs.quality))")
                        Slider(value: $store.prefs.quality, in: 10...100, step: 1)
                    }
                    Toggle("Show statistics", isOn: $store.prefs.stats)
                } header: { Text("Picture") } footer: { Text(store.prefs.fit.about + " The menu of a desktop can change it for that computer.") }
                Section {
                    Toggle("Sound", isOn: $store.prefs.sound)
                    Toggle("Clipboard", isOn: $store.prefs.clipboard)
                } header: { Text("Sharing") } footer: {
                    Text("What you copy on one side can be pasted on the other.\n\nSlipstream \(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? ""). Changes count from the next connection on.")
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}

extension String {
    var trimmed: String { trimmingCharacters(in: .whitespacesAndNewlines) }
}

extension View {
    /// For names and addresses, which are no words.
    func plain() -> some View { textInputAutocapitalization(.never).autocorrectionDisabled() }
}
