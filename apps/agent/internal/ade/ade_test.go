package ade

import (
	"bufio"
	"bytes"
	"context"
	"crypto/rand"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/hanumoka/zm-baton/apps/agent/internal/session"
)

func TestValidateLoopbackAndWildcardOrigin(t *testing.T) {
	if err := ValidateLoopbackAddr("127.0.0.1:18082"); err != nil {
		t.Fatalf("expected 127.0.0.1 to pass, got %v", err)
	}
	for _, bad := range []string{"0.0.0.0:18082", "[::]:18082", "192.168.1.5:18082", "localhost:18082"} {
		if err := ValidateLoopbackAddr(bad); err == nil {
			t.Fatalf("expected %q to be refused", bad)
		}
	}
	if _, err := NewLocalServer(ServerConfig{Token: "tok", AllowedOrigins: []string{"*"}}); err == nil {
		t.Fatalf("wildcard Origin must be rejected")
	}
}

func TestEnsureSessionTokenPermissions(t *testing.T) {
	dir := t.TempDir()
	tok, path, err := EnsureSessionToken(dir)
	if err != nil {
		t.Fatalf("EnsureSessionToken: %v", err)
	}
	if len(tok) != 64 {
		t.Fatalf("expected 64-char hex token, got %d", len(tok))
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read token file: %v", err)
	}
	if strings.TrimSpace(string(raw)) != tok {
		t.Fatalf("token file content mismatch")
	}
	if runtime.GOOS != "windows" {
		st, err := os.Stat(path)
		if err != nil {
			t.Fatalf("stat token file: %v", err)
		}
		if st.Mode().Perm() != 0o600 {
			t.Fatalf("expected 0600 permissions, got %o", st.Mode().Perm())
		}
	}
}

func TestSecurityOriginTokenAndPathConfinement(t *testing.T) {
	repo, wtBase := initTempGitRepo(t)
	tok := "synthetic-ade-token-0123456789abcdef"
	srv, err := NewLocalServer(ServerConfig{
		Token:          tok,
		AllowedOrigins: []string{"http://127.0.0.1:18081"},
		ReposLoader:    func() ([]session.LocalRepo, error) { return []session.LocalRepo{repo}, nil },
	})
	if err != nil {
		t.Fatalf("NewLocalServer: %v", err)
	}
	ts := httptest.NewServer(srv.Handler())
	defer ts.Close()

	// 1. Missing Origin -> 403 CSWSH guard.
	req, _ := http.NewRequest("GET", ts.URL+"/api/ade/health", nil)
	req.Header.Set("Authorization", "Bearer "+tok)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusForbidden {
		t.Fatalf("missing Origin: want 403, got %d", resp.StatusCode)
	}

	// 2. Evil Origin -> 403 CSWSH guard.
	req, _ = http.NewRequest("GET", ts.URL+"/api/ade/health", nil)
	req.Header.Set("Origin", "https://evil.example")
	req.Header.Set("Authorization", "Bearer "+tok)
	resp, _ = http.DefaultClient.Do(req)
	resp.Body.Close()
	if resp.StatusCode != http.StatusForbidden {
		t.Fatalf("evil Origin: want 403, got %d", resp.StatusCode)
	}

	// 3. Allowed Origin + missing/wrong token -> 401.
	req, _ = http.NewRequest("GET", ts.URL+"/api/ade/health", nil)
	req.Header.Set("Origin", "http://127.0.0.1:18081")
	req.Header.Set("Authorization", "Bearer wrong-token")
	resp, _ = http.DefaultClient.Do(req)
	resp.Body.Close()
	if resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("wrong token: want 401, got %d", resp.StatusCode)
	}

	// 4. Allowed Origin + valid token -> 200.
	req, _ = http.NewRequest("GET", ts.URL+"/api/ade/health", nil)
	req.Header.Set("Origin", "http://127.0.0.1:18081")
	req.Header.Set("Authorization", "Bearer "+tok)
	resp, _ = http.DefaultClient.Do(req)
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("valid auth: want 200, got %d", resp.StatusCode)
	}

	// 5. Path traversal escape outside registered repo -> rejected.
	outside := filepath.Dir(wtBase)
	if _, err := ConfinePath(filepath.Join(repo.Root, "..", "escape"), repo.Root); err == nil {
		t.Fatalf("expected ConfinePath to reject parent escape")
	}
	if _, err := StatusAndDiff(context.Background(), repo, outside, ""); err == nil {
		t.Fatalf("expected StatusAndDiff to reject unregistered outside directory")
	}
	if _, err := StatusAndDiff(context.Background(), repo, repo.Root, "../escape.txt"); err == nil {
		t.Fatalf("expected StatusAndDiff to reject .. file traversal")
	}
	if _, err := StatusAndDiff(context.Background(), repo, repo.Root, ".git/config"); err == nil {
		t.Fatalf("expected StatusAndDiff to reject .git/config")
	}
}

