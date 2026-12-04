package ade

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"testing"

	"github.com/hanumoka/zm-baton/apps/agent/internal/session"
)

// The diff of a repository whose folder name ends in a space: the path the worktree list gave is used
// as it is, not as the sibling folder without the space.
func TestDiffKeepsASpaceAtTheEndOfTheWorktreePath(t *testing.T) {
	repo, _ := initTempGitRepo(t)
	spaced := repo.Root + "\u00a0"
	if err := os.Rename(repo.Root, spaced); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(repo.Root, 0o755); err != nil { // the sibling, a repository of its own
		t.Fatal(err)
	}
	runGitMust(t, repo.Root, "init", "-q")
	repo.Root = spaced
	if err := os.WriteFile(filepath.Join(spaced, "README.md"), []byte("hello\nchanged\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	const token = "synthetic-diff-path-token"
	srv, err := NewLocalServer(ServerConfig{
		Token:       token,
		ReposLoader: func() ([]session.LocalRepo, error) { return []session.LocalRepo{repo}, nil },
		Terminals:   NewTerminalManager(nil),
	})
	if err != nil {
		t.Fatal(err)
	}
	ts := httptest.NewServer(srv.Handler())
	defer ts.Close()
	q := url.Values{"repo_key": {repo.Key}, "worktree_path": {spaced}, "file": {"README.md"}}
	req, _ := http.NewRequest(http.MethodGet, ts.URL+"/api/ade/diff?"+q.Encode(), nil)
	req.Header.Set("Origin", "http://127.0.0.1:15173")
	req.Header.Set("Authorization", "Bearer "+token)
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer res.Body.Close()
	if res.StatusCode != http.StatusOK {
		t.Fatalf("diff status %d", res.StatusCode)
	}
	var got DiffResponse
	if err := json.NewDecoder(res.Body).Decode(&got); err != nil {
		t.Fatal(err)
	}
	if len(got.Files) != 1 || got.Files[0].Path != "README.md" {
		t.Fatalf("files %+v", got.Files)
	}
}
