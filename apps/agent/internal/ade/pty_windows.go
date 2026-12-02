//go:build windows

package ade

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"runtime"
	"strings"
	"sync"
	"syscall"
	"unicode/utf16"
	"unsafe"
)

var (
	modKernel32                       = syscall.NewLazyDLL("kernel32.dll")
	procCreatePseudoConsole           = modKernel32.NewProc("CreatePseudoConsole")
	procResizePseudoConsole           = modKernel32.NewProc("ResizePseudoConsole")
	procClosePseudoConsole            = modKernel32.NewProc("ClosePseudoConsole")
	procInitProcThreadAttributeList   = modKernel32.NewProc("InitializeProcThreadAttributeList")
	procUpdateProcThreadAttribute     = modKernel32.NewProc("UpdateProcThreadAttribute")
	procDeleteProcThreadAttributeList = modKernel32.NewProc("DeleteProcThreadAttributeList")
	procCreateProcessW                = modKernel32.NewProc("CreateProcessW")
)

const (
	extendedStartupinfoPresent    = 0x00080000
	createUnicodeEnvironment      = 0x00000400
	procThreadAttributePseudoCons = 0x00020016
)

type startupInfoExW struct {
	startupInfo   syscall.StartupInfo
	attributeList unsafe.Pointer
}

type windowsConPTY struct {
	mu      sync.Mutex
	hpc     uintptr
	inPipe  *os.File
	outPipe *os.File
	proc    syscall.Handle
	thread  syscall.Handle
	pid     int
	closed  bool
	done    chan struct{}
	waitErr error
}

