import SwiftUI

struct RelayView: View {
    @EnvironmentObject private var vm: MeshViewModel

    var body: some View {
        NavigationStack {
            Form {
                Section("Routing Policy") {
                    Toggle("Fail-Closed Relay Mode", isOn: Binding(
                        get: { vm.status.relayModeEnabled },
                        set: { vm.setRelayMode($0) }
                    ))
                    Text("When enabled, traffic routes only through configured relay nodes and never falls back to direct clearnet paths.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            .navigationTitle("Relay")
        }
    }
}
