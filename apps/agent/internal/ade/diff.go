package ade

import (
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"

	"github.com/hanumoka/zm-baton/apps/agent/internal/session"
)

const maxDiffBytes = 128 << 10 // 128 KiB cap for diff/preview responses

// ChangedFile represents one file from `git status --porcelain=v1 -uall`.
type ChangedFile struct {
	Path      string `json:"path"`
	Status    string `json:"status"`
	Untracked bool   `json:"untracked"`
}

// DiffResponse returns the live changed file list and unified diff for a worktree.
type DiffResponse struct {
	WorktreePath string        `json:"worktree_path"`
	Files        []ChangedFile `json:"files"`
	SelectedFile string        `json:"selected_file,omitempty"`
	Diff         string        `json:"diff"`
	Truncated    bool          `json:"truncated"`
}

// StatusAndDiff reads the live changed file list and unified git diff for a confined worktree.
// Rejects `..` path traversal and `.git/` internal paths.
func StatusAndDiff(ctx context.Context, repo session.LocalRepo, worktreePath, selectedFile string) (DiffResponse, error) {
	wtDir, err := ResolveRepoWorktree(ctx, repo, worktreePath)
	if err != nil {
		return DiffResponse{}, err
	}
	statusOut, err := runGit(ctx, wtDir, "status", "--porcelain=v1", "-uall")
	if err != nil {
		return DiffResponse{}, fmt.Errorf("git status: %w", err)
	}
	files := parsePorcelainStatus(statusOut)
	res := DiffResponse{WorktreePath: wtDir, Files: files}

	cleanFile := strings.TrimSpace(selectedFile)
	if cleanFile != "" {
		if err := validateRelativeRepoFile(wtDir, cleanFile); err != nil {
			return DiffResponse{}, err
		}
		res.SelectedFile = cleanFile
	}

	var diffText string
	if cleanFile != "" && isUntracked(files, cleanFile) {
		diffText, res.Truncated, err = readUntrackedPreview(wtDir, cleanFile)
		if err != nil {
			return DiffResponse{}, err
		}
	} else {
		args := []string{"diff", "HEAD"}
		if cleanFile != "" {
			args = append(args, "--", cleanFile)
		}
		raw, derr := runGit(ctx, wtDir, args...)
		if derr != nil {
			// Fresh repo with no HEAD commit yet: fall back to plain `git diff`.
			fallbackArgs := []string{"diff"}
			if cleanFile != "" {
				fallbackArgs = append(fallbackArgs, "--", cleanFile)
			}
			raw, derr = runGit(ctx, wtDir, fallbackArgs...)
			if derr != nil {
				return DiffResponse{}, fmt.Errorf("git diff: %w", derr)
			}
		}
		if len(raw) > maxDiffBytes {
			diffText = raw[:maxDiffBytes]
			res.Truncated = true
		} else {
			diffText = raw
		}
	}
	res.Diff = diffText
	return res, nil
}

func validateRelativeRepoFile(wtDir, rel string) error {
	if filepath.IsAbs(rel) || strings.HasPrefix(rel, "/") || strings.HasPrefix(rel, `\`) {
		return errors.New("file path must be relative to the worktree")
	}
	cleaned := filepath.Clean(rel)
	if cleaned == "." || cleaned == ".." || strings.HasPrefix(cleaned, ".."+string(filepath.Separator)) {
		return errors.New("file path must not escape the worktree")
	}
	slash := filepath.ToSlash(cleaned)
	for _, seg := range strings.Split(slash, "/") {
		if strings.EqualFold(seg, ".git") {
			return errors.New("access to .git internals is forbidden")
		}
	}
	_, err := ConfinePath(filepath.Join(wtDir, cleaned), wtDir)
	return err
}

func parsePorcelainStatus(raw string) []ChangedFile {
	var files []ChangedFile
	for _, line := range strings.Split(strings.ReplaceAll(raw, "\r\n", "\n"), "\n") {
		if len(line) < 4 {
			continue
		}
		code := line[:2]
		path := strings.TrimSpace(line[3:])
		// Handle rename lines `old -> new`.
		if idx := strings.Index(path, " -> "); idx >= 0 {
			path = strings.TrimSpace(path[idx+4:])
		}
		path = strings.Trim(path, `"`)
		if path == "" {
			continue
		}
		files = append(files, ChangedFile{
			Path:      path,
			Status:    strings.TrimSpace(code),
			Untracked: code == "??",
		})
	}
	return files
}

func isUntracked(files []ChangedFile, target string) bool {
	norm := filepath.ToSlash(filepath.Clean(target))
	for _, f := range files {
		if f.Untracked && filepath.ToSlash(filepath.Clean(f.Path)) == norm {
			return true
		}
	}
	return false
}

func readUntrackedPreview(wtDir, rel string) (string, bool, error) {
	full, err := ConfinePath(filepath.Join(wtDir, rel), wtDir)
	if err != nil {
		return "", false, err
	}
	f, err := os.Open(full)
	if err != nil {
		return "", false, err
	}
	defer f.Close()
	data, err := io.ReadAll(io.LimitReader(f, maxDiffBytes+1))
	if err != nil {
		return "", false, err
	}
	truncated := len(data) > maxDiffBytes
	if truncated {
		data = data[:maxDiffBytes]
	}
	var b strings.Builder
	b.WriteString("--- /dev/null\n")
	b.WriteString("+++ b/" + filepath.ToSlash(rel) + "\n")
	for _, line := range strings.Split(strings.ReplaceAll(string(data), "\r\n", "\n"), "\n") {
		b.WriteString("+" + line + "\n")
	}
	return b.String(), truncated, nil
}
