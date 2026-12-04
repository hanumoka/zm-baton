package ade

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"runtime"
	"strings"
	"time"

	"github.com/hanumoka/zm-baton/apps/agent/internal/session"
)

// DefaultAllowedOrigins lists the local web origins permitted to access the local ADE daemon.
// Additional origins (e.g. an Electron shell) must be explicitly passed via --allowed-origins.
var DefaultAllowedOrigins = []string{
	"http://127.0.0.1:18081",
	"http://localhost:18081",
	"http://127.0.0.1:8080",
	"http://localhost:8080",
	"http://127.0.0.1:15173",
	"http://localhost:15173",
}

// ServerConfig configures the loopback-only local ADE control server (DEC-0249).
type ServerConfig struct {
	Addr           string
	ConfigDir      string
	Token          string
	AllowedOrigins []string
	ReposLoader    func() ([]session.LocalRepo, error)
	Terminals      *TerminalManager
}

// LocalServer exposes HTTP and WebSocket ADE endpoints strictly on 127.0.0.1 with Origin + token auth.
type LocalServer struct {
	cfg            ServerConfig
	allowedOrigins map[string]struct{}
	mux            *http.ServeMux
	terminals      *TerminalManager
}

// ValidateLoopbackAddr enforces DEC-0249 §2: local ADE control server MUST bind to 127.0.0.1 only.
func ValidateLoopbackAddr(addr string) error {
	host, _, err := net.SplitHostPort(strings.TrimSpace(addr))
	if err != nil {
		return fmt.Errorf("invalid listen address %q: %w", addr, err)
	}
	if host != "127.0.0.1" {
		return fmt.Errorf("local ADE server must bind to 127.0.0.1 only, refusing %q (DEC-0249)", host)
	}
	return nil
}

// NewLocalServer builds the local ADE HTTP/WebSocket handler with strict Origin and token guards.
func NewLocalServer(cfg ServerConfig) (*LocalServer, error) {
	if strings.TrimSpace(cfg.Token) == "" {
		return nil, errors.New("ADE session token is required")
	}
	origins := cfg.AllowedOrigins
	if len(origins) == 0 {
		origins = DefaultAllowedOrigins
	}
	allowed := make(map[string]struct{}, len(origins))
	for _, o := range origins {
		clean := strings.TrimRight(strings.TrimSpace(o), "/")
		if clean == "" || clean == "*" {
			return nil, errors.New("wildcard or empty Origin is forbidden for local ADE daemon (DEC-0249)")
		}
		allowed[strings.ToLower(clean)] = struct{}{}
	}
	if cfg.ReposLoader == nil {
		dir := cfg.ConfigDir
		cfg.ReposLoader = func() ([]session.LocalRepo, error) { return session.LoadRepos(dir) }
	}
	terms := cfg.Terminals
	if terms == nil {
		terms = NewTerminalManager(nil)
	}
	s := &LocalServer{
		cfg:            cfg,
		allowedOrigins: allowed,
		mux:            http.NewServeMux(),
		terminals:      terms,
	}
	s.registerRoutes()
	return s, nil
}

// Handler returns the authenticated HTTP/WebSocket handler.
func (s *LocalServer) Handler() http.Handler {
	return http.HandlerFunc(s.serveWithSecurity)
}

// Listen binds addr, which must be 127.0.0.1 (DEC-0249); empty means 127.0.0.1:18082.
func Listen(addr string) (net.Listener, error) {
	addr = strings.TrimSpace(addr)
	if addr == "" {
		addr = "127.0.0.1:18082"
	}
	if err := ValidateLoopbackAddr(addr); err != nil {
		return nil, err
	}
	return net.Listen("tcp", addr)
}

// ListenAndServe binds strictly to 127.0.0.1 and serves until ctx is cancelled.
func (s *LocalServer) ListenAndServe(ctx context.Context) error {
	ln, err := Listen(s.cfg.Addr)
	if err != nil {
		return err
	}
	return s.Serve(ctx, ln)
}

