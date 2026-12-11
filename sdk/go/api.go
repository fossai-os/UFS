package ufs

// Convenience wrappers over Call. Anything not covered here: Client.Call(cmd, args).
// Empty optional strings are not sent (the core sees the argument as absent).

import "encoding/json"

// Storage is a storage description (see docs/api.md, "storage").
type Storage map[string]any

// put sets key only when value is not empty.
func put(m map[string]any, key, value string) map[string]any {
	if value != "" {
		m[key] = value
	}
	return m
}

// Local is a folder: USB stick, network share.
func Local(path string) Storage { return Storage{"type": "local", "path": path} }

// WebDAV: flavor is generic, nextcloud, owncloud, mail_ru or yandex ("" means generic).
func WebDAV(url, user, password, flavor string) Storage {
	if flavor == "" {
		flavor = "generic"
	}
	return Storage{"type": "webdav", "url": url, "user": user, "password": password, "flavor": flavor}
}

// GitHub creates the repository when it does not exist (see GitHubRepo).
func GitHub(owner, repo, token string) Storage { return GitHubRepo(owner, repo, token, true) }

// GitHubRepo is GitHub with an explicit create_repo flag.
func GitHubRepo(owner, repo, token string, createRepo bool) Storage {
	return Storage{"type": "github", "owner": owner, "repo": repo, "token": token, "create_repo": createRepo}
}

// Git: provider is gitlab, gitea, forgejo, gogs, bitbucket or git ("" means git).
func Git(url, user, passwordOrToken, provider string) Storage {
	if provider == "" {
		provider = "git"
	}
	return Storage{"type": "git", "url": url, "provider": provider,
		"auth": map[string]any{"type": "password", "user": user, "password": passwordOrToken}}
}

// GitSSH authenticates with a private key file (privateKey is its path).
func GitSSH(url, user, privateKey, provider string) Storage {
	if provider == "" {
		provider = "git"
	}
	return Storage{"type": "git", "url": url, "provider": provider,
		"auth": map[string]any{"type": "ssh_key", "user": user, "private_key": privateKey}}
}

// SVN: user and password may be empty (anonymous access).
func SVN(url, user, password string) Storage {
	s := Storage{"type": "svn", "url": url}
	put(s, "user", user)
	put(s, "password", password)
	return s
}

// Yandex Disk through its REST API; refreshToken and clientID may be empty.
func Yandex(accessToken, refreshToken, clientID string) Storage {
	s := Storage{"type": "yandex", "access_token": accessToken}
	put(s, "refresh_token", refreshToken)
	put(s, "client_id", clientID)
	return s
}

// GoogleDrive: refreshToken, clientID and clientSecret may be empty.
func GoogleDrive(accessToken, refreshToken, clientID, clientSecret string) Storage {
	s := Storage{"type": "gdrive", "access_token": accessToken}
	put(s, "refresh_token", refreshToken)
	put(s, "client_id", clientID)
	put(s, "client_secret", clientSecret)
	return s
}

// GDrive is GoogleDrive.
func GDrive(accessToken, refreshToken, clientID, clientSecret string) Storage {
	return GoogleDrive(accessToken, refreshToken, clientID, clientSecret)
}

// Memory is an in-process storage for tests and examples.
func Memory(name string) Storage { return Storage{"type": "memory", "name": name} }

// ---------------------------------------------------------------------------------------------
// Vaults

// CreatedVault: show RecoveryPhrase (24 words) to the user and ask to write it down.
type CreatedVault struct {
	Vault          string `json:"vault"`
	RecoveryPhrase string `json:"recovery_phrase"`
}

// CreateVault creates a new vault in the storage (vault.create).
func (c *Client) CreateVault(s Storage, name, password string) (CreatedVault, error) {
	return c.CreateVaultAs(s, name, password, "")
}

// CreateVaultAs is CreateVault with the name other computers see this one under ("" = default).
func (c *Client) CreateVaultAs(s Storage, name, password, deviceName string) (CreatedVault, error) {
	var v CreatedVault
	err := c.CallInto("vault.create", put(map[string]any{"storage": s, "name": name, "password": password}, "device_name", deviceName), &v)
	return v, err
}

