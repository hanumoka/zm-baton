//go:build !windows

package ade

import (
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"runtime"
	"strings"
	"sync"
	"syscall"
	"unsafe"
)

type unixPTY struct {
	mu     sync.Mutex
	cmd    *exec.Cmd
	master *os.File
	stdin  io.WriteCloser
	stdout io.ReadCloser
	closed bool
}

// StartPTY launches a child process with a real Linux `/dev/ptmx` PTY when available,
// falling back gracefully to standard pipes in restricted containers or non-Linux POSIX hosts.
func StartPTY(spec PTYSpec) (PTY, error) {
	if strings.TrimSpace(spec.Command) == "" {
		return nil, errors.New("pty command is required")
	}
	if runtime.GOOS == "linux" {
		if p, err := startLinuxPTY(spec); err == nil {
			return p, nil
		}
	}
	return startPipeFallback(spec)
}

func startLinuxPTY(spec PTYSpec) (PTY, error) {
	const (
		tiocsptlck = 0x40045431
		tiocgptn   = 0x80045430
	)
	master, err := os.OpenFile("/dev/ptmx", os.O_RDWR, 0)
	if err != nil {
		return nil, err
	}
	var unlock int32
	if _, _, errno := syscall.Syscall(syscall.SYS_IOCTL, master.Fd(), tiocsptlck, uintptr(unsafe.Pointer(&unlock))); errno != 0 {
		_ = master.Close()
		return nil, errno
	}
	var ptn uint32
	if _, _, errno := syscall.Syscall(syscall.SYS_IOCTL, master.Fd(), tiocgptn, uintptr(unsafe.Pointer(&ptn))); errno != 0 {
		_ = master.Close()
		return nil, errno
	}
	slave, err := os.OpenFile(fmt.Sprintf("/dev/pts/%d", ptn), os.O_RDWR, 0)
	if err != nil {
		_ = master.Close()
		return nil, err
	}
	cmd := exec.Command(spec.Command, spec.Args...)
	cmd.Dir = spec.Dir
	cmd.Env = append(os.Environ(), spec.Env...)
	cmd.Stdin = slave
	cmd.Stdout = slave
	cmd.Stderr = slave
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true, Setctty: true}
	if err := cmd.Start(); err != nil {
		_ = slave.Close()
		_ = master.Close()
		return nil, err
	}
	_ = slave.Close()
	p := &unixPTY{cmd: cmd, master: master}
	if spec.Cols > 0 && spec.Rows > 0 {
		_ = p.Resize(spec.Cols, spec.Rows)
	}
	return p, nil
}

func startPipeFallback(spec PTYSpec) (PTY, error) {
	cmd := exec.Command(spec.Command, spec.Args...)
	cmd.Dir = spec.Dir
	cmd.Env = append(os.Environ(), spec.Env...)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return nil, err
	}
	pr, pw := io.Pipe()
	cmd.Stdout = pw
	cmd.Stderr = pw
	if err := cmd.Start(); err != nil {
		_ = stdin.Close()
		_ = pw.Close()
		_ = pr.Close()
		return nil, err
	}
	go func() {
		_ = cmd.Wait()
		_ = pw.Close()
	}()
	return &unixPTY{cmd: cmd, stdin: stdin, stdout: pr}, nil
}

func (p *unixPTY) Read(b []byte) (int, error) {
	if p.master != nil {
		return p.master.Read(b)
	}
	return p.stdout.Read(b)
}

func (p *unixPTY) Write(b []byte) (int, error) {
	if p.master != nil {
		return p.master.Write(b)
	}
	return p.stdin.Write(b)
}

func (p *unixPTY) PID() int {
	if p.cmd != nil && p.cmd.Process != nil {
		return p.cmd.Process.Pid
	}
	return 0
}

func (p *unixPTY) Resize(cols, rows uint16) error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.closed {
		return errors.New("pty closed")
	}
	if p.master == nil {
		return nil
	}
	type winsize struct {
		Row, Col, Xpixel, Ypixel uint16
	}
	ws := winsize{Row: rows, Col: cols}
	const tiocswinsz = 0x5414
	if runtime.GOOS == "linux" {
		_, _, errno := syscall.Syscall(syscall.SYS_IOCTL, p.master.Fd(), tiocswinsz, uintptr(unsafe.Pointer(&ws)))
		if errno != 0 {
			return errno
		}
	}
	return nil
}

func (p *unixPTY) Wait() error {
	if p.master != nil {
		return p.cmd.Wait()
	}
	return nil
}

func (p *unixPTY) Close() error {
	p.mu.Lock()
	if p.closed {
		p.mu.Unlock()
		return nil
	}
	p.closed = true
	p.mu.Unlock()

	if p.cmd != nil && p.cmd.Process != nil {
		_ = p.cmd.Process.Kill()
	}
	if p.master != nil {
		_ = p.master.Close()
	}
	if p.stdin != nil {
		_ = p.stdin.Close()
	}
	if p.stdout != nil {
		_ = p.stdout.Close()
	}
	return nil
}
