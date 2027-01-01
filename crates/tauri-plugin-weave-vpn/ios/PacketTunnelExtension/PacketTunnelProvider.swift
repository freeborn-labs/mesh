import Foundation
import NetworkExtension

/// iOS NetworkExtension packet tunnel hosting `weave-ffi` under the strict
/// 50 MiB extension memory ceiling (`MobileResourceProfile::ios_extension()`).
///
/// Drop the UniFFI-generated `weave_ffi.swift` + `WeaveFfiFFI.xcframework` into
/// this target and replace `WeavePacketTunnelBridge` calls with `WeaveEngine`.
final class PacketTunnelProvider: NEPacketTunnelProvider {
    private static let appGroupIdentifier = "group.dev.freeborn.mesh"
    private static let defaultTunMtu = 1280
    private static let memoryCeilingBytes: UInt64 = 50 * 1024 * 1024

    override func startTunnel(
        options: [String: NSObject]?,
        completionHandler: @escaping (Error?) -> Void
    ) {
        let providerConfig = (protocolConfiguration as? NETunnelProviderProtocol)?
            .providerConfiguration
        let requestedMtu = (providerConfig?["mtu"] as? Int) ?? Self.defaultTunMtu
        let boundedMtu = min(max(requestedMtu, 576), 9000)

        let settings = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: "10.77.0.1")
        settings.mtu = NSNumber(value: boundedMtu)

        let ipv4 = NEIPv4Settings(addresses: ["10.77.0.2"], subnetMasks: ["255.255.255.255"])
        settings.ipv4Settings = ipv4

        let ipv6 = NEIPv6Settings(addresses: ["fd77:4642::2"], networkPrefixLengths: [128])
        settings.ipv6Settings = ipv6

        setTunnelNetworkSettings(settings) { [weak self] error in
            if let error {
                completionHandler(error)
                return
            }
            guard let self else {
                completionHandler(nil)
                return
            }
            let stateDir = (providerConfig?["stateDir"] as? String)
                ?? self.defaultStateDirectoryPath()
            let relayEndpoint = providerConfig?["relayEndpoint"] as? String
            let storageMode = (providerConfig?["storageMode"] as? String) ?? "encrypted"

            do {
                try self.bootstrapWeaveEngine(
                    stateDir: stateDir,
                    storageMode: storageMode,
                    relayEndpoint: relayEndpoint
                )
                completionHandler(nil)
            } catch {
                completionHandler(error)
            }
        }
    }

    override func stopTunnel(
        with reason: NEProviderStopReason,
        completionHandler: @escaping () -> Void
    ) {
        // Call `try? engine.stopTunnel()` (returns `EngineStatus`) when UniFFI bindings are linked.
        completionHandler()
    }

    private func defaultStateDirectoryPath() -> String {
        if let container = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: Self.appGroupIdentifier
        ) {
            return container.appendingPathComponent("weave-state").path
        }
        return NSTemporaryDirectory().appending("weave-state")
    }

    private func bootstrapWeaveEngine(
        stateDir: String,
        storageMode: String,
        relayEndpoint: String?
    ) throws {
        try FileManager.default.createDirectory(
            atPath: stateDir,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700]
        )

        // Hook point for UniFFI `WeaveEngine.init(stateDir:storageMode:socketProtector:)`:
        // - `storageMode` maps to `StorageMode` (`.encrypted`, `.ramOnly`, `.unencrypted`).
        // - `WeaveEngine.init` defaults to `MobileResourceProfile::ios_extension()`
        //   (`worker_threads: 1`, `packet_ring_slots: 64`, `packet_buffer_bytes: 1400`,
        //   `max_messages_per_peer: 100`, `max_cached_peers: 32`, `max_message_bytes: 1800`),
        //   keeping estimated RAM strictly below `Self.memoryCeilingBytes` (50 MiB).
        // - Call `try engine.configureRelay(endpoint: relayEndpoint)` (-> `EngineStatus`) and
        //   `try engine.setRelayMode(enabled: relayEndpoint != nil)` (-> `EngineStatus`,
        //   fail-closed: throws `WeaveFfiError.RelayUnavailable` if no endpoint is configured).
        // - Pass `packetFlow` tunnel fd into `try engine.startTunnel(tunFd:)` (-> `EngineStatus`).
        _ = (storageMode, relayEndpoint, Self.memoryCeilingBytes)
    }
}
