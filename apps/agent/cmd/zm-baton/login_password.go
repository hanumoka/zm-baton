package main

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"os"
	"os/signal"
	"strings"
	"sync"
)

// passwordSource says how `zm-baton login` gets a login name and password on a server that requires
// sign-in (docs/stage1/auth.md), or nil for a code approved on the Web:
//  1. --web: nil.
//  2. --password-stdin: the first line of standard input, for --user. For a script; if it is a
//     terminal after all, the line is read without echo.
//  3. A terminal: asked there, the password without echo. Asked only once the server says it
//     requires sign-in, so a local server asks nothing.
//  4. Otherwise (a pipe, a file, /dev/null): nil, so the code is shown instead.
func passwordSource(stdin io.Reader, stdout io.Writer, user string, web, fromStdin bool) (func() (string, string, error), error) {
	in, _ := stdin.(*os.File)
	terminal := in != nil && isTerminal(in)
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
			var password string
			var err error
			if terminal {
				password, err = readHidden(in, stdout, "비밀번호(입력해도 화면에 보이지 않는다): ", bufio.NewReader(in))
			} else {
				password, err = firstLine(bufio.NewReader(stdin))
			}
			if err != nil {
				return "", "", err
			}
			if password == "" {
				return "", "", errors.New("no password on standard input")
			}
			return user, password, nil
		}, nil
	case !terminal:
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
		line, err := firstLine(r)
		if err != nil {
			return "", "", err
		}
		if user = strings.TrimSpace(line); user == "" {
			return "", "", errors.New("아이디를 넣지 않았다")
		}
	}
	password, err := readHidden(in, out, "비밀번호(입력해도 화면에 보이지 않는다): ", r)
	if err != nil {
		return "", "", err
	}
	if password == "" {
		return "", "", errors.New("비밀번호를 넣지 않았다")
	}
	return user, password, nil
}

// firstLine reads one line without its line ending; the end of input after some text is that line.
func firstLine(r *bufio.Reader) (string, error) {
	line, err := r.ReadString('\n')
	if err != nil && (err != io.EOF || line == "") {
		if err == io.EOF {
			return "", nil
		}
		return "", err
	}
	return strings.TrimRight(line, "\r\n"), nil
}

// readHidden reads one line with the terminal's echo off, in this order, so nothing typed is shown
// and the terminal never stays without echo:
//  1. Ctrl+C is caught first: from then on it restores the terminal before the process ends.
//  2. The echo goes off, and only then the prompt appears.
//  3. After the line, the terminal's own earlier mode comes back, and only then is Ctrl+C let go.
func readHidden(in *os.File, out io.Writer, prompt string, r *bufio.Reader) (string, error) {
	var mu sync.Mutex
	restore := func() {}
	interrupted := make(chan os.Signal, 1)
	signal.Notify(interrupted, os.Interrupt)
	done := make(chan struct{})
	go func() {
		select {
		case <-interrupted:
			mu.Lock()
			restore()
			fmt.Fprintln(out)
			os.Exit(130)
		case <-done:
		}
	}()
	defer func() {
		close(done)
		signal.Stop(interrupted)
	}()
	mu.Lock()
	back, err := echoOff(in)
	if err == nil {
		restore = back
	}
	mu.Unlock()
	if err != nil {
		return "", fmt.Errorf("could not hide the password as it is typed (%v); use zm-baton login --web", err)
	}
	fmt.Fprint(out, prompt)
	line, err := firstLine(r)
	mu.Lock()
	restore()
	restore = func() {}
	mu.Unlock()
	fmt.Fprintln(out)
	return line, err
}
