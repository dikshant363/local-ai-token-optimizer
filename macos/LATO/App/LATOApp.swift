#if canImport(LATOCore)
import LATOCore
#endif
import SwiftUI

@main
struct LATOApp: App {
    @State private var viewModel = AppViewModel()

    var body: some Scene {
        WindowGroup("LATO") {
            ContentView(viewModel: viewModel)
                .frame(minWidth: 960, minHeight: 620)
                .task {
                    await viewModel.refresh()
                }
        }
        .commands {
            CommandMenu("LATO") {
                Button("Refresh Status") {
                    Task { await viewModel.refresh() }
                }
                .keyboardShortcut("r", modifiers: [.command])

                Divider()

                Button("Verify Cache Consistency") {
                    Task { await viewModel.verifyConsistency() }
                }
                .keyboardShortcut("k", modifiers: [.command, .shift])
            }
        }

        MenuBarExtra("LATO", systemImage: viewModel.isConnected ? "checkmark.shield.fill" : "shield.slash") {
            MenuBarView(viewModel: viewModel)
        }
    }
}