// OpenOptions tells how to open an existing vault. Give exactly one of Password and RecoveryPhrase.
type OpenOptions struct {
	Password       string
	RecoveryPhrase string
	DeviceName     string // "" = the computer name from Config
}

func secretArgs(m map[string]any, password, phrase string) map[string]any {
	put(m, "password", password)
	return put(m, "recovery_phrase", phrase)
}

// OpenVault connects this computer to an existing vault with its password; returns the vault id.
func (c *Client) OpenVault(s Storage, password string) (string, error) {
	return c.OpenVaultWith(s, OpenOptions{Password: password})
}

// OpenVaultWithPhrase connects this computer to an existing vault with its 24-word recovery phrase.
func (c *Client) OpenVaultWithPhrase(s Storage, recoveryPhrase string) (string, error) {
	return c.OpenVaultWith(s, OpenOptions{RecoveryPhrase: recoveryPhrase})
}

// OpenVaultWith connects this computer to an existing vault (vault.open); returns the vault id.
func (c *Client) OpenVaultWith(s Storage, o OpenOptions) (string, error) {
	var r struct{ Vault string }
	args := secretArgs(map[string]any{"storage": s}, o.Password, o.RecoveryPhrase)
	err := c.CallInto("vault.open", put(args, "device_name", o.DeviceName), &r)
	return r.Vault, err
}

// UnlockVault enters the password again when the key on this computer is lost (vault.unlock).
func (c *Client) UnlockVault(vault, password string) error {
	_, err := c.Call("vault.unlock", secretArgs(map[string]any{"vault": vault}, password, ""))
	return err
}

// UnlockVaultWithPhrase is UnlockVault with the recovery phrase.
func (c *Client) UnlockVaultWithPhrase(vault, recoveryPhrase string) error {
	_, err := c.Call("vault.unlock", secretArgs(map[string]any{"vault": vault}, "", recoveryPhrase))
	return err
}

// Vaults lists the vaults connected on this computer (vault.list). Fields: see docs/api.md.
func (c *Client) Vaults() ([]map[string]any, error) {
	var v []map[string]any
	err := c.CallInto("vault.list", nil, &v)
	return v, err
}

// GetVault returns one element of Vaults (vault.get).
func (c *Client) GetVault(vault string) (map[string]any, error) {
	var v map[string]any
	err := c.CallInto("vault.get", map[string]any{"vault": vault}, &v)
	return v, err
}

// SetStorage replaces the access data (new token, app password, moved server). It is kept only
// if it opens the same vault; otherwise an error is returned and the old data stays.
func (c *Client) SetStorage(vault string, s Storage) error {
	_, err := c.Call("vault.set_storage", map[string]any{"vault": vault, "storage": s})
	return err
}

// ForgetVault disconnects this computer from the vault; data in the storage is not touched.
func (c *Client) ForgetVault(vault string) error {
	_, err := c.Call("vault.forget", map[string]any{"vault": vault})
	return err
}

// ChangePassword sets a new vault password.
func (c *Client) ChangePassword(vault, newPassword string) error {
	_, err := c.Call("vault.change_password", map[string]any{"vault": vault, "new_password": newPassword})
	return err
}

// RenewRecoveryPhrase makes a new 24-word phrase; the old one stops working.
func (c *Client) RenewRecoveryPhrase(vault string) (string, error) {
	var r struct {
		RecoveryPhrase string `json:"recovery_phrase"`
	}
	err := c.CallInto("vault.renew_recovery", map[string]any{"vault": vault}, &r)
	return r.RecoveryPhrase, err
}

// Device is a computer connected to a vault (vault.devices).
type Device struct {
	Device       string `json:"device"`
	Name         string `json:"name"`
	LastSeenMs   int64  `json:"last_seen_ms"`
	ThisComputer bool   `json:"this_computer"`
}

// Devices lists the computers connected to the vault, this one first.
func (c *Client) Devices(vault string) ([]Device, error) {
	var d []Device
	err := c.CallInto("vault.devices", map[string]any{"vault": vault}, &d)
	return d, err
}

// Capacity of the vault storage (vault.capacity): total, used, free, max_object, soft_limit, hard_limit, notes.
func (c *Client) Capacity(vault string) (map[string]any, error) {
	var v map[string]any
	err := c.CallInto("vault.capacity", map[string]any{"vault": vault}, &v)
	return v, err
}

