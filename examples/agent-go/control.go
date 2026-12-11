package main

// Local control channel of a running agent: HTTP on 127.0.0.1 with a random token.
//
//	POST /v1/call    {"cmd": "...", "args": {...}}  ->  the UFS response {"ok":..., "result"|"error":...}
//	GET  /v1/events  server-sent events, one UFS event per "data:" line
//
// The address and the token are written to <data_dir>/agent.json (readable only by the owner).

import (
	"bytes"
	"crypto/rand"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"runtime"
	"sync"
	"time"

	ufs "github.com/fossai-os/UFS/sdk/go"
)

type agentInfo struct {
	Addr    string `json:"addr"`
	Token   string `json:"token"`
	PID     int    `json:"pid"`
	Version string `json:"version"`
}

func infoPath(dataDir string) string { return filepath.Join(dataDir, "agent.json") }

// defaultDataDir mirrors the core's default data folder.
func defaultDataDir() string {
	if d := os.Getenv("UFS_DATA_DIR"); d != "" {
		return d
	}
	switch runtime.GOOS {
	case "windows":
		return filepath.Join(os.Getenv("LOCALAPPDATA"), "UFS")
	case "darwin":
		h, _ := os.UserHomeDir()
		return filepath.Join(h, "Library", "Application Support", "UFS")
	default:
		if x := os.Getenv("XDG_DATA_HOME"); x != "" {
			return filepath.Join(x, "UFS")
		}
		h, _ := os.UserHomeDir()
		return filepath.Join(h, ".local", "share", "UFS")
	}
}

type control struct {
	client *ufs.Client
	token  string
	mu     sync.Mutex
	subs   map[chan []byte]struct{}
}

func newControl(c *ufs.Client) *control {
	b := make([]byte, 24)
	_, _ = rand.Read(b)
	ctl := &control{client: c, token: hex.EncodeToString(b), subs: map[chan []byte]struct{}{}}
	c.OnEvent(func(e ufs.Event) {
		j, _ := json.Marshal(e)
		ctl.mu.Lock()
		for ch := range ctl.subs {
			select {
			case ch <- j:
			default: // slow reader: drop rather than block UFS
			}
		}
		ctl.mu.Unlock()
	})
	return ctl
}

func (ctl *control) authorized(r *http.Request) bool {
	got := r.Header.Get("Authorization")
	want := "Bearer " + ctl.token
	return subtle.ConstantTimeCompare([]byte(got), []byte(want)) == 1
}

func (ctl *control) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if !ctl.authorized(r) {
		http.Error(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	switch r.URL.Path {
	case "/v1/call":
		ctl.call(w, r)
	case "/v1/events":
		ctl.events(w, r)
	default:
		http.NotFound(w, r)
	}
}

func (ctl *control) call(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "POST only", http.StatusMethodNotAllowed)
		return
	}
	var req struct {
		Cmd  string          `json:"cmd"`
		Args json.RawMessage `json:"args"`
	}
	if err := json.NewDecoder(io.LimitReader(r.Body, 16<<20)).Decode(&req); err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	var args any
	if len(req.Args) > 0 {
		args = req.Args
	}
	res, err := ctl.client.Call(req.Cmd, args)
	w.Header().Set("Content-Type", "application/json")
	var ue *ufs.Error
	switch {
	case err == nil:
		_ = json.NewEncoder(w).Encode(map[string]any{"ok": true, "result": res})
	case errors.As(err, &ue):
		_ = json.NewEncoder(w).Encode(map[string]any{"ok": false, "error": ue})
	default:
		_ = json.NewEncoder(w).Encode(map[string]any{"ok": false, "error": map[string]string{"code": "internal", "message": err.Error()}})
	}
}

func (ctl *control) events(w http.ResponseWriter, r *http.Request) {
	fl, ok := w.(http.Flusher)
	if !ok {
		http.Error(w, "streaming unsupported", http.StatusInternalServerError)
		return
	}
	ch := make(chan []byte, 64)
	ctl.mu.Lock()
	ctl.subs[ch] = struct{}{}
	ctl.mu.Unlock()
	defer func() {
		ctl.mu.Lock()
		delete(ctl.subs, ch)
		ctl.mu.Unlock()
	}()
	w.Header().Set("Content-Type", "text/event-stream")
	w.Header().Set("Cache-Control", "no-cache")
	fl.Flush()
	ping := time.NewTicker(25 * time.Second)
	defer ping.Stop()
	for {
		select {
		case <-r.Context().Done():
			return
		case j := <-ch:
			fmt.Fprintf(w, "data: %s\n\n", j)
			fl.Flush()
		case <-ping.C:
			fmt.Fprint(w, ": ping\n\n")
			fl.Flush()
		}
	}
}

// serve listens on addr (port 0 = any free port) and writes agent.json.
func (ctl *control) serve(addr, dataDir string) (*http.Server, error) {
	ln, err := net.Listen("tcp", addr)
	if err != nil {
		return nil, err
	}
	srv := &http.Server{Handler: ctl, ReadHeaderTimeout: 10 * time.Second}
	go func() { _ = srv.Serve(ln) }()
	info := agentInfo{Addr: ln.Addr().String(), Token: ctl.token, PID: os.Getpid(), Version: version}
	b, _ := json.MarshalIndent(info, "", "  ")
	if err := os.MkdirAll(dataDir, 0o700); err != nil {
		return srv, err
	}
	return srv, os.WriteFile(infoPath(dataDir), b, 0o600)
}

// ---- client side ---------------------------------------------------------------------------

type remote struct {
	info agentInfo
	http *http.Client
}

func connect(dataDir string) (*remote, error) {
	b, err := os.ReadFile(infoPath(dataDir))
	if err != nil {
		return nil, fmt.Errorf("the UFS agent is not running for %s (start it with: ufs-agent run, or install the service)", dataDir)
	}
	var info agentInfo
	if err := json.Unmarshal(b, &info); err != nil {
		return nil, err
	}
	return &remote{info: info, http: &http.Client{Timeout: 0}}, nil
}

func (r *remote) do(path string, body []byte) (*http.Response, error) {
	method := http.MethodGet
	if body != nil {
		method = http.MethodPost
	}
	req, _ := http.NewRequest(method, "http://"+r.info.Addr+path, bytes.NewReader(body))
	req.Header.Set("Authorization", "Bearer "+r.info.Token)
	resp, err := r.http.Do(req)
	if err != nil {
		return nil, fmt.Errorf("the UFS agent does not answer at %s (is it running?): %w", r.info.Addr, err)
	}
	return resp, nil
}

// Call runs a command in the running agent.
func (r *remote) Call(cmd string, args any) (json.RawMessage, error) {
	body, _ := json.Marshal(map[string]any{"cmd": cmd, "args": args})
	resp, err := r.do("/v1/call", body)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		b, _ := io.ReadAll(resp.Body)
		return nil, fmt.Errorf("agent: %s: %s", resp.Status, bytes.TrimSpace(b))
	}
	var out struct {
		OK     bool            `json:"ok"`
		Result json.RawMessage `json:"result"`
		Error  *ufs.Error      `json:"error"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&out); err != nil {
		return nil, err
	}
	if !out.OK {
		return nil, out.Error
	}
	return out.Result, nil
}
