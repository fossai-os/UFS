// UFS (Unattended File Sync) for Swift: macOS and iOS.
//
//   let ufs = try UfsClient(config: ["start_sync": true])
//   let token = ufs.onEvent { event in print(event.name, event.data ?? "") }
//   let created = try await ufs.createVault(storage: UfsStorage.webdav(url, user, pass, flavor: "nextcloud"),
//                                           name: "Home", password: password)
//   ufs.removeEventHandler(token)
//
// Every typed method exists twice: blocking (`try ufs.vaults()`) and async (`try await ufs.vaults()`).
// Any command of docs/api.md is also available through `callSync` / `call`.

import CUfs
import Foundation

public struct UfsError: Error, CustomStringConvertible {
    /// One of the codes in docs/api.md, or "init_failed" / "closed" / "internal" on the client side.
    public let code: String
    public let message: String
    public init(code: String, message: String) {
        self.code = code
        self.message = message
    }
    public var description: String { "\(code): \(message)" }
}

public struct UfsEvent {
    public let name: String
    public let vault: String?
    public let data: Any?
}

/// Holds handlers; passed to the C side as user data.
private final class EventBox {
    let lock = NSLock()
    var nextToken = 0
    var handlers: [(token: Int, handler: (UfsEvent) -> Void)] = []
}

private final class DoneBox {
    let done: (String) -> Void
    init(_ done: @escaping (String) -> Void) { self.done = done }
}

private func eventThunk(_ user: UnsafeMutableRawPointer?, _ json: UnsafePointer<CChar>?) {
    guard let user, let json else { return }
    let box = Unmanaged<EventBox>.fromOpaque(user).takeUnretainedValue()
    guard let data = String(cString: json).data(using: .utf8),
          let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
          let name = obj["event"] as? String else { return }
    let ev = UfsEvent(name: name, vault: obj["vault"] as? String, data: obj["data"])
    box.lock.lock()
    let hs = box.handlers.map { $0.handler }
    box.lock.unlock()
    hs.forEach { $0(ev) }
}

private func doneThunk(_ user: UnsafeMutableRawPointer?, _ json: UnsafePointer<CChar>?) {
    guard let user else { return }
    let box = Unmanaged<DoneBox>.fromOpaque(user).takeRetainedValue()
    box.done(json.map { String(cString: $0) } ?? "")
}

/// UFS running inside this process. Thread-safe. Call `close()` (or release it) to stop.
public final class UfsClient {
    private var handle: OpaquePointer?
    private let events = EventBox()
    private var nextId = 0
    private let idLock = NSLock()

    public static var nativeVersion: String { String(cString: ufs_version()) }

    /// `config`: data_dir, secret_store ("os"/"file"), device_name, lang ("ru"/"en"), start_sync.
    public init(config: [String: Any] = [:]) throws {
        let json = String(data: try JSONSerialization.data(withJSONObject: config), encoding: .utf8)!
        let user = Unmanaged.passUnretained(events).toOpaque()
        handle = json.withCString { ufs_init($0, eventThunk, user) }
        if handle == nil {
            let e = ufs_last_error()
            defer { ufs_free(e) }
            throw UfsError(code: "init_failed", message: e.map { String(cString: $0) } ?? "UFS failed to start")
        }
    }

    deinit { close() }

    /// Adds an event handler; it runs on a UFS background thread. Returns a token for `removeEventHandler`.
    @discardableResult
    public func onEvent(_ handler: @escaping (UfsEvent) -> Void) -> Int {
        events.lock.lock()
        defer { events.lock.unlock() }
        events.nextToken += 1
        events.handlers.append((token: events.nextToken, handler: handler))
        return events.nextToken
    }

    /// Removes a handler added by `onEvent`. Returns false if there was no such handler.
    @discardableResult
    public func removeEventHandler(_ token: Int) -> Bool {
        events.lock.lock()
        defer { events.lock.unlock() }
        guard let i = events.handlers.firstIndex(where: { $0.token == token }) else { return false }
        events.handlers.remove(at: i)
        return true
    }

    private func request(_ cmd: String, _ args: [String: Any]) throws -> String {
        idLock.lock()
        nextId += 1
        let id = nextId
        idLock.unlock()
        let data = try JSONSerialization.data(withJSONObject: ["id": id, "cmd": cmd, "args": args] as [String: Any])
        return String(data: data, encoding: .utf8)!
    }

