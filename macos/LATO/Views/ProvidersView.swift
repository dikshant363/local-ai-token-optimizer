import SwiftUI

struct ProvidersView: View {
    let viewModel: AppViewModel

    private let providers: [(id: String, name: String, note: String)] = [
        ("openai", "OpenAI", "Chat Completions adapter ready (M3). API key stored strictly in macOS Keychain."),
        ("anthropic", "Anthropic", "Messages adapter ready (M3). Supports prompt caching hints."),
        ("gemini", "Google Gemini", "generateContent adapter ready (M3). Auth via x-goog-api-key header only."),
        ("compatible", "OpenAI-Compatible", "Local Ollama / vLLM / LM Studio endpoint (API key optional)."),
    ]

    @State private var selectedAccount: String?
    @State private var draftKey = ""
    @State private var refreshTick = 0

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                Text("AI Providers")
                    .font(.largeTitle.weight(.semibold))
                Text("Credentials are stored directly in your macOS Keychain using Apple Security Framework. They are never saved to config files, logs, or SQLite.")
                    .font(.callout)
                    .foregroundStyle(.secondary)

                ForEach(providers, id: \.id) { provider in
                    let stored = refreshTick >= 0 && viewModel.providerKeyStored(account: provider.id)
                    GroupBox {
                        HStack {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(provider.name).font(.headline)
                                Text(provider.note).font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Text(stored ? "Key in Keychain" : "Not Configured")
                                .font(.caption.weight(.medium))
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background((stored ? Color.green : Color.secondary).opacity(0.18), in: Capsule())

                            Button(stored ? "Replace Key" : "Add Key") {
                                selectedAccount = provider.id
                                draftKey = ""
                            }

                            if stored {
                                Button("Remove", role: .destructive) {
                                    do {
                                        try viewModel.keychain.deleteAPIKey(account: provider.id)
                                        refreshTick += 1
                                        viewModel.lastMessage = "Removed \(provider.name) key from Keychain."
                                    } catch {
                                        viewModel.lastError = error.localizedDescription
                                    }
                                }
                            }
                        }
                        .padding(4)
                    }
                }
            }
            .padding(24)
            .sheet(isPresented: Binding(
                get: { selectedAccount != nil },
                set: { if !$0 { selectedAccount = nil } }
            )) {
                if let account = selectedAccount {
                    VStack(alignment: .leading, spacing: 14) {
                        Text("Store API Key for \(account)")
                            .font(.headline)
                        SecureField("Paste API key (stored only in macOS Keychain)", text: $draftKey)
                            .textFieldStyle(.roundedBorder)
                            .frame(width: 380)
                        HStack {
                            Spacer()
                            Button("Cancel") {
                                draftKey = ""
                                selectedAccount = nil
                            }
                            Button("Save to Keychain") {
                                do {
                                    try viewModel.keychain.saveAPIKey(draftKey, account: account)
                                    draftKey = ""
                                    selectedAccount = nil
                                    refreshTick += 1
                                    viewModel.lastMessage = "Saved API key in macOS Keychain."
                                } catch {
                                    viewModel.lastError = error.localizedDescription
                                }
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(draftKey.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        }
                    }
                    .padding(24)
                }
            }
        }
    }
}
