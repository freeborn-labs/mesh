import SwiftUI

struct OverviewView: View {
    @EnvironmentObject private var vm: MeshViewModel

    var body: some View {
        NavigationStack {
            List {
                Section("Status") {
                    LabeledContent("Tunnel", value: vm.status.tunnelRunning ? "Active" : "Stopped")
                    LabeledContent("Mode", value: vm.status.relayModeEnabled ? "Relay (Fail-Closed)" : "Direct P2P")
                    LabeledContent("Backend", value: DistributionConfig.backendLabel)
                    LabeledContent("Distribution", value: DistributionConfig.flavorName)
                    LabeledContent("Local ID", value: vm.status.localIdentity)
                    LabeledContent("Peers", value: "\(vm.status.onlinePeerCount) / \(vm.status.peerCount) online")
                    LabeledContent("Extension RAM Cap", value: "\(vm.status.memoryBudgetMB) MB")
                }

                Section {
                    Button(vm.status.tunnelRunning ? "Stop Tunnel" : "Start Tunnel") {
                        vm.toggleTunnel()
                    }
                }

                if let error = vm.lastError {
                    Section("Error") {
                        Text(error).foregroundStyle(.red)
                    }
                }
            }
            .navigationTitle("Freeborn Mesh")
        }
    }
}
