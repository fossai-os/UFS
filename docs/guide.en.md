# UFS: step-by-step guide

*[Русская версия](guide.md)*

This guide is for people who have never set up synchronization. If something is unclear, open an
[Issue](https://github.com/fossai-os/UFS/issues) and we will improve it.

**Contents**

1. [What UFS is, in plain words](#1-what-ufs-is-in-plain-words)
2. [Installation](#2-installation)
3. [Choosing a storage](#3-choosing-a-storage)
4. [Connecting a storage — step by step for each service](#4-connecting-a-storage)
5. [First computer: create a storage](#5-first-computer-create-a-storage)
6. [Which folders to synchronize](#6-which-folders-to-synchronize)
7. [Second computer](#7-second-computer)
8. [UFS questions: conflicts and other unclear cases](#8-ufs-questions)
9. [Version history: get back an old or deleted file](#9-version-history)
10. [Password and recovery phrase](#10-password-and-recovery-phrase)
11. [Settings](#11-settings)
12. [Servers, NAS, computers nobody logs into](#12-servers-nas-computers-nobody-logs-into)
13. [Command line](#13-command-line)
14. [If something goes wrong](#14-if-something-goes-wrong)

---

## 1. What UFS is, in plain words

UFS keeps the same files on all your computers: put a document on the Desktop at home, and a few
seconds later it is on the Desktop at work.

It is like OneDrive or Dropbox, with three differences:

* **You choose the storage.** Files live where you already have space: GitHub, GitLab, Nextcloud,
  Yandex Disk, Mail.ru Cloud, your own server, a home NAS or even a USB stick. There are no UFS
  servers.
* **Everything is encrypted on your computer.** Only encrypted packs reach the storage. The
  service owner sees neither the contents nor the names of your files and folders — only the
  storage name, how many computers are connected and the total size. Without the password (or the
  recovery phrase) nobody can open them, including us.
* **UFS never decides for you.** If the same file was changed on two computers, if the folder on
  the second computer is not empty, if many files were suddenly deleted — UFS stops right there,
  keeps every version and asks what to do, explaining the situation in plain words.

**Words used below:**

| Word | Meaning |
|---|---|
| Storage | where the encrypted data lives (a GitHub repository, a Nextcloud folder, a NAS…). One storage can hold any number of folders |
| Folder | what is synchronized: Desktop, Documents or any folder of yours |
| Storage password | you choose it when creating the storage. Needed to connect a new computer |
| Recovery phrase | 24 English words. Opens the storage if the password is forgotten |
| Question | an unclear situation where UFS waits for your decision |

## 2. Installation

### Windows, macOS, Linux — the desktop app

![UFS main window: the "Home & Work" storage, Documents and Projects folders, one question waiting](images/desktop-main.en.png)

The app lives in the notification area (next to the clock). The icon shows the state:

| Icon | Meaning |
|---|---|
| normal | everything is up to date |
| with arrows | synchronizing |
| with an exclamation mark | there is a question — click the icon |
| with a pause sign | synchronization is paused |
| red | an error (for example, no internet) — UFS retries by itself |

**Download for Windows:** `UFS-0.1.0-windows-x64-Setup.exe` from the
[Releases](https://github.com/fossai-os/UFS/releases) page. It installs for the current user, no
admin rights needed, and offers new versions by itself. If Windows SmartScreen warns about an
unknown publisher (the program is not code-signed yet), choose "More info" → "Run anyway". Without
installing: `UFS-…-Portable.zip`. On macOS and Linux build it yourself for now — see
[examples/desktop](../examples/desktop/README.md).

To start UFS automatically, enable "Start UFS when I sign in" in the settings. Closing the window
does not stop synchronization — to quit completely, use the icon menu.

### Without a graphical interface

* **A service** for servers and NAS — [ufs-agent](../examples/agent-go/README.md), see [section 12](#12-servers-nas-computers-nobody-logs-into).
* **Command line and console interface** — [ufs](../examples/cli-python/README.md), see [section 13](#13-command-line).

## 3. Choosing a storage

| Storage | Free space | Good for | Keep in mind |
|---|---|---|---|
| Folder, USB stick, NAS | — | home, an office with a shared drive | all computers must see that folder |
| Nextcloud / ownCloud | your server or a provider | people who already have Nextcloud | — |
| Yandex Disk | 5–10 GB | most people in Russia | sign in through the browser, no passwords |
| Mail.ru Cloud | 8 GB | — | support is experimental |
| GitHub | repository up to 1 GB, then UFS switches to Releases by itself | documents, code, small folders | — |
| GitLab | recommended up to 5 GB (hard limit 10 GB) | the same; self-hosted GitLab works too | — |
| Gitea / Forgejo / Gogs | your server | people with their own git server | limits are set by the administrator |
| Bitbucket | recommended up to 2 GB (hard limit 4 GB) | — | — |
| Your own git server over SSH | — | administrators | needs an SSH key |
| SVN (Subversion) | your server | companies using SVN | needs the svn and svnmucc programs |
| Other WebDAV | depends on the server | — | — |

**Tip for beginners:** if you have Yandex Disk or Nextcloud, start with it. If you are a
programmer, GitHub or GitLab. At home with a NAS, a folder on the NAS.

UFS has no limit on the size of a single file, even on GitHub: files are cut into pieces of
0.25–4 MB, pieces are put into packs of up to 45 MB, and identical pieces (say, a copy of the same
video in another folder) are not uploaded twice.

UFS watches how full the storage is and warns you in advance when space runs out or the service's
recommended limit is near.

> One folder — one storage. One storage can hold many folders, and different folders can live in
> different storages (for example, Documents on Nextcloud and projects on GitLab).

## 4. Connecting a storage

In the app press **"+ Connect a storage"**, choose the service and fill in the fields. Below is the same in
detail. **Wherever possible, use a separate app password instead of your main account password** —
it is easy to revoke, and your main password never leaves the browser.

### Folder, USB stick or network share (NAS)

Good for a home NAS, a shared network folder or a USB stick you carry between computers, or a
folder synchronized by another program.

1. Choose "Folder, USB stick or network drive".
2. Enter the folder, e.g. `\\NAS\share\UFS` or `E:\UFS` (on macOS/Linux: `/Volumes/NAS/UFS`,
   `/mnt/nas/UFS`).

### Nextcloud / ownCloud

1. Find the server address — it is what you open in the browser, e.g. `https://cloud.example.com`.
2. Create a separate password: in Nextcloud open **Settings → Security → App passwords**, type
   "UFS" and press **Create new app password**.
3. In UFS enter the server address, your login and that password. The cloud folder is called `UFS`
   by default.

UFS builds the full WebDAV address itself (`…/remote.php/dav/files/LOGIN/UFS`).

### Yandex Disk

**Sign in through the browser (recommended):**

1. Choose "Yandex Disk" → "Sign in through the browser".
2. UFS shows a code and opens the Yandex page. Sign in, enter the code and press **Allow** (a phone
   works too).
3. The wizard goes on by itself.

UFS gets access **only to its own folder** "Apps/UFS - Unattended File Sync" on the Disk; your other
files are not visible to it. UFS never sees or keeps your Yandex password — only the access key
Yandex issues, encrypted with the system's means.

**App password (WebDAV)** — if the browser sign-in is not possible:
[id.yandex.ru](https://id.yandex.ru) → Security → App passwords → Files (WebDAV), name "UFS",
Create; the login is your Yandex login without `@yandex.ru`.

> **Speed.** Yandex limits every connection to about 1 Mbit/s (≈ 0.12 MB/s). UFS sends files over
> 16 connections at once, so uploads run at the speed of your internet connection instead: in a
> test 40 MB went up in 14 seconds.

### Mail.ru Cloud

1. Open Mail.ru mail settings → **Security → Passwords for external apps**.
2. Press **Add**, name it "UFS", allow access to **Cloud (WebDAV)**.
3. The login in UFS is your full e-mail address.

### Google Drive

Browser sign-in comes in the next version of the app. Developers can already pass OAuth tokens in
the storage description (`"type": "gdrive"`, see [api.md](api.md)).

### GitHub

1. On github.com: avatar → **Settings → Developer settings → Personal access tokens → Fine-grained
   tokens → Generate new token**.
2. Name "UFS", expiration as you like, Repository access: **All repositories** (or a repository you
   created beforehand).
3. **Permissions → Repository permissions → Contents: Read and write, Administration: Read and
   write** (so UFS can create a private repository).
4. Press **Generate token** and paste it into UFS together with your GitHub login and the
   repository name (`ufs-vault` by default).

![Connecting GitHub: step-by-step hint on creating a token](images/desktop-wizard-github.en.png)

The repository will be **private**. Data lives in the `ufs` branch. When the repository grows to
1 GB (GitHub's recommendation for git), UFS automatically starts putting new packs into Releases of
the same repository.

> When the token expires, UFS reports that the storage rejects it. Create a new token and enter it
> through the storage menu → **"Change access data…"**. Folders do not need to be reconnected and
> no data is affected. The same way you change an app password of any service or the address of a
> server that moved.

### GitLab

1. Create an empty private project: **New project → Create blank project, Visibility: Private**,
   e.g. `ufs-vault`.
2. In the project: **Settings → Access tokens → Add new token**, role **Maintainer**, scope
   **write_repository**.
3. The address for UFS is the **Clone with HTTPS** link, e.g. `https://gitlab.com/ivan/ufs-vault.git`.

Self-hosted GitLab works the same way.

### Gitea / Forgejo / Gogs

Create an empty private repository. The address is the HTTPS clone link. Instead of the password
you can use an access token (**Settings → Applications → Generate token** with repository write
access).

### Bitbucket

Create an empty private repository. Password: an App password (**Personal settings → App passwords →
Create**, **Repositories: Write**). The address is the HTTPS "Clone" link.

### Your own git server over SSH

An address like `ssh://git@server/srv/ufs.git` or `git@server:ufs.git`. Create an empty repository
on the server with:

```
git init --bare ufs.git
```

The key is your private SSH key (usually `C:\Users\you\.ssh\id_ed25519` or `~/.ssh/id_ed25519`).

### SVN (Subversion)

The address of a folder in the repository, e.g. `https://svn.example.com/repos/main/ufs` (it will be
created). The Subversion tools (`svn` and `svnmucc`) must be installed on this computer. All changes
of one synchronization go into SVN as one revision.

### Other WebDAV server

The full address of a folder on the WebDAV server, login and password.

## 5. First computer: create a storage

1. Open UFS → **+ Connect a storage → Create a new storage**.
2. Choose the service and fill in the fields (see [section 4](#4-connecting-a-storage)). UFS checks
   access before creating anything.
3. Name the storage, e.g. "Home" or "Work".
4. **Choose a storage password.** You need it on every new computer. On this computer UFS keeps the
   key itself (in the system's protected store), so you do not type the password every time.
5. **Write down the recovery phrase** — the 24 words on the screen. On paper is best; keep it away
   from the computer. If the password is forgotten and the phrase is lost, **nobody can open the
   data**.
6. Choose the folders to synchronize ([section 6](#6-which-folders-to-synchronize)).

That is all. The first upload may take a while (depends on size and internet speed); the main
window shows it in percent, and the tray icon tooltip shows the overall percentage. The upload can
be interrupted (shut the computer down, close the app): what was sent is kept, and UFS continues
from there next time.

## 6. Which folders to synchronize

* **User files** — one checkbox for all standard folders at once: Desktop, Documents, Downloads,
  Pictures, Music, Videos; untick the ones you do not need below it. UFS finds where they are on
  every computer, even if the user name differs or the folder was moved to another drive.
* **Any other folder** — "+ Another folder…" in the wizard or the "+ Folder" button of the storage.

Later, the "User files" item in the "+ Folder" window adds all standard folders at once (those
already added are skipped); on the command line: `ufs add-folder STORAGE user-files`.

What UFS does **not** synchronize by default: system and temporary files — `desktop.ini`,
`Thumbs.db`, `.DS_Store`, Office temporary files `~$…` and LibreOffice `.~lock…`, `*.tmp`, the
recycle bin and system folders of drives. In the folder settings you can turn this off, and also
turn on:

* **exclude shortcuts** (`*.lnk`) — handy for the Desktop: program shortcuts often lead nowhere on
  another computer;
* **developer rules** — `node_modules`, `bin`, `obj`, `target`, `build`, `dist`, `.vs`, `.gradle`,
  `__pycache__`, `.venv`, `.dart_tool`.

Your own rules are written like `.gitignore`. In the folder settings you can also choose the
direction: **both ways**, **upload only** (a backup) or **download only**.

## 7. Second computer

1. Install UFS and open **+ Connect a storage → Connect an existing storage**.
2. Choose the same service and enter the same access data.
3. Enter the **storage password** (or the recovery phrase).
4. UFS shows the folders of the storage. Tick the ones you need on this computer and where to put
   them. The Desktop automatically goes to this computer's Desktop.

**If the folder on the second computer is not empty** (for example, the Desktop has its own files),
UFS touches nothing and asks:

| Answer | What happens |
|---|---|
| **Merge** (usually the right choice) | files from both computers end up in the folder. If a file with the same name differs, there is a separate conflict question |
| Take from the storage | the folder on this computer becomes as in the storage |
| Take from this computer | the storage becomes as this folder |
| Cancel | the folder is not connected, nothing changes |

UFS says in the question exactly what will be replaced. If in doubt, choose "Merge".

## 8. UFS questions

When UFS cannot decide safely by itself, it **asks a question**: the tray icon changes and a
notification appears.

![A conflict question: explanation and three answers](images/desktop-questions.en.png)
 Until you answer, nothing is overwritten or deleted — both versions are kept.
Other files keep synchronizing meanwhile.

| Situation | Why it asks | Choices |
|---|---|---|
| **A file changed on two computers** | both versions are new; it is unknown which one is right | keep this one, keep the other one, **keep both** (the second gets a name like `report (from OFFICE-PC 2026-12-11 16-23).docx`) |
| **Many files deleted at once** (50 or more, or from 10 files if that is a third of the folder) | maybe by accident, or ransomware | on this computer: delete everywhere / restore; on another: delete here too / keep |
| **The folder on a new computer is not empty** | see [section 7](#7-second-computer) | merge / take from the storage / take from here / cancel |
| **The file name is not allowed** | e.g. `:` in a name is fine on macOS but not on Windows | rename / skip |

For file conflicts there is a checkbox **"Do the same for all similar questions"** — handy when
there are many.

Not sure what to choose? Choose **"Keep both"**: nothing is lost, and you can delete the extra copy
later.

## 9. Version history

When a file is replaced by a newer version or deleted, the previous version is kept in the storage
for **30 days**; after that UFS removes it by itself to save space.

To get a file back: in the UFS window open the folder menu → **"Version history…"** → choose the file
and time → **"Restore"**. Deleted files are there too.

## 10. Password and recovery phrase

All of this is in the storage menu of the main window.

* **Change the password:** "Change password…". The old password no longer connects new computers;
  computers already connected keep working with nothing to type.
* **New recovery phrase:** if the old one may have leaked — "New recovery phrase…". The old phrase
  stops working; write down the new one.
* **Forgot the password:** on a connected computer simply set a new one with "Change password…". If
  no connected computer is at hand, connect the storage again and at the password step tick "I don't
  remember the password — I'll enter the 24-word phrase".
* **Lost both the password and the phrase:** connected computers keep working — set a new password
  and write down a new phrase right away. If no connected computers are left, the data cannot be
  opened: that is how the encryption works.
* **A computer was sold or stolen:** revoke the app password or token UFS used at the service
  (in the Nextcloud, Yandex, GitHub… settings) and create a new one. On your other computers enter
  it through "Change access data…" in the storage menu. Without access to the service the old
  computer gets nothing more. Then change the storage password and create a new recovery phrase.
  Files already on that computer cannot be removed this way — so enable disk encryption on laptops
  (BitLocker, FileVault).

## 11. Settings

* **How fast other computers see changes.** UFS sends your changes a couple of seconds after a file
  is saved. Other computers check the storage with a short cheap request: every 10 seconds during
  the first 5 minutes after changes, every 30 seconds normally, every 5 minutes after an hour
  without changes. The normal interval is in the settings ("How often to check the cloud"), the
  others are set with `ufs settings`.
* **Pause** — the "Pause" button at the top of the main window for everything, or the "Pause"
  button of a folder for that folder only.
* **Autostart** — "Start UFS when I sign in".
* **Name of this computer** — it appears under this name in the "Computers…" list and in the names
  of conflict copies. By default it is the system's computer name.
* **Language** — English or Russian.

![The settings window](images/desktop-settings.en.png)

## 12. Servers, NAS, computers nobody logs into

The **ufs-agent** service synchronizes even when nobody is logged in:

```
ufs-agent service install            # Windows: the "UFS" service (run as administrator)
sudo ufs-agent service install       # Linux: a systemd service
ufs-agent service install --user     # Linux: a user service; macOS: a LaunchAgent
```

Then control it with the same program or with `ufs`: create or connect a storage, add folders,
answer questions. Details: [service README](../examples/agent-go/README.md).

## 13. Command line

`ufs` works through the running service, or by itself if there is none:

```
ufs create --storage local:/mnt/nas/ufs --name Home     # without --storage it asks step by step
ufs add-folder Home documents
ufs status
ufs questions -i        # answer questions one by one
ufs tui                 # console interface: S — sync, Q — questions, X — exit
```

![ufs status, ufs folders and ufs questions in a console](images/cli.en.png)

![The ufs tui console interface](images/tui.en.png)

All commands: [README](../examples/cli-python/README.md).

## 14. If something goes wrong

| Message | What to do |
|---|---|
| "Wrong password or recovery phrase." | check the keyboard layout and Caps Lock; if the password is forgotten, see [section 10](#10-password-and-recovery-phrase) |
| "The storage rejected the login, password or token." | the app password or token was revoked, expired or lacks write access. Create a new one and enter it with "Change access data…" |
| "Cannot reach the storage." | check the internet and the address; UFS retries by itself (after 15 s, 30 s, 1 min… up to 5 min) |
| "The storage asks to wait (too many requests)." | do nothing: the service limited the request rate, UFS continues later |
| "The storage is full." | free space at the provider or upgrade the plan; storage menu → "Storage space…" shows the usage |
| "The storage is locked on this computer: enter the password." | UFS did not find the saved key (e.g. after reinstalling the system) — enter the storage password |
| "This storage is already connected (maybe another copy of UFS is running)." | another copy of UFS is open, or ufs-agent runs with the same data folder — close the extra one |

If nothing helps, open an [Issue](https://github.com/fossai-os/UFS/issues): describe what you did and
attach the error text. Do not delete anything from the storage by hand.

UFS keeps its settings in `%LOCALAPPDATA%\UFS` (Windows), `~/Library/Application Support/UFS`
(macOS), `~/.local/share/UFS` (Linux); the "Open the UFS data folder" button in the settings opens
it. Passwords, tokens and keys are encrypted with the system's means (Windows DPAPI, macOS
Keychain) or kept in a file only you can read (Linux).
