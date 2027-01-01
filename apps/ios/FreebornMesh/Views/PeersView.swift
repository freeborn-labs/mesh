import SwiftUI

struct PeersView: View {
    @EnvironmentObject private var vm: MeshViewModel
    @State private var pairingCode = ""

    var body: some View {
        NavigationStack {
            List {
                Section("Add Peer") {
                    TextField("Pairing URI or code", text: $pairingCode)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    Button("Pair Peer") {
                        vm.pairPeer(pairingCode)
                        pairingCode = ""
                    }
                    .disabled(pairingCode.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }

                Section("Known Peers") {
                    if vm.peers.isEmpty {
                        Text("No peers paired yet.")
                            .foregroundStyle(.secondary)
                    } else {
                        ForEach(vm.peers) { peer in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(peer.displayName).font(.headline)
                                Text("\(peer.online ? "Online" : "Offline") · \(peer.viaRelay ? "Relay" : "Direct")")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            .swipeActions(edge: .trailing) {
                                Button("Remove", role: .destructive) {
                                    vm.removePeer(id: peer.id)
                                }
                            }
                        }
                    }
                }
            }
            .navigationTitle("Peers")
        }
    }
}