// Serve serves on ln until ctx is cancelled. It returns only after every terminal is closed, so a
// process that ends when Serve returns leaves no terminal running.
func (s *LocalServer) Serve(ctx context.Context, ln net.Listener) error {
	srv := &http.Server{
		Handler:           s.Handler(),
		ReadHeaderTimeout: 10 * time.Second,
	}
	closed := make(chan struct{})
	go func() {
		defer close(closed)
		<-ctx.Done()
		shutCtx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		defer cancel()
		_ = srv.Shutdown(shutCtx)
		s.terminals.CloseAll()
	}()
	err := srv.Serve(ln)
	if errors.Is(err, http.ErrServerClosed) {
		<-closed
		return nil
	}
	s.terminals.CloseAll()
	return err
}

func (s *LocalServer) serveWithSecurity(w http.ResponseWriter, r *http.Request) {
	origin := strings.TrimRight(strings.TrimSpace(r.Header.Get("Origin")), "/")
	if origin == "" || !s.isOriginAllowed(origin) {
		writeJSONError(w, http.StatusForbidden, "허용되지 않은 Origin 요청을 차단했다(DEC-0249 CSWSH 방어)")
		return
	}
	w.Header().Set("Access-Control-Allow-Origin", origin)
	w.Header().Set("Vary", "Origin")
	w.Header().Set("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
	w.Header().Set("Access-Control-Allow-Headers", "Authorization, Content-Type, X-ZM-Baton-ADE-Token")

	if r.Method == http.MethodOptions {
		w.WriteHeader(http.StatusNoContent)
		return
	}

	token := s.extractRequestToken(r)
	if !ConstantTimeTokenMatch(s.cfg.Token, token) {
		writeJSONError(w, http.StatusUnauthorized, "로컬 ADE 세션 토큰이 없거나 일치하지 않는다(DEC-0249)")
		return
	}
	s.mux.ServeHTTP(w, r)
}

func (s *LocalServer) isOriginAllowed(origin string) bool {
	_, ok := s.allowedOrigins[strings.ToLower(origin)]
	return ok
}

func (s *LocalServer) extractRequestToken(r *http.Request) string {
	auth := strings.TrimSpace(r.Header.Get("Authorization"))
	if strings.HasPrefix(strings.ToLower(auth), "bearer ") {
		return strings.TrimSpace(auth[7:])
	}
	if hdr := strings.TrimSpace(r.Header.Get("X-ZM-Baton-ADE-Token")); hdr != "" {
		return hdr
	}
	if wsTok, _ := extractWebSocketToken(r); wsTok != "" {
		return wsTok
	}
	return ""
}

func (s *LocalServer) registerRoutes() {
	s.mux.HandleFunc("/api/ade/health", s.handleHealth)
	s.mux.HandleFunc("/api/ade/repos", s.handleRepos)
	s.mux.HandleFunc("/api/ade/worktrees", s.handleListWorktrees)
	s.mux.HandleFunc("/api/ade/worktrees/create", s.handleCreateWorktree)
	s.mux.HandleFunc("/api/ade/worktrees/remove", s.handleRemoveWorktree)
	s.mux.HandleFunc("/api/ade/diff", s.handleDiff)
	s.mux.HandleFunc("/api/ade/terminals", s.handleTerminals)
	s.mux.HandleFunc("/api/ade/terminals/", s.handleTerminalAction)
	s.mux.HandleFunc("/ws/ade/terminals/", s.handleTerminalWS)
}

func (s *LocalServer) handleHealth(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "GET only")
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"ok":   true,
		"mode": "local_ade",
		"os":   runtime.GOOS,
		"arch": runtime.GOARCH,
	})
}

func (s *LocalServer) handleRepos(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "GET only")
		return
	}
	repos, err := s.cfg.ReposLoader()
	if err != nil {
		writeJSONError(w, http.StatusInternalServerError, err.Error())
		return
	}
	type repoOut struct {
		Key  string `json:"repo_key"`
		Name string `json:"name"`
	}
	out := make([]repoOut, 0, len(repos))
	for _, rp := range repos {
		out = append(out, repoOut{Key: rp.Key, Name: rp.Name})
	}
	writeJSON(w, http.StatusOK, map[string]any{"repos": out})
}

