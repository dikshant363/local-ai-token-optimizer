import SwiftUI

struct SemanticView: View {
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text("Semantic Engine")
                    .font(.largeTitle.weight(.semibold))
                GroupBox("Status") {
                    LabeledContent("Semantic Cache", value: "Disabled by default (opt-in)")
                    LabeledContent("Default Threshold", value: "0.95 cosine similarity")
                    LabeledContent("Default Age Limit", value: "7 days")
                    LabeledContent("Vector Index", value: "Exact flat cosine (1.32 ms / 10k @ 384d on M4)")
                    LabeledContent("Local Embedding Model", value: "NOT CONFIGURED (Candle safetensors pending)")
                }
                Text("Tool executions, financial transactions, secrets, live information, external-state requests, structured outputs, and untracked multi-turn context are strictly blocked from semantic reuse.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            .padding(24)
        }
    }
}

struct AgentsView: View {
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text("Agent Integrations")
                    .font(.largeTitle.weight(.semibold))
                GroupBox("Planned Explicit Integrations (M8)") {
                    LabeledContent("Rust MCP Server (rmcp)", value: "Scheduled — M8")
                    LabeledContent("Claude Code", value: "Scheduled — M8")
                    LabeledContent("Gemini CLI", value: "Scheduled — M8")
                    LabeledContent("Antigravity", value: "Scheduled — M8")
                    LabeledContent("GitHub Context", value: "Git discovery/diff implemented (M5)")
                }
                Text("LATO never claims transparent interception of applications that do not expose supported hooks, MCP servers, or configurable API endpoints.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            .padding(24)
        }
    }
}

struct ModelsView: View {
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text("Embedding & Local Models")
                    .font(.largeTitle.weight(.semibold))
                GroupBox("Runtime") {
                    LabeledContent("Compute Target", value: "Apple Silicon ARM64")
                    LabeledContent("Metal Acceleration", value: "Feature-gated (CPU fallback active)")
                    LabeledContent("Model Weights", value: "None downloaded yet")
                    LabeledContent("Memory Policy", value: "Lazy load & unload when idle")
                }
            }
            .padding(24)
        }
    }
}

struct StorageView: View {
    let viewModel: AppViewModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text("Storage")
                    .font(.largeTitle.weight(.semibold))
                if let st = viewModel.status {
                    GroupBox("SQLite & Blob Store") {
                        LabeledContent("Data Directory", value: st.dataDir)
                        LabeledContent("Schema Version", value: "v\(st.database.schemaVersion)")
                        LabeledContent("Integrity Check", value: st.database.ok ? "ok" : "FAILED")
                        LabeledContent("Database File", value: ByteCountFormatter.string(fromByteCount: Int64(st.database.dbFileBytes), countStyle: .file))
                        LabeledContent("WAL File", value: ByteCountFormatter.string(fromByteCount: Int64(st.database.walFileBytes), countStyle: .file))
                        LabeledContent("Blob Storage Used", value: ByteCountFormatter.string(fromByteCount: Int64(st.cacheStats.diskBlobBytes), countStyle: .file))
                        LabeledContent("Storage Quota", value: ByteCountFormatter.string(fromByteCount: Int64(st.maxCacheBytes), countStyle: .file))
                        LabeledContent("zstd Compression", value: st.compressionEnabled ? "Enabled" : "Disabled")
                    }
                } else {
                    Text("Connect to lato-service to inspect storage metrics.")
                        .foregroundStyle(.secondary)
                }
            }
            .padding(24)
        }
    }
}

struct SecurityView: View {
    let viewModel: AppViewModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text("Security & Privacy")
                    .font(.largeTitle.weight(.semibold))
                GroupBox("Active Guarantees") {
                    LabeledContent("IPC Transport", value: "Unix Domain Socket only (0600 inside 0700 dir)")
                    LabeledContent("Peer Auth", value: "Kernel peer_cred() UID check")
                    LabeledContent("Exposed TCP Ports", value: "None by default")
                    LabeledContent("Telemetry", value: "Disabled by default")
                    LabeledContent("Secret Persistence", value: "Blocked (redaction + policy bypass)")
                    LabeledContent("Credential Store", value: "macOS Keychain (Security Framework)")
                    LabeledContent("Socket Path", value: viewModel.socketPath)
                }
            }
            .padding(24)
        }
    }
}

struct SettingsView: View {
    @Bindable var viewModel: AppViewModel

    var body: some View {
        Form {
            Section("Service Connection") {
                TextField("Unix Socket Path", text: $viewModel.socketPath)
                Button("Reconnect") {
                    Task { await viewModel.refresh() }
                }
            }
            Section("macOS Integration") {
                Toggle("Launch at Login", isOn: Binding(
                    get: { viewModel.launchAtLoginEnabled },
                    set: { viewModel.setLaunchAtLogin($0) }
                ))
                HStack {
                    Text("Notifications: \(viewModel.notificationsAuthorized ? "Authorized" : "Not Authorized")")
                    Spacer()
                    Button("Request Permission") {
                        Task { await viewModel.requestNotifications() }
                    }
                }
            }
        }
        .formStyle(.grouped)
        .padding(24)
        .navigationTitle("Settings")
    }
}
