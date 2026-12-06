import XCTest
@testable import OpenDeckOS

final class ProtocolTests: XCTestCase {
    func testDecodeHostState() throws {
        let json = #"{"type":"state","cols":5,"rows":3,"page":0,"page_name":"Home","keys":[{"index":0,"label":"Docs","color":[30,90,200]}],"devices":["Elgato Stream Deck MK.2"]}"#
        let s = try JSONDecoder().decode(DeckState.self, from: Data(json.utf8))
        XCTAssertEqual(s.cols, 5)
        XCTAssertEqual(s.pageName, "Home")
        XCTAssertEqual(s.key(at: 0)?.label, "Docs")
        XCTAssertNil(s.key(at: 1))
    }

    @MainActor
    func testURLBuilding() {
        XCTAssertEqual(DeckClient.url(host: "192.168.0.10:9000", token: "abc")?.absoluteString,
                       "ws://192.168.0.10:9000/ws?token=abc")
        XCTAssertEqual(DeckClient.url(host: "mac.local", token: "t")?.port, 7878)
        XCTAssertNil(DeckClient.url(host: "", token: "t"))
    }
}
