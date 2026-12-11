// ufs-agent — UFS as a background service (Windows service, systemd, launchd) with a command line
// to control it. Typical use: a server, NAS or home computer that synchronizes without anyone
// signed in.
//
//	ufs-agent run                         run in the foreground (Ctrl+C stops)
//	ufs-agent service install             install and start as a system service
//	ufs-agent status | vaults | folders | questions | sync | events | call …
package main

import (
	"bufio"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"os"
	"os/signal"
	"strings"
	"syscall"
	"text/tabwriter"
	"time"

	ufs "github.com/fossai-os/UFS/sdk/go"
	"golang.org/x/term"
)

const version = "0.1.0"

const usage = `ufs-agent %s — UFS (Unattended File Sync) service and command line

Running UFS:
  ufs-agent run [--data-dir DIR] [--listen 127.0.0.1:0] [--device-name NAME]
  ufs-agent service install [--data-dir DIR] [--user]   install as a service and start it
  ufs-agent service uninstall | start | stop [--user]

Controlling the running agent:
  ufs-agent status                         state of every storage
  ufs-agent vaults                         storages connected on this computer
  ufs-agent create  --storage JSON --name NAME     create a storage (asks for the password)
  ufs-agent open    --storage JSON                 connect an existing storage
  ufs-agent unlock  VAULT                          enter the password of a locked storage
  ufs-agent folders VAULT
  ufs-agent add-folder VAULT PATH [--name NAME]
  ufs-agent connect VAULT FOLDER PATH
  ufs-agent sync [VAULT]                   synchronize now
  ufs-agent questions                      questions waiting for an answer
  ufs-agent answer VAULT QUESTION CHOICE [--all]
  ufs-agent events                         print events as they happen
  ufs-agent call CMD [JSON-ARGS]           any command of docs/api.md

Global: --data-dir DIR (or UFS_DATA_DIR). Passwords: typed hidden, or from UFS_PASSWORD.
--storage accepts JSON, @file.json (JSON in a file), local:PATH (a folder, USB stick, NAS share) or
yandex (Yandex Disk: sign in by confirming a code in any browser).
Storage JSON examples: {"type":"local","path":"/mnt/nas/ufs"}
  {"type":"webdav","url":"https://cloud.example.com/remote.php/dav/files/me/UFS","user":"me","password":"…","flavor":"nextcloud"}
`

func main() {
	if isWindowsService() {
		runAsWindowsService()
		return
	}
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, "error:", err)
		var ue *ufs.Error
		if errors.As(err, &ue) {
			os.Exit(3)
		}
		os.Exit(1)
	}
}

// pullGlobal removes --data-dir from anywhere in args.
func pullGlobal(args []string) (dataDir string, rest []string) {
	for i := 0; i < len(args); i++ {
		a := args[i]
		switch {
		case a == "--data-dir" && i+1 < len(args):
			dataDir = args[i+1]
			i++
		case strings.HasPrefix(a, "--data-dir="):
			dataDir = strings.TrimPrefix(a, "--data-dir=")
		default:
			rest = append(rest, a)
		}
	}
	if dataDir == "" {
		dataDir = defaultDataDir()
	}
	return
}

