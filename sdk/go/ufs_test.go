package ufs

// Needs the core library: set UFS_LIB to ufs.dll / libufs.so / libufs.dylib.

import (
	"errors"
	"fmt"
	"math/rand"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
)

func open(t *testing.T, name string) *Client {
	t.Helper()
	c, err := Open(Config{DataDir: t.TempDir(), SecretStore: "file", DeviceName: name})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(c.Close)
	return c
}

func TestVersionAndErrors(t *testing.T) {
	v, err := NativeVersion()
	if err != nil || v == "" {
		t.Fatal(v, err)
	}
	c := open(t, "PC")
	_, err = c.Call("no.such", nil)
	var e *Error
	if !errors.As(err, &e) || e.Code != "unknown_command" {
		t.Fatal(err)
	}
}

func TestTwoComputers(t *testing.T) {
	st := Memory(fmt.Sprintf("go-%x", rand.Uint64()))
	fa, fb := t.TempDir(), t.TempDir()
	a, b := open(t, "PC-A"), open(t, "PC-B")
	var mu sync.Mutex
	var events []Event
	a.OnEvent(func(e Event) { mu.Lock(); events = append(events, e); mu.Unlock() })
	removed := 0
	remove := a.OnEvent(func(Event) { mu.Lock(); removed++; mu.Unlock() })
	remove()
	remove()

	var v CreatedVault
	if err := a.CallInto("vault.create", map[string]any{"storage": st, "name": "Дом", "password": "pw", "insecure_fast_kdf": true}, &v); err != nil {
		t.Fatal(err)
	}
	if len(strings.Fields(v.RecoveryPhrase)) != 24 {
		t.Fatal(v.RecoveryPhrase)
	}
	folder, err := a.AddFolder(v.Vault, fa, "Docs")
	if err != nil {
		t.Fatal(err)
	}
	os.WriteFile(filepath.Join(fa, "hello.txt"), []byte("привет"), 0o644)
	if r := <-a.CallAsync("sync.now", map[string]any{"vault": v.Vault}); r.Err != nil {
		t.Fatal(r.Err)
	}

	var e *Error
	if _, err := b.OpenVault(st, "bad"); !errors.As(err, &e) || e.Code != "wrong_secret" {
		t.Fatal(err)
	}
	if id, err := b.OpenVault(st, "pw"); err != nil || id != v.Vault {
		t.Fatal(id, err)
	}
	fs, err := b.Folders(v.Vault)
	if err != nil || len(fs) != 1 || fs[0].Name != "Docs" {
		t.Fatal(fs, err)
	}
	if q, err := b.ConnectFolder(v.Vault, folder, fb); err != nil || q != "" {
		t.Fatal(q, err)
	}
	if rep, err := b.SyncReport(v.Vault); err != nil || !rep[v.Vault].OK {
		t.Fatal(rep, err)
	}
	if got, _ := os.ReadFile(filepath.Join(fb, "hello.txt")); string(got) != "привет" {
		t.Fatal(string(got))
	}
	if ds, err := b.Devices(v.Vault); err != nil || len(ds) != 2 || !ds[0].ThisComputer || ds[0].Name != "PC-B" {
		t.Fatal(ds, err)
	}

	// History: the file on B is replaced by a download, the old text goes to history.
	os.WriteFile(filepath.Join(fa, "hello.txt"), []byte("v2"), 0o644)
	a.SyncNow(v.Vault)
	b.SyncNow(v.Vault)
	if got, _ := os.ReadFile(filepath.Join(fb, "hello.txt")); string(got) != "v2" {
		t.Fatal(string(got))
	}
	hs, err := b.History(v.Vault, folder, "")
	if err != nil || len(hs) != 1 || hs[0].Path != "hello.txt" || hs[0].Reason != "replaced" {
		t.Fatal(hs, err)
	}
	restored, err := b.Restore(v.Vault, hs[0].ID)
	if err != nil {
		t.Fatal(err)
	}
	if got, _ := os.ReadFile(restored); string(got) != "привет" {
		t.Fatal(restored, string(got))
	}
	os.Remove(restored)

	// New access data must open the same vault.
	if err := b.SetStorage(v.Vault, Memory(fmt.Sprintf("go-other-%x", rand.Uint64()))); !errors.As(err, &e) {
		t.Fatal("set_storage to another storage:", err)
	}

	// Recovery phrase: renew, then open on a third computer with the new one.
	phrase, err := a.RenewRecoveryPhrase(v.Vault)
	if err != nil || len(strings.Fields(phrase)) != 24 || phrase == v.RecoveryPhrase {
		t.Fatal(phrase, err)
	}
	c3 := open(t, "PC-C")
	if _, err := c3.OpenVaultWithPhrase(st, v.RecoveryPhrase); !errors.As(err, &e) || e.Code != "wrong_secret" {
		t.Fatal("old phrase:", err)
	}
	if id, err := c3.OpenVaultWith(st, OpenOptions{RecoveryPhrase: phrase, DeviceName: "PC-C2"}); err != nil || id != v.Vault {
		t.Fatal(id, err)
	}

	os.WriteFile(filepath.Join(fa, "hello.txt"), []byte("A"), 0o644)
	os.WriteFile(filepath.Join(fb, "hello.txt"), []byte("BB"), 0o644)
	a.SyncNow(v.Vault)
	b.SyncNow(v.Vault)
	qs, err := b.Questions()
	if err != nil || len(qs) != 1 || qs[0].Kind != "file_conflict" || len(qs[0].Choices) != 3 {
		t.Fatal(qs, err)
	}
	if err := b.Answer(v.Vault, qs[0].ID, "keep_both", false); err != nil {
		t.Fatal(err)
	}
	b.SyncNow(v.Vault)
	if ents, _ := os.ReadDir(fb); len(ents) != 2 {
		t.Fatal(ents)
	}
	mu.Lock()
	defer mu.Unlock()
	found := false
	for _, e := range events {
		found = found || e.Name == "vault.opened"
	}
	if !found {
		t.Fatal("no vault.opened event")
	}
	if removed != 0 {
		t.Fatal("removed handler was called", removed)
	}
}

func TestStorageHelpersOmitEmpty(t *testing.T) {
	if s := SVN("https://x/svn", "", ""); len(s) != 2 {
		t.Fatal(s)
	}
	if s := GoogleDrive("t", "", "id", ""); len(s) != 3 || s["client_id"] != "id" {
		t.Fatal(s)
	}
	if s := GitHubRepo("me", "r", "t", false); s["create_repo"] != false {
		t.Fatal(s)
	}
	if s := WebDAV("u", "a", "p", ""); s["flavor"] != "generic" {
		t.Fatal(s)
	}
}