// StartPTY launches a child process attached to a real Windows ConPTY (CreatePseudoConsole).
func StartPTY(spec PTYSpec) (PTY, error) {
	if strings.TrimSpace(spec.Command) == "" {
		return nil, errors.New("pty command is required")
	}
	if err := procCreatePseudoConsole.Find(); err != nil {
		return nil, fmt.Errorf("Windows ConPTY unavailable: %w", err)
	}
	exePath, err := exec.LookPath(spec.Command)
	if err != nil {
		return nil, fmt.Errorf("resolve executable %q: %w", spec.Command, err)
	}
	cols := spec.Cols
	if cols == 0 {
		cols = 120
	}
	rows := spec.Rows
	if rows == 0 {
		rows = 32
	}

	var ptyInRead, ptyInWrite syscall.Handle
	if err := syscall.CreatePipe(&ptyInRead, &ptyInWrite, nil, 0); err != nil {
		return nil, fmt.Errorf("create input pipe: %w", err)
	}
	var ptyOutRead, ptyOutWrite syscall.Handle
	if err := syscall.CreatePipe(&ptyOutRead, &ptyOutWrite, nil, 0); err != nil {
		_ = syscall.CloseHandle(ptyInRead)
		_ = syscall.CloseHandle(ptyInWrite)
		return nil, fmt.Errorf("create output pipe: %w", err)
	}

	coord := uintptr(uint32(cols) | (uint32(rows) << 16))
	var hpc uintptr
	r1, _, _ := procCreatePseudoConsole.Call(coord, uintptr(ptyInRead), uintptr(ptyOutWrite), 0, uintptr(unsafe.Pointer(&hpc)))
	if r1 != 0 {
		_ = syscall.CloseHandle(ptyInRead)
		_ = syscall.CloseHandle(ptyInWrite)
		_ = syscall.CloseHandle(ptyOutRead)
		_ = syscall.CloseHandle(ptyOutWrite)
		return nil, fmt.Errorf("CreatePseudoConsole failed: HRESULT 0x%x", r1)
	}
	// Close the ConPTY child-side pipe ends after CreateProcessW attaches to the pseudo console.
	defer func() {
		_ = syscall.CloseHandle(ptyInRead)
		_ = syscall.CloseHandle(ptyOutWrite)
	}()

	// Build PROC_THREAD_ATTRIBUTE_LIST with PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE.
	var attrSize uintptr
	_, _, _ = procInitProcThreadAttributeList.Call(0, 1, 0, uintptr(unsafe.Pointer(&attrSize)))
	attrBuf := make([]byte, attrSize)
	rInit, _, initErr := procInitProcThreadAttributeList.Call(uintptr(unsafe.Pointer(&attrBuf[0])), 1, 0, uintptr(unsafe.Pointer(&attrSize)))
	if rInit == 0 {
		_, _, _ = procClosePseudoConsole.Call(hpc)
		_ = syscall.CloseHandle(ptyInWrite)
		_ = syscall.CloseHandle(ptyOutRead)
		return nil, fmt.Errorf("InitializeProcThreadAttributeList: %w", initErr)
	}
	defer func() {
		_, _, _ = procDeleteProcThreadAttributeList.Call(uintptr(unsafe.Pointer(&attrBuf[0])))
		runtime.KeepAlive(attrBuf)
	}()

	rUpd, _, updErr := procUpdateProcThreadAttribute.Call(
		uintptr(unsafe.Pointer(&attrBuf[0])),
		0,
		procThreadAttributePseudoCons,
		hpc,
		unsafe.Sizeof(hpc),
		0,
		0,
	)
	if rUpd == 0 {
		_, _, _ = procClosePseudoConsole.Call(hpc)
		_ = syscall.CloseHandle(ptyInWrite)
		_ = syscall.CloseHandle(ptyOutRead)
		return nil, fmt.Errorf("UpdateProcThreadAttribute: %w", updErr)
	}

	cmdLine := buildWindowsCmdLine(exePath, spec.Args)
	cmdPtr, err := syscall.UTF16PtrFromString(cmdLine)
	if err != nil {
		_, _, _ = procClosePseudoConsole.Call(hpc)
		_ = syscall.CloseHandle(ptyInWrite)
		_ = syscall.CloseHandle(ptyOutRead)
		return nil, err
	}
	var dirPtr *uint16
	if strings.TrimSpace(spec.Dir) != "" {
		dirPtr, err = syscall.UTF16PtrFromString(spec.Dir)
		if err != nil {
			_, _, _ = procClosePseudoConsole.Call(hpc)
			_ = syscall.CloseHandle(ptyInWrite)
			_ = syscall.CloseHandle(ptyOutRead)
			return nil, err
		}
	}
	envBlock := buildWindowsEnvBlock(spec.Env)

	var si startupInfoExW
	si.startupInfo.Cb = uint32(unsafe.Sizeof(si))
	// Setting STARTF_USESTDHANDLES with nil std handles prevents inheriting redirected parent pipes
	// (e.g. CI runners or daemon stdio) so Windows binds stdio strictly to the attached ConPTY.
	si.startupInfo.Flags = syscall.STARTF_USESTDHANDLES
	si.attributeList = unsafe.Pointer(&attrBuf[0])
	var pi syscall.ProcessInformation

	flags := uintptr(extendedStartupinfoPresent | createUnicodeEnvironment)
	rCreate, _, createErr := procCreateProcessW.Call(
		0,
		uintptr(unsafe.Pointer(cmdPtr)),
		0,
		0,
		0,
		flags,
		uintptr(unsafe.Pointer(&envBlock[0])),
		uintptr(unsafe.Pointer(dirPtr)),
		uintptr(unsafe.Pointer(&si)),
		uintptr(unsafe.Pointer(&pi)),
	)
	runtime.KeepAlive(cmdPtr)
	runtime.KeepAlive(dirPtr)
	runtime.KeepAlive(envBlock)
	if rCreate == 0 {
		_, _, _ = procClosePseudoConsole.Call(hpc)
		_ = syscall.CloseHandle(ptyInWrite)
		_ = syscall.CloseHandle(ptyOutRead)
		return nil, fmt.Errorf("CreateProcessW under ConPTY: %w", createErr)
	}

	p := &windowsConPTY{
		hpc:     hpc,
		inPipe:  os.NewFile(uintptr(ptyInWrite), "conpty-in"),
		outPipe: os.NewFile(uintptr(ptyOutRead), "conpty-out"),
		proc:    pi.Process,
		thread:  pi.Thread,
		pid:     int(pi.ProcessId),
		done:    make(chan struct{}),
	}
	// ConPTY keeps the output pipe open after the child exits until ClosePseudoConsole is called.
	// Watch the child process handle and release the pseudo-console on exit so Read observes EOF.
	go func() {
		_, err := syscall.WaitForSingleObject(p.proc, syscall.INFINITE)
		p.mu.Lock()
		p.waitErr = err
		hpcToClose := p.hpc
		p.hpc = 0
		p.mu.Unlock()
		if hpcToClose != 0 {
			_, _, _ = procClosePseudoConsole.Call(hpcToClose)
		}
		close(p.done)
	}()
	return p, nil
}