    private static func unwrap(_ text: String) throws -> Any? {
        guard let obj = try? JSONSerialization.jsonObject(with: Data(text.utf8), options: [.fragmentsAllowed]) as? [String: Any] else {
            throw UfsError(code: "internal", message: text.isEmpty ? "empty response" : text)
        }
        if obj["ok"] as? Bool == true {
            let r = obj["result"]
            return r is NSNull ? nil : r
        }
        let e = obj["error"] as? [String: Any]
        throw UfsError(code: e?["code"] as? String ?? "internal", message: e?["message"] as? String ?? text)
    }

    /// Runs a command and blocks until it finishes. Returns the `result` (nil for none).
    public func callSync(_ cmd: String, _ args: [String: Any] = [:]) throws -> Any? {
        guard let handle else { throw UfsError(code: "closed", message: "client is closed") }
        let req = try request(cmd, args)
        let r = req.withCString { ufs_call(handle, $0) }
        defer { ufs_free(r) }
        return try Self.unwrap(r.map { String(cString: $0) } ?? "")
    }

    /// Runs a command on a UFS thread. Returns the `result` (nil for none).
    public func call(_ cmd: String, _ args: [String: Any] = [:]) async throws -> Any? {
        guard let handle else { throw UfsError(code: "closed", message: "client is closed") }
        let req = try request(cmd, args)
        let text: String = await withCheckedContinuation { cont in
            let box = Unmanaged.passRetained(DoneBox { cont.resume(returning: $0) }).toOpaque()
            req.withCString { ufs_call_async(handle, $0, doneThunk, box) }
        }
        return try Self.unwrap(text)
    }

    public func close() {
        if let h = handle {
            handle = nil
            ufs_shutdown(h)
        }
    }

    // MARK: - Argument builders and result conversion

    /// Drops nil values: optional arguments are never sent as null.
    private static func args(_ d: [String: Any?]) -> [String: Any] { d.compactMapValues { $0 } }

    private static func object(_ v: Any?) -> [String: Any] { v as? [String: Any] ?? [:] }
    private static func array(_ v: Any?) -> [[String: Any]] { v as? [[String: Any]] ?? [] }
    private static func string(_ v: Any?, _ key: String) -> String { object(v)[key] as? String ?? "" }

    private static func secretArgs(_ base: [String: Any?], password: String?, recoveryPhrase: String?) throws -> [String: Any] {
        guard (password == nil) != (recoveryPhrase == nil) else {
            throw UfsError(code: "bad_request", message: "give exactly one of password / recoveryPhrase")
        }
        var a = args(base)
        if let password { a["password"] = password }
        if let recoveryPhrase { a["recovery_phrase"] = recoveryPhrase }
        return a
    }

    private static func createArgs(_ storage: [String: Any], _ name: String, _ password: String, _ deviceName: String?) -> [String: Any] {
        args(["storage": storage, "name": name, "password": password, "device_name": deviceName])
    }

    private static func openArgs(_ storage: [String: Any], _ password: String?, _ phrase: String?, _ deviceName: String?) throws -> [String: Any] {
        try secretArgs(["storage": storage, "device_name": deviceName], password: password, recoveryPhrase: phrase)
    }

    private static func addFolderArgs(_ vault: String, _ localPath: String, _ name: String?, _ settings: [String: Any]?) -> [String: Any] {
        args(["vault": vault, "local_path": localPath, "name": name, "settings": settings])
    }

    private static func connectResult(_ r: Any?) -> String? {
        let o = object(r)
        return o["result"] as? String == "needs_answer" ? o["question"] as? String : nil
    }

    private static func answerArgs(_ vault: String, _ question: String, _ choice: String, _ similar: Bool) -> [String: Any] {
        ["vault": vault, "question": question, "choice": choice, "apply_to_similar": similar]
    }

    // MARK: - Vaults (blocking)

    /// vault.create → ["vault": id, "recovery_phrase": 24 words]: show the phrase to the user.
    public func createVault(storage: [String: Any], name: String, password: String, deviceName: String? = nil) throws -> [String: Any] {
        Self.object(try callSync("vault.create", Self.createArgs(storage, name, password, deviceName)))
    }

    /// vault.open (second computer) with exactly one of password / recoveryPhrase. Returns the vault id.
    public func openVault(storage: [String: Any], password: String? = nil, recoveryPhrase: String? = nil,
                          deviceName: String? = nil) throws -> String {
        Self.string(try callSync("vault.open", Self.openArgs(storage, password, recoveryPhrase, deviceName)), "vault")
    }

