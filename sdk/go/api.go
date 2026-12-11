package ufs

// Convenience wrappers over Call. Anything not covered here: Client.Call(cmd, args).

// Storage is a storage description (see docs/api.md, "storage").
type Storage map[string]any

func Local(path string) Storage { return Storage{"type": "local", "path": path} }

// WebDAV: flavor is generic, nextcloud, owncloud, mail_ru or yandex.
func WebDAV(url, user, password, flavor string) Storage {
	return Storage{"type": "webdav", "url": url, "user": user, "password": password, "flavor": flavor}
}

func GitHub(owner, repo, token string) Storage {
	return Storage{"type": "github", "owner": owner, "repo": repo, "token": token, "create_repo": true}
}

// Git: provider is gitlab, gitea, forgejo, gogs, bitbucket or git.
func Git(url, user, passwordOrToken, provider string) Storage {
	return Storage{"type": "git", "url": url, "provider": provider,
		"auth": map[string]any{"type": "password", "user": user, "password": passwordOrToken}}
}

func GitSSH(url, user, privateKey, provider string) Storage {
	return Storage{"type": "git", "url": url, "provider": provider,
		"auth": map[string]any{"type": "ssh_key", "user": user, "private_key": privateKey}}
}

func SVN(url, user, password string) Storage {
	return Storage{"type": "svn", "url": url, "user": user, "password": password}
}

func Yandex(accessToken, refreshToken, clientID string) Storage {
	return Storage{"type": "yandex", "access_token": accessToken, "refresh_token": refreshToken, "client_id": clientID}
}

func GoogleDrive(accessToken, refreshToken, clientID, clientSecret string) Storage {
	return Storage{"type": "gdrive", "access_token": accessToken, "refresh_token": refreshToken,
		"client_id": clientID, "client_secret": clientSecret}
}

// Memory is an in-process storage for tests and examples.
func Memory(name string) Storage { return Storage{"type": "memory", "name": name} }

// CreatedVault: show RecoveryPhrase (24 words) to the user and ask to write it down.
type CreatedVault struct {
	Vault          string `json:"vault"`
	RecoveryPhrase string `json:"recovery_phrase"`
}

func (c *Client) CreateVault(s Storage, name, password string) (CreatedVault, error) {
	var v CreatedVault
	err := c.CallInto("vault.create", map[string]any{"storage": s, "name": name, "password": password}, &v)
	return v, err
}

// OpenVault connects this computer to an existing vault.
func (c *Client) OpenVault(s Storage, password string) (string, error) {
	var r struct{ Vault string }
	err := c.CallInto("vault.open", map[string]any{"storage": s, "password": password}, &r)
	return r.Vault, err
}

// Folder as returned by folder.list.
type Folder struct {
	ID            string `json:"id"`
	Name          string `json:"name"`
	Known         string `json:"known"`
	LocalPath     string `json:"local_path"`
	State         string `json:"state"`
	Files         int    `json:"files"`
	Bytes         uint64 `json:"bytes"`
	OpenQuestions int    `json:"open_questions"`
}

func (c *Client) Folders(vault string) ([]Folder, error) {
	var f []Folder
	err := c.CallInto("folder.list", map[string]any{"vault": vault}, &f)
	return f, err
}

func (c *Client) AddFolder(vault, localPath, name string) (string, error) {
	var r struct{ Folder string }
	err := c.CallInto("folder.add", map[string]any{"vault": vault, "local_path": localPath, "name": name}, &r)
	return r.Folder, err
}

// AddKnownFolder: desktop, documents, downloads, pictures, music, videos.
func (c *Client) AddKnownFolder(vault, known string) (string, error) {
	var r struct{ Folder string }
	err := c.CallInto("folder.add", map[string]any{"vault": vault, "known": known}, &r)
	return r.Folder, err
}

// ConnectFolder returns a question id when the local folder already has files.
func (c *Client) ConnectFolder(vault, folder, localPath string) (string, error) {
	var r struct {
		Result   string
		Question string
	}
	err := c.CallInto("folder.connect", map[string]any{"vault": vault, "folder": folder, "local_path": localPath}, &r)
	return r.Question, err
}

func (c *Client) SyncNow(vault string) error {
	_, err := c.Call("sync.now", map[string]any{"vault": vault})
	return err
}

func (c *Client) StartSync() error { _, err := c.Call("sync.start", nil); return err }
func (c *Client) StopSync() error  { _, err := c.Call("sync.stop", nil); return err }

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

func (c *Client) Questions() ([]Question, error) {
	var q []Question
	err := c.CallInto("questions.list", nil, &q)
	return q, err
}

func (c *Client) Answer(vault, question, choice string, applyToSimilar bool) error {
	_, err := c.Call("questions.answer", map[string]any{"vault": vault, "question": question, "choice": choice, "apply_to_similar": applyToSimilar})
	return err
}
