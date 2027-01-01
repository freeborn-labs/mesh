import SwiftUI

@main
struct FreebornMeshApp: App {
    @StateObject private var viewModel = MeshViewModel()

    var body: some Scene {
        WindowGroup {
            ContentView()
                .environmentObject(viewModel)
        }
    }
}
