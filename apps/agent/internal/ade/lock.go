package ade

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

// LockFileName is held by the running ADE of a config folder for as long as it runs. The folder has
// one token file, so it serves one ADE at a time. The operating system drops the hold when the process
// ends, however it ends, so a lock is never left behind.
const LockFileName = "ade.lock"

// errLocked is what lockFile returns when another process holds the lock.
var errLocked = errors.New("locked")

// BusyError means another ADE of the same config folder is running.
type BusyError struct{ Dir, Addr string }

func (e *BusyError) Error() string {
	at := e.Addr
	if at == "" {
		at = "an address it did not record"
	}
	return fmt.Sprintf("another ADE of this config folder (%s) is running at %s; stop it first, or its token file would be replaced", e.Dir, at)
}

// LockConfigDir takes dir's lock for an ADE listening at addr and records addr in it. It fails with a
// *BusyError, before anything else in dir is touched, while another ADE of dir runs on any port. The
// returned release ends the hold; so does the process ending.
func LockConfigDir(dir, addr string) (release func(), err error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, fmt.Errorf("create ade config dir: %w", err)
	}
	path := filepath.Join(dir, LockFileName)
	f, err := lockFile(path)
	if errors.Is(err, errLocked) {
		held, _ := os.ReadFile(path)
		return nil, &BusyError{Dir: dir, Addr: strings.TrimSpace(string(held))}
	}
	if err != nil {
		return nil, fmt.Errorf("lock ade config dir: %w", err)
	}
	// The address only names the holder in a second start's error; that error says so when it is missing.
	if err := f.Truncate(0); err == nil {
		_, _ = f.WriteAt([]byte(addr+"\n"), 0)
	}
	return func() { _ = f.Close() }, nil
}
