//go:build !windows

package main

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
)

func isWindowsService() bool { return false }
func runAsWindowsService()   {}

// serviceCommand installs a systemd unit (Linux) or a launchd agent (macOS).
//
//	--user  per-user service (no root needed, runs while the user is logged in or lingering)
func serviceCommand(dataDir string, args []string) error {
	user := false
	var rest []string
	for _, a := range args {
		if a == "--user" {
			user = true
		} else {
			rest = append(rest, a)
		}
	}
	if len(rest) == 0 {
		return errors.New("usage: ufs-agent service install|uninstall|start|stop [--user] [--data-dir DIR]")
	}
	if runtime.GOOS == "darwin" {
		return launchd(dataDir, rest[0])
	}
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	unitDir := "/etc/systemd/system"
	ctl := []string{}
	if user {
		h, _ := os.UserHomeDir()
		unitDir = filepath.Join(h, ".config", "systemd", "user")
		ctl = append(ctl, "--user")
	} else if os.Getenv("UFS_DATA_DIR") == "" && dataDir == defaultDataDir() {
		dataDir = "/var/lib/ufs"
	}
	unit := filepath.Join(unitDir, "ufs-agent.service")
	systemctl := func(a ...string) error {
		c := exec.Command("systemctl", append(append([]string{}, ctl...), a...)...)
		c.Stdout, c.Stderr = os.Stdout, os.Stderr
		return c.Run()
	}
	switch rest[0] {
	case "install":
		wanted := "multi-user.target"
		if user {
			wanted = "default.target"
		}
		text := fmt.Sprintf(`[Unit]
Description=UFS — Unattended File Sync
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=%s run --data-dir %s
Restart=on-failure
RestartSec=10

[Install]
WantedBy=%s
`, exe, dataDir, wanted)
		if err := os.MkdirAll(unitDir, 0o755); err != nil {
			return err
		}
		if err := os.WriteFile(unit, []byte(text), 0o644); err != nil {
			return fmt.Errorf("%w (run as root, or use --user)", err)
		}
		if err := systemctl("daemon-reload"); err != nil {
			return err
		}
		if err := systemctl("enable", "--now", "ufs-agent.service"); err != nil {
			return err
		}
		fmt.Printf("Service installed and started. Data folder: %s\nControl it with: ufs-agent --data-dir %s status\n", dataDir, dataDir)
		return nil
	case "uninstall":
		_ = systemctl("disable", "--now", "ufs-agent.service")
		if err := os.Remove(unit); err != nil && !os.IsNotExist(err) {
			return err
		}
		_ = systemctl("daemon-reload")
		fmt.Println("Service removed. The data folder is kept:", dataDir)
		return nil
	case "start", "stop":
		return systemctl(rest[0], "ufs-agent.service")
	}
	return fmt.Errorf("unknown service command %q", rest[0])
}

func launchd(dataDir, action string) error {
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	h, _ := os.UserHomeDir()
	plist := filepath.Join(h, "Library", "LaunchAgents", "org.ufs.agent.plist")
	launchctl := func(a ...string) error {
		c := exec.Command("launchctl", a...)
		c.Stdout, c.Stderr = os.Stdout, os.Stderr
		return c.Run()
	}
	switch action {
	case "install":
		text := fmt.Sprintf(`<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>org.ufs.agent</string>
  <key>ProgramArguments</key><array><string>%s</string><string>run</string><string>--data-dir</string><string>%s</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
</dict></plist>
`, exe, dataDir)
		if err := os.MkdirAll(filepath.Dir(plist), 0o755); err != nil {
			return err
		}
		if err := os.WriteFile(plist, []byte(text), 0o644); err != nil {
			return err
		}
		return launchctl("load", "-w", plist)
	case "uninstall":
		_ = launchctl("unload", "-w", plist)
		return os.Remove(plist)
	case "start":
		return launchctl("start", "org.ufs.agent")
	case "stop":
		return launchctl("stop", "org.ufs.agent")
	}
	return fmt.Errorf("unknown service command %q", action)
}
