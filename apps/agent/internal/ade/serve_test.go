package ade

import (
	"context"
	"io"
	"testing"
	"time"
)

// blockingPTY reads nothing until it is closed.
type blockingPTY struct{ closed chan struct{} }

func (p *blockingPTY) Read([]byte) (int, error) {
	<-p.closed
	return 0, io.EOF
}
func (p *blockingPTY) Write(b []byte) (int, error)    { return len(b), nil }
func (p *blockingPTY) Resize(cols, rows uint16) error { return nil }
func (p *blockingPTY) Wait() error {
	<-p.closed
	return nil
}
func (p *blockingPTY) Close() error {
	select {
	case <-p.closed:
	default:
		close(p.closed)
	}
	return nil
}
func (p *blockingPTY) PID() int { return 4242 }

// Serve returns only after every terminal is closed: `ade serve` ends right after it, and a terminal
// closed later would be left running.
func TestServeClosesEveryTerminalBeforeItReturns(t *testing.T) {
	pty := &blockingPTY{closed: make(chan struct{})}
	tm := NewTerminalManager(nil)
	tm.startPTY = func(PTYSpec) (PTY, error) { return pty, nil }
	if _, err := tm.Spawn("git:abc", t.TempDir(), "shell", "", 80, 24); err != nil {
		t.Fatalf("spawn: %v", err)
	}
	srv, err := NewLocalServer(ServerConfig{Token: "serve-test-token", Terminals: tm})
	if err != nil {
		t.Fatal(err)
	}
	ln, err := Listen("127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- srv.Serve(ctx, ln) }()
	cancel()
	select {
	case err := <-done:
		if err != nil {
			t.Fatalf("serve: %v", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("serve did not return")
	}
	select {
	case <-pty.closed:
	default:
		t.Fatal("serve returned with a terminal still open")
	}
}

func TestListenRefusesOtherHosts(t *testing.T) {
	if _, err := Listen("0.0.0.0:0"); err == nil {
		t.Fatal("listen on 0.0.0.0 was allowed")
	}
}
