import Foundation
import XCTest
@testable import Ufs

final class UfsTests: XCTestCase {
    func tmp() -> String {
        let d = FileManager.default.temporaryDirectory.appendingPathComponent("ufs-swift-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        return d.path
    }

    func client(_ name: String) throws -> UfsClient {
        try UfsClient(config: ["data_dir": tmp(), "secret_store": "file", "device_name": name])
    }

    func read(_ dir: String, _ name: String) throws -> String {
        try String(contentsOfFile: (dir as NSString).appendingPathComponent(name), encoding: .utf8)
    }

    func write(_ dir: String, _ name: String, _ text: String) throws {
        try text.write(toFile: (dir as NSString).appendingPathComponent(name), atomically: false, encoding: .utf8)
    }

    func errorCode(_ body: () async throws -> Void) async -> String? {
        do {
            try await body()
            return nil
        } catch let e as UfsError {
            return e.code
        } catch {
            return "\(error)"
        }
    }

    func testCreateAndErrors() async throws {
        XCTAssertFalse(UfsClient.nativeVersion.isEmpty)
        let u = try client("MAC")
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
        let list = try await u.vaults()
        XCTAssertEqual(list.count, 1)
        let known = try await u.knownFolders()
        XCTAssertFalse(known.isEmpty)

        let token = u.onEvent { _ in }
        XCTAssertTrue(u.removeEventHandler(token))
        XCTAssertFalse(u.removeEventHandler(token))
    }

    func testStorageHelpers() {
        XCTAssertEqual(UfsStorage.svn("u").count, 2)
        XCTAssertEqual(UfsStorage.yandex(accessToken: "t", clientId: "c")["client_id"] as? String, "c")
        XCTAssertNil(UfsStorage.gdrive(accessToken: "t")["refresh_token"])
        let ssh = UfsStorage.gitSsh("git@host:me/v.git", user: "git", privateKeyPath: "/k")["auth"] as? [String: Any]
        XCTAssertEqual(ssh?["type"] as? String, "ssh_key")
        XCTAssertEqual(ssh?["private_key"] as? String, "/k")
    }

    func testTwoComputers() async throws {
        let st = UfsStorage.memory("swift-\(UUID().uuidString)")
        let fa = tmp(), fb = tmp()
        let a = try client("MAC-A")
        let b = try client("MAC-B")
        defer {
            a.close()
            b.close()
        }
        let created = try await a.call("vault.create", [
            "storage": st, "name": "Home", "password": "pw", "insecure_fast_kdf": true,
        ]) as? [String: Any]
        let vault = try XCTUnwrap(created?["vault"] as? String)
        let phrase = try XCTUnwrap(created?["recovery_phrase"] as? String)
        XCTAssertEqual(phrase.split(separator: " ").count, 24)

        let folder = try await a.addFolder(vault, localPath: fa, name: "Docs")
        try write(fa, "hello.txt", "v1")
        let report = try await a.syncNow(vault)
        XCTAssertEqual((report[vault] as? [String: Any])?["ok"] as? Bool, true)

        // Second computer: wrong password, then the recovery phrase.
        let wrong = await errorCode { _ = try await b.openVault(storage: st, password: "bad") }
        XCTAssertEqual(wrong, "wrong_secret")
        let opened = try await b.openVault(storage: st, recoveryPhrase: phrase)
        XCTAssertEqual(opened, vault)
        try await b.unlockVault(vault, password: "pw")
        let bFolders = try await b.folders(vault)
        XCTAssertEqual(bFolders.first?["name"] as? String, "Docs")
        let question = try await b.connectFolder(vault, folder: folder, localPath: fb)
        XCTAssertNil(question)
        _ = try await b.syncNow(vault)
        XCTAssertEqual(try read(fb, "hello.txt"), "v1")
        let devices = try await b.devices(vault)
        XCTAssertEqual(devices.count, 2)

        // History: replaced on A, the old version is kept on B and restored under another name.
        try write(fa, "hello.txt", "version 2")
        _ = try await a.syncNow(vault)
        _ = try await b.syncNow(vault)
        XCTAssertEqual(try read(fb, "hello.txt"), "version 2")
        let hist = try await b.history(vault, folder: folder)
        let first = try XCTUnwrap(hist.first)
        XCTAssertEqual(first["path"] as? String, "hello.txt")
        let id = try XCTUnwrap((first["id"] as? NSNumber)?.int64Value)
        let restored = try await b.restore(vault, versionId: id)
        XCTAssertEqual(try String(contentsOfFile: restored, encoding: .utf8), "v1")
        XCTAssertEqual(try read(fb, "hello.txt"), "version 2")

        // A conflict becomes a question.
        try write(fa, "hello.txt", "A")
        try write(fb, "hello.txt", "BB")
        _ = try await a.syncNow(vault)
        _ = try await b.syncNow(vault)
        let qs = try await b.questions()
        XCTAssertEqual(qs.first?["kind"] as? String, "file_conflict")
        let qid = try XCTUnwrap(qs.first?["id"] as? String)
        try await b.answer(vault, question: qid, choice: "keep_both")
        let left = try await b.questions(vault)
        XCTAssertTrue(left.isEmpty)

        // New access data must open the same vault.
        let bad = await errorCode { try await b.setStorage(vault, storage: UfsStorage.memory("other-\(UUID().uuidString)")) }
        XCTAssertNotNil(bad)

        // A new recovery phrase replaces the old one.
        let fresh = try await a.renewRecoveryPhrase(vault)
        XCTAssertEqual(fresh.split(separator: " ").count, 24)
        XCTAssertNotEqual(fresh, phrase)
        let c = try client("MAC-C")
        defer { c.close() }
        let old = await errorCode { _ = try await c.openVault(storage: st, recoveryPhrase: phrase) }
        XCTAssertEqual(old, "wrong_secret")
        let both = await errorCode { _ = try await c.openVault(storage: st, password: "pw", recoveryPhrase: fresh) }
        XCTAssertEqual(both, "bad_request")
        let reopened = try await c.openVault(storage: st, recoveryPhrase: fresh, deviceName: "MAC-C")
        XCTAssertEqual(reopened, vault)
    }
}
