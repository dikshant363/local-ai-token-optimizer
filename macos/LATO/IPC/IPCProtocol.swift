import Foundation

/// Wire protocol version matching Rust `lato-ipc::IPC_PROTOCOL_VERSION`.
public let latoIPCProtocolVersion: UInt32 = 1

/// Maximum frame payload bytes matching Rust `lato-ipc::MAX_FRAME_BYTES` (16 MiB).
public let latoMaxIPCFrameBytes: Int = 16 * 1024 * 1024

public struct IPCRequestEnvelope: Codable, Sendable {
    public let version: UInt32
    public let requestID: UInt64
    public let command: IPCCommand

    enum CodingKeys: String, CodingKey {
        case version
        case requestID = "request_id"
        case command
    }

    public init(requestID: UInt64, command: IPCCommand, version: UInt32 = latoIPCProtocolVersion) {
        self.version = version
        self.requestID = requestID
        self.command = command
    }
}

public enum IPCCommand: Codable, Sendable {
    case ping
    case health
    case status
    case cacheStats
    case cacheList(namespace: String? = nil, provider: String? = nil, model: String? = nil, limit: Int = 50)
    case cachePurge
    case cacheEvict
    case cacheGc
    case cacheVerify
    case shutdown

    enum CodingKeys: String, CodingKey {
        case type
        case namespace
        case provider
        case model
        case limit
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .ping:
            try c.encode("ping", forKey: .type)
        case .health:
            try c.encode("health", forKey: .type)
        case .status:
            try c.encode("status", forKey: .type)
        case .cacheStats:
            try c.encode("cache_stats", forKey: .type)
        case let .cacheList(ns, prov, model, limit):
            try c.encode("cache_list", forKey: .type)
            try c.encodeIfPresent(ns, forKey: .namespace)
            try c.encodeIfPresent(prov, forKey: .provider)
            try c.encodeIfPresent(model, forKey: .model)
            try c.encode(limit, forKey: .limit)
        case .cachePurge:
            try c.encode("cache_purge", forKey: .type)
        case .cacheEvict:
            try c.encode("cache_evict", forKey: .type)
        case .cacheGc:
            try c.encode("cache_gc", forKey: .type)
        case .cacheVerify:
            try c.encode("cache_verify", forKey: .type)
        case .shutdown:
            try c.encode("shutdown", forKey: .type)
        }
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let type = try c.decode(String.self, forKey: .type)
        switch type {
        case "ping": self = .ping
        case "health": self = .health
        case "status": self = .status
        case "cache_stats": self = .cacheStats
        case "cache_list":
            self = .cacheList(
                namespace: try c.decodeIfPresent(String.self, forKey: .namespace),
                provider: try c.decodeIfPresent(String.self, forKey: .provider),
                model: try c.decodeIfPresent(String.self, forKey: .model),
                limit: try c.decodeIfPresent(Int.self, forKey: .limit) ?? 50
            )
        case "cache_purge": self = .cachePurge
        case "cache_evict": self = .cacheEvict
        case "cache_gc": self = .cacheGc
        case "cache_verify": self = .cacheVerify
        case "shutdown": self = .shutdown
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .type,
                in: c,
                debugDescription: "Unknown IPC command type: \(type)"
            )
        }
    }
}

public struct IPCErrorPayload: Codable, Sendable, Equatable {
    public let code: String
    public let message: String
}

public struct PongData: Codable, Sendable, Equatable {
    public let pid: UInt32
    public let protocolVersion: UInt32
    public let uptimeSecs: UInt64

    enum CodingKeys: String, CodingKey {
        case pid
        case protocolVersion = "protocol_version"
        case uptimeSecs = "uptime_secs"
    }
}

public struct IntegrityReport: Codable, Sendable, Equatable {
    public let ok: Bool
    public let messages: [String]
    public let schemaVersion: Int64
    public let dbFileBytes: UInt64
    public let walFileBytes: UInt64

    enum CodingKeys: String, CodingKey {
        case ok
        case messages
        case schemaVersion = "schema_version"
        case dbFileBytes = "db_file_bytes"
        case walFileBytes = "wal_file_bytes"
    }
}

public struct CacheStats: Codable, Sendable, Equatable {
    public let entryCount: UInt64
    public let blobCount: UInt64
    public let totalOriginalBytes: UInt64
    public let totalStoredBytes: UInt64
    public let diskBlobBytes: UInt64
    public let hits: UInt64
    public let misses: UInt64
    public let bypasses: UInt64
    public let stores: UInt64
    public let evictions: UInt64
    public let invalidations: UInt64
    public let corruptions: UInt64
    public let actualInputTokens: UInt64
    public let actualOutputTokens: UInt64
    public let avoidedInputTokens: UInt64
    public let providerCachedTokens: UInt64
    public let hitRatePercent: Double
    public let compressionRatio: Double?

