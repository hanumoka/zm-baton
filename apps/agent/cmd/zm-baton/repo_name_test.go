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
	"sync/atomic"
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
// meanwhile, if not nil, runs before it answers.
func refusingServer(t *testing.T, meanwhile func()) string {
	mux := http.NewServeMux()
	mux.HandleFunc("POST /api/devices/{id}/repositories", func(w http.ResponseWriter, r *http.Request) {
		if meanwhile != nil {
			meanwhile()
		}
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(http.StatusBadRequest)
		io.WriteString(w, `{"error":"name must be a folder name of 1-100 characters, not a path"}`)
	})
	srv := httptest.NewServer(mux)
	t.Cleanup(srv.Close)
	return srv.URL
}

// When the server refuses, repo add removes nothing: the worktree folder it made stays and the next add
// uses it, and what someone put at that path while the server answered is kept.
func TestRepoAddRemovesNothingWhenTheServerRefuses(t *testing.T) {
	root := cliRepo(t)
	trees := root + "-zm-baton-runs"
	var swap atomic.Bool
	home := loggedIn(t, refusingServer(t, func() {
		if !swap.Load() {
			return
		}
		// the person moves the empty folder away and puts a file of theirs there
		if err := os.Rename(trees, trees+"-moved"); err != nil {
			t.Error(err)
		}
		if err := os.WriteFile(trees, []byte("mine"), 0o644); err != nil {
			t.Error(err)
		}
	}))
	var out bytes.Buffer
	if code := run([]string{"repo", "add", root}, nil, &out, &out); code == 0 {
		t.Fatalf("repo add exited 0: %s", out.String())
	}
	if info, err := os.Stat(trees); err != nil || !info.IsDir() {
		t.Fatalf("the worktree folder repo add made went: %v", err)
	}
	if code := run([]string{"repo", "add", root}, nil, &out, &out); code == 0 {
		t.Fatalf("repo add exited 0: %s", out.String())
	}
	if err := os.Remove(trees); err != nil {
		t.Fatal(err)
	}
	swap.Store(true)
	if code := run([]string{"repo", "add", root}, nil, &out, &out); code == 0 {
		t.Fatalf("repo add exited 0: %s", out.String())
	}
	if b, err := os.ReadFile(trees); err != nil || string(b) != "mine" {
		t.Fatalf("the file put at the worktree path went or changed: %q %v", b, err)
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
	loggedIn(t, refusingServer(t, nil))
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

// On Linux a default worktree folder name over 255 bytes is refused before anything is made.
func TestRepoAddRefusesADefaultWorktreeFolderOver255Bytes(t *testing.T) {
	if runtime.GOOS != "linux" {
		t.Skip("Windows and macOS count a name in characters")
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

// With --top (the desktop app passes it) repo add takes DIR only while it is its repository's top folder,
// as it finds it when it looks: a folder that is inside another repository by then is refused untouched.
func TestRepoAddTopTakesOnlyTheTopFolder(t *testing.T) {
	srv, url := newRepoServer(t)
	loggedIn(t, url)
	root := cliRepo(t)
	sub := filepath.Join(root, "sub")
	if err := os.Mkdir(sub, 0o755); err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if code := run([]string{"repo", "add", "--top", sub}, nil, &out, &out); code == 0 || !strings.Contains(out.String(), "is not the top folder of its repository") {
		t.Fatalf("exited %d: %s", code, out.String())
	}
	if _, err := os.Stat(root + "-zm-baton-runs"); !os.IsNotExist(err) {
		t.Fatalf("a worktree folder was made: %v", err)
	}
	if len(srv.bodies) != 0 {
		t.Fatalf("reached the server: %v", srv.bodies)
	}
	out.Reset()
	if code := run([]string{"repo", "add", "--top", root}, nil, &out, &out); code != 0 {
		t.Fatalf("exited %d: %s", code, out.String())
	}
	if len(srv.bodies) != 1 {
		t.Fatalf("server got %v", srv.bodies)
	}
}
