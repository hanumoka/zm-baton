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

// refusingServer answers every repository it is sent with 400, as the server does for a name it refuses.
func refusingServer(t *testing.T) string {
	mux := http.NewServeMux()
	mux.HandleFunc("POST /api/devices/{id}/repositories", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(http.StatusBadRequest)
		io.WriteString(w, `{"error":"name must be a folder name of 1-100 characters, not a path"}`)
	})
	srv := httptest.NewServer(mux)
	t.Cleanup(srv.Close)
	return srv.URL
}

// When the server refuses the repository, the worktree folder this call made beside it goes again;
// one that was there before stays.
func TestRepoAddTakesBackTheWorktreeFolderWhenTheServerRefuses(t *testing.T) {
	home := loggedIn(t, refusingServer(t))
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

// A link at the worktree path is never removed when the server refuses: this call did not make it. One
// to a folder (repo add uses that folder) and one whose target is gone (repo add cannot make the folder).
func TestRepoAddLeavesALinkAtTheWorktreePath(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("symbolic links need a privilege on Windows")
	}
	loggedIn(t, refusingServer(t))
	for _, gone := range []bool{false, true} {
		root := cliRepo(t)
		link := root + "-zm-baton-runs"
		target := filepath.Join(t.TempDir(), "runs")
		if !gone {
			if err := os.Mkdir(target, 0o755); err != nil {
				t.Fatal(err)
			}
		}
		if err := os.Symlink(target, link); err != nil {
			t.Fatal(err)
		}
		var out bytes.Buffer
		if code := run([]string{"repo", "add", root}, nil, &out, &out); code == 0 {
			t.Fatalf("repo add exited 0: %s", out.String())
		}
		if got, err := os.Readlink(link); err != nil || got != target {
			t.Fatalf("target gone %v: the link went or changed: %q %v", gone, got, err)
		}
	}
}

// On Linux and macOS a default worktree folder name over 255 bytes is refused before anything is made.
func TestRepoAddRefusesADefaultWorktreeFolderOver255Bytes(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("Windows counts a name in UTF-16 units")
	}
	srv, url := newRepoServer(t)
	loggedIn(t, url)
	root := filepath.Join(t.TempDir(), strings.Repeat("가", 81)) // 243 bytes; 257 with -zm-baton-runs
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
	if code := run([]string{"repo", "add", root}, nil, &out, &out); code == 0 || !strings.Contains(out.String(), "over 255 bytes") {
		t.Fatalf("exited %d: %s", code, out.String())
	}
	if len(srv.bodies) != 0 {
		t.Fatalf("reached the server: %v", srv.bodies)
	}
}

// When the server took the repository but this PC could not save it, the worktree folder stays: adding
// again (same first commit, same key) uses it.
func TestRepoAddKeepsTheWorktreeFolderOnceTheServerTookIt(t *testing.T) {
	srv, url := newRepoServer(t)
	home := loggedIn(t, url)
	if err := os.WriteFile(filepath.Join(home, "repos.json"), []byte("not json"), 0o600); err != nil {
		t.Fatal(err)
	}
	root := cliRepo(t)
	var out bytes.Buffer
	if code := run([]string{"repo", "add", root}, nil, &out, &out); code == 0 {
		t.Fatalf("repo add exited 0 with a broken repos.json: %s", out.String())
	}
	if len(srv.bodies) != 1 {
		t.Fatalf("server got %v", srv.bodies)
	}
	if info, err := os.Stat(root + "-zm-baton-runs"); err != nil || !info.IsDir() {
		t.Fatalf("the worktree folder went after the server took the repository: %v", err)
	}
}
