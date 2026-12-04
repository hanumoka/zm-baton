package main

import (
	"bytes"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	"github.com/hanumoka/zm-baton/apps/agent/internal/session"
)

func TestRepoNameProblemCountsAsTheServerDoes(t *testing.T) {
	for _, ok := range []string{"demo", "두근두근 게임", strings.Repeat("가", 100), "a b", "a\u0085b"} {
		if err := repoNameProblem(ok); err != nil {
			t.Fatalf("%q: %v", ok, err)
		}
	}
	// 51 characters outside the basic plane are 102 UTF-16 units, over the server's 100.
	// U+001C is space to Kotlin only, U+0085 to Go only, U+FEFF to JavaScript only: all refused at an end.
	for _, bad := range []string{"", " ", strings.Repeat("x", 101), strings.Repeat("😀", 51), "a:b", "a/b", `a\b`,
		"\x1c", "a\x1c", "\u0085", "demo\u0085", "\ufeffdemo", "demo\u3000", "demo\u00a0"} {
		if err := repoNameProblem(bad); err == nil {
			t.Fatalf("%q was accepted", bad)
		}
	}
}

// A repository whose folder name the server would refuse is refused before the worktree folder is
// made beside it and before anything reaches the server.
func TestRepoAddRefusesANameTheServerRefuses(t *testing.T) {
	srv, url := newRepoServer(t)
	home := loggedIn(t, url)
	names := []string{strings.Repeat("x", 101)}
	if runtime.GOOS != "windows" {
		names = append(names, "a:b", `alpha\ beta`)
	}
	for _, name := range names {
		root := filepath.Join(t.TempDir(), name)
		if err := os.Mkdir(root, 0o755); err != nil {
			t.Fatal(err)
		}
		for _, args := range [][]string{{"init", "--quiet"}, {"commit", "--quiet", "--allow-empty", "-m", "first"}} {
			cmd := exec.Command("git", append([]string{"-C", root, "-c", "user.name=t", "-c", "user.email=t@example.com"}, args...)...)
			if out, err := cmd.CombinedOutput(); err != nil {
				t.Fatalf("git %v: %v\n%s", args, err, out)
			}
		}
		var out bytes.Buffer
		if code := run([]string{"repo", "add", root}, nil, &out, &out); code == 0 || !strings.Contains(out.String(), "cannot be a repository name") {
			t.Fatalf("%q: exited %d: %s", name, code, out.String())
		}
		if _, err := os.Stat(root + "-zm-baton-runs"); !os.IsNotExist(err) {
			t.Fatalf("%q: the worktree folder was made: %v", name, err)
		}
	}
	if len(srv.bodies) != 0 {
		t.Fatalf("refused repositories reached the server: %v", srv.bodies)
	}
	if repos, _ := session.LoadRepos(home); len(repos) != 0 {
		t.Fatalf("saved: %v", repos)
	}
}

// When the server refuses the repository, the worktree folder this call made beside it goes again;
// one that was there before stays.
func TestRepoAddTakesBackTheWorktreeFolderWhenTheServerRefuses(t *testing.T) {
	mux := http.NewServeMux()
	mux.HandleFunc("POST /api/devices/{id}/repositories", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(http.StatusBadRequest)
		io.WriteString(w, `{"error":"name must be a folder name of 1-100 characters, not a path"}`)
	})
	srv := httptest.NewServer(mux)
	t.Cleanup(srv.Close)
	home := loggedIn(t, srv.URL)
	root := cliRepo(t)
	trees := root + "-zm-baton-runs"
	var out bytes.Buffer
	if code := run([]string{"repo", "add", root}, nil, &out, &out); code == 0 {
		t.Fatalf("repo add exited 0: %s", out.String())
	}
	if _, err := os.Stat(trees); !os.IsNotExist(err) {
		t.Fatalf("the worktree folder was left: %v", err)
	}
	if err := os.Mkdir(trees, 0o755); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"repo", "add", root}, nil, &out, &out); code == 0 {
		t.Fatalf("repo add exited 0: %s", out.String())
	}
	if _, err := os.Stat(trees); err != nil {
		t.Fatalf("a worktree folder that was there before went: %v", err)
	}
	if repos, _ := session.LoadRepos(home); len(repos) != 0 {
		t.Fatalf("saved: %v", repos)
	}
}
