import Foundation
import XCTest
@testable import Ufs

final class UfsTests: XCTestCase {
    func tmp() -> String {
        let d = FileManager.default.temporaryDirectory.appendingPathComponent("ufs-swift-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        return d.path
    }

    func testCreateAndErrors() async throws {
        XCTAssertFalse(UfsClient.nativeVersion.isEmpty)
        let u = try UfsClient(config: ["data_dir": tmp(), "secret_store": "file", "device_name": "MAC"])
        defer { u.close() }
        let v = try u.callSync("version") as? [String: Any]
        XCTAssertEqual(v?["protocol"] as? Int, 1)
        do {
            _ = try await u.call("no.such")
            XCTFail("no error")
        } catch let e as UfsError {
            XCTAssertEqual(e.code, "unknown_command")
        }
        let created = try await u.call("vault.create", [
            "storage": UfsStorage.memory("swift-\(UUID().uuidString)"), "name": "V", "password": "p", "insecure_fast_kdf": true,
        ]) as? [String: Any]
        XCTAssertEqual((created?["recovery_phrase"] as? String)?.split(separator: " ").count, 24)
    }
}
