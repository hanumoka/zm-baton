package session

import (
	"context"
	"os"
	"strings"
	"time"
)

// EnvAdeSessionID is set on child processes spawned by the embedded ADE terminal (DEC-0249 A/B Rule 1).
const EnvAdeSessionID = "ZM_BATON_ADE_SESSION_ID"

// ResolveEffectiveSessionID unifies global Go hook reporting with embedded ADE terminal tabs
// (DEC-0249 A/B Rule 1): when ZM_BATON_ADE_SESSION_ID is present in the process environment,
// hooks use that single canonical session identifier so events are never reported twice.
func ResolveEffectiveSessionID(hookSessionID, envAdeSessionID string) string {
	if clean := strings.TrimSpace(envAdeSessionID); clean != "" {
		return clean
	}
	return strings.TrimSpace(hookSessionID)
}

// NotifyTerminalAnswered synchronizes a direct terminal answer in the embedded ADE with any open
// `#inbox` permission relay for the same session (DEC-0249 A/B Rule 3) by sending a `resumed` event
// immediately when local state marks the session as waiting.
func NotifyTerminalAnswered(ctx context.Context, dir, executor, adeSessionID string) (closed bool, err error) {
	sid := strings.TrimSpace(adeSessionID)
	if sid == "" || strings.TrimSpace(dir) == "" {
		return false, nil
	}
	if strings.TrimSpace(executor) == "" {
		executor = "claude_code"
	}
	st, ok, err := LoadState(dir, executor, sid)
	if err != nil || !ok || st.Off || st.SessionID == "" || !st.Waiting {
		return false, err
	}
	h := &Hooks{Dir: dir, Executor: executor}
	err = h.send(ctx, HookInput{SessionID: sid}, func(s *State) []Event {
		if !s.Waiting {
			return nil
		}
		s.Waiting = false
		return []Event{{Kind: "resumed", Payload: map[string]any{"source": "ade_terminal"}}}
	})
	if err != nil {
		return false, err
	}
	return true, nil
}

// currentAdeSessionEnv reads ZM_BATON_ADE_SESSION_ID from the hook process environment.
func currentAdeSessionEnv() string {
	return os.Getenv(EnvAdeSessionID)
}

// DefaultTerminalSyncTimeout bounds terminal pre-answer relay sync calls so keystrokes never block.
const DefaultTerminalSyncTimeout = 1500 * time.Millisecond
