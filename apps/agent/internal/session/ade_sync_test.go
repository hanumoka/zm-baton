package session

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
)

func TestAdeSessionUnificationAndTerminalPreAnswerSync(t *testing.T) {
	dir := t.TempDir()
	var mu sync.Mutex
	var registeredExecIDs []string
	var receivedKinds []string

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case r.Method == http.MethodPost && r.URL.Path == "/api/sessions":
			var req RegisterRequest
			_ = json.NewDecoder(r.Body).Decode(&req)
			mu.Lock()
			registeredExecIDs = append(registeredExecIDs, req.ExecutorSessionID)
			mu.Unlock()
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(http.StatusCreated)
			_, _ = w.Write([]byte(`{"session_id":"ses_unified_1","token":"tok_1","status_card":"ok","relay_enabled":true}`))
		case r.Method == http.MethodPost && strings.HasSuffix(r.URL.Path, "/events"):
			var body struct {
				Events []Event `json:"events"`
			}
			_ = json.NewDecoder(r.Body).Decode(&body)
			mu.Lock()
			for _, ev := range body.Events {
				receivedKinds = append(receivedKinds, ev.Kind)
			}
			mu.Unlock()
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(http.StatusOK)
			_, _ = w.Write([]byte(`{"stored":1,"duplicates":0,"rejected":0,"reasons":[]}`))
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer srv.Close()

	if err := SaveConfig(dir, Config{Server: srv.URL, DeviceID: "dev_ade_1", DeviceToken: "devtok_1"}); err != nil {
		t.Fatal(err)
	}

	// A/B Rule 1: ZM_BATON_ADE_SESSION_ID unifies hook reporting so global hook + ADE never double-register.
	t.Setenv(EnvAdeSessionID, "ade_canon_999")
	var stdout bytes.Buffer
	h := &Hooks{Dir: dir, Executor: "claude_code", Stdout: &stdout}
	if err := h.Run(context.Background(), "session-start", strings.NewReader(`{"session_id":"claude_raw_123"}`)); err != nil {
		t.Fatalf("session-start hook: %v", err)
	}
	mu.Lock()
	if len(registeredExecIDs) != 1 || registeredExecIDs[0] != "ade_canon_999" {
		t.Fatalf("expected unified executor_session_id ade_canon_999, got %v", registeredExecIDs)
	}
	mu.Unlock()

	// Mark session as waiting (simulating an open #inbox relay), then trigger A/B Rule 3 terminal pre-answer sync.
	if err := h.Run(context.Background(), "notification", strings.NewReader(`{"session_id":"claude_raw_123","notification_type":"permission_prompt"}`)); err != nil {
		t.Fatalf("notification hook: %v", err)
	}
	closed, err := NotifyTerminalAnswered(context.Background(), dir, "claude_code", "ade_canon_999")
	if err != nil {
		t.Fatalf("NotifyTerminalAnswered: %v", err)
	}
	if !closed {
		t.Fatalf("expected NotifyTerminalAnswered to report closed=true")
	}
	mu.Lock()
	foundResumed := false
	for _, k := range receivedKinds {
		if k == "resumed" {
			foundResumed = true
		}
	}
	mu.Unlock()
	if !foundResumed {
		t.Fatalf("expected resumed event to close open #inbox relay, got %v", receivedKinds)
	}
	st, ok, err := LoadState(dir, "claude_code", "ade_canon_999")
	if err != nil || !ok || st.Waiting {
		t.Fatalf("expected state Waiting=false after terminal pre-answer sync, got ok=%v waiting=%v err=%v", ok, st.Waiting, err)
	}
}
