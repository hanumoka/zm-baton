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

// adeCmd runs `zm-baton ade serve`. With --until-stdin-closes it stops, closing every terminal, when
// stdin ends: the desktop app holds that pipe, so the ADE it started ends with the app even when the
// app is killed, and the app never has to end a process by its number (zm-docs DEC-0281 4항).
func adeCmd(args []string, stdin io.Reader, stdout, stderr io.Writer) error {
	if len(args) == 0 || args[0] != "serve" {
		return errors.New("usage: zm-baton ade serve [--addr 127.0.0.1:18082] [--allowed-origins URL,...] [--until-stdin-closes]")
	}
	fs := flag.NewFlagSet("ade serve", flag.ContinueOnError)
	fs.SetOutput(stderr)
	addr := fs.String("addr", "127.0.0.1:18082", "loopback-only address for the local ADE server")
	originsRaw := fs.String("allowed-origins", "", "comma-separated allowed Origin URLs")
	untilStdin := fs.Bool("until-stdin-closes", false, "stop, closing every terminal, when standard input closes")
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
	// The port first, the token file second: an `ade serve` that cannot have the port must fail before
	// it replaces the token of the one that has it.
	ln, err := ade.Listen(*addr)
	if err != nil {
		return err
	}
	// One ADE per config folder, held until this process ends: an ADE of this folder running on another
	// port keeps its token file.
	release, err := ade.LockConfigDir(dir, ln.Addr().String())
	if err != nil {
		_ = ln.Close()
		return err
	}
	defer release()
	token, tokenPath, err := ade.EnsureSessionToken(dir)
	if err != nil {
		_ = ln.Close()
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
		_ = ln.Close()
		return err
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt)
	defer stop()
	if *untilStdin {
		go func() {
			_, _ = io.Copy(io.Discard, stdin)
			stop()
		}()
	}
	fmt.Fprintf(stdout, "zm-baton local ADE listening on http://%s (token file: %s)\n", *addr, tokenPath)
	return srv.Serve(ctx, ln)
}
