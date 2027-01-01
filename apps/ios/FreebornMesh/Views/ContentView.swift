import SwiftUI

struct ContentView: View {
    var body: some View {
        TabView {
            OverviewView()
                .tabItem { Label("Overview", systemImage: "gauge") }
            PeersView()
                .tabItem { Label("Peers", systemImage: "person.2") }
            MessagesView()
                .tabItem { Label("Messages", systemImage: "message") }
            RelayView()
                .tabItem { Label("Relay", systemImage: "network") }
            SettingsView()
                .tabItem { Label("Settings", systemImage: "gearshape") }
        }
    }
}
