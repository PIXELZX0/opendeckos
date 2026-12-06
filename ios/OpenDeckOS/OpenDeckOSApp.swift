import SwiftUI

@main
struct OpenDeckOSApp: App {
    @State private var client = DeckClient()
    @AppStorage("host") private var host = ""
    @AppStorage("token") private var token = ""

    var body: some Scene {
        WindowGroup {
            Group {
                if client.state == nil {
                    ConnectView(client: client, host: $host, token: $token)
                } else {
                    DeckView(client: client)
                }
            }
            .preferredColorScheme(.dark)
            .task {
                if !host.isEmpty, !token.isEmpty { client.connect(host: host, token: token) }
            }
        }
    }
}
