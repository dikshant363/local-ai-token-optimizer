import SwiftUI

struct OverviewView: View {
    let viewModel: AppViewModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text("Overview")
                    .font(.largeTitle.weight(.semibold))

                if let st = viewModel.status {
                    let cs = st.cacheStats
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 180))], spacing: 14) {
                        MetricCard(
                            title: "Exact Cache Hits",
                            value: "\(cs.hits)",
                            subtitle: String(format: "%.1f%% hit rate", cs.hitRatePercent),
                            systemImage: "bolt.shield"
                        )
                        MetricCard(
                            title: "Avoided Input Tokens",
                            value: "\(cs.avoidedInputTokens)",
                            subtitle: "Provider-reported only",
                            systemImage: "arrow.down.circle"
                        )
                        MetricCard(
                            title: "Stored Entries",
                            value: "\(cs.entryCount)",
                            subtitle: "\(cs.blobCount) deduplicated blobs",
                            systemImage: "internaldrive"
                        )
                        MetricCard(
                            title: "Policy Bypasses",
                            value: "\(cs.bypasses)",
                            subtitle: "Secrets / unsafe / explicit",
                            systemImage: "hand.raised"
                        )
                    }

                    GroupBox("Service Runtime") {
                        LabeledContent("Status", value: "Running (\(st.milestone))")
                        LabeledContent("PID", value: "\(st.pid)")
                        LabeledContent("Uptime", value: "\(st.uptimeSecs)s")
                        LabeledContent("SQLite Schema", value: "v\(st.database.schemaVersion) (\(st.database.ok ? "ok" : "FAILED"))")
                        LabeledContent("Telemetry", value: st.telemetryEnabled ? "Enabled" : "Disabled (default)")
                    }
                } else {
                    ContentUnavailableView {
                        Label("lato-service Not Connected", systemImage: "shield.slash")
                    } description: {
                        Text("Start the Rust background daemon to view live cache metrics:\n`./target/aarch64-apple-darwin/release/lato-service`")
                    } actions: {
                        Button("Retry Connection") {
                            Task { await viewModel.refresh() }
                        }
                        .buttonStyle(.borderedProminent)
                    }
                    .padding(.top, 24)
                }
            }
            .padding(24)
        }
    }
}