func TestWorktreeLifecycleExternalReflectionAndDiff(t *testing.T) {
	ctx := context.Background()
	repo, wtBase := initTempGitRepo(t)

	// Create worktree via ADE API helper.
	created, err := CreateWorktree(ctx, repo, "feat/ade-demo", "HEAD")
	if err != nil {
		t.Fatalf("CreateWorktree: %v", err)
	}
	if created.Branch != "feat/ade-demo" || created.IsMain {
		t.Fatalf("unexpected created worktree: %+v", created)
	}

	// Modify tracked file and add untracked file inside new worktree.
	if err := os.WriteFile(filepath.Join(created.Path, "README.md"), []byte("hello\nchanged line\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(created.Path, "new_note.txt"), []byte("untracked content\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	diffRes, err := StatusAndDiff(ctx, repo, created.Path, "README.md")
	if err != nil {
		t.Fatalf("StatusAndDiff tracked: %v", err)
	}
	if len(diffRes.Files) != 2 {
		t.Fatalf("expected 2 changed files, got %+v", diffRes.Files)
	}
	if !strings.Contains(diffRes.Diff, "+changed line") {
		t.Fatalf("expected unified diff to contain +changed line, got %q", diffRes.Diff)
	}
	untrackedRes, err := StatusAndDiff(ctx, repo, created.Path, "new_note.txt")
	if err != nil {
		t.Fatalf("StatusAndDiff untracked: %v", err)
	}
	if !strings.Contains(untrackedRes.Diff, "+untracked content") {
		t.Fatalf("expected untracked preview, got %q", untrackedRes.Diff)
	}

	// A/B Rule 2: external terminal creates a worktree directly with `git worktree add`; ListWorktrees sees it immediately.
	extDir := filepath.Join(wtBase, "external-wt")
	runGitMust(t, repo.Root, "worktree", "add", "-b", "feat/external-term", extDir, "HEAD")
	live, err := ListWorktrees(ctx, repo)
	if err != nil {
		t.Fatalf("ListWorktrees: %v", err)
	}
	foundExt := false
	for _, wt := range live {
		if wt.Branch == "feat/external-term" {
			foundExt = true
		}
	}
	if !foundExt {
		t.Fatalf("expected external worktree feat/external-term to appear immediately, got %+v", live)
	}

	// Main checkout cannot be removed.
	if err := RemoveWorktree(ctx, repo, repo.Root, true); err == nil {
		t.Fatalf("expected RemoveWorktree to refuse removing main checkout")
	}
	// Created worktree can be removed cleanly with force (since it has dirty test edits).
	if err := RemoveWorktree(ctx, repo, created.Path, true); err != nil {
		t.Fatalf("RemoveWorktree created: %v", err)
	}
}

func TestPTYWebSocketStreamingAndRelaySync(t *testing.T) {
	repo, _ := initTempGitRepo(t)
	tok := "synthetic-ws-token-9876543210abcdef"

	var syncMu sync.Mutex
	var syncedSessions []string
	tm := NewTerminalManager(func(_ context.Context, adeSessionID, _ string) {
		syncMu.Lock()
		syncedSessions = append(syncedSessions, adeSessionID)
		syncMu.Unlock()
	})
	defer tm.CloseAll()

	srv, err := NewLocalServer(ServerConfig{
		Token:          tok,
		AllowedOrigins: []string{"http://127.0.0.1:18081"},
		ReposLoader:    func() ([]session.LocalRepo, error) { return []session.LocalRepo{repo}, nil },
		Terminals:      tm,
	})
	if err != nil {
		t.Fatal(err)
	}
	ts := httptest.NewServer(srv.Handler())
	defer ts.Close()

	// Spawn a real shell PTY tab in repo.Root.
	spawnBody := fmt.Sprintf(`{"repo_key":%q,"worktree_path":%q,"preset":"shell","cols":100,"rows":24}`, repo.Key, repo.Root)
	req, _ := http.NewRequest("POST", ts.URL+"/api/ade/terminals", strings.NewReader(spawnBody))
	req.Header.Set("Origin", "http://127.0.0.1:18081")
	req.Header.Set("Authorization", "Bearer "+tok)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusCreated {
		t.Fatalf("spawn terminal: want 201, got %d", resp.StatusCode)
	}
	var tab TerminalSummary
	if err := json.NewDecoder(resp.Body).Decode(&tab); err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(tab.AdeSessionID, "ade_") {
		t.Fatalf("expected ade_ session id, got %q", tab.AdeSessionID)
	}

	// Open WebSocket with valid Origin + Sec-WebSocket-Protocol subprotocol token.
	conn, br := dialTestWebSocket(t, ts.Listener.Addr().String(), "/ws/ade/terminals/"+tab.ID, "http://127.0.0.1:18081", wsSubprotocolPrefix+tok)
	defer conn.Close()

	// Ask shell to print the injected ZM_BATON_ADE_SESSION_ID (A/B Rule 1 + real PTY I/O + Rule 3 relay sync).
	var cmdText string
	if runtime.GOOS == "windows" {
		cmdText = "echo SID=%ZM_BATON_ADE_SESSION_ID%\r\n"
	} else {
		cmdText = "echo SID=$ZM_BATON_ADE_SESSION_ID\n"
	}
	writeMaskedWSFrame(t, conn, []byte(cmdText))

	// Read frames until we see our injected ADE session ID echoed back from the PTY.
	wantMarker := "SID=" + tab.AdeSessionID
	deadline := time.Now().Add(8 * time.Second)
	var collected strings.Builder
	for time.Now().Before(deadline) {
		_ = conn.SetReadDeadline(time.Now().Add(2 * time.Second))
		frame, err := readUnmaskedWSFrame(br)
		if err != nil {
			break
		}
		collected.Write(frame)
		if strings.Contains(collected.String(), wantMarker) {
			break
		}
	}
	if !strings.Contains(collected.String(), wantMarker) {
		t.Fatalf("expected PTY output to contain %q, got %q", wantMarker, collected.String())
	}

	// Verify A/B Rule 3 relay sync callback fired when newline input was written to the terminal.
	syncMu.Lock()
	gotSynced := append([]string(nil), syncedSessions...)
	syncMu.Unlock()
	if len(gotSynced) == 0 || gotSynced[0] != tab.AdeSessionID {
		t.Fatalf("expected relay sync callback for %q, got %v", tab.AdeSessionID, gotSynced)
	}

	// Resize & close cleanly.
	if err := tm.Resize(tab.ID, 120, 36); err != nil {
		t.Fatalf("Resize: %v", err)
	}
	if err := tm.Close(tab.ID); err != nil {
		t.Fatalf("Close: %v", err)
	}
}

func initTempGitRepo(t *testing.T) (session.LocalRepo, string) {
	t.Helper()
	base := t.TempDir()
	root := filepath.Join(base, "demo-repo")
	wtBase := filepath.Join(base, "worktrees")
	if err := os.MkdirAll(root, 0o755); err != nil {
		t.Fatal(err)
	}
	runGitMust(t, root, "init")
	runGitMust(t, root, "config", "user.email", "test@example.com")
	runGitMust(t, root, "config", "user.name", "Test User")
	if err := os.WriteFile(filepath.Join(root, "README.md"), []byte("hello\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	runGitMust(t, root, "add", "README.md")
	runGitMust(t, root, "commit", "-m", "init")
	return session.LocalRepo{
		Key:       "git:demo-repo",
		Name:      "demo-repo",
		Root:      root,
		Worktrees: wtBase,
	}, wtBase
}

func runGitMust(t *testing.T, dir string, args ...string) {
	t.Helper()
	cmd := exec.Command("git", args...)
	cmd.Dir = dir
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("git %v failed: %v\n%s", args, err, string(out))
	}
}

func dialTestWebSocket(t *testing.T, addr, path, origin, subproto string) (net.Conn, *bufio.Reader) {
	t.Helper()
	conn, err := net.DialTimeout("tcp", addr, 3*time.Second)
	if err != nil {
		t.Fatalf("dial ws: %v", err)
	}
	var keyBytes [16]byte
	_, _ = rand.Read(keyBytes[:])
	key := base64.StdEncoding.EncodeToString(keyBytes[:])
	req := fmt.Sprintf("GET %s HTTP/1.1\r\nHost: %s\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: %s\r\nSec-WebSocket-Version: 13\r\nOrigin: %s\r\nSec-WebSocket-Protocol: %s\r\n\r\n",
		path, addr, key, origin, subproto)
	if _, err := conn.Write([]byte(req)); err != nil {
		t.Fatalf("write ws handshake: %v", err)
	}
	br := bufio.NewReader(conn)
	statusLine, err := br.ReadString('\n')
	if err != nil || !strings.Contains(statusLine, "101") {
		t.Fatalf("expected 101 Switching Protocols, got %q (err=%v)", statusLine, err)
	}
	for {
		line, err := br.ReadString('\n')
		if err != nil {
			t.Fatalf("read ws headers: %v", err)
		}
		if line == "\r\n" {
			break
		}
	}
	return conn, br
}

func writeMaskedWSFrame(t *testing.T, conn net.Conn, payload []byte) {
	t.Helper()
	var buf bytes.Buffer
	buf.WriteByte(0x80 | wsOpcodeText)
	n := len(payload)
	if n < 126 {
		buf.WriteByte(0x80 | byte(n))
	} else {
		buf.WriteByte(0x80 | 126)
		var ext [2]byte
		binary.BigEndian.PutUint16(ext[:], uint16(n))
		buf.Write(ext[:])
	}
	mask := [4]byte{0x12, 0x34, 0x56, 0x78}
	buf.Write(mask[:])
	masked := make([]byte, n)
	for i := range payload {
		masked[i] = payload[i] ^ mask[i%4]
	}
	buf.Write(masked)
	if _, err := conn.Write(buf.Bytes()); err != nil {
		t.Fatalf("write ws frame: %v", err)
	}
}

func readUnmaskedWSFrame(br *bufio.Reader) ([]byte, error) {
	var hdr [2]byte
	if _, err := br.Read(hdr[:1]); err != nil {
		return nil, err
	}
	if _, err := br.Read(hdr[1:2]); err != nil {
		return nil, err
	}
	length := int(hdr[1] & 0x7F)
	if length == 126 {
		var ext [2]byte
		if _, err := br.Read(ext[:1]); err != nil {
			return nil, err
		}
		if _, err := br.Read(ext[1:2]); err != nil {
			return nil, err
		}
		length = int(binary.BigEndian.Uint16(ext[:]))
	}
	data := make([]byte, length)
	read := 0
	for read < length {
		n, err := br.Read(data[read:])
		if err != nil {
			return nil, err
		}
		read += n
	}
	return data, nil
}
