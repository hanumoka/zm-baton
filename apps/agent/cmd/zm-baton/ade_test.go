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
	firstAddr := freeAddr(t)
	first, done, token := serveUntilClosed(t, dir, firstAddr, origin)
	err := adeCmd([]string{"serve", "--addr", freeAddr(t), "--allowed-origins", origin}, strings.NewReader(""), io.Discard, io.Discard)
	if err == nil || !strings.Contains(err.Error(), "another ADE of this config folder") || !strings.Contains(err.Error(), "running at "+firstAddr) {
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

// Two ADEs of one config folder starting at the same moment on two ports: one runs, the other stops
// before it writes anything, and the token file is the running one's.
func TestAdeServeTwoStartsOfOneFolderAtOnce(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("ZM_BATON_HOME", dir)
	const origin = "http://127.0.0.1:18091"
	addrs := []string{freeAddr(t), freeAddr(t)}
	type started struct {
		w    *io.PipeWriter
		done chan error
	}
	runs := make([]started, 2)
	for i, addr := range addrs {
		r, w := io.Pipe()
		runs[i] = started{w, make(chan error, 1)}
		go func(addr string, r io.Reader, done chan error) {
			done <- adeCmd([]string{"serve", "--addr", addr, "--allowed-origins", origin, "--until-stdin-closes"}, r, io.Discard, io.Discard)
		}(addr, r, runs[i].done)
	}
	var refused error
	loser := -1
	select {
	case refused = <-runs[0].done:
		loser = 0
	case refused = <-runs[1].done:
		loser = 1
	case <-time.After(10 * time.Second):
		t.Fatal("neither start was refused")
	}
	if refused == nil || !strings.Contains(refused.Error(), "another ADE of this config folder") {
		t.Fatalf("refused start: %v", refused)
	}
	winner := 1 - loser
	tok, err := os.ReadFile(filepath.Join(dir, ade.TokenFileName))
	for i := 0; i < 100 && len(tok) == 0; i++ {
		time.Sleep(50 * time.Millisecond)
		tok, err = os.ReadFile(filepath.Join(dir, ade.TokenFileName))
	}
	if err != nil {
		t.Fatal(err)
	}
	req, _ := http.NewRequest(http.MethodGet, "http://"+addrs[winner]+"/api/ade/health", nil)
	req.Header.Set("Origin", origin)
	req.Header.Set("Authorization", "Bearer "+strings.TrimSpace(string(tok)))
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	res.Body.Close()
	if res.StatusCode != http.StatusOK {
		t.Fatalf("the token file does not open the running ADE: %d", res.StatusCode)
	}
	runs[winner].w.Close()
	if err := <-runs[winner].done; err != nil {
		t.Fatal(err)
	}
}

// Two config folders run their ADEs side by side.
func TestAdeServeTwoFoldersSideBySide(t *testing.T) {
	const origin = "http://127.0.0.1:18091"
	a, b := t.TempDir(), t.TempDir()
	t.Setenv("ZM_BATON_HOME", a)
	first, doneA, _ := serveUntilClosed(t, a, freeAddr(t), origin)
	t.Setenv("ZM_BATON_HOME", b)
	second, doneB, _ := serveUntilClosed(t, b, freeAddr(t), origin)
	first.Close()
	second.Close()
	if err := <-doneA; err != nil {
		t.Fatal(err)
	}
	if err := <-doneB; err != nil {
		t.Fatal(err)
	}
}

// The token file of versions before the folder lock is left as it is: an older ADE may still use it.
func TestAdeServeLeavesTheOlderTokenFile(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("ZM_BATON_HOME", dir)
	older := filepath.Join(dir, "ade-token")
	if err := os.WriteFile(older, []byte("older\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	w, done, token := serveUntilClosed(t, dir, freeAddr(t), "http://127.0.0.1:18091")
	if got, _ := os.ReadFile(older); string(got) != "older\n" {
		t.Fatalf("the older token file was changed: %q", got)
	}
	if token == "older" {
		t.Fatal("the new ADE took the older token")
	}
	w.Close()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}
