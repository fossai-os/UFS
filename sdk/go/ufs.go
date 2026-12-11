// Package ufs is the Go binding of UFS (Unattended File Sync): encrypted folder
// synchronization through GitHub, GitLab, WebDAV (Nextcloud, Mail.ru), Yandex Disk,
// Google Drive, SVN and other storages.
//
// The package loads the UFS core library (ufs.dll / libufs.so / libufs.dylib) at run time
// without cgo. Set UFS_LIB to its path, or put it next to the program.
//
//	c, err := ufs.Open(ufs.Config{StartSync: true})
//	v, err := c.CreateVault(ufs.WebDAV(url, user, appPassword, "nextcloud"), "Home", password)
//	_, err = c.AddKnownFolder(v.Vault, "desktop")
//
// Every command of docs/api.md is available through Client.Call.
package ufs

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"sync"
	"sync/atomic"
	"unsafe"

	"github.com/ebitengine/purego"
)

// Error is an error reported by UFS. Code is stable (see docs/api.md).
type Error struct {
	Code    string `json:"code"`
	Message string `json:"message"`
}

func (e *Error) Error() string { return e.Code + ": " + e.Message }

// Event is a notification from UFS background work (sync.finished, questions.changed…).
type Event struct {
	Name  string          `json:"event"`
	Vault string          `json:"vault,omitempty"`
	Data  json.RawMessage `json:"data,omitempty"`
}

// Config tells how to start UFS. Zero values mean defaults.
type Config struct {
	DataDir     string `json:"data_dir,omitempty"`
	SecretStore string `json:"secret_store,omitempty"` // "os" (DPAPI/Keychain) or "file"
	DeviceName  string `json:"device_name,omitempty"`
	Lang        string `json:"lang,omitempty"` // "ru" or "en"
	StartSync   bool   `json:"start_sync"`
}

var (
	loadOnce sync.Once
	loadErr  error

	cVersion   func() *byte
	cInit      func(cfg *byte, cb uintptr, user uintptr) uintptr
	cLastError func() *byte
	cCall      func(h uintptr, req *byte) *byte
	cCallAsync func(h uintptr, req *byte, cb uintptr, user uintptr)
	cFree      func(p *byte)
	cShutdown  func(h uintptr)

	eventCb, doneCb uintptr

	clients sync.Map // handle key -> *Client
	pending sync.Map // key -> chan string
	nextKey atomic.Uint64
)

func libName() string {
	switch runtime.GOOS {
	case "windows":
		return "ufs.dll"
	case "darwin":
		return "libufs.dylib"
	default:
		return "libufs.so"
	}
}

func load() error {
	loadOnce.Do(func() {
		var candidates []string
		if p := os.Getenv("UFS_LIB"); p != "" {
			candidates = append(candidates, p)
		}
		if exe, err := os.Executable(); err == nil {
			candidates = append(candidates, filepath.Join(filepath.Dir(exe), libName()))
		}
		candidates = append(candidates, libName())
		var h uintptr
		var err error
		for _, c := range candidates {
			if h, err = openLibrary(c); err == nil {
				break
			}
		}
		if err != nil {
			loadErr = fmt.Errorf("UFS core library not found (set UFS_LIB): %w", err)
			return
		}
		purego.RegisterLibFunc(&cVersion, h, "ufs_version")
		purego.RegisterLibFunc(&cInit, h, "ufs_init")
		purego.RegisterLibFunc(&cLastError, h, "ufs_last_error")
		purego.RegisterLibFunc(&cCall, h, "ufs_call")
		purego.RegisterLibFunc(&cCallAsync, h, "ufs_call_async")
		purego.RegisterLibFunc(&cFree, h, "ufs_free")
		purego.RegisterLibFunc(&cShutdown, h, "ufs_shutdown")
		eventCb = purego.NewCallback(onEvent)
		doneCb = purego.NewCallback(onDone)
	})
	return loadErr
}

func cstr(s string) *byte {
	b := make([]byte, len(s)+1)
	copy(b, s)
	return &b[0]
}

func gostr(p *byte) string {
	if p == nil {
		return ""
	}
	n := 0
	for *(*byte)(unsafe.Add(unsafe.Pointer(p), n)) != 0 {
		n++
	}
	return string(unsafe.Slice(p, n))
}

func take(p *byte) string {
	s := gostr(p)
	if p != nil {
		cFree(p)
	}
	return s
}

