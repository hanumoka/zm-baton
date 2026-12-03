//go:build !windows

package main

import (
	"os"
	"os/exec"
)

// isTerminal is true for a terminal, false for a pipe or a file.
func isTerminal(f *os.File) bool {
	info, err := f.Stat()
	return err == nil && info.Mode()&os.ModeCharDevice != 0
}

// echoOff stops the terminal showing what is typed (stty, as on every Unix-like system), and returns
// how to turn it back on.
func echoOff(f *os.File) (func(), error) {
	off := exec.Command("stty", "-echo")
	off.Stdin = f
	if err := off.Run(); err != nil {
		return nil, err
	}
	return func() {
		on := exec.Command("stty", "echo")
		on.Stdin = f
		_ = on.Run()
	}, nil
}
