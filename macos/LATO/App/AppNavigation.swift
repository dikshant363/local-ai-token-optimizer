import Foundation

/// All 11 required native macOS navigation screens for LATO Desktop.
public enum NavigationItem: String, CaseIterable, Identifiable, Sendable {
    case overview
    case analytics
    case cache
    case semantic
    case context
    case providers
    case agents
    case models
    case storage
    case security
    case settings

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .overview: "Overview"
        case .analytics: "Analytics"
        case .cache: "Cache"
        case .semantic: "Semantic Engine"
        case .context: "Context"
        case .providers: "Providers"
        case .agents: "Agents"
        case .models: "Models"
        case .storage: "Storage"
        case .security: "Security"
        case .settings: "Settings"
        }
    }

    public var systemImage: String {
        switch self {
        case .overview: "gauge.with.dots.needle.33percent"
        case .analytics: "chart.bar.xaxis"
        case .cache: "internaldrive"
        case .semantic: "sparkle.magnifyingglass"
        case .context: "folder.badge.gearshape"
        case .providers: "network"
        case .agents: "terminal"
        case .models: "cpu"
        case .storage: "externaldrive.badge.checkmark"
        case .security: "lock.shield"
        case .settings: "gearshape"
        }
    }
}
