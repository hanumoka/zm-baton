package ade

import (
	"io"
	"os"
	"runtime"
	"strings"
)

// PTYSpec configures a spawned local terminal process (Claude Code, Codex, or interactive shell).
type PTYSpec struct {
	Command string
	Args    []string
	Dir     string
	Env     []string
	Cols    uint16
	Rows    uint16
}

// PTY represents a running ConPTY (Windows) or PTY (Unix/Linux/macOS) terminal session.
type PTY interface {
	io.ReadWriteCloser
	Resize(cols, rows uint16) error
	Wait() error
	PID() int
}

// DefaultShellCommand returns the OS-appropriate default interactive shell.
func DefaultShellCommand() (string, []string) {
	if runtime.GOOS == "windows" {
		if pwsh := os.Getenv("COMSPEC"); strings.TrimSpace(pwsh) != "" {
			return pwsh, nil
		}
		return "cmd.exe", nil
	}
	if sh := os.Getenv("SHELL"); strings.TrimSpace(sh) != "" {
		return sh, nil
	}
	return "/bin/sh", nil
}

// ResolveExecutorCommand maps an ADE preset (`claude`, `codex`, `shell`) to an executable and args.
// Rejects arbitrary shell command injection strings: only known presets are accepted by the API.
func ResolveExecutorCommand(preset string) (string, []string, bool) {
	switch strings.ToLower(strings.TrimSpace(preset)) {
	case "", "shell":
		cmd, args := DefaultShellCommand()
		return cmd, args, true
	case "claude":
		return "claude", nil, true
	case "codex":
		return "codex", nil, true
	default:
		return "", nil, false
	}
}