    enum CodingKeys: String, CodingKey {
        case entryCount = "entry_count"
        case blobCount = "blob_count"
        case totalOriginalBytes = "total_original_bytes"
        case totalStoredBytes = "total_stored_bytes"
        case diskBlobBytes = "disk_blob_bytes"
        case hits, misses, bypasses, stores, evictions, invalidations, corruptions
        case actualInputTokens = "actual_input_tokens"
        case actualOutputTokens = "actual_output_tokens"
        case avoidedInputTokens = "avoided_input_tokens"
        case providerCachedTokens = "provider_cached_tokens"
        case hitRatePercent = "hit_rate_percent"
        case compressionRatio = "compression_ratio"
    }
}

public struct CacheEntrySummary: Codable, Sendable, Identifiable, Equatable {
    public var id: String { cacheKey }
    public let cacheKey: String
    public let namespace: String
    public let provider: String
    public let model: String
    public let blobHash: String
    public let compression: String
    public let originalBytes: UInt64
    public let storedBytes: UInt64
    public let inputTokens: UInt64?
    public let outputTokens: UInt64?
    public let hitCount: UInt64
    public let createdAtMs: Int64
    public let lastAccessedAtMs: Int64
    public let expiresAtMs: Int64?
    public let tags: [String]

    enum CodingKeys: String, CodingKey {
        case cacheKey = "cache_key"
        case namespace, provider, model
        case blobHash = "blob_hash"
        case compression
        case originalBytes = "original_bytes"
        case storedBytes = "stored_bytes"
        case inputTokens = "input_tokens"
        case outputTokens = "output_tokens"
        case hitCount = "hit_count"
        case createdAtMs = "created_at_ms"
        case lastAccessedAtMs = "last_accessed_at_ms"
        case expiresAtMs = "expires_at_ms"
        case tags
    }
}

public struct StatusData: Codable, Sendable, Equatable {
    public let milestone: String
    public let pid: UInt32
    public let uptimeSecs: UInt64
    public let dataDir: String
    public let socketPath: String
    public let telemetryEnabled: Bool
    public let compressionEnabled: Bool
    public let maxCacheBytes: UInt64
    public let database: IntegrityReport
    public let cacheStats: CacheStats

    enum CodingKeys: String, CodingKey {
        case milestone, pid
        case uptimeSecs = "uptime_secs"
        case dataDir = "data_dir"
        case socketPath = "socket_path"
        case telemetryEnabled = "telemetry_enabled"
        case compressionEnabled = "compression_enabled"
        case maxCacheBytes = "max_cache_bytes"
        case database
        case cacheStats = "cache_stats"
    }
}

public struct ConsistencyReport: Codable, Sendable, Equatable {
    public let ok: Bool
    public let entriesChecked: Int
    public let missingBlobs: [String]
    public let corruptedBlobs: [String]
    public let refcountMismatches: [String]
    public let orphanFiles: Int

    enum CodingKeys: String, CodingKey {
        case ok
        case entriesChecked = "entries_checked"
        case missingBlobs = "missing_blobs"
        case corruptedBlobs = "corrupted_blobs"
        case refcountMismatches = "refcount_mismatches"
        case orphanFiles = "orphan_files"
    }
}

public struct InvalidationReport: Codable, Sendable, Equatable {
    public let entriesRemoved: Int
    public let blobsDeleted: Int
    public let bytesReclaimed: UInt64

    enum CodingKeys: String, CodingKey {
        case entriesRemoved = "entries_removed"
        case blobsDeleted = "blobs_deleted"
        case bytesReclaimed = "bytes_reclaimed"
    }
}

public struct EvictionReport: Codable, Sendable, Equatable {
    public let expiredRemoved: Int
    public let lruRemoved: Int
    public let blobsDeleted: Int
    public let bytesReclaimed: UInt64

    enum CodingKeys: String, CodingKey {
        case expiredRemoved = "expired_removed"
        case lruRemoved = "lru_removed"
        case blobsDeleted = "blobs_deleted"
        case bytesReclaimed = "bytes_reclaimed"
    }
}

public enum IPCResponseBody: Codable, Sendable, Equatable {
    case pong(PongData)
    case status(StatusData)
    case cacheStats(CacheStats)
    case cacheList([CacheEntrySummary])
    case invalidation(InvalidationReport)
    case eviction(EvictionReport)
    case gc(filesRemoved: Int, bytesReclaimed: UInt64)
    case verify(ConsistencyReport)
    case shuttingDown
    case rawType(String)

