package session

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
)

// A folder whose name ends in a space (here a no-break space) is its own repository: trimming Git's
// output would name the sibling without it, and `repo add` would register that one.
func TestRepoAtKeepsASpaceAtTheEndOfTheFolderName(t *testing.T) {
	if _, err := exec.LookPath("git"); err != nil {
		t.Skip("git is not installed")
	}
	parent := t.TempDir()
	sibling := filepath.Join(parent, "demo")
	chosen := filepath.Join(parent, "demo\u00a0")
	run := func(dir string, args ...string) {
		t.Helper()
		cmd := exec.Command("git", append([]string{"-C", dir, "-c", "user.name=Tester", "-c", "user.email=tester@example.invalid"}, args...)...)
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("git %v: %v\n%s", args, err, out)
		}
	}
	for _, d := range []string{sibling, chosen} {
		if err := os.Mkdir(d, 0o755); err != nil {
			t.Fatal(err)
		}
		run(d, "init", "-q", "-b", "main")
	}
	run(sibling, "commit", "-q", "--allow-empty", "-m", "one")
	if err := os.Mkdir(filepath.Join(chosen, "sub\u00a0"), 0o755); err != nil {
		t.Fatal(err)
	}
	r, err := RepoAt(context.Background(), filepath.Join(chosen, "sub\u00a0"))
	if err != nil {
		t.Fatal(err)
	}
	want, _ := filepath.EvalSymlinks(chosen)
	got, _ := filepath.EvalSymlinks(r.Root)
	if got != want {
		t.Fatalf("Root = %q, want %q", r.Root, chosen)
	}
	if r.Prefix != "sub\u00a0" {
		t.Fatalf("Prefix = %q", r.Prefix)
	}
	if r.Key != "" {
		t.Fatalf("the chosen repository has no commit, but Key = %q (the sibling's?)", r.Key)
	}
}
