import Foundation
#if canImport(LATOCore)
@testable import LATOCore
#else
@testable import LATO
#endif
import Testing

@Test func encodesLengthPrefixedPingFrame() throws {
    let env = IPCRequestEnvelope(requestID: 42, command: .ping)
    let frame = try encodeIPCFrame(env)
    #expect(frame.count > 4)

    let lenBE = frame.prefix(4).withUnsafeBytes { raw in
        UInt32(bigEndian: raw.loadUnaligned(as: UInt32.self))
    }
    #expect(Int(lenBE) == frame.count - 4)

    let payload = frame.dropFirst(4)
    let decoded = try JSONDecoder().decode(IPCRequestEnvelope.self, from: payload)
    #expect(decoded.version == latoIPCProtocolVersion)
    #expect(decoded.requestID == 42)
}

@Test func decodesRustPongResponseEnvelope() throws {
    let json = #"{"version":1,"request_id":9,"result":{"Ok":{"type":"pong","pid":777,"protocol_version":1,"uptime_secs":12}}}"#
    let env = try JSONDecoder().decode(IPCResponseEnvelope.self, from: Data(json.utf8))
    #expect(env.version == 1)
    #expect(env.requestID == 9)
    #expect(env.err == nil)
    if case let .pong(pong) = env.ok {
        #expect(pong.pid == 777)
        #expect(pong.uptimeSecs == 12)
    } else {
        Issue.record("Expected pong body")
    }
}

@Test func decodesRustRemoteErrorEnvelope() throws {
    let json = #"{"version":1,"request_id":10,"result":{"Err":{"code":"policy_bypassed","message":"secret detected"}}}"#
    let env = try JSONDecoder().decode(IPCResponseEnvelope.self, from: Data(json.utf8))
    #expect(env.ok == nil)
    #expect(env.err?.code == "policy_bypassed")
    #expect(env.err?.message == "secret detected")
}

@Test func exposesAllElevenNavigationScreens() {
    #expect(NavigationItem.allCases.count == 11)
}
