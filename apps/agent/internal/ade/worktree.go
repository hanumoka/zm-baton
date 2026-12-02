package ade

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"

	"github.com/hanumoka/zm-baton/apps/agent/internal/session"
)

// WorktreeInfo represents one live Git worktree parsed from `git worktree list --porcelain`.
// Never cached in a separate DB: every read reflects external terminal & ADE changes immediately.
type WorktreeInfo struct {
	Path       string `json:"path"`
	Head       string `json:"head"`
	Branch     string `json:"branch"`
	Detached   bool   `json:"detached"`
	Bare       bool   `json:"bare"`
	Locked     bool   `json:"locked"`
	IsMain     bool   `json:"is_main"`
	RepoKey    string `json:"repo_key"`
	RepoName   string `json:"repo_name"`
}

var safeSlugRe = regexp.MustCompile(`[^a-zA-Z0-9._-]+`)

// ConfinePath checks that targetPath (after cleaning and symlink resolution) is equal to or strictly
// underneath at least one of allowedRoots. Rejects `..` escapes and unregistered directories.
func ConfinePath(targetPath string, allowedRoots ...string) (string, error) {
	if strings.TrimSpace(targetPath) == "" {
		return "", errors.New("path is empty")
	}
	absTarget, err := filepath.Abs(targetPath)
	if err != nil {
		return "", fmt.Errorf("abs path: %w", err)
	}
	resolvedTarget := evalSymlinksAllowMissing(absTarget)
	for _, root := range allowedRoots {
		if strings.TrimSpace(root) == "" {
			continue
		}
		absRoot, err := filepath.Abs(root)
		if err != nil {
			continue
		}
		resolvedRoot := evalSymlinksAllowMissing(absRoot)
		if isUnderOrEqual(resolvedTarget, resolvedRoot) {
			return resolvedTarget, nil
		}
	}
	return "", fmt.Errorf("path %q escapes allowed registered repository boundaries", targetPath)
}

func evalSymlinksAllowMissing(p string) string {
	if resolved, err := filepath.EvalSymlinks(p); err == nil {
		return filepath.Clean(resolved)
	}
	// If the leaf does not exist yet (e.g. new worktree dir), resolve the existing parent.
	parent := filepath.Dir(p)
	if parent != p {
		return filepath.Join(evalSymlinksAllowMissing(parent), filepath.Base(p))
	}
	return filepath.Clean(p)
}

func isUnderOrEqual(target, root string) bool {
	if runtime.GOOS == "windows" {
		target = strings.ToLower(target)
		root = strings.ToLower(root)
	}
	rel, err := filepath.Rel(root, target)
	if err != nil {
		return false
	}
	if rel == "." {
		return true
	}
	return rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator))
}

// ListWorktrees queries `git worktree list --porcelain` directly (DEC-0249 A/B Rule 2).
func ListWorktrees(ctx context.Context, repo session.LocalRepo) ([]WorktreeInfo, error) {
	if strings.TrimSpace(repo.Root) == "" {
		return nil, errors.New("repository root is empty")
	}
	out, err := runGit(ctx, repo.Root, "worktree", "list", "--porcelain")
	if err != nil {
		return nil, fmt.Errorf("git worktree list: %w", err)
	}
	return parseWorktreePorcelain(out, repo), nil
}

func parseWorktreePorcelain(raw string, repo session.LocalRepo) []WorktreeInfo {
	var list []WorktreeInfo
	blocks := strings.Split(strings.ReplaceAll(raw, "\r\n", "\n"), "\n\n")
	mainRoot := evalSymlinksAllowMissing(repo.Root)
	for idx, block := range blocks {
		block = strings.TrimSpace(block)
		if block == "" {
			continue
		}
		var wt WorktreeInfo
		wt.RepoKey = repo.Key
		wt.RepoName = repo.Name
		for _, line := range strings.Split(block, "\n") {
			switch {
			case strings.HasPrefix(line, "worktree "):
				wt.Path = filepath.Clean(strings.TrimPrefix(line, "worktree "))
			case strings.HasPrefix(line, "HEAD "):
				wt.Head = strings.TrimPrefix(line, "HEAD ")
			case strings.HasPrefix(line, "branch "):
				ref := strings.TrimPrefix(line, "branch ")
				wt.Branch = strings.TrimPrefix(ref, "refs/heads/")
			case line == "detached":
				wt.Detached = true
			case line == "bare":
				wt.Bare = true
			case strings.HasPrefix(line, "locked"):
				wt.Locked = true
			}
		}
		if wt.Path == "" {
			continue
		}
		resolved := evalSymlinksAllowMissing(wt.Path)
		wt.IsMain = idx == 0 || samePath(resolved, mainRoot)
		list = append(list, wt)
	}
	return list
}

func samePath(a, b string) bool {
	if runtime.GOOS == "windows" {
		return strings.EqualFold(filepath.Clean(a), filepath.Clean(b))
	}
	return filepath.Clean(a) == filepath.Clean(b)
}

