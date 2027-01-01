import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var vm: MeshViewModel

    var body: some View {
        NavigationStack {
            Form {
                Section("Storage") {
                    Picker("Message Storage Mode", selection: $vm.storageMode) {
                        ForEach(StorageMode.allCases) { mode in
                            Text(mode.rawValue).tag(mode)
                        }
                    }
                    Button("Clear All Messages", role: .destructive) {
                        vm.clearMessages(peerId: nil)
                    }
                }

                Section("Build Info") {
                    LabeledContent("Distribution", value: DistributionConfig.flavorName)
                    LabeledContent("App Group", value: kAppGroupIdentifier)
                    LabeledContent("Extension RAM Cap", value: "\(vm.status.memoryBudgetMB) MB")
                }
            }
            .navigationTitle("Settings")
        }
    }
}
