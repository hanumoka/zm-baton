// Package ade implements the local embedded ADE workspace daemon (DEC-0249):
// loopback-only HTTP/WebSocket control server, owner-only session token, strict Origin checks,
// authoritative Git worktree & diff inspection, and cross-platform PTY/ConPTY terminal sessions.
//
// Invariant (DEC-0247, DEC-0249): all local shell, PTY, worktree and diff execution happens here
// on the user's PC — never inside the central JVM server container.
package ade

import (
	"crypto/rand"
	"crypto/subtle"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

// TokenFileName holds the running ADE's session token. Versions before the config folder lock wrote
// "ade-token"; this name is new so that an older ADE still running keeps its file (zm-docs DEC-0281).
const TokenFileName = "ade-session-token"

// EnsureSessionToken generates a fresh 32-byte random hex session token and writes it atomically
// to <dir>/ade-session-token with owner-only permissions (0600 on Unix, current-user ACL on Windows).
// Call it only while holding LockConfigDir: the folder has one token file for one ADE.
func EnsureSessionToken(dir string) (token string, tokenPath string, err error) {
	if strings.TrimSpace(dir) == "" {
		return "", "", errors.New("ade config dir is required")
	}
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return "", "", fmt.Errorf("create ade config dir: %w", err)
	}
	buf := make([]byte, 32)
	if _, err := rand.Read(buf); err != nil {
		return "", "", fmt.Errorf("generate ade token: %w", err)
	}
	token = hex.EncodeToString(buf)
	tokenPath = filepath.Join(dir, TokenFileName)
	if err := writeOwnerOnlyFile(tokenPath, []byte(token+"\n")); err != nil {
		return "", "", fmt.Errorf("write ade token: %w", err)
	}
	return token, tokenPath, nil
}

// ConstantTimeTokenMatch compares a presented token against the active session token.
func ConstantTimeTokenMatch(expected, candidate string) bool {
	if expected == "" || candidate == "" {
		return false
	}
	return subtle.ConstantTimeCompare([]byte(expected), []byte(candidate)) == 1
}
