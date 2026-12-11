//go:build windows

package main

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"time"

	"golang.org/x/sys/windows/svc"
	"golang.org/x/sys/windows/svc/eventlog"
	"golang.org/x/sys/windows/svc/mgr"
)

const serviceName = "UFS"

func isWindowsService() bool {
	ok, err := svc.IsWindowsService()
	return err == nil && ok
}

type winService struct{}

func (winService) Execute(args []string, req <-chan svc.ChangeRequest, status chan<- svc.Status) (bool, uint32) {
	status <- svc.Status{State: svc.StartPending}
	dataDir, rest := pullGlobal(os.Args[1:])
	listen := "127.0.0.1:0"
	for i := 0; i+1 < len(rest); i++ {
		if rest[i] == "--listen" {
			listen = rest[i+1]
		}
	}
	elog, _ := eventlog.Open(serviceName)
	log := func(s string) {
		if elog != nil {
			_ = elog.Info(1, s)
		}
	}
	stop := make(chan os.Signal, 1)
	done := make(chan error, 1)
	go func() { done <- serveAgent(dataDir, listen, "", stop, log) }()
	status <- svc.Status{State: svc.Running, Accepts: svc.AcceptStop | svc.AcceptShutdown}
	for {
		select {
		case err := <-done:
			if err != nil && elog != nil {
				_ = elog.Error(1, err.Error())
			}
			return false, 1
		case c := <-req:
			switch c.Cmd {
			case svc.Interrogate:
				status <- c.CurrentStatus
			case svc.Stop, svc.Shutdown:
				status <- svc.Status{State: svc.StopPending}
				stop <- os.Interrupt
				select {
				case <-done:
				case <-time.After(20 * time.Second):
				}
				return false, 0
			}
		}
	}
}

func runAsWindowsService() {
	_ = svc.Run(serviceName, winService{})
}

func serviceCommand(dataDir string, args []string) error {
	if len(args) == 0 {
		return errors.New("usage: ufs-agent service install|uninstall|start|stop [--data-dir DIR]")
	}
	// A service runs as LocalSystem: its data must not live in a user profile.
	if os.Getenv("UFS_DATA_DIR") == "" && dataDir == defaultDataDir() {
		dataDir = filepath.Join(os.Getenv("ProgramData"), "UFS")
	}
	m, err := mgr.Connect()
	if err != nil {
		return fmt.Errorf("cannot reach the service manager (run the command as administrator): %w", err)
	}
	defer m.Disconnect()
	switch args[0] {
	case "install":
		exe, err := os.Executable()
		if err != nil {
			return err
		}
		s, err := m.CreateService(serviceName, exe, mgr.Config{
			DisplayName: "UFS — Unattended File Sync",
			Description: "Encrypted folder synchronization through your own cloud or server.",
			StartType:   mgr.StartAutomatic,
		}, "--data-dir", dataDir)
		if err != nil {
			return err
		}
		defer s.Close()
		_ = eventlog.InstallAsEventCreate(serviceName, eventlog.Error|eventlog.Warning|eventlog.Info)
		_ = s.SetRecoveryActions([]mgr.RecoveryAction{{Type: mgr.ServiceRestart, Delay: 10 * time.Second}}, 86400)
		if err := s.Start(); err != nil {
			return err
		}
		fmt.Printf("Service %q installed and started. Data folder: %s\nControl it with: ufs-agent --data-dir \"%s\" status\n", serviceName, dataDir, dataDir)
		return nil
	case "uninstall":
		s, err := m.OpenService(serviceName)
		if err != nil {
			return err
		}
		defer s.Close()
		_, _ = s.Control(svc.Stop)
		_ = eventlog.Remove(serviceName)
		if err := s.Delete(); err != nil {
			return err
		}
		fmt.Println("Service removed. The data folder is kept:", dataDir)
		return nil
	case "start":
		s, err := m.OpenService(serviceName)
		if err != nil {
			return err
		}
		defer s.Close()
		return s.Start()
	case "stop":
		s, err := m.OpenService(serviceName)
		if err != nil {
			return err
		}
		defer s.Close()
		_, err = s.Control(svc.Stop)
		return err
	}
	return fmt.Errorf("unknown service command %q", args[0])
}
