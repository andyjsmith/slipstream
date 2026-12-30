import Foundation
import Observation
import Security

struct Computer: Codable, Identifiable, Equatable {
    var id = UUID()
    var name = ""
    var address = ""
    var user = ""
    /// Nil takes the one of the settings.
    var fit: Fit?

    var bare: String { address.hasPrefix("slip://") ? String(address.dropFirst(7)) : address }
    var title: String { name.isEmpty ? bare : name }
}

enum Sizes: Int, Codable, CaseIterable {
    case small, automatic, large
    var title: String { ["Small", "Automatic", "Large"][rawValue] }
    var more: Int { [-50, 0, 50][rawValue] }
}

/// Which size a desktop has. The numbers are those of the native half.
enum Fit: Int, Codable, CaseIterable {
    case automatic, device, host
    var title: String { ["Automatic", "Always resize", "Never resize"][rawValue] }
    var about: String {
        ["Computers with a monitor keep their resolution. Others, such as virtual machines, get the size of this device.",
         "The desktop always gets the size of this device, where the host can do that.",
         "The desktop keeps its resolution, and is shown smaller or larger."][rawValue]
    }
}

struct Prefs: Codable, Equatable {
    var touchpad = true
    var fit = Fit.automatic
    var sizes = Sizes.automatic
    var fps = 0
    var quality = 75.0
    var mbps = 0
    var mode = 0
    var sound = true
    var clipboard = true
    var stats = false
}

/// What to ask the host for: width, height, and percent.
struct Shape: Equatable {
    var width = 0, height = 0, scale = 0

    /// The longest side that is worth its bandwidth on a display of this size.
    static let longest = 2560.0

    init() {}

    /// A desktop as wide as the device is long, so that turning it does not rearrange the windows there.
    init(pixels: CGSize, density: Double, sizes: Sizes) {
        let (long, short) = (max(pixels.width, pixels.height), min(pixels.width, pixels.height))
        let less = min(1, Shape.longest / long)
        let even = { (n: Double) in max(200, Int((n * less).rounded())) / 2 * 2 }
        // As large as in other apps, but with room for a window about as wide as on a small laptop.
        let scale = Int((min(density * less * 100, long * less / 1280 * 100) / 25).rounded()) * 25 + sizes.more
        (width, height, self.scale) = (even(long), even(short), min(300, max(100, scale)))
    }
}

@Observable
final class Store {
    private(set) var computers: [Computer] = Store.load("computers") ?? []
    var prefs: Prefs = Store.load("prefs") ?? Prefs() {
        didSet { Store.save("prefs", prefs) }
    }

    private static func load<T: Decodable>(_ name: String) -> T? {
        UserDefaults.standard.data(forKey: name).flatMap { try? JSONDecoder().decode(T.self, from: $0) }
    }
    private static func save<T: Encodable>(_ name: String, _ value: T) {
        UserDefaults.standard.set(try? JSONEncoder().encode(value), forKey: name)
    }
    private func write(_ all: [Computer]) {
        computers = all
        Store.save("computers", all)
    }

    func put(_ c: Computer) {
        var all = computers
        if let i = all.firstIndex(where: { $0.id == c.id }) { all[i] = c } else { all.append(c) }
        write(all)
    }

    func remove(_ c: Computer) {
        write(computers.filter { $0.id != c.id })
        setPassword(c.id, nil)
        // Another entry may be for the same host.
        if !computers.contains(where: { slip_app_same_host($0.address, c.address) }) { slip_app_forget(c.address) }
    }

    /// Puts it first in the list.
    func used(_ id: UUID) {
        guard let c = computers.first(where: { $0.id == id }) else { return }
        write([c] + computers.filter { $0.id != id })
    }

    // Passwords are in the device's keychain, and stay on the device.

    private func query(_ id: UUID) -> [CFString: Any] {
        [kSecClass: kSecClassGenericPassword, kSecAttrService: "Slipstream", kSecAttrAccount: id.uuidString]
    }

    func setPassword(_ id: UUID, _ password: String?) {
        SecItemDelete(query(id) as CFDictionary)
        guard let password, !password.isEmpty else { return }
        var item = query(id)
        item[kSecValueData] = Data(password.utf8)
        item[kSecAttrAccessible] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        SecItemAdd(item as CFDictionary, nil)
    }

    func password(_ id: UUID) -> String? {
        var item = query(id)
        item[kSecReturnData] = true
        var out: CFTypeRef?
        guard SecItemCopyMatching(item as CFDictionary, &out) == errSecSuccess, let data = out as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }
}
