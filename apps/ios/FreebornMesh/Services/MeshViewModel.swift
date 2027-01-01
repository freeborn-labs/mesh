import Foundation
import NetworkExtension
import SwiftUI

@MainActor
final class MeshViewModel: ObservableObject, WeaveEventListener {
    @Published var status: MeshStatus
    @Published var peers: [PeerInfo] = []
    @Published var selectedPeerId: String?
    @Published var messages: [MessageRecord] = []
    @Published var storageMode: StorageMode = .encrypted
    @Published var lastError: String?

    private let bridge: WeaveBridge

    init(bridge: WeaveBridge = .shared) {
        self.bridge = bridge
        self.status = bridge.getStatus()
        bridge.listener = self
        try? bridge.initialize(storageMode: storageMode)
        refresh()
    }

    func refresh() {
        status = bridge.getStatus()
        peers = bridge.listPeers()
        if let current = selectedPeerId, peers.contains(where: { $0.id == current }) {
            messages = bridge.listMessages(peerId: current)
        } else {
            selectedPeerId = peers.first?.id
            messages = selectedPeerId.map { bridge.listMessages(peerId: $0) } ?? []
        }
    }

    func toggleTunnel() {
        if status.tunnelRunning {
            bridge.stopTunnel()
        } else {
            configureAndStartTunnel()
        }
        refresh()
    }

    private func configureAndStartTunnel() {
        NETunnelProviderManager.loadAllFromPreferences { [weak self] managers, error in
            if let error {
                Task { @MainActor in self?.lastError = error.localizedDescription }
                return
            }
            let manager = managers?.first ?? NETunnelProviderManager()
            let proto = NETunnelProviderProtocol()
            proto.providerBundleIdentifier = kTunnelBundleIdentifier
            proto.serverAddress = "Freeborn Mesh"
            manager.protocolConfiguration = proto
            manager.localizedDescription = "Freeborn Mesh"
            manager.isEnabled = true

            manager.saveToPreferences { saveError in
                if let saveError {
                    Task { @MainActor in self?.lastError = saveError.localizedDescription }
                    return
                }
                do {
                    try manager.connection.startVPNTunnel()
                    Task { @MainActor in
                        self?.bridge.startTunnel(tunFd: -1)
                        self?.refresh()
                    }
                } catch {
                    Task { @MainActor in self?.lastError = error.localizedDescription }
                }
            }
        }
    }

    func pairPeer(_ code: String) {
        do {
            let peer = try bridge.pairPeer(code)
            selectedPeerId = peer.id
            lastError = nil
            refresh()
        } catch {
            lastError = error.localizedDescription
        }
    }

    func renamePeer(id: String, name: String) {
        bridge.renamePeer(id: id, name: name)
        refresh()
    }

    func removePeer(id: String) {
        bridge.removePeer(id: id)
        refresh()
    }

    func selectPeer(_ peerId: String) {
        selectedPeerId = peerId
        messages = bridge.listMessages(peerId: peerId)
    }

    func sendMessage(_ body: String) {
        guard let peerId = selectedPeerId else { return }
        let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        _ = bridge.sendMessage(peerId: peerId, body: trimmed)
        refresh()
    }

    func clearMessages(peerId: String?) {
        bridge.clearMessages(peerId: peerId)
        refresh()
    }

    func setRelayMode(_ enabled: Bool) {
        bridge.setRelayMode(enabled: enabled)
        refresh()
    }

    nonisolated func onStatusChanged(_ status: MeshStatus) {
        Task { @MainActor in self.status = status }
    }

    nonisolated func onMessageReceived(_ message: MessageRecord) {
        Task { @MainActor in
            if message.peerId == self.selectedPeerId {
                self.refresh()
            }
        }
    }

    nonisolated func onError(_ message: String) {
        Task { @MainActor in self.lastError = message }
    }
}