func (s *LocalServer) handleListWorktrees(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "GET only")
		return
	}
	repoKey := strings.TrimSpace(r.URL.Query().Get("repo_key"))
	repos, err := s.cfg.ReposLoader()
	if err != nil {
		writeJSONError(w, http.StatusInternalServerError, err.Error())
		return
	}
	var all []WorktreeInfo
	for _, rp := range repos {
		if repoKey != "" && rp.Key != repoKey {
			continue
		}
		wts, err := ListWorktrees(r.Context(), rp)
		if err != nil {
			writeJSONError(w, http.StatusBadRequest, err.Error())
			return
		}
		all = append(all, wts...)
	}
	if all == nil {
		all = []WorktreeInfo{}
	}
	writeJSON(w, http.StatusOK, map[string]any{"worktrees": all})
}

func (s *LocalServer) handleCreateWorktree(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "POST only")
		return
	}
	var req struct {
		RepoKey string `json:"repo_key"`
		Branch  string `json:"branch"`
		BaseRef string `json:"base_ref"`
	}
	if err := decodeLimitedJSON(r.Body, &req); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	repo, err := s.findRepo(req.RepoKey)
	if err != nil {
		writeJSONError(w, http.StatusNotFound, err.Error())
		return
	}
	wt, err := CreateWorktree(r.Context(), repo, req.Branch, req.BaseRef)
	if err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusCreated, wt)
}

func (s *LocalServer) handleRemoveWorktree(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "POST only")
		return
	}
	var req struct {
		RepoKey      string `json:"repo_key"`
		WorktreePath string `json:"worktree_path"`
		Force        bool   `json:"force"`
	}
	if err := decodeLimitedJSON(r.Body, &req); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	repo, err := s.findRepo(req.RepoKey)
	if err != nil {
		writeJSONError(w, http.StatusNotFound, err.Error())
		return
	}
	if err := RemoveWorktree(r.Context(), repo, req.WorktreePath, req.Force); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"removed": true})
}

func (s *LocalServer) handleDiff(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "GET only")
		return
	}
	repoKey := strings.TrimSpace(r.URL.Query().Get("repo_key"))
	// The worktree path is one the worktree list gave, exactly: a folder name may end in a space.
	wtPath := r.URL.Query().Get("worktree_path")
	file := strings.TrimSpace(r.URL.Query().Get("file"))
	repo, err := s.findRepo(repoKey)
	if err != nil {
		writeJSONError(w, http.StatusNotFound, err.Error())
		return
	}
	res, err := StatusAndDiff(r.Context(), repo, wtPath, file)
	if err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, res)
}

func (s *LocalServer) handleTerminals(w http.ResponseWriter, r *http.Request) {
	switch r.Method {
	case http.MethodGet:
		writeJSON(w, http.StatusOK, map[string]any{"terminals": s.terminals.List()})
	case http.MethodPost:
		var req struct {
			RepoKey      string `json:"repo_key"`
			WorktreePath string `json:"worktree_path"`
			Preset       string `json:"preset"`
			Title        string `json:"title"`
			Cols         uint16 `json:"cols"`
			Rows         uint16 `json:"rows"`
		}
		if err := decodeLimitedJSON(r.Body, &req); err != nil {
			writeJSONError(w, http.StatusBadRequest, err.Error())
			return
		}
		repo, err := s.findRepo(req.RepoKey)
		if err != nil {
			writeJSONError(w, http.StatusNotFound, err.Error())
			return
		}
		wtDir, err := ResolveRepoWorktree(r.Context(), repo, req.WorktreePath)
		if err != nil {
			writeJSONError(w, http.StatusBadRequest, err.Error())
			return
		}
		tab, err := s.terminals.Spawn(repo.Key, wtDir, req.Preset, req.Title, req.Cols, req.Rows)
		if err != nil {
			writeJSONError(w, http.StatusBadRequest, err.Error())
			return
		}
		writeJSON(w, http.StatusCreated, tab)
	default:
		writeJSONError(w, http.StatusMethodNotAllowed, "GET or POST only")
	}
}

