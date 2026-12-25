import AppKit
import SwiftUI

struct MenuBarView: View {
    let viewModel: AppViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let st = viewModel.status {
                Text("LATO Running (PID \(st.pid))")
                    .font(.headline)
                Text(String(format: "Hit rate: %.1f%% (%llu / %llu)", st.cacheStats.hitRatePercent, st.cacheStats.hits, st.cacheStats.hits + st.cacheStats.misses))
                    .font(.caption)
                Text("Avoided input tokens: \(st.cacheStats.avoidedInputTokens)")
                    .font(.caption)
            } else {
                Text("lato-service: Not Connected")
                    .font(.headline)
            }

            Divider()

            Button("Refresh") {
                Task { await viewModel.refresh() }
            }
            Button("Verify Cache") {
                Task { await viewModel.verifyConsistency() }
            }
            .disabled(!viewModel.isConnected)
            Button("Stop Service") {
                Task { await viewModel.stopService() }
            }
            .disabled(!viewModel.isConnected)

            Divider()

            Button("Quit LATO") {
                NSApplication.shared.terminate(nil)
            }
            .keyboardShortcut("q")
        }
        .padding(6)
    }
}
