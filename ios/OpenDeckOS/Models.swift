import SwiftUI

/// Mirrors the host's `state` message (core/src/host.rs).
struct DeckState: Decodable, Equatable {
    struct Key: Decodable, Equatable, Identifiable {
        let index: Int
        let label: String
        let color: [UInt8]
        var id: Int { index }
        var swiftColor: Color {
            guard color.count == 3 else { return .gray }
            return Color(red: Double(color[0]) / 255, green: Double(color[1]) / 255, blue: Double(color[2]) / 255)
        }
    }
    let type: String
    let cols: Int
    let rows: Int
    let page: Int
    let pageName: String
    let keys: [Key]
    let devices: [String]

    enum CodingKeys: String, CodingKey {
        case type, cols, rows, page, keys, devices
        case pageName = "page_name"
    }

    func key(at index: Int) -> Key? { keys.first { $0.index == index } }
}