func (s *LocalServer) handleTerminalAction(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "POST only")
		return
	}
	rest := strings.TrimPrefix(r.URL.Path, "/api/ade/terminals/")
	parts := strings.Split(rest, "/")
	if len(parts) != 2 || parts[0] == "" {
		writeJSONError(w, http.StatusNotFound, "not found")
		return
	}
	tabID, action := parts[0], parts[1]
	switch action {
	case "input":
		var req struct {
			Data string `json:"data"`
		}
		if err := decodeLimitedJSON(r.Body, &req); err != nil {
			writeJSONError(w, http.StatusBadRequest, err.Error())
			return
		}
		if err := s.terminals.WriteInput(r.Context(), tabID, []byte(req.Data)); err != nil {
			writeJSONError(w, http.StatusNotFound, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"ok": true})
	case "resize":
		var req struct {
			Cols uint16 `json:"cols"`
			Rows uint16 `json:"rows"`
		}
		if err := decodeLimitedJSON(r.Body, &req); err != nil {
			writeJSONError(w, http.StatusBadRequest, err.Error())
			return
		}
		if err := s.terminals.Resize(tabID, req.Cols, req.Rows); err != nil {
			writeJSONError(w, http.StatusNotFound, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"ok": true})
	case "close":
		if err := s.terminals.Close(tabID); err != nil {
			writeJSONError(w, http.StatusNotFound, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"closed": true})
	default:
		writeJSONError(w, http.StatusNotFound, "unknown terminal action")
	}
}

func (s *LocalServer) handleTerminalWS(w http.ResponseWriter, r *http.Request) {
	tabID := strings.TrimPrefix(r.URL.Path, "/ws/ade/terminals/")
	if tabID == "" || strings.Contains(tabID, "/") {
		writeJSONError(w, http.StatusNotFound, "terminal id required")
		return
	}
	snapshot, stream, unsub, err := s.terminals.Subscribe(tabID)
	if err != nil {
		writeJSONError(w, http.StatusNotFound, err.Error())
		return
	}
	defer unsub()

	_, selectedProto := extractWebSocketToken(r)
	ws, err := upgradeWebSocket(w, r, selectedProto)
	if err != nil {
		return
	}
	defer ws.Close()

	// Send terminal byte streams as RFC 6455 Binary frames so multibyte UTF-8 sequences split across
	// PTY reads or ring-buffer truncation never trigger browser 1007 Invalid Frame Payload disconnects.
	if len(snapshot) > 0 {
		_ = ws.WriteFrame(wsOpcodeBinary, snapshot)
	}
	done := make(chan struct{})
	go func() {
		defer close(done)
		for chunk := range stream {
			if err := ws.WriteFrame(wsOpcodeBinary, chunk); err != nil {
				return
			}
		}
		_ = ws.WriteFrame(wsOpcodeClose, []byte{0x03, 0xE8}) // 1000 Normal Closure
		_ = ws.Close()
	}()
	for {
		op, payload, err := ws.ReadMessage()
		if err != nil || op == wsOpcodeClose {
			return
		}
		if op == wsOpcodeText || op == wsOpcodeBinary {
			_ = s.terminals.WriteInput(r.Context(), tabID, payload)
		}
	}
}

func (s *LocalServer) findRepo(repoKey string) (session.LocalRepo, error) {
	key := strings.TrimSpace(repoKey)
	if key == "" {
		return session.LocalRepo{}, errors.New("repo_key is required")
	}
	repos, err := s.cfg.ReposLoader()
	if err != nil {
		return session.LocalRepo{}, err
	}
	for _, rp := range repos {
		if rp.Key == key {
			return rp, nil
		}
	}
	return session.LocalRepo{}, fmt.Errorf("repository %q is not registered on this device", key)
}

func decodeLimitedJSON(body io.Reader, dst any) error {
	dec := json.NewDecoder(io.LimitReader(body, 64<<10))
	if err := dec.Decode(dst); err != nil {
		return fmt.Errorf("invalid JSON body: %w", err)
	}
	return nil
}

func writeJSON(w http.ResponseWriter, status int, payload any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(payload)
}

func writeJSONError(w http.ResponseWriter, status int, message string) {
	writeJSON(w, status, map[string]string{"error": message})
}
