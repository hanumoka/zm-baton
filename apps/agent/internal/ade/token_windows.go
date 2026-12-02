//go:build windows

package ade

import (
	"fmt"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
)

// writeOwnerOnlyFile writes the ADE session token and restricts NTFS ACLs to the current user
// (DEC-0249: owner-only token file on Windows).
func writeOwnerOnlyFile(path string, data []byte) error {
	dir := filepath.Dir(path)
	tmp, err := os.CreateTemp(dir, ".ade-token-*")
	if err != nil {
		return err
	}
	tmpName := tmp.Name()
	cleanup := true
	defer func() {
		if cleanup {
			_ = os.Remove(tmpName)
		}
	}()
	if _, err := tmp.Write(data); err != nil {
		_ = tmp.Close()
		return err
	}
	if err := tmp.Sync(); err != nil {
		_ = tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	if err := restrictWindowsACL(tmpName); err != nil {
		return err
	}
	_ = os.Remove(path)
	if err := os.Rename(tmpName, path); err != nil {
		return err
	}
	cleanup = false
	return restrictWindowsACL(path)
}

func restrictWindowsACL(path string) error {
	u, err := user.Current()
	if err != nil {
		return fmt.Errorf("resolve current windows user: %w", err)
	}
	// /inheritance:r removes inherited ACEs; /grant:r grants full control to current user SID only.
	grant := "*" + u.Uid + ":(F)"
	cmd := exec.Command("icacls", path, "/inheritance:r", "/grant:r", grant)
	if out, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("restrict windows ACL on token file: %w (%s)", err, string(out))
	}
	return nil
}
