package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"os/signal"
	"strings"

	"github.com/hanumoka/zm-baton/apps/agent/internal/ade"
	"github.com/hanumoka/zm-baton/apps/agent/internal/session"
)

func adeCmd(args []string, stdout, stderr io.Writer) error {
	if len(args) == 0 || args[0] != "serve" {
		return errors.New("usage: zm-baton ade serve [--addr 127.0.0.1:18082] [--allowed-origins URL,...]")
	}
	fs := flag.NewFlagSet("ade serve", flag.ContinueOnError)
	fs.SetOutput(stderr)
	addr := fs.String("addr", "127.0.0.1:18082", "loopback-only address for the local ADE server")
	originsRaw := fs.String("allowed-origins", "", "comma-separated allowed Origin URLs")
	if err := fs.Parse(args[1:]); err != nil {
		return err
	}
	if err := ade.ValidateLoopbackAddr(*addr); err != nil {
		return err
	}
	dir, err := session.Dir()
	if err != nil {
		return err
	}
	token, tokenPath, err := ade.EnsureSessionToken(dir)
	if err != nil {
		return err
	}
	var allowedOrigins []string
	if strings.TrimSpace(*originsRaw) != "" {
		for _, part := range strings.Split(*originsRaw, ",") {
			if p := strings.TrimSpace(part); p != "" {
				allowedOrigins = append(allowedOrigins, p)
			}
		}
	}
	terms := ade.NewTerminalManager(func(ctx context.Context, adeSessionID, _ string) {
		syncCtx, cancel := context.WithTimeout(ctx, session.DefaultTerminalSyncTimeout)
		defer cancel()
		_, _ = session.NotifyTerminalAnswered(syncCtx, dir, "claude_code", adeSessionID)
	})
	srv, err := ade.NewLocalServer(ade.ServerConfig{
		Addr:           *addr,
		ConfigDir:      dir,
		Token:          token,
		AllowedOrigins: allowedOrigins,
		Terminals:      terms,
	})
	if err != nil {
		return err
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt)
	defer stop()
	fmt.Fprintf(stdout, "zm-baton local ADE listening on http://%s (token file: %s)\n", *addr, tokenPath)
	return srv.ListenAndServe(ctx)
}