    /// vault.unlock with exactly one of password / recoveryPhrase (the key on this computer is lost).
    public func unlockVault(_ vault: String, password: String? = nil, recoveryPhrase: String? = nil) throws {
        _ = try callSync("vault.unlock", Self.secretArgs(["vault": vault], password: password, recoveryPhrase: recoveryPhrase))
    }

    /// vault.list
    public func vaults() throws -> [[String: Any]] { Self.array(try callSync("vault.list")) }

    /// vault.get
    public func vault(_ vault: String) throws -> [String: Any] { Self.object(try callSync("vault.get", ["vault": vault])) }

    /// vault.set_storage: new access data (token, app password, moved server). Throws if it does not open the same vault.
    public func setStorage(_ vault: String, storage: [String: Any]) throws {
        _ = try callSync("vault.set_storage", ["vault": vault, "storage": storage])
    }

    /// vault.forget: disconnect this computer (data in the cloud stays).
    public func forgetVault(_ vault: String) throws { _ = try callSync("vault.forget", ["vault": vault]) }

    public func changePassword(_ vault: String, newPassword: String) throws {
        _ = try callSync("vault.change_password", ["vault": vault, "new_password": newPassword])
    }

    /// vault.renew_recovery → the new phrase (the old one stops working).
    public func renewRecoveryPhrase(_ vault: String) throws -> String {
        Self.string(try callSync("vault.renew_recovery", ["vault": vault]), "recovery_phrase")
    }

    public func devices(_ vault: String) throws -> [[String: Any]] { Self.array(try callSync("vault.devices", ["vault": vault])) }
    public func capacity(_ vault: String) throws -> [String: Any] { Self.object(try callSync("vault.capacity", ["vault": vault])) }

    /// storage.test → kind, location, has_vault, capacity.
    public func testStorage(_ storage: [String: Any]) throws -> [String: Any] {
        Self.object(try callSync("storage.test", ["storage": storage]))
    }

    // MARK: - Folders (blocking)

    public func knownFolders() throws -> [[String: Any]] { Self.array(try callSync("known_folders.list")) }
    public func folders(_ vault: String) throws -> [[String: Any]] { Self.array(try callSync("folder.list", ["vault": vault])) }

    /// folder.add with a local path. Returns the folder id.
    public func addFolder(_ vault: String, localPath: String, name: String? = nil, settings: [String: Any]? = nil) throws -> String {
        Self.string(try callSync("folder.add", Self.addFolderArgs(vault, localPath, name, settings)), "folder")
    }

    /// folder.add of a known folder: desktop, documents, downloads, pictures, music, videos. Returns the folder id.
    public func addKnownFolder(_ vault: String, known: String, name: String? = nil) throws -> String {
        Self.string(try callSync("folder.add", Self.args(["vault": vault, "known": known, "name": name])), "folder")
    }

    /// folder.connect. Returns the question id when the local folder is not empty ("needs_answer"), else nil.
    public func connectFolder(_ vault: String, folder: String, localPath: String? = nil) throws -> String? {
        Self.connectResult(try callSync("folder.connect", Self.args(["vault": vault, "folder": folder, "local_path": localPath])))
    }

    public func disconnectFolder(_ vault: String, folder: String) throws {
        _ = try callSync("folder.disconnect", ["vault": vault, "folder": folder])
    }

    public func pauseFolder(_ vault: String, folder: String, paused: Bool) throws {
        _ = try callSync("folder.pause", ["vault": vault, "folder": folder, "paused": paused])
    }

    public func setFolderSettings(_ vault: String, folder: String, settings: [String: Any]) throws {
        _ = try callSync("folder.settings", ["vault": vault, "folder": folder, "settings": settings])
    }

    // MARK: - Sync, settings, questions, history (blocking)

    /// sync.now (all vaults when nil) → ["<vault>": ["ok": …, "report" | "error": …]].
    public func syncNow(_ vault: String? = nil) throws -> [String: Any] {
        Self.object(try callSync("sync.now", Self.args(["vault": vault])))
    }

    public func startSync() throws { _ = try callSync("sync.start") }
    public func stopSync() throws { _ = try callSync("sync.stop") }
    public func syncStatus() throws -> [String: Any] { Self.object(try callSync("sync.status")) }

    public func settings() throws -> [String: Any] { Self.object(try callSync("settings.get")) }

