import SwiftUI

struct ConnectView: View {
    let client: DeckClient
    @Binding var host: String
    @Binding var token: String

    var body: some View {
        NavigationStack {
            Form {
                Section("호스트") {
                    TextField("주소 예: 192.168.0.10:7878", text: $host)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(.URL)
                    SecureField("페어링 토큰", text: $token)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                }
                Section {
                    Button(client.status == .connecting ? "연결 중…" : "연결") {
                        client.connect(host: host.trimmingCharacters(in: .whitespaces),
                                       token: token.trimmingCharacters(in: .whitespaces))
                    }
                    .disabled(host.isEmpty || token.isEmpty || client.status == .connecting)
                } footer: {
                    VStack(alignment: .leading, spacing: 6) {
                        if let e = client.lastError { Text(e).foregroundStyle(.red) }
                        Text("PC에서 `OPENDECK_LAN=1`(앱) 또는 `opendeckd --lan`으로 실행하고, 출력된 토큰(~/.opendeckos/token)을 입력하세요.")
                    }
                }
            }
            .navigationTitle("OpenDeck OS")
        }
    }
}
