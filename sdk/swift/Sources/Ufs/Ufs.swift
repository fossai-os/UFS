// UFS (Unattended File Sync) for Swift: macOS and iOS.
//
//   let ufs = try UfsClient(config: ["start_sync": true])
//   ufs.onEvent { event in print(event.name, event.data ?? "") }
//   let v = try await ufs.call("vault.create", ["storage": UfsStorage.webdav(url, user, pass, flavor: "nextcloud"),
//                                               "name": "Home", "password": password])
//
// Every command of docs/api.md is available through `call`.

import CUfs
import Foundation

public struct UfsError: Error, CustomStringConvertible {
    public let code: String
    public let message: String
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
    var handlers: [(UfsEvent) -> Void] = []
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
    let hs = box.handlers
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

    /// Handlers run on a UFS background thread.
    public func onEvent(_ handler: @escaping (UfsEvent) -> Void) {
        events.lock.lock()
        events.handlers.append(handler)
        events.lock.unlock()
    }

    private func request(_ cmd: String, _ args: [String: Any]) throws -> String {
        idLock.lock()
        nextId += 1
        let id = nextId
        idLock.unlock()
        let data = try JSONSerialization.data(withJSONObject: ["id": id, "cmd": cmd, "args": args])
        return String(data: data, encoding: .utf8)!
    }

    private static func unwrap(_ text: String) throws -> Any? {
        guard let obj = try JSONSerialization.jsonObject(with: Data(text.utf8), options: [.fragmentsAllowed]) as? [String: Any] else {
            throw UfsError(code: "internal", message: text)
        }
        if obj["ok"] as? Bool == true { return obj["result"] }
        let e = obj["error"] as? [String: Any]
        throw UfsError(code: e?["code"] as? String ?? "internal", message: e?["message"] as? String ?? text)
    }

    /// Runs a command and blocks until it finishes (use for quick commands).
    public func callSync(_ cmd: String, _ args: [String: Any] = [:]) throws -> Any? {
        guard let handle else { throw UfsError(code: "closed", message: "client is closed") }
        let req = try request(cmd, args)
        let r = req.withCString { ufs_call(handle, $0) }
        defer { ufs_free(r) }
        return try Self.unwrap(r.map { String(cString: $0) } ?? "")
    }

    /// Runs a command on a UFS thread.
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
}

/// Storage descriptions for vault.create / vault.open (see docs/api.md).
public enum UfsStorage {
    public static func local(_ path: String) -> [String: Any] { ["type": "local", "path": path] }
    /// flavor: generic, nextcloud, owncloud, mail_ru, yandex.
    public static func webdav(_ url: String, _ user: String, _ password: String, flavor: String = "generic") -> [String: Any] {
        ["type": "webdav", "url": url, "user": user, "password": password, "flavor": flavor]
    }
    public static func github(owner: String, repo: String, token: String) -> [String: Any] {
        ["type": "github", "owner": owner, "repo": repo, "token": token, "create_repo": true]
    }
    /// provider: gitlab, gitea, forgejo, gogs, bitbucket, git.
    public static func git(_ url: String, user: String, password: String, provider: String = "git") -> [String: Any] {
        ["type": "git", "url": url, "provider": provider, "auth": ["type": "password", "user": user, "password": password]]
    }
    public static func memory(_ name: String) -> [String: Any] { ["type": "memory", "name": name] }
}
