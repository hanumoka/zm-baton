package ade

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"strings"
	"sync"
	"time"
)

// EnvAdeSessionID is injected into every terminal spawned by the embedded ADE (DEC-0249 A/B Rule 1).
// Global Go hooks read this variable to unify `agent_sessions` reporting and prevent duplicate events.
const EnvAdeSessionID = "ZM_BATON_ADE_SESSION_ID"

const maxTerminalRingBytes = 64 << 10

// RelaySyncFunc notifies the session relay layer when the user types an interactive answer directly
// inside an embedded ADE terminal (DEC-0249 A/B Rule 3: closes waiting `#inbox` relay items promptly).
type RelaySyncFunc func(ctx context.Context, adeSessionID string, input string)

// TerminalSummary describes one live or exited ADE terminal tab.
type TerminalSummary struct {
	ID           string    `json:"id"`
	AdeSessionID string    `json:"ade_session_id"`
	RepoKey      string    `json:"repo_key"`
	WorktreePath string    `json:"worktree_path"`
	Preset       string    `json:"preset"`
	Title        string    `json:"title"`
	PID          int       `json:"pid"`
	Running      bool      `json:"running"`
	CreatedAt    time.Time `json:"created_at"`
}

type terminalTab struct {
	mu       sync.Mutex
	summary  TerminalSummary
	pty      PTY
	ring     []byte
	subs     map[chan []byte]struct{}
	closedCh chan struct{}
}

// TerminalManager manages multi-tab ConPTY/PTY sessions inside the local ADE daemon.
type TerminalManager struct {
	mu          sync.Mutex
	tabs        map[string]*terminalTab
	startPTY    func(PTYSpec) (PTY, error)
	relaySyncer RelaySyncFunc
}

// NewTerminalManager creates a multi-tab terminal manager backed by OS PTY/ConPTY.
func NewTerminalManager(relaySyncer RelaySyncFunc) *TerminalManager {
	return &TerminalManager{
		tabs:        make(map[string]*terminalTab),
		startPTY:    StartPTY,
		relaySyncer: relaySyncer,
	}
}

// Spawn starts a new terminal tab inside a confined worktree directory, injecting ZM_BATON_ADE_SESSION_ID.
func (m *TerminalManager) Spawn(repoKey, worktreePath, preset, title string, cols, rows uint16) (TerminalSummary, error) {
	cmd, args, ok := ResolveExecutorCommand(preset)
	if !ok {
		return TerminalSummary{}, fmt.Errorf("unsupported terminal preset %q (use shell, claude, or codex)", preset)
	}
	return m.spawnCommand(repoKey, worktreePath, preset, title, cmd, args, cols, rows)
}

func (m *TerminalManager) spawnCommand(repoKey, worktreePath, preset, title, cmd string, args []string, cols, rows uint16) (TerminalSummary, error) {
	tabID := "trm_" + randomHex(8)
	adeSessionID := "ade_" + randomHex(12)
	if strings.TrimSpace(title) == "" {
		if strings.TrimSpace(preset) == "" {
			title = "터미널"
		} else {
			title = preset
		}
	}
	p, err := m.startPTY(PTYSpec{
		Command: cmd,
		Args:    args,
		Dir:     worktreePath,
		Env: []string{
			EnvAdeSessionID + "=" + adeSessionID,
			"TERM=xterm-256color",
		},
		Cols: cols,
		Rows: rows,
	})
	if err != nil {
		return TerminalSummary{}, err
	}
	tab := &terminalTab{
		summary: TerminalSummary{
			ID:           tabID,
			AdeSessionID: adeSessionID,
			RepoKey:      repoKey,
			WorktreePath: worktreePath,
			Preset:       preset,
			Title:        title,
			PID:          p.PID(),
			Running:      true,
			CreatedAt:    time.Now().UTC(),
		},
		pty:      p,
		subs:     make(map[chan []byte]struct{}),
		closedCh: make(chan struct{}),
	}

	m.mu.Lock()
	m.tabs[tabID] = tab
	m.mu.Unlock()

	go m.pumpOutput(tab)
	return tab.summary, nil
}

