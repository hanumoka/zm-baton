//go:build windows

package ade

import (
	"fmt"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
)

// writeOwnerOnlyFile creates an empty temp file, locks its NTFS ACL to the current user SID
// BEFORE writing the token bytes, and renames it into place (DEC-0249: zero inherited-ACL window).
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
	if err := tmp.Close(); err != nil {
		return err
	}
	if err := restrictWindowsACL(tmpName); err != nil {
		return err
	}
	f, err := os.OpenFile(tmpName, os.O_WRONLY|os.O_TRUNC, 0o600)
	if err != nil {
		return err
	}
	if _, err := f.Write(data); err != nil {
		_ = f.Close()
		return err
	}
	if err := f.Sync(); err != nil {
		_ = f.Close()
		return err
	}
	if err := f.Close(); err != nil {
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
	icaclsExe := "icacls.exe"
	if sysRoot := os.Getenv("SystemRoot"); sysRoot != "" {
		icaclsExe = filepath.Join(sysRoot, "System32", "icacls.exe")
	}
	// /inheritance:r removes inherited ACEs; /grant:r grants full control to current user SID only.
	grant := "*" + u.Uid + ":(F)"
	cmd := exec.Command(icaclsExe, path, "/inheritance:r", "/grant:r", grant)
	if out, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("restrict windows ACL on token file: %w (%s)", err, string(out))
	}
	return nil
}