    /// settings.set with the given fields. Returns the new settings.
    public func setSettings(_ changes: [String: Any]) throws -> [String: Any] {
        Self.object(try callSync("settings.set", changes))
    }

    /// questions.list (all vaults when nil).
    public func questions(_ vault: String? = nil) throws -> [[String: Any]] {
        Self.array(try callSync("questions.list", Self.args(["vault": vault])))
    }

    /// questions.answer → report.
    @discardableResult
    public func answer(_ vault: String, question: String, choice: String, applyToSimilar: Bool = false) throws -> Any? {
        try callSync("questions.answer", Self.answerArgs(vault, question, choice, applyToSimilar))
    }

    /// history.list → [id, folder, path, reason, time_ms, size].
    public func history(_ vault: String, folder: String? = nil, path: String? = nil) throws -> [[String: Any]] {
        Self.array(try callSync("history.list", Self.args(["vault": vault, "folder": folder, "path": path])))
    }

    /// history.restore → the restored file path.
    public func restore(_ vault: String, versionId: Int64) throws -> String {
        Self.string(try callSync("history.restore", ["vault": vault, "id": versionId]), "path")
    }

    // MARK: - Async versions (same names; Swift picks these inside async code with `await`)

    public func createVault(storage: [String: Any], name: String, password: String, deviceName: String? = nil) async throws -> [String: Any] {
        Self.object(try await call("vault.create", Self.createArgs(storage, name, password, deviceName)))
    }

    public func openVault(storage: [String: Any], password: String? = nil, recoveryPhrase: String? = nil,
                          deviceName: String? = nil) async throws -> String {
        Self.string(try await call("vault.open", Self.openArgs(storage, password, recoveryPhrase, deviceName)), "vault")
    }

    public func unlockVault(_ vault: String, password: String? = nil, recoveryPhrase: String? = nil) async throws {
        _ = try await call("vault.unlock", Self.secretArgs(["vault": vault], password: password, recoveryPhrase: recoveryPhrase))
    }

    public func vaults() async throws -> [[String: Any]] { Self.array(try await call("vault.list")) }
    public func vault(_ vault: String) async throws -> [String: Any] { Self.object(try await call("vault.get", ["vault": vault])) }

    public func setStorage(_ vault: String, storage: [String: Any]) async throws {
        _ = try await call("vault.set_storage", ["vault": vault, "storage": storage])
    }

    public func forgetVault(_ vault: String) async throws { _ = try await call("vault.forget", ["vault": vault]) }

    public func changePassword(_ vault: String, newPassword: String) async throws {
        _ = try await call("vault.change_password", ["vault": vault, "new_password": newPassword])
    }

    public func renewRecoveryPhrase(_ vault: String) async throws -> String {
        Self.string(try await call("vault.renew_recovery", ["vault": vault]), "recovery_phrase")
    }

    public func devices(_ vault: String) async throws -> [[String: Any]] { Self.array(try await call("vault.devices", ["vault": vault])) }
    public func capacity(_ vault: String) async throws -> [String: Any] { Self.object(try await call("vault.capacity", ["vault": vault])) }

    public func testStorage(_ storage: [String: Any]) async throws -> [String: Any] {
        Self.object(try await call("storage.test", ["storage": storage]))
    }

    public func knownFolders() async throws -> [[String: Any]] { Self.array(try await call("known_folders.list")) }
    public func folders(_ vault: String) async throws -> [[String: Any]] { Self.array(try await call("folder.list", ["vault": vault])) }

    public func addFolder(_ vault: String, localPath: String, name: String? = nil, settings: [String: Any]? = nil) async throws -> String {
        Self.string(try await call("folder.add", Self.addFolderArgs(vault, localPath, name, settings)), "folder")
    }

    public func addKnownFolder(_ vault: String, known: String, name: String? = nil) async throws -> String {
        Self.string(try await call("folder.add", Self.args(["vault": vault, "known": known, "name": name])), "folder")
    }

    public func connectFolder(_ vault: String, folder: String, localPath: String? = nil) async throws -> String? {
        Self.connectResult(try await call("folder.connect", Self.args(["vault": vault, "folder": folder, "local_path": localPath])))
    }

    public func disconnectFolder(_ vault: String, folder: String) async throws {
        _ = try await call("folder.disconnect", ["vault": vault, "folder": folder])
    }

    public func pauseFolder(_ vault: String, folder: String, paused: Bool) async throws {
        _ = try await call("folder.pause", ["vault": vault, "folder": folder, "paused": paused])
    }