// TestStorage checks access before creating a vault (storage.test): kind, location, has_vault, capacity.
func (c *Client) TestStorage(s Storage) (map[string]any, error) {
	var v map[string]any
	err := c.CallInto("storage.test", map[string]any{"storage": s}, &v)
	return v, err
}

// ---------------------------------------------------------------------------------------------
// Folders

// KnownFolder is a standard folder of this computer (known_folders.list).
type KnownFolder struct {
	Known string `json:"known"`
	Name  string `json:"name"`
	Path  string `json:"path"`
}

// KnownFolders lists Desktop, Documents, Downloads, Pictures, Music, Videos.
func (c *Client) KnownFolders() ([]KnownFolder, error) {
	var k []KnownFolder
	err := c.CallInto("known_folders.list", nil, &k)
	return k, err
}

// Folder as returned by folder.list.
type Folder struct {
	ID            string         `json:"id"`
	Name          string         `json:"name"`
	Known         string         `json:"known"`
	LocalPath     string         `json:"local_path"`
	State         string         `json:"state"`
	Settings      map[string]any `json:"settings"`
	Files         int            `json:"files"`
	Bytes         uint64         `json:"bytes"`
	OpenQuestions int            `json:"open_questions"`
}

// Folders lists the folders of the vault.
func (c *Client) Folders(vault string) ([]Folder, error) {
	var f []Folder
	err := c.CallInto("folder.list", map[string]any{"vault": vault}, &f)
	return f, err
}

// AddFolder adds a local folder to the vault; name "" = the folder's own name. Returns the folder id.
func (c *Client) AddFolder(vault, localPath, name string) (string, error) {
	return c.AddFolderWith(vault, localPath, name, nil)
}

// AddFolderWith is AddFolder with folder settings (direction, ignore…; nil = defaults).
func (c *Client) AddFolderWith(vault, localPath, name string, settings map[string]any) (string, error) {
	var r struct{ Folder string }
	args := put(map[string]any{"vault": vault, "local_path": localPath}, "name", name)
	if settings != nil {
		args["settings"] = settings
	}
	err := c.CallInto("folder.add", args, &r)
	return r.Folder, err
}

// AddKnownFolder: desktop, documents, downloads, pictures, music, videos.
func (c *Client) AddKnownFolder(vault, known string) (string, error) {
	return c.AddKnownFolderNamed(vault, known, "")
}

// AddKnownFolderNamed is AddKnownFolder with a folder name ("" = the standard name).
func (c *Client) AddKnownFolderNamed(vault, known, name string) (string, error) {
	var r struct{ Folder string }
	err := c.CallInto("folder.add", put(map[string]any{"vault": vault, "known": known}, "name", name), &r)
	return r.Folder, err
}

// ConnectFolder starts syncing a vault folder on this computer (localPath "" = the same known
// folder). Returns a question id when the local folder already has files (answer it with Answer),
// "" when the folder is connected.
func (c *Client) ConnectFolder(vault, folder, localPath string) (string, error) {
	var r struct {
		Result   string
		Question string
	}
	err := c.CallInto("folder.connect", put(map[string]any{"vault": vault, "folder": folder}, "local_path", localPath), &r)
	if r.Result != "needs_answer" {
		r.Question = ""
	}
	return r.Question, err
}

// DisconnectFolder stops syncing the folder on this computer; the files stay.
func (c *Client) DisconnectFolder(vault, folder string) error {
	_, err := c.Call("folder.disconnect", map[string]any{"vault": vault, "folder": folder})
	return err
}

// PauseFolder pauses or resumes syncing of one folder.
func (c *Client) PauseFolder(vault, folder string, paused bool) error {
	_, err := c.Call("folder.pause", map[string]any{"vault": vault, "folder": folder, "paused": paused})
	return err
}

// SetFolderSettings changes direction, ignore rules and other folder settings (docs/api.md).
func (c *Client) SetFolderSettings(vault, folder string, settings map[string]any) error {
	if settings == nil {
		settings = map[string]any{}
	}
	_, err := c.Call("folder.settings", map[string]any{"vault": vault, "folder": folder, "settings": settings})
	return err
}

