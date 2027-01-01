import SwiftUI

struct MessagesView: View {
    @EnvironmentObject private var vm: MeshViewModel
    @State private var draft = ""

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if !vm.peers.isEmpty {
                    Picker("Peer", selection: Binding(
                        get: { vm.selectedPeerId ?? vm.peers.first?.id ?? "" },
                        set: { vm.selectPeer($0) }
                    )) {
                        ForEach(vm.peers) { peer in
                            Text(peer.displayName).tag(peer.id)
                        }
                    }
                    .pickerStyle(.segmented)
                    .padding()
                }

                List(vm.messages) { msg in
                    VStack(alignment: msg.outgoing ? .trailing : .leading, spacing: 4) {
                        Text(msg.outgoing ? "You" : msg.peerId)
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                        Text(msg.body)
                    }
                    .frame(maxWidth: .infinity, alignment: msg.outgoing ? .trailing : .leading)
                }

                HStack {
                    TextField("Encrypted message", text: $draft)
                        .textFieldStyle(.roundedBorder)
                    Button("Send") {
                        vm.sendMessage(draft)
                        draft = ""
                    }
                    .disabled(vm.selectedPeerId == nil || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                .padding()
            }
            .navigationTitle("Messages")
            .toolbar {
                Button("Clear") {
                    vm.clearMessages(peerId: vm.selectedPeerId)
                }
                .disabled(vm.selectedPeerId == nil)
            }
        }
    }
}
