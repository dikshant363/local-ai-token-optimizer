#if canImport(LATOCore)
import LATOCore
#endif
import Observation
import ServiceManagement
import SwiftUI

/// Central @MainActor view model driven strictly by real IPC responses (zero fabricated data).
@Observable
@MainActor
final class AppViewModel {
    var selectedItem: NavigationItem = .overview
    var socketPath: String = UnixSocketClient.defaultSocketPath()
    var status: StatusData?
    var lastVerify: ConsistencyReport?
    var lastMessage: String?
    var lastError: String?
    var isRefreshing = false
    var trackedRepositories: [URL] = []
    var launchAtLoginEnabled = false
    var notificationsAuthorized = false

    let keychain = KeychainService()
    private let notifications = NotificationService()
    private let controller = ServiceController()

    var isConnected: Bool { status != nil }

    func refresh() async {
        isRefreshing = true
        defer { isRefreshing = false }
        await controller.updateSocketPath(socketPath)
        do {
            status = try await controller.fetchStatus()
            lastError = nil
        } catch {
            status = nil
            lastError = error.localizedDescription
        }
    }

    func verifyConsistency() async {
        do {
            let report = try await controller.verifyConsistency()
            lastVerify = report
            lastMessage = report.ok
                ? "Consistency check passed (\(report.entriesChecked) entries verified)."
                : "Consistency issues found: \(report.missingBlobs.count) missing, \(report.corruptedBlobs.count) corrupted."
            lastError = nil
        } catch {
            lastError = error.localizedDescription
        }
    }

    func evictExpired() async {
        do {
            let rep = try await controller.evictExpired()
            lastMessage = "Evicted \(rep.expiredRemoved) expired, \(rep.lruRemoved) LRU entries (\(rep.bytesReclaimed) bytes reclaimed)."
            await refresh()
        } catch {
            lastError = error.localizedDescription
        }
    }

    func runGC() async {
        do {
            let (files, bytes) = try await controller.runGC()
            lastMessage = "GC removed \(files) orphan/stale file(s), reclaiming \(bytes) bytes."
            await refresh()
        } catch {
            lastError = error.localizedDescription
        }
    }

    func purgeAllCache() async {
        do {
            let rep = try await controller.purgeCache()
            lastMessage = "Purged \(rep.entriesRemoved) cache entries (\(rep.bytesReclaimed) bytes reclaimed)."
            if notificationsAuthorized {
                await notifications.post(title: "LATO Cache Purged", body: "\(rep.entriesRemoved) entries removed.")
            }
            await refresh()
        } catch {
            lastError = error.localizedDescription
        }
    }

    func stopService() async {
        do {
            try await controller.stopService()
            lastMessage = "Shutdown signal sent to lato-service."
            status = nil
        } catch {
            lastError = error.localizedDescription
        }
    }

    func addRepository(_ url: URL) {
        let standardized = url.standardizedFileURL
        guard !trackedRepositories.contains(standardized) else { return }
        trackedRepositories.append(standardized)
        lastMessage = "Added repository: \(standardized.lastPathComponent)"
    }

    func removeRepository(_ url: URL) {
        trackedRepositories.removeAll { $0 == url }
    }

    func requestNotifications() async {
        notificationsAuthorized = await notifications.requestAuthorization()
    }

    func setLaunchAtLogin(_ enabled: Bool) {
        do {
            if enabled {
                try SMAppService.mainApp.register()
            } else {
                try SMAppService.mainApp.unregister()
            }
            launchAtLoginEnabled = enabled
        } catch {
            lastError = "Launch at login update failed: \(error.localizedDescription)"
        }
    }

    func providerKeyStored(account: String) -> Bool {
        keychain.hasAPIKey(account: account)
    }
}
