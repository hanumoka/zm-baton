package main

import (
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/hanumoka/zm-baton/apps/agent/internal/ade"
)

// A second `ade serve` on a port another one holds fails before it writes the token file, so the token
// of the running one stays valid (zm-docs DEC-0281: two starters at once).
func TestAdeServeOnATakenPortLeavesTheTokenFile(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("ZM_BATON_HOME", dir)
	tokenPath := filepath.Join(dir, ade.TokenFileName)
	if err := os.WriteFile(tokenPath, []byte("running\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	if err := adeCmd([]string{"serve", "--addr", ln.Addr().String()}, strings.NewReader(""), io.Discard, io.Discard); err == nil {
		t.Fatal("ade serve on a taken port did not fail")
	}
	if got, _ := os.ReadFile(tokenPath); string(got) != "running\n" {
		t.Fatalf("token file was replaced: %q", got)
	}
}

// With --until-stdin-closes the ADE stops when its stdin ends (the desktop app's pipe closing).
func TestAdeServeUntilStdinClosesStops(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("ZM_BATON_HOME", dir)
	probe, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	addr := probe.Addr().String()
	probe.Close()
	const origin = "http://127.0.0.1:18091"
	r, w := io.Pipe()
	done := make(chan error, 1)
	go func() {
		done <- adeCmd([]string{"serve", "--addr", addr, "--allowed-origins", origin, "--until-stdin-closes"}, r, io.Discard, io.Discard)
	}()
	up := time.Now().Add(10 * time.Second)
	for {
		if tok, _ := os.ReadFile(filepath.Join(dir, ade.TokenFileName)); len(tok) > 0 {
			req, _ := http.NewRequest(http.MethodGet, "http://"+addr+"/api/ade/health", nil)
			req.Header.Set("Origin", origin)
			req.Header.Set("Authorization", "Bearer "+strings.TrimSpace(string(tok)))
			if res, err := http.DefaultClient.Do(req); err == nil {
				res.Body.Close()
				if res.StatusCode == http.StatusOK {
					break
				}
			}
		}
		select {
		case err := <-done:
			t.Fatalf("ade serve ended before it answered: %v", err)
		default:
		}
		if time.Now().After(up) {
			t.Fatal("ade serve did not answer")
		}
		time.Sleep(50 * time.Millisecond)
	}
	w.Close()
	select {
	case err := <-done:
		if err != nil {
			t.Fatalf("ade serve: %v", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("ade serve kept running after its stdin closed")
	}
}

// freeAddr is a 127.0.0.1 port nothing listens on right now.
func freeAddr(t *testing.T) string {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	return ln.Addr().String()
}

// serveUntilClosed starts `ade serve --until-stdin-closes` and waits until it answers with the token
// in dir; closing the returned writer stops it.
func serveUntilClosed(t *testing.T, dir, addr, origin string) (io.Closer, <-chan error, string) {
	t.Helper()
	r, w := io.Pipe()
	done := make(chan error, 1)
	go func() {
		done <- adeCmd([]string{"serve", "--addr", addr, "--allowed-origins", origin, "--until-stdin-closes"}, r, io.Discard, io.Discard)
	}()
	up := time.Now().Add(10 * time.Second)
	for {
		if tok, _ := os.ReadFile(filepath.Join(dir, ade.TokenFileName)); len(tok) > 0 {
			req, _ := http.NewRequest(http.MethodGet, "http://"+addr+"/api/ade/health", nil)
			req.Header.Set("Origin", origin)
			req.Header.Set("Authorization", "Bearer "+strings.TrimSpace(string(tok)))
			if res, err := http.DefaultClient.Do(req); err == nil {
				res.Body.Close()
				if res.StatusCode == http.StatusOK {
					return w, done, strings.TrimSpace(string(tok))
				}
			}
		}
		select {
		case err := <-done:
			t.Fatalf("ade serve ended before it answered: %v", err)
		default:
		}
		if time.Now().After(up) {
			t.Fatal("ade serve did not answer")
		}
		time.Sleep(50 * time.Millisecond)
	}
}

// One ADE per config folder: a second on another port is refused and the first keeps its token file.
func TestAdeServeRefusesASecondADEOfTheSameFolder(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("ZM_BATON_HOME", dir)
	const origin = "http://127.0.0.1:18091"
	first, done, token := serveUntilClosed(t, dir, freeAddr(t), origin)
	err := adeCmd([]string{"serve", "--addr", freeAddr(t), "--allowed-origins", origin}, strings.NewReader(""), io.Discard, io.Discard)
	if err == nil || !strings.Contains(err.Error(), "another ADE of this config folder") {
		t.Fatalf("second ADE of the same folder: %v", err)
	}
	if got, _ := os.ReadFile(filepath.Join(dir, ade.TokenFileName)); strings.TrimSpace(string(got)) != token {
		t.Fatal("the first ADE's token file was replaced")
	}
	first.Close()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	// Once the first has stopped, another port may be used.
	second, done2, _ := serveUntilClosed(t, dir, freeAddr(t), origin)
	second.Close()
	if err := <-done2; err != nil {
		t.Fatal(err)
	}
}
