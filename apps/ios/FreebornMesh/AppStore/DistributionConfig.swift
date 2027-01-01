import Foundation

/// AppStore distribution configuration.
/// Strictly uses Apple's `NEPacketTunnelProvider` with zero direct daemon or privilege hooks.
public enum DistributionConfig {
    public static let flavorName = "AppStore"
    public static let backendLabel = "NetworkExtension (NEPacketTunnelProvider)"
    public static func prefersLocalDaemonSocket() -> Bool { false }
}
