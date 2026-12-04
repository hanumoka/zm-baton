package ade

import (
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"
)

// AddrFileName records where the ADE of a config folder listens. The folder has one token file, so it
// can serve one ADE at a time: a second one would replace the token the first still checks.
const AddrFileName = "ade-addr"

// ClaimConfigDir is called after addr is bound and before the token file is written. It refuses when
// another ADE of dir still answers at the address it recorded (on another port; one on addr itself
// would have kept this one from binding), and otherwise records addr. An ADE older than this file is
// not seen.
func ClaimConfigDir(dir, addr string) error {
	path := filepath.Join(dir, AddrFileName)
	if b, err := os.ReadFile(path); err == nil {
		prev := strings.TrimSpace(string(b))
		if prev != "" && prev != addr && ValidateLoopbackAddr(prev) == nil && answersAt(prev) {
			return fmt.Errorf("another ADE of this config folder (%s) is running at %s; stop it first, or its token file would be replaced", dir, prev)
		}
	}
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return fmt.Errorf("create ade config dir: %w", err)
	}
	return writeOwnerOnlyFile(path, []byte(addr+"\n"))
}

// answersAt reports whether an ADE answers at addr: asked without an Origin, it refuses with its own
// JSON error (serveWithSecurity). No token is sent.
func answersAt(addr string) bool {
	client := &http.Client{Timeout: time.Second}
	res, err := client.Get("http://" + addr + "/api/ade/health")
	if err != nil {
		return false
	}
	defer res.Body.Close()
	if res.StatusCode != http.StatusForbidden {
		return false
	}
	var body struct {
		Error string `json:"error"`
	}
	if json.NewDecoder(io.LimitReader(res.Body, 4096)).Decode(&body) != nil {
		return false
	}
	return strings.Contains(body.Error, "DEC-0249")
}