func run(argv []string) error {
	dataDir, args := pullGlobal(argv)
	if len(args) == 0 || args[0] == "help" || args[0] == "-h" || args[0] == "--help" {
		fmt.Printf(usage, version)
		return nil
	}
	cmd, args := args[0], args[1:]
	switch cmd {
	case "version":
		v, err := ufs.NativeVersion()
		fmt.Printf("ufs-agent %s, core %s\n", version, v)
		return err
	case "run":
		fs := flag.NewFlagSet("run", flag.ExitOnError)
		listen := fs.String("listen", "127.0.0.1:0", "control address")
		device := fs.String("device-name", "", "name of this computer")
		_ = fs.Parse(args)
		stop := make(chan os.Signal, 1)
		signal.Notify(stop, os.Interrupt, syscall.SIGTERM)
		return serveAgent(dataDir, *listen, *device, stop, func(s string) { fmt.Println(time.Now().Format("15:04:05"), s) })
	case "service":
		return serviceCommand(dataDir, args)
	}

	r, err := connect(dataDir)
	if err != nil {
		return err
	}
	switch cmd {
	case "call":
		if len(args) == 0 {
			return errors.New("usage: ufs-agent call CMD [JSON-ARGS]")
		}
		var a any
		if len(args) > 1 {
			if err := json.Unmarshal([]byte(args[1]), &a); err != nil {
				return fmt.Errorf("arguments are not valid JSON: %w", err)
			}
		}
		res, err := r.Call(args[0], a)
		if err != nil {
			return err
		}
		return printJSON(res)
	case "status", "vaults":
		return status(r)
	case "create", "open":
		fs := flag.NewFlagSet(cmd, flag.ExitOnError)
		storage := fs.String("storage", "", "storage: JSON, @file.json or local:PATH")
		name := fs.String("name", "", "storage name (create)")
		phrase := fs.Bool("recovery-phrase", false, "use the 24-word recovery phrase instead of the password (open)")
		_ = fs.Parse(args)
		var st any
		if *storage == "yandex" {
			st, err = yandexSignIn(r)
		} else {
			st, err = parseStorage(*storage)
		}
		if err != nil {
			return err
		}
		if cmd == "create" {
			if *name == "" {
				return errors.New("--name is required")
			}
			pw, err := password("New storage password: ", true)
			if err != nil {
				return err
			}
			res, err := r.Call("vault.create", map[string]any{"storage": st, "name": *name, "password": pw})
			if err != nil {
				return err
			}
			var v struct {
				Vault          string `json:"vault"`
				RecoveryPhrase string `json:"recovery_phrase"`
			}
			_ = json.Unmarshal(res, &v)
			fmt.Printf("Storage created: %s\n\nRECOVERY PHRASE — write these 24 words down and keep them safe.\nThey are the only way to open your files if the password is lost:\n\n  %s\n\n", v.Vault, v.RecoveryPhrase)
			return nil
		}
		args := map[string]any{"storage": st}
		if *phrase {
			p, err := line("Recovery phrase (24 words): ")
			if err != nil {
				return err
			}
			args["recovery_phrase"] = p
		} else {
			pw, err := password("Storage password: ", false)
			if err != nil {
				return err
			}
			args["password"] = pw
		}
		res, err := r.Call("vault.open", args)
		if err != nil {
			return err
		}
		return printJSON(res)
	case "unlock":
		if len(args) != 1 {
			return errors.New("usage: ufs-agent unlock VAULT")
		}
		pw, err := password("Storage password: ", false)
		if err != nil {
			return err
		}
		_, err = r.Call("vault.unlock", map[string]any{"vault": args[0], "password": pw})
		if err == nil {
			fmt.Println("unlocked")
		}
		return err
	case "folders":
		if len(args) != 1 {
			return errors.New("usage: ufs-agent folders VAULT")
		}
		return folders(r, args[0])
	case "add-folder":
		fs := flag.NewFlagSet(cmd, flag.ExitOnError)
		name := fs.String("name", "", "name in the storage")
		_ = fs.Parse(reorder(args))
		if fs.NArg() != 2 {
			return errors.New("usage: ufs-agent add-folder VAULT PATH [--name NAME]")
		}
		a := map[string]any{"vault": fs.Arg(0), "local_path": fs.Arg(1)}
		if *name != "" {
			a["name"] = *name
		}
		res, err := r.Call("folder.add", a)
		if err != nil {
			return err
		}
		return printJSON(res)
	case "connect":
		if len(args) != 3 {
			return errors.New("usage: ufs-agent connect VAULT FOLDER PATH")
		}
		res, err := r.Call("folder.connect", map[string]any{"vault": args[0], "folder": args[1], "local_path": args[2]})
		if err != nil {
			return err
		}
		var c struct{ Result, Question string }
		_ = json.Unmarshal(res, &c)
		if c.Result == "needs_answer" {
			fmt.Println("The local folder already has files. Answer the question to continue:")
			return questions(r)
		}
		fmt.Println("connected")
		return nil
	case "sync":
		a := map[string]any{}
		if len(args) > 0 {
			a["vault"] = args[0]
		}
		res, err := r.Call("sync.now", a)
		if err != nil {
			return err
		}
		return printJSON(res)
	case "questions":
		return questions(r)
	case "answer":
		fs := flag.NewFlagSet(cmd, flag.ExitOnError)
		all := fs.Bool("all", false, "do the same for all similar questions")
		_ = fs.Parse(reorder(args))
		if fs.NArg() != 3 {
			return errors.New("usage: ufs-agent answer VAULT QUESTION CHOICE [--all]")
		}
		_, err := r.Call("questions.answer", map[string]any{"vault": fs.Arg(0), "question": fs.Arg(1), "choice": fs.Arg(2), "apply_to_similar": *all})
		if err == nil {
			fmt.Println("done")
		}
		return err
	case "events":
		return events(r)
	}
	return fmt.Errorf("unknown command %q (see ufs-agent help)", cmd)
}

// reorder puts flags before positional arguments (the flag package stops at the first positional one).
func reorder(args []string) []string {
	var flags, pos []string
	for i := 0; i < len(args); i++ {
		if strings.HasPrefix(args[i], "-") {
			flags = append(flags, args[i])
			if !strings.Contains(args[i], "=") && args[i] != "--all" && i+1 < len(args) {
				flags = append(flags, args[i+1])
				i++
			}
		} else {
			pos = append(pos, args[i])
		}
	}
	return append(flags, pos...)
}

