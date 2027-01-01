import Foundation
import NetworkExtension
import Tauri
import UIKit

enum WeaveVpnConstants {
    static let appGroupIdentifier = "group.dev.freeborn.mesh"
    static let tunnelBundleIdentifier = "dev.freeborn.mesh.PacketTunnel"
    static let defaultTunMtu: Int = 1280
    static let memoryCeilingBytes: UInt64 = 50 * 1024 * 1024
}

struct StartVpnArgs: Decodable {
    let relayEndpoint: String?
    let mtu: Int?
    let storageMode: String?
    let stateDir: String?
}

struct VpnStatePayload: Encodable {
    let status: String
    let backend: String
    let tunActive: Bool
    let relayEnabled: Bool
    let estimatedMemoryBytes: UInt64
    let memoryCeilingBytes: UInt64
    let lastError: String?
}

/// Tauri v2 iOS plugin managing `NETunnelProviderManager` backed by the
/// `group.dev.freeborn.mesh` App Group container.
///
/// Store-safe implementation: contains zero elevated-privilege or daemon hooks.
@objc public class WeaveVpnPlugin: Plugin {
    @objc public func startVpn(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(StartVpnArgs.self)
        loadOrCreateManager { result in
            switch result {
            case .failure(let error):
                invoke.reject(error.localizedDescription)
            case .success(let manager):
                let proto = (manager.protocolConfiguration as? NETunnelProviderProtocol)
                    ?? NETunnelProviderProtocol()
                proto.providerBundleIdentifier = WeaveVpnConstants.tunnelBundleIdentifier
                proto.serverAddress = args.relayEndpoint ?? "mesh.local"

                var config: [String: Any] = [
                    "mtu": args.mtu ?? WeaveVpnConstants.defaultTunMtu,
                    "storageMode": args.storageMode ?? "encrypted",
                ]
                if let relayEndpoint = args.relayEndpoint {
                    config["relayEndpoint"] = relayEndpoint
                }
                if let stateDir = args.stateDir {
                    config["stateDir"] = stateDir
                } else if let groupUrl = FileManager.default.containerURL(
                    forSecurityApplicationGroupIdentifier: WeaveVpnConstants.appGroupIdentifier
                ) {
                    config["stateDir"] = groupUrl.appendingPathComponent("weave-state").path
                }
                proto.providerConfiguration = config

                manager.protocolConfiguration = proto
                manager.localizedDescription = "Freeborn Mesh"
                manager.isEnabled = true

                manager.saveToPreferences { saveError in
                    if let saveError {
                        invoke.reject(saveError.localizedDescription)
                        return
                    }
                    do {
                        try manager.connection.startVPNTunnel()
                        let payload = Self.statePayload(
                            from: manager.connection.status,
                            relayEnabled: args.relayEndpoint != nil,
                            lastError: nil
                        )
                        invoke.resolve(payload)
                    } catch {
                        invoke.reject(error.localizedDescription)
                    }
                }
            }
        }
    }

    @objc public func stopVpn(_ invoke: Invoke) {
        NETunnelProviderManager.loadAllFromPreferences { managers, error in
            if let error {
                invoke.reject(error.localizedDescription)
                return
            }
            managers?
                .filter {
                    ($0.protocolConfiguration as? NETunnelProviderProtocol)?
                        .providerBundleIdentifier == WeaveVpnConstants.tunnelBundleIdentifier
                }
                .forEach { $0.connection.stopVPNTunnel() }
            invoke.resolve(
                VpnStatePayload(
                    status: "disconnected",
                    backend: "iosPacketTunnel",
                    tunActive: false,
                    relayEnabled: false,
                    estimatedMemoryBytes: 0,
                    memoryCeilingBytes: WeaveVpnConstants.memoryCeilingBytes,
                    lastError: nil
                )
            )
        }
    }

    @objc public func getVpnState(_ invoke: Invoke) {
        NETunnelProviderManager.loadAllFromPreferences { managers, error in
            if let error {
                invoke.reject(error.localizedDescription)
                return
            }
            let manager = managers?.first {
                ($0.protocolConfiguration as? NETunnelProviderProtocol)?
                    .providerBundleIdentifier == WeaveVpnConstants.tunnelBundleIdentifier
            }
            let status = manager?.connection.status ?? .disconnected
            let relayConfigured = ((manager?.protocolConfiguration as? NETunnelProviderProtocol)?
                .providerConfiguration?["relayEndpoint"] as? String) != nil
            invoke.resolve(
                Self.statePayload(
                    from: status,
                    relayEnabled: status == .connected && relayConfigured,
                    lastError: nil
                )
            )
        }
    }

    @objc public func isRootDaemonAvailable(_ invoke: Invoke) {
        invoke.resolve(["value": false])
    }

    private func loadOrCreateManager(
        completion: @escaping (Result<NETunnelProviderManager, Error>) -> Void
    ) {
        NETunnelProviderManager.loadAllFromPreferences { managers, error in
            if let error {
                completion(.failure(error))
                return
            }
            if let existing = managers?.first(where: {
                ($0.protocolConfiguration as? NETunnelProviderProtocol)?
                    .providerBundleIdentifier == WeaveVpnConstants.tunnelBundleIdentifier
            }) {
                completion(.success(existing))
                return
            }
            completion(.success(NETunnelProviderManager()))
        }
    }

    private static func statePayload(
        from status: NEVPNStatus,
        relayEnabled: Bool,
        lastError: String?
    ) -> VpnStatePayload {
        let stateString: String
        let active: Bool
        switch status {
        case .connected:
            stateString = "connected"
            active = true
        case .connecting, .reasserting:
            stateString = "connecting"
            active = false
        case .disconnecting:
            stateString = "disconnecting"
            active = false
        case .invalid:
            stateString = "error"
            active = false
        case .disconnected:
            stateString = "disconnected"
            active = false
        @unknown default:
            stateString = "disconnected"
            active = false
        }

        return VpnStatePayload(
            status: stateString,
            backend: "iosPacketTunnel",
            tunActive: active,
            relayEnabled: active && relayEnabled,
            estimatedMemoryBytes: 0,
            memoryCeilingBytes: WeaveVpnConstants.memoryCeilingBytes,
            lastError: lastError
        )
    }
}

@_cdecl("init_plugin_weave_vpn")
func initPlugin() -> Plugin {
    return WeaveVpnPlugin()
}
