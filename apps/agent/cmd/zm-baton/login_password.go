package main

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"os"
	"os/signal"
	"strings"
)

// passwordSource says how `zm-baton login` gets a login name and password on a server that requires
// sign-in (docs/stage1/auth.md), or nil for a code approved on the Web:
//  1. --web: nil.
//  2. --password-stdin: the first line of standard input, for --user. For a script; nothing is asked.
//  3. A terminal: asked there, the password without echo. Asked only once the server says it
//     requires sign-in, so a local server asks nothing.
//  4. Otherwise (no terminal, such as a pipe): nil, so the code is shown instead.
func passwordSource(stdin io.Reader, stdout io.Writer, user string, web, fromStdin bool) (func() (string, string, error), error) {
	switch {
	case web && fromStdin:
		return nil, errors.New("--web and --password-stdin cannot go together")
	case web:
		return nil, nil
	case fromStdin:
		if user == "" {
			return nil, errors.New("--password-stdin needs --user")
		}
		return func() (string, string, error) {
			line, err := bufio.NewReader(stdin).ReadString('\n')
			password := strings.TrimRight(line, "\r\n")
			if password == "" {
				if err != nil && err != io.EOF {
					return "", "", err
				}
				return "", "", errors.New("no password on standard input")
			}
			return user, password, nil
		}, nil
	}
	in, ok := stdin.(*os.File)
	if !ok || !isTerminal(in) {
		return nil, nil
	}
	return func() (string, string, error) { return askInTerminal(in, stdout, user) }, nil
}

// askInTerminal asks the login name (unless given) and the password, the way the Web screen does.
func askInTerminal(in *os.File, out io.Writer, user string) (string, string, error) {
	r := bufio.NewReader(in)
	fmt.Fprintln(out, "이 서버는 로그인을 요구한다. 웹 화면에서 쓰는 아이디와 비밀번호로 이 기기를 등록한다.")
	fmt.Fprintln(out, "(웹에서 코드로 허락하려면 zm-baton login --web)")
	if user == "" {
		fmt.Fprint(out, "아이디: ")
		line, err := r.ReadString('\n')
		user = strings.TrimSpace(line)
		if user == "" {
			if err != nil && err != io.EOF {
				return "", "", err
			}
			return "", "", errors.New("아이디를 넣지 않았다")
		}
	}
	fmt.Fprint(out, "비밀번호(입력해도 화면에 보이지 않는다): ")
	password, err := readHidden(in, r)
	fmt.Fprintln(out)
	if err != nil {
		return "", "", err
	}
	if password == "" {
		return "", "", errors.New("비밀번호를 넣지 않았다")
	}
	return user, password, nil
}

// readHidden reads one line with the terminal's echo off, and turns the echo back on even when the
// person presses Ctrl+C: the console keeps its mode after this process ends.
func readHidden(in *os.File, r *bufio.Reader) (string, error) {
	restore, err := echoOff(in)
	if err != nil {
		return "", fmt.Errorf("could not hide the password as it is typed (%v); use zm-baton login --web", err)
	}
	interrupted := make(chan os.Signal, 1)
	signal.Notify(interrupted, os.Interrupt)
	done := make(chan struct{})
	go func() {
		select {
		case <-interrupted:
			restore()
			os.Exit(130)
		case <-done:
		}
	}()
	line, err := r.ReadString('\n')
	close(done)
	signal.Stop(interrupted)
	restore()
	if err != nil && err != io.EOF {
		return "", err
	}
	return strings.TrimRight(line, "\r\n"), nil
}