// serveAgent runs UFS with background sync and the control channel until stop fires.
func serveAgent(dataDir, listen, device string, stop <-chan os.Signal, log func(string)) error {
	c, err := ufs.Open(ufs.Config{DataDir: dataDir, DeviceName: device, StartSync: true})
	if err != nil {
		return err
	}
	defer c.Close()
	c.OnEvent(func(e ufs.Event) {
		switch e.Name {
		case "sync.finished", "sync.failed", "questions.changed", "vault.opened", "vault.removed":
			log(fmt.Sprintf("%s %s %s", e.Name, short(e.Vault), compact(e.Data)))
		}
	})
	ctl := newControl(c)
	srv, err := ctl.serve(listen, dataDir)
	if err != nil {
		return err
	}
	defer func() {
		_ = srv.Close()
		_ = os.Remove(infoPath(dataDir))
	}()
	log(fmt.Sprintf("UFS agent %s started; data folder %s", version, dataDir))
	if b, err := os.ReadFile(infoPath(dataDir)); err == nil {
		var i agentInfo
		_ = json.Unmarshal(b, &i)
		log("control address " + i.Addr)
	}
	<-stop
	log("stopping")
	return nil
}

// yandexSignIn signs in to Yandex Disk: the user confirms a code in any browser.
func yandexSignIn(r *remote) (any, error) {
	raw, err := r.Call("oauth.start", map[string]any{"provider": "yandex"})
	if err != nil {
		return nil, err
	}
	var c struct {
		DeviceCode      string `json:"device_code"`
		UserCode        string `json:"user_code"`
		VerificationURL string `json:"verification_url"`
		Interval        int    `json:"interval"`
		ExpiresIn       int    `json:"expires_in"`
	}
	if err := json.Unmarshal(raw, &c); err != nil {
		return nil, err
	}
	fmt.Fprintf(os.Stderr, "Signing in to Yandex Disk: open %s (on any computer or phone), sign in,\nenter this code and press \"Allow\". UFS gets access only to its own folder \"Apps/UFS\".\n\n    %s\n\n", c.VerificationURL, c.UserCode)
	interval := time.Duration(max(c.Interval, 2)) * time.Second
	deadline := time.Now().Add(time.Duration(c.ExpiresIn) * time.Second)
	for time.Now().Before(deadline) {
		time.Sleep(interval)
		res, err := r.Call("oauth.poll", map[string]any{"provider": "yandex", "device_code": c.DeviceCode})
		if err != nil {
			return nil, err
		}
		var p struct {
			Status  string         `json:"status"`
			Storage map[string]any `json:"storage"`
		}
		if err := json.Unmarshal(res, &p); err != nil {
			return nil, err
		}
		if p.Status == "done" {
			fmt.Fprintln(os.Stderr, "Signed in.")
			return p.Storage, nil
		}
	}
	return nil, errors.New("the sign-in code has expired; run the command again")
}

// parseStorage accepts JSON, @file.json or local:PATH.
func parseStorage(s string) (any, error) {
	switch {
	case s == "":
		return nil, errors.New("--storage is required (JSON, @file.json or local:PATH; see ufs-agent help)")
	case strings.HasPrefix(s, "local:"):
		return map[string]any{"type": "local", "path": strings.TrimPrefix(s, "local:")}, nil
	case strings.HasPrefix(s, "@"):
		b, err := os.ReadFile(strings.TrimPrefix(s, "@"))
		if err != nil {
			return nil, err
		}
		s = string(b)
	}
	var st any
	if err := json.Unmarshal([]byte(s), &st); err != nil {
		return nil, fmt.Errorf("--storage is not valid JSON: %w", err)
	}
	return st, nil
}

func short(id string) string {
	if len(id) > 8 {
		return id[:8]
	}
	return id
}

func compact(raw json.RawMessage) string {
	if len(raw) == 0 || string(raw) == "{}" || string(raw) == "null" {
		return ""
	}
	if len(raw) > 300 {
		return string(raw[:300]) + "…"
	}
	return string(raw)
}

func printJSON(raw json.RawMessage) error {
	var v any
	if err := json.Unmarshal(raw, &v); err != nil {
		fmt.Println(string(raw))
		return nil
	}
	b, _ := json.MarshalIndent(v, "", "  ")
	fmt.Println(string(b))
	return nil
}

