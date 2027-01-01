import Foundation

public let kAppGroupIdentifier = "group.dev.freeborn.mesh"
public let kTunnelBundleIdentifier = "dev.freeborn.mesh.PacketTunnel"

/// Mirrors `weave_tun::MobileResourceProfile` to stay strictly under Apple's
/// 50 MB `NEPacketTunnelProvider` memory ceiling.
public struct MobileResourceProfile: Equatable, Sendable {
    public let workerThreads: Int
    public let packetRingCapacity: Int
    public let maxCachedMessagesPerPeer: Int
    public let memoryBudgetBytes: Int

    public static let iosExtensionDefault = MobileResourceProfile(
        workerThreads: 1,
        packetRingCapacity: 256,
        maxCachedMessagesPerPeer: 100,
        memoryBudgetBytes: 32 * 1024 * 1024 // 32 MB target ceiling (< 50 MB hard cap)
    )
}

public enum StorageMode: String, CaseIterable, Identifiable, Sendable {
    case encrypted = "ENCRYPTED"
    case ramOnly = "RAM_ONLY"
    case unencrypted = "UNENCRYPTED"

    public var id: String { rawValue }
}

public struct PeerInfo: Identifiable, Equatable, Sendable {
    public let id: String
    public var displayName: String
    public var online: Bool
    public var viaRelay: Bool
    public var latencyMs: Int64?
}

public struct MessageRecord: Identifiable, Equatable, Sendable {
    public let id: String
    public let peerId: String
    public let body: String
    public let outgoing: Bool
    public let timestampEpochSec: Int64
}

public struct MeshStatus: Equatable, Sendable {
    public var tunnelRunning: Bool
    public var relayModeEnabled: Bool
    public var localIdentity: String
    public var activeBackend: String
    public var peerCount: Int
    public var onlinePeerCount: Int
    public var memoryBudgetMB: Int
}
