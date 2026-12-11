# UFS — Unattended File Sync

*[Русский](README.md)*

**UFS is a library for keeping folders the same on all your computers — like OneDrive, but through
a storage you choose, encrypted on your own computer.** The core is written in Rust; SDKs exist for
C#, Go, Python, Java, Kotlin, Node.js, Dart, C/C++ and Swift — embed UFS into your own programs.
Ready-made programs built on these SDKs live in [examples/](examples/README.md) and can be used right
away.

Desktop, Documents, Downloads and any other folder stay identical on your home and work computers,
laptop and server. The data lives where you already have space:

GitHub · GitLab (including self-hosted) · Gitea / Forgejo / Gogs · Bitbucket · your own git server over SSH ·
SVN · Nextcloud / ownCloud · Yandex Disk · Mail.ru Cloud · Google Drive · any WebDAV ·
a folder, USB stick or NAS

> ⚠️ Work in progress; the first release is being prepared. Use it for important data only if you
> keep a separate backup.

## Why UFS

* **Your data, your storage.** There are no UFS servers; nothing to buy or sign up for.
* **Encrypted on the device.** XChaCha20-Poly1305, key derived from the password with Argon2id,
  24-word recovery phrase. The storage only sees encrypted packs — neither contents nor file names.
* **UFS never decides for you.** A file changed on two computers, a non-empty folder on a new
  computer, many files deleted at once — UFS asks, explains the situation in plain words, and
  overwrites nothing until you answer.
* **Nothing gets lost.** Replaced and deleted files stay in the version history for 30 days.
* **Nearly instant.** Changes are sent within a couple of seconds; other computers check the
  storage with a cheap request every 10–30 seconds (configurable).
* **For everyone.** A desktop app with a wizard that explains, for every service, where to get an
  app password or token; a service for servers; a command line; SDKs for nine languages.

## Getting started

* **To use it** — 📖 [step-by-step guide for beginners](docs/guide.en.md): choosing a storage,
  connecting each service, the second computer, how to answer UFS questions, restoring files and
  passwords.
* **To embed it** — 🧩 [SDK guide](docs/sdk.md) (in Russian, with an English summary) and the
  [list of SDKs](sdk/README.md).

## Library and SDKs

| Language | Package | Documentation |
|---|---|---|
| C# / .NET | `Ufs` (assembly `Ufs.Net`) | [sdk/csharp](sdk/csharp/README.md) |
| Python | `ufs-sync` | [sdk/python](sdk/python/README.md) |
| Go | `github.com/fossai-os/UFS/sdk/go` | [sdk/go](sdk/go/README.md) |
| Java | `io.github.anomal3:ufs` | [sdk/java](sdk/java/README.md) |
| Kotlin | `ufs-kotlin` (coroutines, Flow) | [sdk/kotlin](sdk/kotlin/README.md) |
| Node.js / TypeScript | `ufs-sync` | [sdk/node](sdk/node/README.md) |
| Dart / Flutter | `ufs_sync` | [sdk/dart](sdk/dart/README.md) |
| C / C++ | `ufs.h`, `ufs.hpp` | [sdk/cpp](sdk/cpp/README.md) |
| Swift | `Ufs` (SwiftPM) | [sdk/swift](sdk/swift/README.md) |

Every SDK works the same way: open UFS, create or connect a storage, add folders, receive events and
answer conflict questions. Any command of [docs/api.md](docs/api.md) can also be called directly.

```python
import ufs
with ufs.Client(start_sync=True) as u:
    v = u.create_vault(ufs.storage.webdav(url, user, app_password, "nextcloud"), "Home", password)
    print("Write down:", v["recovery_phrase"])
    u.add_folder(v["vault"], known="desktop")
```

## Ready-made programs (examples)

| Program | Built on | Where |
|---|---|---|
| Desktop app (Windows, macOS, Linux): tray icon, connection wizard, questions, version history | C# SDK + Avalonia | [examples/desktop](examples/desktop/README.md) |
| `ufs-agent` service: syncs without a logged-in user (Windows service, systemd, launchd) | Go SDK | [examples/agent-go](examples/agent-go/README.md) |
| `ufs` command line and console interface | Python SDK | [examples/cli-python](examples/cli-python/README.md) |

| Main window | Conflict question |
|---|---|
| ![](docs/images/desktop-main.en.png) | ![](docs/images/desktop-questions.en.png) |

## Status

| Part | Status |
|---|---|
| Encryption, storage format, sync engine, conflict questions | ✅ tests, two-computer scenarios |
| Storages: folder/NAS, WebDAV (Nextcloud, ownCloud, Yandex, Mail.ru), GitHub, GitLab, Gitea, Bitbucket, git over SSH, SVN, Google Drive, Yandex Disk API | ✅ (browser sign-in for Google and Yandex — ⏳) |
| Command API, C ABI (`ufs-api`, `ufs-ffi`, `ufsd`) | ✅ [docs/api.md](docs/api.md) (in Russian) |
| SDKs for nine languages | ✅ tested on Windows (Swift not yet built on a Mac) |
| Desktop app, service, command line | ✅ |
| Installers, testing across computers and OSes, CI | ⏳ |
| Files on demand (visible, downloaded when opened) | v2 |

## How it works

```
 Computer A                                    Computer B
 ┌───────────────┐                             ┌───────────────┐
 │ Desktop       │   changes → encryption      │ Desktop       │
 │ Documents     │ ──► packs ──► storage ─────►│ Documents     │
 │ …             │        (GitHub, Nextcloud,  │ …             │
 └───────────────┘         NAS, …)             └───────────────┘
```

* Changes are collected into encrypted **packs**; small files are packed together, large files are
  split into chunks, identical chunks are not uploaded twice.
* A **journal** in the storage records which file versions exist; every computer appends its
  changes and reconciles them with the others.
* Computers do not need to be online at the same time and do not know about each other — they only
  share the storage.
* When two computers change the same thing, it is not "last writer wins" but a **question** to the
  user.

Format details: [core/crates/ufs-format](core/crates/ufs-format); the protocol for programs:
[docs/api.md](docs/api.md).

## For developers

Core (Rust ≥ 1.89):

```
cd core
cargo test --workspace
cargo build --release -p ufs-ffi     # ufs.dll / libufs.so / libufs.dylib for SDKs and clients
```

How to embed UFS: [docs/sdk.md](docs/sdk.md). Any command can be sent as a JSON request through the
C ABI, `ufsd` (stdin/stdout) or the `ufs-agent` HTTP channel.

Tools for the SDKs and clients install portably (the system is not changed):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\devtools-install.ps1   # F:\DevTools by default
. F:\DevTools\env.ps1                                                     # use them in this console
```

## Contributing

Bugs and ideas: [Issues](https://github.com/fossai-os/UFS/issues). Pull requests are welcome;
please discuss large changes in an Issue first.

## License

MIT or Apache-2.0, at your option ([`LICENSE-MIT`](LICENSE-MIT), [`LICENSE-APACHE`](LICENSE-APACHE)).

Anyone may use, modify, embed (including in commercial and closed-source software) and distribute
UFS. Just keep the copyright notice and the license text. Apache-2.0 additionally grants an explicit
patent license.

By contributing to this repository you agree that your contributions are licensed under the same
terms (MIT OR Apache-2.0).
