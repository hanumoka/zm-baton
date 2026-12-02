package ade

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/hanumoka/zm-baton/apps/agent/internal/session"
)

type splitChunkPTY struct {
	chunks [][]byte
	idx    int
	closed chan struct{}
}

func (p *splitChunkPTY) Read(b []byte) (int, error) {
	if p.idx >= len(p.chunks) {
		<-p.closed
		return 0, io.EOF
	}
	n := copy(b, p.chunks[p.idx])
	p.idx++
	return n, nil
}
func (p *splitChunkPTY) Write(b []byte) (int, error)    { return len(b), nil }
func (p *splitChunkPTY) Resize(cols, rows uint16) error { return nil }
func (p *splitChunkPTY) Wait() error {
	<-p.closed
	return nil
}
func (p *splitChunkPTY) Close() error {
	select {
	case <-p.closed:
	default:
		close(p.closed)
	}
	return nil
}
func (p *splitChunkPTY) PID() int { return 4242 }

// Verifies Opus Round 1 B-2 (binary WS frames for split UTF-8), B-3 (15173 origin) and H-c (.GIT case-insensitive block).
func TestMultibyteBinaryWebSocketFramesOrigin15173AndCaseInsensitiveGitBlock(t *testing.T) {
	repo, _ := initTempGitRepo(t)
	token := "ade-round2-test-token"

	// Prepare a 3-byte UTF-8 Korean string deliberately split mid-character across PTY read chunks.
	fullUTF8 := []byte("한글터미널출력")
	fakePTY := &splitChunkPTY{
		chunks: [][]byte{fullUTF8[:2], fullUTF8[2:5], fullUTF8[5:]},
		closed: make(chan struct{}),
	}
	tm := NewTerminalManager(nil)
	tm.startPTY = func(spec PTYSpec) (PTY, error) { return fakePTY, nil }

	srv, err := NewLocalServer(ServerConfig{
		Token:       token,
		ReposLoader: func() ([]session.LocalRepo, error) { return []session.LocalRepo{repo}, nil },
		Terminals:   tm,
	})
	if err != nil {
		t.Fatalf("NewLocalServer: %v", err)
	}
	ts := httptest.NewServer(srv.Handler())
	defer ts.Close()
	defer tm.CloseAll()

	// B-3: DefaultAllowedOrigins must allow Vite dev port 15173 and reject 5173.
	reqAllowed, _ := http.NewRequest(http.MethodGet, ts.URL+"/api/ade/health", nil)
	reqAllowed.Header.Set("Origin", "http://127.0.0.1:15173")
	reqAllowed.Header.Set("Authorization", "Bearer "+token)
	respAllowed, err := http.DefaultClient.Do(reqAllowed)
	if err != nil {
		t.Fatalf("health 15173: %v", err)
	}
	respAllowed.Body.Close()
	if respAllowed.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 for Origin http://127.0.0.1:15173, got %d", respAllowed.StatusCode)
	}

	reqDenied, _ := http.NewRequest(http.MethodGet, ts.URL+"/api/ade/health", nil)
	reqDenied.Header.Set("Origin", "http://127.0.0.1:5173")
	reqDenied.Header.Set("Authorization", "Bearer "+token)
	respDenied, err := http.DefaultClient.Do(reqDenied)
	if err != nil {
		t.Fatalf("health 5173: %v", err)
	}
	respDenied.Body.Close()
	if respDenied.StatusCode != http.StatusForbidden {
		t.Fatalf("expected 403 for unconfigured Origin 5173, got %d", respDenied.StatusCode)
	}

	// H-c: .GIT/config must be blocked case-insensitively.
	if _, err := StatusAndDiff(context.Background(), repo, repo.Root, ".GIT/config"); err == nil {
		t.Fatalf("expected case-insensitive .GIT/config diff request to be rejected")
	}

	// B-2: Spawn tab producing split UTF-8 chunks and confirm WebSocket emits Binary opcode frames (0x02).
	body, _ := json.Marshal(map[string]any{
		"repo_key":      repo.Key,
		"worktree_path": repo.Root,
		"preset":        "shell",
	})
	reqSpawn, _ := http.NewRequest(http.MethodPost, ts.URL+"/api/ade/terminals", bytes.NewReader(body))
	reqSpawn.Header.Set("Origin", "http://127.0.0.1:15173")
	reqSpawn.Header.Set("Authorization", "Bearer "+token)
	reqSpawn.Header.Set("Content-Type", "application/json")
	respSpawn, err := http.DefaultClient.Do(reqSpawn)
	if err != nil {
		t.Fatalf("spawn terminal: %v", err)
	}
	var tab TerminalSummary
	_ = json.NewDecoder(respSpawn.Body).Decode(&tab)
	respSpawn.Body.Close()
	if respSpawn.StatusCode != http.StatusCreated {
		t.Fatalf("expected 201 spawning tab, got %d", respSpawn.StatusCode)
	}

	addr := strings.TrimPrefix(ts.URL, "http://")
	conn, br := dialTestWebSocket(t, addr, "/ws/ade/terminals/"+tab.ID, "http://127.0.0.1:15173", wsSubprotocolPrefix+token)
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(3 * time.Second))

	var collected []byte
	for len(collected) < len(fullUTF8) {
		var hdr [2]byte
		if _, err := io.ReadFull(br, hdr[:]); err != nil {
			t.Fatalf("read ws frame header: %v", err)
		}
		op := hdr[0] & 0x0F
		if op != wsOpcodeBinary {
			t.Fatalf("expected wsOpcodeBinary (2) for terminal output frame, got opcode %d", op)
		}
		n := int(hdr[1] & 0x7F)
		payload := make([]byte, n)
		if _, err := io.ReadFull(br, payload); err != nil {
			t.Fatalf("read ws frame payload: %v", err)
		}
		collected = append(collected, payload...)
	}
	if !bytes.Equal(collected, fullUTF8) {
		t.Fatalf("expected reassembled multibyte UTF-8 %q, got %q", string(fullUTF8), string(collected))
	}
	_ = fakePTY.Close()
}
