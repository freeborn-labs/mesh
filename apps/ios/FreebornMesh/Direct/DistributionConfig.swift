import Foundation

/// Opt-in direct/sideload distribution configuration (isolated from `AppStore`).
/// Checks whether a local `freeborn-meshd` Unix socket is present before falling
/// back to Apple's `NEPacketTunnelProvider`.
public enum DistributionConfig {
    public static let flavorName = "Direct"
    public static let rootlessSocketPath = "/var/jb/var/run/freeborn-meshd.sock"
    public static let rootfulSocketPath = "/var/run/freeborn-meshd.sock"

    public static func activeDaemonSocketPath() -> String? {
        let fm = FileManager.default
        if fm.fileExists(atPath: rootlessSocketPath) {
            return rootlessSocketPath
        }
        if fm.fileExists(atPath: rootfulSocketPath) {
            return rootfulSocketPath
        }
        return nil
    }

    public static func prefersLocalDaemonSocket() -> Bool {
        activeDaemonSocketPath() != nil
    }

    public static var backendLabel: String {
        if activeDaemonSocketPath() != nil {
            return "Local Daemon Socket"
        }
        return "NetworkExtension (fallback)"
    }
}