// CreateWorktree validates the branch name, creates a confined worktree directory under repo.Worktrees
// (or <repo.Root>/.worktrees), and executes `git worktree add -b`.
func CreateWorktree(ctx context.Context, repo session.LocalRepo, branchName, baseRef string) (WorktreeInfo, error) {
	branch := strings.TrimSpace(branchName)
	if branch == "" || strings.HasPrefix(branch, "-") || strings.Contains(branch, "..") {
		return WorktreeInfo{}, errors.New("invalid branch name")
	}
	if _, err := runGit(ctx, repo.Root, "check-ref-format", "--branch", branch); err != nil {
		return WorktreeInfo{}, fmt.Errorf("invalid git branch name %q", branch)
	}
	base := strings.TrimSpace(baseRef)
	if base == "" {
		base = "HEAD"
	}
	if strings.HasPrefix(base, "-") {
		return WorktreeInfo{}, errors.New("invalid base_ref")
	}
	wtBase := strings.TrimSpace(repo.Worktrees)
	if wtBase == "" {
		wtBase = filepath.Join(repo.Root, ".worktrees")
	}
	if err := os.MkdirAll(wtBase, 0o755); err != nil {
		return WorktreeInfo{}, fmt.Errorf("prepare worktrees dir: %w", err)
	}
	slug := strings.Trim(safeSlugRe.ReplaceAllString(branch, "-"), "-.")
	if slug == "" || slug == "." || slug == ".." {
		return WorktreeInfo{}, errors.New("branch produced empty directory slug")
	}
	targetDir := filepath.Join(wtBase, slug)
	confined, err := ConfinePath(targetDir, wtBase, repo.Root)
	if err != nil {
		return WorktreeInfo{}, err
	}
	if _, err := runGit(ctx, repo.Root, "worktree", "add", "-b", branch, confined, base); err != nil {
		return WorktreeInfo{}, fmt.Errorf("git worktree add: %w", err)
	}
	all, err := ListWorktrees(ctx, repo)
	if err != nil {
		return WorktreeInfo{}, err
	}
	for _, wt := range all {
		if samePath(evalSymlinksAllowMissing(wt.Path), confined) {
			return wt, nil
		}
	}
	return WorktreeInfo{Path: confined, Branch: branch, RepoKey: repo.Key, RepoName: repo.Name}, nil
}

// RemoveWorktree safely removes a non-main worktree confined to the registered repository.
func RemoveWorktree(ctx context.Context, repo session.LocalRepo, wtPath string, force bool) error {
	allowed := []string{repo.Root}
	if strings.TrimSpace(repo.Worktrees) != "" {
		allowed = append(allowed, repo.Worktrees)
	}
	// Also allow existing worktree paths reported by git worktree list for this repo.
	live, err := ListWorktrees(ctx, repo)
	if err != nil {
		return err
	}
	var matched *WorktreeInfo
	reqResolved := evalSymlinksAllowMissing(wtPath)
	for i := range live {
		if samePath(evalSymlinksAllowMissing(live[i].Path), reqResolved) {
			matched = &live[i]
			break
		}
	}
	if matched == nil {
		if _, err := ConfinePath(wtPath, allowed...); err != nil {
			return err
		}
		return fmt.Errorf("worktree %q is not registered in git worktree list", wtPath)
	}
	if matched.IsMain {
		return errors.New("cannot remove the main repository checkout")
	}
	args := []string{"worktree", "remove"}
	if force {
		args = append(args, "--force")
	}
	args = append(args, matched.Path)
	if _, err := runGit(ctx, repo.Root, args...); err != nil {
		return fmt.Errorf("git worktree remove: %w", err)
	}
	return nil
}

// ResolveRepoWorktree verifies that targetWorktree belongs to repo (either from git worktree list
// or confined to repo root/worktrees) and rejects path traversal outside registered boundaries.
func ResolveRepoWorktree(ctx context.Context, repo session.LocalRepo, targetWorktree string) (string, error) {
	if strings.TrimSpace(targetWorktree) == "" {
		return evalSymlinksAllowMissing(repo.Root), nil
	}
	live, err := ListWorktrees(ctx, repo)
	if err != nil {
		return "", err
	}
	reqResolved := evalSymlinksAllowMissing(targetWorktree)
	for _, wt := range live {
		if samePath(evalSymlinksAllowMissing(wt.Path), reqResolved) {
			return evalSymlinksAllowMissing(wt.Path), nil
		}
	}
	return "", fmt.Errorf("worktree %q is outside registered repository %q", targetWorktree, repo.Key)
}

func runGit(ctx context.Context, dir string, args ...string) (string, error) {
	cmd := exec.CommandContext(ctx, "git", args...)
	cmd.Dir = dir
	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		msg := strings.TrimSpace(stderr.String())
		if msg == "" {
			msg = err.Error()
		}
		return "", errors.New(msg)
	}
	return stdout.String(), nil
}
