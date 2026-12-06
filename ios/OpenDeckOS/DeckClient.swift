import Foundation
import Observation

/// WebSocket client for an OpenDeck OS host. Reconnects automatically.
@MainActor
@Observable
final class DeckClient {
    enum Status { case disconnected, connecting, connected }

    private(set) var status: Status = .disconnected
    private(set) var state: DeckState?
    private(set) var lastError: String?

    private var task: URLSessionWebSocketTask?
    private var retry: Task<Void, Never>?
    private var target: (host: String, token: String)?

    static func url(host: String, token: String) -> URL? {
        var c = URLComponents()
        c.scheme = "ws"
        let parts = host.split(separator: ":", maxSplits: 1).map(String.init)
        guard let name = parts.first, !name.isEmpty else { return nil }
        c.host = name
        c.port = parts.count > 1 ? Int(parts[1]) : 7878
        c.path = "/ws"
        c.queryItems = [URLQueryItem(name: "token", value: token)]
        return c.url
    }

    func connect(host: String, token: String) {
        disconnect()
        target = (host, token)
        open()
    }

    func disconnect() {
        retry?.cancel()
        task?.cancel(with: .goingAway, reason: nil)
        task = nil
        target = nil
        status = .disconnected
    }

    func press(_ key: Int) {
        let payload = #"{"type":"press","key":\#(key)}"#
        task?.send(.string(payload)) { _ in }
    }

    private func open() {
        guard let t = target, let url = Self.url(host: t.host, token: t.token) else {
            lastError = "주소 형식이 올바르지 않습니다"
            return
        }
        status = .connecting
        let ws = URLSession.shared.webSocketTask(with: url)
        task = ws
        ws.resume()
        receive(ws)
    }

    private func receive(_ ws: URLSessionWebSocketTask) {
        ws.receive { [weak self] result in
            Task { @MainActor in
                guard let self, self.task === ws else { return }
                switch result {
                case .success(let msg):
                    if case .string(let s) = msg,
                       let st = try? JSONDecoder().decode(DeckState.self, from: Data(s.utf8)) {
                        self.state = st
                        self.status = .connected
                        self.lastError = nil
                    }
                    self.receive(ws)
                case .failure(let err):
                    self.status = .disconnected
                    self.lastError = err.localizedDescription
                    self.scheduleRetry()
                }
            }
        }
    }

    private func scheduleRetry() {
        retry?.cancel()
        retry = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2))
            guard !Task.isCancelled else { return }
            self?.open()
        }
    }
}