func (m *TerminalManager) pumpOutput(tab *terminalTab) {
	buf := make([]byte, 4096)
	for {
		n, err := tab.pty.Read(buf)
		if n > 0 {
			chunk := make([]byte, n)
			copy(chunk, buf[:n])
			tab.mu.Lock()
			tab.ring = append(tab.ring, chunk...)
			if len(tab.ring) > maxTerminalRingBytes {
				tab.ring = append([]byte(nil), tab.ring[len(tab.ring)-maxTerminalRingBytes:]...)
			}
			for ch := range tab.subs {
				select {
				case ch <- chunk:
				default:
				}
			}
			tab.mu.Unlock()
		}
		if err != nil {
			break
		}
	}
	_ = tab.pty.Wait()
	tab.mu.Lock()
	tab.summary.Running = false
	for ch := range tab.subs {
		close(ch)
		delete(tab.subs, ch)
	}
	select {
	case <-tab.closedCh:
	default:
		close(tab.closedCh)
	}
	tab.mu.Unlock()
}

// List returns all terminal tabs currently tracked by the local ADE daemon.
func (m *TerminalManager) List() []TerminalSummary {
	m.mu.Lock()
	defer m.mu.Unlock()
	out := make([]TerminalSummary, 0, len(m.tabs))
	for _, tab := range m.tabs {
		tab.mu.Lock()
		out = append(out, tab.summary)
		tab.mu.Unlock()
	}
	return out
}

// WriteInput sends keystrokes/commands to the terminal PTY and notifies the relay syncer when an
// interactive newline answer is submitted (DEC-0249 A/B Rule 3).
func (m *TerminalManager) WriteInput(ctx context.Context, tabID string, data []byte) error {
	tab, err := m.get(tabID)
	if err != nil {
		return err
	}
	if _, err := tab.pty.Write(data); err != nil {
		return err
	}
	if m.relaySyncer != nil && (strings.Contains(string(data), "\r") || strings.Contains(string(data), "\n")) {
		tab.mu.Lock()
		adeSid := tab.summary.AdeSessionID
		tab.mu.Unlock()
		m.relaySyncer(ctx, adeSid, string(data))
	}
	return nil
}

// Resize updates the terminal window dimensions.
func (m *TerminalManager) Resize(tabID string, cols, rows uint16) error {
	tab, err := m.get(tabID)
	if err != nil {
		return err
	}
	return tab.pty.Resize(cols, rows)
}

// Subscribe returns a snapshot of the ring buffer and a live output channel for WebSocket streaming.
func (m *TerminalManager) Subscribe(tabID string) (snapshot []byte, stream <-chan []byte, unsubscribe func(), err error) {
	tab, err := m.get(tabID)
	if err != nil {
		return nil, nil, nil, err
	}
	ch := make(chan []byte, 64)
	tab.mu.Lock()
	snapshot = append([]byte(nil), tab.ring...)
	if tab.summary.Running {
		tab.subs[ch] = struct{}{}
	} else {
		close(ch)
	}
	tab.mu.Unlock()
	unsub := func() {
		tab.mu.Lock()
		if _, ok := tab.subs[ch]; ok {
			delete(tab.subs, ch)
			close(ch)
		}
		tab.mu.Unlock()
	}
	return snapshot, ch, unsub, nil
}

// Close terminates one terminal tab and removes it from the manager.
func (m *TerminalManager) Close(tabID string) error {
	m.mu.Lock()
	tab, ok := m.tabs[tabID]
	if ok {
		delete(m.tabs, tabID)
	}
	m.mu.Unlock()
	if !ok {
		return errors.New("terminal tab not found")
	}
	return tab.pty.Close()
}

// CloseAll terminates every running terminal tab on daemon shutdown.
func (m *TerminalManager) CloseAll() {
	m.mu.Lock()
	tabs := make([]*terminalTab, 0, len(m.tabs))
	for id, tab := range m.tabs {
		tabs = append(tabs, tab)
		delete(m.tabs, id)
	}
	m.mu.Unlock()
	for _, tab := range tabs {
		_ = tab.pty.Close()
	}
}

func (m *TerminalManager) get(tabID string) (*terminalTab, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	tab, ok := m.tabs[tabID]
	if !ok {
		return nil, errors.New("terminal tab not found")
	}
	return tab, nil
}

func randomHex(nBytes int) string {
	b := make([]byte, nBytes)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}