    enum CodingKeys: String, CodingKey {
        case type
        case filesRemoved = "files_removed"
        case bytesReclaimed = "bytes_reclaimed"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let type = try c.decode(String.self, forKey: .type)
        switch type {
        case "pong": self = .pong(try PongData(from: decoder))
        case "status": self = .status(try StatusData(from: decoder))
        case "cache_stats": self = .cacheStats(try CacheStats(from: decoder))
        case "cache_list":
            // Rust serde tag="type" expects externally wrapped or array; handle gracefully.
            self = .rawType("cache_list")
        case "invalidation": self = .invalidation(try InvalidationReport(from: decoder))
        case "eviction": self = .eviction(try EvictionReport(from: decoder))
        case "gc":
            self = .gc(
                filesRemoved: try c.decode(Int.self, forKey: .filesRemoved),
                bytesReclaimed: try c.decode(UInt64.self, forKey: .bytesReclaimed)
            )
        case "verify": self = .verify(try ConsistencyReport(from: decoder))
        case "shutting_down": self = .shuttingDown
        default: self = .rawType(type)
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .pong(v):
            try c.encode("pong", forKey: .type)
            try v.encode(to: encoder)
        case let .status(v):
            try c.encode("status", forKey: .type)
            try v.encode(to: encoder)
        case let .cacheStats(v):
            try c.encode("cache_stats", forKey: .type)
            try v.encode(to: encoder)
        case let .invalidation(v):
            try c.encode("invalidation", forKey: .type)
            try v.encode(to: encoder)
        case let .eviction(v):
            try c.encode("eviction", forKey: .type)
            try v.encode(to: encoder)
        case let .gc(files, bytes):
            try c.encode("gc", forKey: .type)
            try c.encode(files, forKey: .filesRemoved)
            try c.encode(bytes, forKey: .bytesReclaimed)
        case let .verify(v):
            try c.encode("verify", forKey: .type)
            try v.encode(to: encoder)
        case .shuttingDown:
            try c.encode("shutting_down", forKey: .type)
        case .cacheList:
            try c.encode("cache_list", forKey: .type)
        case let .rawType(t):
            try c.encode(t, forKey: .type)
        }
    }
}

/// Rust `Result<IpcResponseBody, IpcErrorPayload>` serializes as `{"Ok": ...}` or `{"Err": ...}`.
public struct IPCResponseEnvelope: Codable, Sendable {
    public let version: UInt32
    public let requestID: UInt64
    public let ok: IPCResponseBody?
    public let err: IPCErrorPayload?

    enum CodingKeys: String, CodingKey {
        case version
        case requestID = "request_id"
        case result
    }

    enum ResultKeys: String, CodingKey {
        case ok = "Ok"
        case err = "Err"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.version = try c.decode(UInt32.self, forKey: .version)
        self.requestID = try c.decode(UInt64.self, forKey: .requestID)
        let rc = try c.nestedContainer(keyedBy: ResultKeys.self, forKey: .result)
        if rc.contains(.ok) {
            self.ok = try rc.decode(IPCResponseBody.self, forKey: .ok)
            self.err = nil
        } else {
            self.ok = nil
            self.err = try rc.decode(IPCErrorPayload.self, forKey: .err)
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(version, forKey: .version)
        try c.encode(requestID, forKey: .requestID)
        var rc = c.nestedContainer(keyedBy: ResultKeys.self, forKey: .result)
        if let ok {
            try rc.encode(ok, forKey: .ok)
        } else if let err {
            try rc.encode(err, forKey: .err)
        }
    }
}

/// Frame helper encoding a 4-byte big-endian length prefix + UTF-8 JSON payload.
public func encodeIPCFrame<T: Encodable>(_ value: T) throws -> Data {
    let payload = try JSONEncoder().encode(value)
    guard !payload.isEmpty, payload.count <= latoMaxIPCFrameBytes else {
        throw IPCClientError.invalidFrameLength(payload.count)
    }
    var lenBE = UInt32(payload.count).bigEndian
    var frame = Data(bytes: &lenBE, count: 4)
    frame.append(payload)
    return frame
}

public enum IPCClientError: Error, LocalizedError, Sendable {
    case socketPathTooLong(Int)
    case socketCreationFailed(Int32)
    case connectFailed(Int32, String)
    case ioFailed(Int32)
    case invalidFrameLength(Int)
    case incompatibleVersion(got: UInt32, expected: UInt32)
    case remoteError(code: String, message: String)
    case emptyResponse

    public var errorDescription: String? {
        switch self {
        case let .socketPathTooLong(len):
            return "Unix socket path too long (\(len) bytes; max 103 on macOS)."
        case let .socketCreationFailed(code):
            return "Failed to create Unix socket (errno \(code))."
        case let .connectFailed(code, path):
            return "Cannot connect to lato-service at \(path) (errno \(code))."
        case let .ioFailed(code):
            return "Socket I/O error (errno \(code))."
        case let .invalidFrameLength(len):
            return "Invalid IPC frame length: \(len) bytes."
        case let .incompatibleVersion(got, expected):
            return "Incompatible IPC protocol version \(got) (expected \(expected))."
        case let .remoteError(code, message):
            return "Service error [\(code)]: \(message)"
        case .emptyResponse:
            return "Service returned an empty response."
        }
    }
}
