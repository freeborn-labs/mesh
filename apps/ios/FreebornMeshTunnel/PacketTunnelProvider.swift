import NetworkExtension

/// `NEPacketTunnelProvider` extension backing the Freeborn Mesh iOS app.
///
/// Uses App Group `group.dev.freeborn.mesh` for shared state and enforces
/// `MobileResourceProfile.iosExtensionDefault` (32 MB target ceiling, strictly
/// under Apple's 50 MB NetworkExtension memory limit).
final class PacketTunnelProvider: NEPacketTunnelProvider {

    private let resourceProfile = MobileResourceProfile.iosExtensionDefault
    private lazy var bridge = WeaveBridge(profile: resourceProfile)

    override func startTunnel(
        options: [String: NSObject]?,
        completionHandler: @escaping (Error?) -> Void
    ) {
        let settings = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: "10.250.0.1")
        let ipv4 = NEIPv4Settings(addresses: ["10.250.0.2"], subnetMasks: ["255.255.255.0"])
        ipv4.includedRoutes = [NEIPv4Route(destinationAddress: "10.250.0.0", subnetMask: "255.255.255.0")]
        settings.ipv4Settings = ipv4
        settings.mtu = 1400

        setTunnelNetworkSettings(settings) { [weak self] error in
            if let error {
                completionHandler(error)
                return
            }
            guard let self else {
                completionHandler(nil)
                return
            }
            do {
                try self.bridge.initialize(stateDir: WeaveBridge.appGroupStateURL(), storageMode: .encrypted)
                // Pass tunnel fd / packetFlow adapter once WeaveFFI XCFramework is linked.
                self.bridge.startTunnel(tunFd: -1)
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
        _ = reason
        bridge.stopTunnel()
        completionHandler()
    }
}
