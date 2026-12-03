//go:build !windows

package main

import (
	"os"
	"os/exec"
	"strings"
)

// isTerminal is true for a terminal only. A character device is not enough (/dev/null is one), so
// it asks stty for the terminal's settings, which only a terminal has.
func isTerminal(f *os.File) bool {
	info, err := f.Stat()
	if err != nil || info.Mode()&os.ModeCharDevice == 0 {
		return false
	}
	_, err = stty(f, "-g")
	return err == nil
}

// echoOff stops the terminal showing what is typed (stty, as on every Unix-like system), and returns
// how to put back the settings it had, echo included, rather than turning echo on regardless.
func echoOff(f *os.File) (func(), error) {
	saved, err := stty(f, "-g")
	if err != nil {
		return nil, err
	}
	if _, err := stty(f, "-echo"); err != nil {
		return nil, err
	}
	return func() { _, _ = stty(f, strings.TrimSpace(saved)) }, nil
}

func stty(f *os.File, arg string) (string, error) {
	cmd := exec.Command("stty", arg)
	cmd.Stdin = f
	out, err := cmd.Output()
	return string(out), err
}
