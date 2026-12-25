#if canImport(LATOCore)
import LATOCore
#endif
import SwiftUI

struct ContentView: View {
    @Bindable var viewModel: AppViewModel

    var body: some View {
        NavigationSplitView {
            List(NavigationItem.allCases, selection: $viewModel.selectedItem) { item in
                Label(item.title, systemImage: item.systemImage)
                    .tag(item)
            }
            .navigationTitle("LATO")
            .frame(minWidth: 190)
        } detail: {
            VStack(spacing: 0) {
                if let msg = viewModel.lastMessage {
                    StatusBanner(text: msg, isError: false) { viewModel.lastMessage = nil }
                }
                if let err = viewModel.lastError, viewModel.status != nil {
                    StatusBanner(text: err, isError: true) { viewModel.lastError = nil }
                }

                Group {
                    switch viewModel.selectedItem {
                    case .overview: OverviewView(viewModel: viewModel)
                    case .analytics: AnalyticsView(viewModel: viewModel)
                    case .cache: CacheView(viewModel: viewModel)
                    case .semantic: SemanticView()
                    case .context: ContextView(viewModel: viewModel)
                    case .providers: ProvidersView(viewModel: viewModel)
                    case .agents: AgentsView()
                    case .models: ModelsView()
                    case .storage: StorageView(viewModel: viewModel)
                    case .security: SecurityView(viewModel: viewModel)
                    case .settings: SettingsView(viewModel: viewModel)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .toolbar {
                ToolbarItemGroup(placement: .primaryAction) {
                    Circle()
                        .fill(viewModel.isConnected ? Color.green : Color.secondary)
                        .frame(width: 8, height: 8)
                        .accessibilityLabel(viewModel.isConnected ? "Service connected" : "Service disconnected")

                    Button {
                        Task { await viewModel.refresh() }
                    } label: {
                        Label("Refresh", systemImage: "arrow.clockwise")
                    }
                    .disabled(viewModel.isRefreshing)
                }
            }
        }
    }
}

struct StatusBanner: View {
    let text: String
    let isError: Bool
    let dismiss: () -> Void

    var body: some View {
        HStack {
            Image(systemName: isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .foregroundStyle(isError ? .orange : .green)
            Text(text)
                .font(.callout)
            Spacer()
            Button("Dismiss", action: dismiss)
                .buttonStyle(.borderless)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(isError ? Color.orange.opacity(0.12) : Color.green.opacity(0.12))
    }
}

struct MetricCard: View {
    let title: String
    let value: String
    let subtitle: String
    let systemImage: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(title, systemImage: systemImage)
                .font(.caption)
                .foregroundStyle(.secondary)
            Text(value)
                .font(.title2.weight(.semibold).monospacedDigit())
            Text(subtitle)
                .font(.caption2)
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14)
        .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
    }
}