// ---------------------------------------------------------------------------------------------
// Sync and settings

// SyncOutcome is the result of SyncReport for one vault.
type SyncOutcome struct {
	OK     bool            `json:"ok"`
	Report json.RawMessage `json:"report,omitempty"`
	Error  *Error          `json:"error,omitempty"`
}

// SyncNow synchronizes the vault now ("" = all vaults). Per-vault failures are not returned:
// use SyncReport for them.
func (c *Client) SyncNow(vault string) error {
	_, err := c.SyncReport(vault)
	return err
}

// SyncReport synchronizes the vault now ("" = all vaults) and returns outcomes keyed by vault id.
func (c *Client) SyncReport(vault string) (map[string]SyncOutcome, error) {
	var r map[string]SyncOutcome
	err := c.CallInto("sync.now", put(map[string]any{}, "vault", vault), &r)
	return r, err
}

func (c *Client) StartSync() error { _, err := c.Call("sync.start", nil); return err }
func (c *Client) StopSync() error  { _, err := c.Call("sync.stop", nil); return err }

// SyncStatus: {running, paused, vaults}.
func (c *Client) SyncStatus() (map[string]any, error) {
	var v map[string]any
	err := c.CallInto("sync.status", nil, &v)
	return v, err
}

// Settings of this computer (settings.get): lang, device_name, poll_*_s, paused…
func (c *Client) Settings() (map[string]any, error) {
	var v map[string]any
	err := c.CallInto("settings.get", nil, &v)
	return v, err
}

// SetSettings changes the given settings fields and returns the new settings.
func (c *Client) SetSettings(changes map[string]any) (map[string]any, error) {
	var v map[string]any
	if changes == nil {
		changes = map[string]any{}
	}
	err := c.CallInto("settings.set", changes, &v)
	return v, err
}

// ---------------------------------------------------------------------------------------------
// Questions

// Choice of a question.
type Choice struct {
	ID          string `json:"id"`
	Label       string `json:"label"`
	Description string `json:"description"`
}

// Question to the user (conflict, first connection, mass deletion, bad name).
type Question struct {
	ID          string   `json:"id"`
	Vault       string   `json:"vault"`
	Kind        string   `json:"kind"`
	FolderName  string   `json:"folder_name"`
	Path        string   `json:"path"`
	State       string   `json:"state"`
	Title       string   `json:"title"`
	Explanation string   `json:"explanation"`
	Choices     []Choice `json:"choices"`
}

// Questions lists the open questions of all vaults.
func (c *Client) Questions() ([]Question, error) { return c.VaultQuestions("") }

// VaultQuestions lists the open questions of one vault ("" = all vaults).
func (c *Client) VaultQuestions(vault string) ([]Question, error) {
	var q []Question
	err := c.CallInto("questions.list", put(map[string]any{}, "vault", vault), &q)
	return q, err
}

// Answer answers a question with one of its Choices; applyToSimilar answers the same kind of
// questions of the folder the same way.
func (c *Client) Answer(vault, question, choice string, applyToSimilar bool) error {
	_, err := c.Call("questions.answer", map[string]any{"vault": vault, "question": question, "choice": choice, "apply_to_similar": applyToSimilar})
	return err
}

// ---------------------------------------------------------------------------------------------
// History

// Version is a saved earlier version of a file (history.list).
type Version struct {
	ID     int64  `json:"id"`
	Folder string `json:"folder"`
	Path   string `json:"path"`
	Reason string `json:"reason"`
	TimeMs int64  `json:"time_ms"`
	Size   uint64 `json:"size"`
}

// History lists saved versions; folder and path may be "" (all).
func (c *Client) History(vault, folder, path string) ([]Version, error) {
	var h []Version
	args := put(put(map[string]any{"vault": vault}, "folder", folder), "path", path)
	err := c.CallInto("history.list", args, &h)
	return h, err
}

// Restore copies a saved version back into the folder and returns the restored file path
// (a new name next to the file when the file exists).
func (c *Client) Restore(vault string, versionID int64) (string, error) {
	var r struct{ Path string }
	err := c.CallInto("history.restore", map[string]any{"vault": vault, "id": versionID}, &r)
	return r.Path, err
}