    public func setFolderSettings(_ vault: String, folder: String, settings: [String: Any]) async throws {
        _ = try await call("folder.settings", ["vault": vault, "folder": folder, "settings": settings])
    }

    public func syncNow(_ vault: String? = nil) async throws -> [String: Any] {
        Self.object(try await call("sync.now", Self.args(["vault": vault])))
    }

    public func startSync() async throws { _ = try await call("sync.start") }
    public func stopSync() async throws { _ = try await call("sync.stop") }
    public func syncStatus() async throws -> [String: Any] { Self.object(try await call("sync.status")) }

    public func settings() async throws -> [String: Any] { Self.object(try await call("settings.get")) }

    public func setSettings(_ changes: [String: Any]) async throws -> [String: Any] {
        Self.object(try await call("settings.set", changes))
    }

    public func questions(_ vault: String? = nil) async throws -> [[String: Any]] {
        Self.array(try await call("questions.list", Self.args(["vault": vault])))
    }

    @discardableResult
    public func answer(_ vault: String, question: String, choice: String, applyToSimilar: Bool = false) async throws -> Any? {
        try await call("questions.answer", Self.answerArgs(vault, question, choice, applyToSimilar))
    }

    public func history(_ vault: String, folder: String? = nil, path: String? = nil) async throws -> [[String: Any]] {
        Self.array(try await call("history.list", Self.args(["vault": vault, "folder": folder, "path": path])))
    }

    public func restore(_ vault: String, versionId: Int64) async throws -> String {
        Self.string(try await call("history.restore", ["vault": vault, "id": versionId]), "path")
    }
}

/// Storage descriptions for vault.create / vault.open / setStorage / testStorage (see docs/api.md).
/// Optional values that are nil are not included.
public enum UfsStorage {
    private static func clean(_ d: [String: Any?]) -> [String: Any] { d.compactMapValues { $0 } }

    /// A folder: USB stick, network share.
    public static func local(_ path: String) -> [String: Any] { ["type": "local", "path": path] }
    /// flavor: generic, nextcloud, owncloud, mail_ru, yandex.
    public static func webdav(_ url: String, _ user: String, _ password: String, flavor: String = "generic") -> [String: Any] {
        ["type": "webdav", "url": url, "user": user, "password": password, "flavor": flavor]
    }
    public static func github(owner: String, repo: String, token: String, createRepo: Bool = true) -> [String: Any] {
        ["type": "github", "owner": owner, "repo": repo, "token": token, "create_repo": createRepo]
    }
    /// provider: gitlab, gitea, forgejo, gogs, bitbucket, git. password: password or access token.
    public static func git(_ url: String, user: String, password: String, provider: String = "git") -> [String: Any] {
        ["type": "git", "url": url, "provider": provider, "auth": ["type": "password", "user": user, "password": password]]
    }
    /// Git over SSH with a private key file.
    public static func gitSsh(_ url: String, user: String, privateKeyPath: String, provider: String = "git") -> [String: Any] {
        ["type": "git", "url": url, "provider": provider, "auth": ["type": "ssh_key", "user": user, "private_key": privateKeyPath]]
    }
    public static func svn(_ url: String, user: String? = nil, password: String? = nil) -> [String: Any] {
        clean(["type": "svn", "url": url, "user": user, "password": password])
    }
    /// Yandex Disk (OAuth).
    public static func yandex(accessToken: String, refreshToken: String? = nil, clientId: String? = nil) -> [String: Any] {
        clean(["type": "yandex", "access_token": accessToken, "refresh_token": refreshToken, "client_id": clientId])
    }
    /// Google Drive (OAuth).
    public static func gdrive(accessToken: String, refreshToken: String? = nil, clientId: String? = nil,
                              clientSecret: String? = nil) -> [String: Any] {
        clean(["type": "gdrive", "access_token": accessToken, "refresh_token": refreshToken,
               "client_id": clientId, "client_secret": clientSecret])
    }
    public static func googleDrive(accessToken: String, refreshToken: String? = nil, clientId: String? = nil,
                                   clientSecret: String? = nil) -> [String: Any] {
        gdrive(accessToken: accessToken, refreshToken: refreshToken, clientId: clientId, clientSecret: clientSecret)
    }
    /// In-process storage for tests and examples.
    public static func memory(_ name: String) -> [String: Any] { ["type": "memory", "name": name] }
}
