import SwiftUI

struct DeckView: View {
    let client: DeckClient

    var body: some View {
        if let s = client.state {
            VStack(spacing: 16) {
                header(s)
                Grid(horizontalSpacing: 12, verticalSpacing: 12) {
                    ForEach(0..<s.rows, id: \.self) { r in
                        GridRow {
                            ForEach(0..<s.cols, id: \.self) { c in
                                KeyButton(key: s.key(at: r * s.cols + c)) {
                                    client.press(r * s.cols + c)
                                }
                            }
                        }
                    }
                }
                .frame(maxWidth: 900)
                Spacer(minLength: 0)
            }
            .padding()
        }
    }

    private func header(_ s: DeckState) -> some View {
        HStack {
            Label(client.status == .connected ? "연결됨" : "재연결 중…",
                  systemImage: client.status == .connected ? "circle.fill" : "circle.dotted")
                .foregroundStyle(client.status == .connected ? .green : .orange)
            Spacer()
            Text("\(s.pageName) · " + (s.devices.isEmpty ? "장치 없음" : s.devices.joined(separator: ", ")))
                .foregroundStyle(.secondary)
            Button("연결 해제") { client.disconnect() }
        }
        .font(.footnote)
    }
}

private struct KeyButton: View {
    let key: DeckState.Key?
    let action: () -> Void

    var body: some View {
        Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            action()
        } label: {
            RoundedRectangle(cornerRadius: 16)
                .fill(key?.swiftColor ?? Color(white: 0.07))
                .aspectRatio(1, contentMode: .fit)
                .overlay {
                    Text(key?.label ?? "")
                        .font(.system(.headline, design: .rounded))
                        .foregroundStyle(.white)
                        .multilineTextAlignment(.center)
                        .minimumScaleFactor(0.5)
                        .padding(6)
                }
        }
        .buttonStyle(PressStyle())
        .disabled(key == nil)
    }
}

private struct PressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.94 : 1)
            .animation(.easeOut(duration: 0.08), value: configuration.isPressed)
    }
}