func onEvent(user uintptr, js *byte) uintptr {
	v, ok := clients.Load(user)
	if !ok {
		return 0
	}
	c := v.(*Client)
	var e Event
	if json.Unmarshal([]byte(gostr(js)), &e) == nil {
		c.mu.Lock()
		hs := append([]handler{}, c.handlers...)
		c.mu.Unlock()
		for _, h := range hs {
			func() {
				defer func() { _ = recover() }()
				h.fn(e)
			}()
		}
	}
	return 0
}

func onDone(user uintptr, js *byte) uintptr {
	if v, ok := pending.LoadAndDelete(user); ok {
		v.(chan string) <- gostr(js)
	}
	return 0
}

// NativeVersion is the version of the loaded core library.
func NativeVersion() (string, error) {
	if err := load(); err != nil {
		return "", err
	}
	return gostr(cVersion()), nil
}

// Client is UFS running inside this process. Safe for concurrent use. Close it to stop.
type Client struct {
	h        uintptr
	key      uintptr
	ids      atomic.Uint64
	mu       sync.Mutex
	handlers []handler
	nextH    uint64
	closed   atomic.Bool
}

type handler struct {
	id uint64
	fn func(Event)
}

// Open starts UFS.
func Open(cfg Config) (*Client, error) {
	if err := load(); err != nil {
		return nil, err
	}
	js, _ := json.Marshal(cfg)
	c := &Client{key: uintptr(nextKey.Add(1))}
	clients.Store(c.key, c)
	h := cInit(cstr(string(js)), eventCb, c.key)
	if h == 0 {
		clients.Delete(c.key)
		return nil, &Error{Code: "init_failed", Message: take(cLastError())}
	}
	c.h = h
	return c, nil
}

// OnEvent adds an event handler and returns a function that removes it (safe to call twice).
// Handlers run on a UFS background thread (not the goroutine that called Open); a panic in a
// handler is recovered. Keep handlers short and hand long work to another goroutine.
func (c *Client) OnEvent(h func(Event)) (remove func()) {
	c.mu.Lock()
	c.nextH++
	id := c.nextH
	c.handlers = append(c.handlers, handler{id, h})
	c.mu.Unlock()
	return func() {
		c.mu.Lock()
		defer c.mu.Unlock()
		for i, x := range c.handlers {
			if x.id == id {
				c.handlers = append(c.handlers[:i:i], c.handlers[i+1:]...)
				return
			}
		}
	}
}

type response struct {
	OK     bool            `json:"ok"`
	Result json.RawMessage `json:"result"`
	Error  *Error          `json:"error"`
}

func (c *Client) request(cmd string, args any) (string, error) {
	if args == nil {
		args = map[string]any{}
	}
	b, err := json.Marshal(map[string]any{"id": c.ids.Add(1), "cmd": cmd, "args": args})
	return string(b), err
}

func unwrap(text string) (json.RawMessage, error) {
	var r response
	if err := json.Unmarshal([]byte(text), &r); err != nil {
		return nil, err
	}
	if !r.OK {
		if r.Error == nil {
			return nil, &Error{Code: "internal", Message: text}
		}
		return nil, r.Error
	}
	return r.Result, nil
}

// Call runs any command from docs/api.md and returns the raw JSON result.
func (c *Client) Call(cmd string, args any) (json.RawMessage, error) {
	if c.closed.Load() {
		return nil, errors.New("ufs: client is closed")
	}
	req, err := c.request(cmd, args)
	if err != nil {
		return nil, err
	}
	return unwrap(take(cCall(c.h, cstr(req))))
}

// CallAsync runs a command in the background; the result arrives on the channel.
func (c *Client) CallAsync(cmd string, args any) <-chan Result {
	out := make(chan Result, 1)
	if c.closed.Load() {
		out <- Result{Err: errors.New("ufs: client is closed")}
		return out
	}
	req, err := c.request(cmd, args)
	if err != nil {
		out <- Result{Err: err}
		return out
	}
	key := uintptr(nextKey.Add(1))
	ch := make(chan string, 1)
	pending.Store(key, ch)
	cCallAsync(c.h, cstr(req), doneCb, key)
	go func() {
		v, err := unwrap(<-ch)
		out <- Result{Value: v, Err: err}
	}()
	return out
}

// Result of CallAsync.
type Result struct {
	Value json.RawMessage
	Err   error
}

// CallInto runs a command and decodes the result into out.
func (c *Client) CallInto(cmd string, args any, out any) error {
	r, err := c.Call(cmd, args)
	if err != nil || out == nil {
		return err
	}
	return json.Unmarshal(r, out)
}

// Close stops synchronization and frees the core.
func (c *Client) Close() {
	if c.closed.Swap(true) {
		return
	}
	cShutdown(c.h)
	clients.Delete(c.key)
}
