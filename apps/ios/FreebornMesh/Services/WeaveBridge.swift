import Foundation

public protocol WeaveEventListener: AnyObject {
    func onStatusChanged(_ status: MeshStatus)
    func onMessageReceived(_ message: MessageRecord)
    func onError(_ message: String)
}

/// Clean Swift adapter matching the `crates/weave-ffi` UniFFI contract.
///
/// Once bindings are generated via `crates/weave-ffi/bindings/generate-bindings.sh`,
/// drop the generated Swift files & XCFramework into `apps/ios/Generated/` and forward
/// these calls directly to `WeaveEngine` from `WeaveFFI` (mapping `EngineStatus.tunnelActive`,
/// `relayEnabled`, `localPeerId`, `pairedPeerCount`, `memoryCeilingBytes` and `WeaveFfiError`).
public final class WeaveBridge {
    public static let shared = WeaveBridge()

    private let profile: MobileResourceProfile
    private var localIdentity = "fb-ios-preview"
    private var tunnelRunning = false
    private var relayEndpoint: String?
    private var relayEnabled = false
    private var peers: [PeerInfo] = []
    private var messages: [MessageRecord] = []
    public weak var listener: WeaveEventListener?

    public init(profile: MobileResourceProfile = .iosExtensionDefault) {
        self.profile = profile
    }

    public static func appGroupStateURL() -> URL {
        if let container = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: kAppGroupIdentifier
        ) {
            return container.appendingPathComponent("state", isDirectory: true)
        }
        return FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("freeborn-mesh", isDirectory: true)
    }

    public func initialize(stateDir: URL? = nil, storageMode: StorageMode = .encrypted) throws {
        let dir = stateDir ?? Self.appGroupStateURL()
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        _ = storageMode
        emitStatus()
    }

    public func getLocalIdentity() -> String {
        localIdentity
    }

    public func listPeers() -> [PeerInfo] {
        peers
    }

    public func pairPeer(_ uriOrCode: String) throws -> PeerInfo {
        let trimmed = uriOrCode.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw NSError(domain: "dev.freeborn.mesh", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "Pairing code cannot be empty"
            ])
        }
        let peer = PeerInfo(
            id: "peer-\(peers.count + 1)",
            displayName: String(trimmed.prefix(24)),
            online: false,
            viaRelay: relayEnabled,
            latencyMs: nil
        )
        peers.append(peer)
        emitStatus()
        return peer
    }

    public func renamePeer(id: String, name: String) {
        if let idx = peers.firstIndex(where: { $0.id == id }) {
            peers[idx].displayName = name.trimmingCharacters(in: .whitespacesAndNewlines)
            emitStatus()
        }
    }

    public func removePeer(id: String) {
        peers.removeAll { $0.id == id }
        messages.removeAll { $0.peerId == id }
        emitStatus()
    }

    public func listMessages(peerId: String, limit: Int? = nil) -> [MessageRecord] {
        let cap = min(limit ?? profile.maxCachedMessagesPerPeer, profile.maxCachedMessagesPerPeer)
        let filtered = messages.filter { $0.peerId == peerId }
        return Array(filtered.suffix(max(1, cap)))
    }

    public func sendMessage(peerId: String, body: String) -> MessageRecord {
        let record = MessageRecord(
            id: UUID().uuidString,
            peerId: peerId,
            body: body,
            outgoing: true,
            timestampEpochSec: Int64(Date().timeIntervalSince1970)
        )
        messages.append(record)
        return record
    }

    public func clearMessages(peerId: String?) {
        if let peerId {
            messages.removeAll { $0.peerId == peerId }
        } else {
            messages.removeAll()
        }
    }

    public func configureRelay(endpoint: String?) {
        let trimmed = endpoint?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let trimmed, !trimmed.isEmpty {
            relayEndpoint = trimmed
        } else {
            relayEndpoint = nil
            relayEnabled = false
        }
        emitStatus()
    }

    public func setRelayMode(enabled: Bool) {
        // Fail-closed: mirrors `WeaveEngine::set_relay_mode` (`WeaveFfiError.RelayUnavailable`).
        if enabled && relayEndpoint == nil {
            relayEnabled = false
            listener?.onError("cannot enable relay mode without a configured relay endpoint")
            emitStatus()
            return
        }
        relayEnabled = enabled
        emitStatus()
    }

    public func startTunnel(tunFd: Int32) {
        _ = tunFd
        tunnelRunning = true
        emitStatus()
    }

    public func stopTunnel() {
        tunnelRunning = false
        emitStatus()
    }

    public func getStatus() -> MeshStatus {
        MeshStatus(
            tunnelRunning: tunnelRunning,
            relayModeEnabled: relayEnabled,
            localIdentity: localIdentity,
            activeBackend: tunnelRunning ? "NEPacketTunnelProvider (weave-ffi)" : "Idle",
            peerCount: peers.count,
            onlinePeerCount: peers.filter(\.online).count,
            memoryBudgetMB: profile.memoryBudgetBytes / (1024 * 1024)
        )
    }

    private func emitStatus() {
        listener?.onStatusChanged(getStatus())
    }
}
