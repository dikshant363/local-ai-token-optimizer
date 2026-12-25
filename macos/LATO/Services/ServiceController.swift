import Foundation

/// High-level IPC service controller communicating with `lato-service`.
public actor ServiceController {
    private var client: UnixSocketClient

    public init(socketPath: String = UnixSocketClient.defaultSocketPath()) {
        self.client = UnixSocketClient(socketPath: socketPath)
    }

    public func updateSocketPath(_ path: String) {
        self.client = UnixSocketClient(socketPath: path)
    }

    public func fetchStatus() async throws -> StatusData {
        let body = try await client.send(.status)
        guard case let .status(data) = body else {
            throw IPCClientError.emptyResponse
        }
        return data
    }

    public func ping() async throws -> PongData {
        let body = try await client.send(.ping)
        guard case let .pong(data) = body else {
            throw IPCClientError.emptyResponse
        }
        return data
    }

    public func purgeCache() async throws -> InvalidationReport {
        let body = try await client.send(.cachePurge)
        guard case let .invalidation(report) = body else {
            throw IPCClientError.emptyResponse
        }
        return report
    }

    public func evictExpired() async throws -> EvictionReport {
        let body = try await client.send(.cacheEvict)
        guard case let .eviction(report) = body else {
            throw IPCClientError.emptyResponse
        }
        return report
    }

    public func runGC() async throws -> (Int, UInt64) {
        let body = try await client.send(.cacheGc)
        guard case let .gc(files, bytes) = body else {
            throw IPCClientError.emptyResponse
        }
        return (files, bytes)
    }

    public func verifyConsistency() async throws -> ConsistencyReport {
        let body = try await client.send(.cacheVerify)
        guard case let .verify(report) = body else {
            throw IPCClientError.emptyResponse
        }
        return report
    }

    public func stopService() async throws {
        _ = try await client.send(.shutdown)
    }
}
