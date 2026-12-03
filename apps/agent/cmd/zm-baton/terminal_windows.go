//go:build windows

package main

import (
	"os"
	"syscall"
)

const enableEchoInput = 0x0004

var setConsoleMode = syscall.NewLazyDLL("kernel32.dll").NewProc("SetConsoleMode")

// isTerminal is true for a console (PowerShell, Windows Terminal, cmd), false for a pipe or a file.
func isTerminal(f *os.File) bool {
	var mode uint32
	return syscall.GetConsoleMode(syscall.Handle(f.Fd()), &mode) == nil
}

// echoOff stops the console showing what is typed, and returns how to restore its mode.
func echoOff(f *os.File) (func(), error) {
	h := syscall.Handle(f.Fd())
	var mode uint32
	if err := syscall.GetConsoleMode(h, &mode); err != nil {
		return nil, err
	}
	if ok, _, err := setConsoleMode.Call(uintptr(h), uintptr(mode&^enableEchoInput)); ok == 0 {
		return nil, err
	}
	return func() { _, _, _ = setConsoleMode.Call(uintptr(h), uintptr(mode)) }, nil
}
