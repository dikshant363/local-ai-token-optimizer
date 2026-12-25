import Darwin
import Foundation

/// Safe, length-prefixed Unix Domain Socket client matching Rust `lato-ipc`.
public actor UnixSocketClient {
    public let socketPath: String
    private var nextRequestID: UInt64 = 1

    public init(socketPath: String = UnixSocketClient.defaultSocketPath()) {
        self.socketPath = socketPath
    }

    public static func defaultSocketPath() -> String {
        let base = FileManager.default
            .urls(for: .applicationSupportDirectory, in: .userDomainMask)
            .first?
            .path ?? NSHomeDirectory() + "/Library/Application Support"
        return "\(base)/LATO/run/lato.sock"
    }

    public func send(_ command: IPCCommand) throws -> IPCResponseBody {
        let reqID = nextRequestID
        nextRequestID += 1
        let envelope = IPCRequestEnvelope(requestID: reqID, command: command)
        let frame = try encodeIPCFrame(envelope)

        let pathBytes = Array(socketPath.utf8CString)
        guard pathBytes.count <= MemoryLayout.size(ofValue: sockaddr_un().sun_path) else {
            throw IPCClientError.socketPathTooLong(pathBytes.count)
        }

        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            throw IPCClientError.socketCreationFailed(errno)
        }
        defer { close(fd) }

        // Prevent SIGPIPE crashes on disconnected peer.
        var noSigPipe: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &addr.sun_path) { dest in
            for (i, byte) in pathBytes.enumerated() where i < dest.count {
                dest[i] = UInt8(bitPattern: byte)
            }
        }

        let addrLen = socklen_t(MemoryLayout<sockaddr_un>.size)
        let rc = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                Darwin.connect(fd, sockPtr, addrLen)
            }
        }
        guard rc == 0 else {
            throw IPCClientError.connectFailed(errno, socketPath)
        }

        try writeAll(fd: fd, data: frame)

        let header = try readExact(fd: fd, count: 4)
        let payloadLen = header.withUnsafeBytes { raw -> Int in
            let be = raw.loadUnaligned(as: UInt32.self)
            return Int(UInt32(bigEndian: be))
        }
        guard payloadLen > 0, payloadLen <= latoMaxIPCFrameBytes else {
            throw IPCClientError.invalidFrameLength(payloadLen)
        }

        let bodyData = try readExact(fd: fd, count: payloadLen)
        let response = try JSONDecoder().decode(IPCResponseEnvelope.self, from: bodyData)

        guard response.version == latoIPCProtocolVersion else {
            throw IPCClientError.incompatibleVersion(got: response.version, expected: latoIPCProtocolVersion)
        }
        if let err = response.err {
            throw IPCClientError.remoteError(code: err.code, message: err.message)
        }
        guard let ok = response.ok else {
            throw IPCClientError.emptyResponse
        }
        return ok
    }

    private func writeAll(fd: Int32, data: Data) throws {
        try data.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return }
            var offset = 0
            while offset < data.count {
                let written = Darwin.send(fd, base.advanced(by: offset), data.count - offset, 0)
                if written < 0 {
                    if errno == EINTR { continue }
                    throw IPCClientError.ioFailed(errno)
                }
                offset += written
            }
        }
    }

    private func readExact(fd: Int32, count: Int) throws -> Data {
        var buffer = Data(count: count)
        try buffer.withUnsafeMutableBytes { raw in
            guard let base = raw.baseAddress else { return }
            var offset = 0
            while offset < count {
                let n = Darwin.recv(fd, base.advanced(by: offset), count - offset, 0)
                if n < 0 {
                    if errno == EINTR { continue }
                    throw IPCClientError.ioFailed(errno)
                }
                if n == 0 {
                    throw IPCClientError.ioFailed(ECONNRESET)
                }
                offset += n
            }
        }
        return buffer
    }
}