func status(r *remote) error {
	res, err := r.Call("vault.list", nil)
	if err != nil {
		return err
	}
	var vs []struct {
		Vault         string                    `json:"vault"`
		Name          string                    `json:"name"`
		Kind          string                    `json:"kind"`
		Open          bool                      `json:"open"`
		Folders       int                       `json:"folders"`
		OpenQuestions int                       `json:"open_questions"`
		Syncing       bool                      `json:"syncing"`
		LastSyncMs    int64                     `json:"last_sync_ms"`
		LastError     *struct{ Message string } `json:"last_error"`
		OpenError     *struct{ Message string } `json:"open_error"`
	}
	if err := json.Unmarshal(res, &vs); err != nil {
		return err
	}
	if len(vs) == 0 {
		fmt.Println("No storage connected. Create one: ufs-agent create --storage JSON --name NAME")
		return nil
	}
	w := tabwriter.NewWriter(os.Stdout, 0, 2, 2, ' ', 0)
	fmt.Fprintln(w, "VAULT\tNAME\tTYPE\tSTATE\tFOLDERS\tQUESTIONS\tLAST SYNC")
	for _, v := range vs {
		state := "ok"
		switch {
		case !v.Open:
			state = "locked"
			if v.OpenError != nil {
				state = "locked: " + v.OpenError.Message
			}
		case v.Syncing:
			state = "syncing"
		case v.LastError != nil:
			state = "error: " + v.LastError.Message
		}
		last := "never"
		if v.LastSyncMs > 0 {
			last = time.UnixMilli(v.LastSyncMs).Format("2006-01-02 15:04:05")
		}
		fmt.Fprintf(w, "%s\t%s\t%s\t%s\t%d\t%d\t%s\n", v.Vault, v.Name, v.Kind, state, v.Folders, v.OpenQuestions, last)
	}
	return w.Flush()
}

func folders(r *remote, vault string) error {
	res, err := r.Call("folder.list", map[string]any{"vault": vault})
	if err != nil {
		return err
	}
	var fs []ufs.Folder
	if err := json.Unmarshal(res, &fs); err != nil {
		return err
	}
	w := tabwriter.NewWriter(os.Stdout, 0, 2, 2, ' ', 0)
	fmt.Fprintln(w, "FOLDER\tNAME\tSTATE\tFILES\tLOCAL PATH")
	for _, f := range fs {
		fmt.Fprintf(w, "%s\t%s\t%s\t%d\t%s\n", f.ID, f.Name, f.State, f.Files, f.LocalPath)
	}
	return w.Flush()
}

func questions(r *remote) error {
	res, err := r.Call("questions.list", nil)
	if err != nil {
		return err
	}
	var qs []ufs.Question
	if err := json.Unmarshal(res, &qs); err != nil {
		return err
	}
	n := 0
	for _, q := range qs {
		if q.State != "open" {
			continue
		}
		n++
		fmt.Printf("── %s\n   %s · %s\n   %s\n", q.Title, q.FolderName, q.Path, strings.ReplaceAll(q.Explanation, "\n", "\n   "))
		for _, c := range q.Choices {
			fmt.Printf("   • %-18s %s — %s\n", c.ID, c.Label, c.Description)
		}
		fmt.Printf("   answer: ufs-agent answer %s %s CHOICE\n\n", q.Vault, q.ID)
	}
	if n == 0 {
		fmt.Println("No questions.")
	}
	return nil
}

func events(r *remote) error {
	resp, err := r.do("/v1/events", nil)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	sc := bufio.NewScanner(resp.Body)
	sc.Buffer(make([]byte, 1<<20), 16<<20)
	for sc.Scan() {
		if l := sc.Text(); strings.HasPrefix(l, "data: ") {
			fmt.Println(time.Now().Format("15:04:05"), strings.TrimPrefix(l, "data: "))
		}
	}
	return sc.Err()
}

func line(prompt string) (string, error) {
	fmt.Fprint(os.Stderr, prompt)
	s, err := bufio.NewReader(os.Stdin).ReadString('\n')
	return strings.TrimSpace(s), err
}

func password(prompt string, confirm bool) (string, error) {
	if p := os.Getenv("UFS_PASSWORD"); p != "" {
		return p, nil
	}
	if !term.IsTerminal(int(os.Stdin.Fd())) {
		return line(prompt)
	}
	read := func(p string) (string, error) {
		fmt.Fprint(os.Stderr, p)
		b, err := term.ReadPassword(int(os.Stdin.Fd()))
		fmt.Fprintln(os.Stderr)
		return string(b), err
	}
	a, err := read(prompt)
	if err != nil {
		return "", err
	}
	if confirm {
		if len(a) < 8 {
			return "", errors.New("the password must have at least 8 characters")
		}
		b, err := read("Again: ")
		if err != nil {
			return "", err
		}
		if a != b {
			return "", errors.New("passwords do not match")
		}
	}
	return a, nil
}