func (p *windowsConPTY) Read(b []byte) (int, error)  { return p.outPipe.Read(b) }
func (p *windowsConPTY) Write(b []byte) (int, error) { return p.inPipe.Write(b) }
func (p *windowsConPTY) PID() int                    { return p.pid }

func (p *windowsConPTY) Resize(cols, rows uint16) error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.closed || p.hpc == 0 {
		return errors.New("pty closed")
	}
	if cols == 0 {
		cols = 80
	}
	if rows == 0 {
		rows = 24
	}
	coord := uintptr(uint32(cols) | (uint32(rows) << 16))
	r1, _, _ := procResizePseudoConsole.Call(p.hpc, coord)
	if r1 != 0 {
		return fmt.Errorf("ResizePseudoConsole failed: HRESULT 0x%x", r1)
	}
	return nil
}

func (p *windowsConPTY) Wait() error {
	<-p.done
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.waitErr
}

func (p *windowsConPTY) Close() error {
	p.mu.Lock()
	if p.closed {
		p.mu.Unlock()
		return nil
	}
	p.closed = true
	hpc := p.hpc
	p.hpc = 0
	p.mu.Unlock()

	_ = syscall.TerminateProcess(p.proc, 1)
	if hpc != 0 {
		_, _, _ = procClosePseudoConsole.Call(hpc)
	}
	<-p.done
	_ = p.inPipe.Close()
	_ = p.outPipe.Close()
	_ = syscall.CloseHandle(p.thread)
	_ = syscall.CloseHandle(p.proc)
	return nil
}

func buildWindowsCmdLine(exe string, args []string) string {
	parts := make([]string, 0, 1+len(args))
	parts = append(parts, syscall.EscapeArg(exe))
	for _, a := range args {
		parts = append(parts, syscall.EscapeArg(a))
	}
	return strings.Join(parts, " ")
}

func buildWindowsEnvBlock(extra []string) []uint16 {
	merged := mergeEnv(os.Environ(), extra)
	var out []uint16
	for _, kv := range merged {
		if kv == "" {
			continue
		}
		out = append(out, utf16.Encode([]rune(kv))...)
		out = append(out, 0)
	}
	if len(out) == 0 {
		out = append(out, 0)
	}
	out = append(out, 0)
	return out
}

func mergeEnv(base, overrides []string) []string {
	idx := make(map[string]int, len(base))
	out := make([]string, 0, len(base)+len(overrides))
	for _, kv := range base {
		k, _, ok := strings.Cut(kv, "=")
		if !ok {
			continue
		}
		lk := strings.ToUpper(k)
		if pos, exists := idx[lk]; exists {
			out[pos] = kv
		} else {
			idx[lk] = len(out)
			out = append(out, kv)
		}
	}
	for _, kv := range overrides {
		k, _, ok := strings.Cut(kv, "=")
		if !ok {
			continue
		}
		lk := strings.ToUpper(k)
		if pos, exists := idx[lk]; exists {
			out[pos] = kv
		} else {
			idx[lk] = len(out)
			out = append(out, kv)
		}
	}
	return out
}
