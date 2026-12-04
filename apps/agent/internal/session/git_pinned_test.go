package session

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

// A .git moved away right after RepoAt found the top folder never makes it read the key of the
// repository above: the key is that repository's own, or none.
func TestRepoAtNeverReadsTheKeyOfTheRepositoryAbove(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("the git stand-in is a shell script")
	}
	real, err := exec.LookPath("git")
	if err != nil {
		t.Skip("git is not installed")
	}
	parent := t.TempDir()
	child := filepath.Join(parent, "child")
	run := func(dir string, args ...string) string {
		t.Helper()
		cmd := exec.Command(real, append([]string{"-C", dir, "-c", "user.name=t", "-c", "user.email=t@example.com"}, args...)...)
		out, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("git %v: %v\n%s", args, err, out)
		}
		return strings.TrimSpace(string(out))
	}
	run(parent, "init", "-q", "-b", "main")
	run(parent, "commit", "-q", "--allow-empty", "-m", "parent")
	if err := os.Mkdir(child, 0o755); err != nil {
		t.Fatal(err)
	}
	run(child, "init", "-q", "-b", "main")
	run(child, "commit", "-q", "--allow-empty", "-m", "child")
	parentKey := "git:" + run(parent, "rev-list", "--max-parents=0", "HEAD")
	childKey := "git:" + run(child, "rev-list", "--max-parents=0", "HEAD")

	// A git that, once it has told where the top folder is, moves the child's .git away.
	bin := t.TempDir()
	flag := filepath.Join(bin, "move-once")
	script := "#!/bin/sh\n\"$REAL_GIT\" \"$@\"\ncode=$?\ncase \"$*\" in *--show-toplevel*) if [ -f \"$MOVE_FLAG\" ]; then rm -f \"$MOVE_FLAG\"; mv \"$CHILD/.git\" \"$CHILD.git-away\"; fi;; esac\nexit $code\n"
	if err := os.WriteFile(filepath.Join(bin, "git"), []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(flag, nil, 0o644); err != nil {
		t.Fatal(err)
	}
	t.Setenv("REAL_GIT", real)
	t.Setenv("MOVE_FLAG", flag)
	t.Setenv("CHILD", child)
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))

	r, err := RepoAt(context.Background(), child)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(child + ".git-away"); err != nil {
		t.Fatalf("the stand-in did not move .git: %v", err)
	}
	if r.Key == parentKey {
		t.Fatalf("the child folder %s got the key of the repository above", r.Root)
	}
	if r.Key != "" && r.Key != childKey {
		t.Fatalf("key %q is neither the child's nor none", r.Key)
	}
}
