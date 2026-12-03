package session

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"
)

// authServer fakes the sign-in endpoints a server offers (docs/stage1/auth.md). The tokens are synthetic.
type authServer struct {
	mu       sync.Mutex
	mode     string
	polls    []string // what each poll answers, in order; "" hands the token over
	seen     []string // method, path and Authorization of every request
	approved bool
	// password, when set, is the one sign-in accepts; device calls then need its cookie and CSRF token.
	password  string
	signedOut bool
	// redirectTo, when set, answers the sign-in with a 307 to it; logoutFails answers sign-out with 500.
	redirectTo  string
	logoutFails bool
}

const fakeToken = "zmbd_synthetic-device-token"

func (s *authServer) handler(t *testing.T) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		s.mu.Lock()
		defer s.mu.Unlock()
		s.seen = append(s.seen, r.Method+" "+r.URL.Path+" "+r.Header.Get("Authorization"))
		w.Header().Set("Content-Type", "application/json")
		if s.password != "" && r.Method == http.MethodPost && strings.HasPrefix(r.URL.Path, "/api/devices") {
			if c, err := r.Cookie("zmb_login"); err != nil || c.Value != "synthetic-login" || r.Header.Get("X-CSRF-Token") != "csrf-synthetic" {
				w.WriteHeader(http.StatusUnauthorized)
				_, _ = w.Write([]byte(`{"message":"로그인이 필요하다"}`))
				return
			}
		}
		switch {
		case r.Method == http.MethodPost && r.URL.Path == "/api/auth/login" && s.redirectTo != "":
			http.Redirect(w, r, s.redirectTo+"/api/auth/login", http.StatusTemporaryRedirect)
		case r.Method == http.MethodPost && r.URL.Path == "/api/auth/logout" && s.logoutFails:
			w.WriteHeader(http.StatusInternalServerError)
		case r.Method == http.MethodPost && r.URL.Path == "/api/auth/login":
			var body map[string]string
			_ = json.NewDecoder(r.Body).Decode(&body)
			if s.password == "" || body["login"] != "owner" || body["password"] != s.password {
				w.WriteHeader(http.StatusUnauthorized)
				_, _ = w.Write([]byte(`{"message":"아이디나 비밀번호가 맞지 않다"}`))
				return
			}
			http.SetCookie(w, &http.Cookie{Name: "zmb_login", Value: "synthetic-login", Path: "/", HttpOnly: true})
			_, _ = w.Write([]byte(`{"mode":"required","csrf_token":"csrf-synthetic"}`))
		case r.Method == http.MethodPost && r.URL.Path == "/api/auth/logout":
			s.signedOut = r.Header.Get("X-CSRF-Token") == "csrf-synthetic"
			_, _ = w.Write([]byte(`{"mode":"required"}`))
		case r.URL.Path == "/api/auth/state" && s.mode == "":
			w.WriteHeader(http.StatusNotFound) // a server from before sign-in
		case r.URL.Path == "/api/auth/state":
			_, _ = w.Write([]byte(`{"mode":"` + s.mode + `","secure":false}`))
		case r.Method == http.MethodPost && r.URL.Path == "/api/devices":
			w.WriteHeader(http.StatusCreated)
			if s.mode == "" {
				_, _ = w.Write([]byte(`{"device_id":"dev_new"}`))
				return
			}
			_, _ = w.Write([]byte(`{"device_id":"dev_new","device_token":"` + fakeToken + `"}`))
		case r.Method == http.MethodPost && r.URL.Path == "/api/devices/dev_old/token":
			_, _ = w.Write([]byte(`{"device_id":"dev_old","device_token":"` + fakeToken + `"}`))
		case r.Method == http.MethodPost && r.URL.Path == "/api/device-logins":
			var body map[string]string
			_ = json.NewDecoder(r.Body).Decode(&body)
			if body["name"] == "" {
				t.Errorf("device login without a name: %v", body)
			}
			_, _ = w.Write([]byte(`{"device_code":"zmbc_synthetic","user_code":"BCDF-GHJK","verification_path":"/#me",
				"verification_path_complete":"/#me?device_login=BCDF-GHJK","expires_in":600,"interval":2}`))
		case r.Method == http.MethodPost && r.URL.Path == "/api/device-logins/token":
			next := "authorization_pending"
			if len(s.polls) > 0 {
				next, s.polls = s.polls[0], s.polls[1:]
			}
			if next == "" {
				_, _ = w.Write([]byte(`{"device_id":"dev_old","device_token":"` + fakeToken + `"}`))
				return
			}
			w.WriteHeader(http.StatusBadRequest)
			_, _ = w.Write([]byte(`{"error":"` + next + `"}`))
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}
}

func startAuthServer(t *testing.T, mode string, polls ...string) (*authServer, string) {
	s := &authServer{mode: mode, polls: polls}
	srv := httptest.NewServer(s.handler(t))
	t.Cleanup(srv.Close)
	return s, srv.URL
}

func TestLoginOnALocalServerRegistersADeviceAndKeepsItsToken(t *testing.T) {
	_, url := startAuthServer(t, "local")
	var shown bytes.Buffer
	res, err := Login(context.Background(), LoginOptions{Server: url, Name: "pc", OS: "windows", Show: &shown})
	if err != nil {
		t.Fatal(err)
	}
	if res.Config != (Config{url, "dev_new", fakeToken}) || res.Rekeyed || res.Mode != "local" {
		t.Fatalf("login = %+v", res)
	}
	if strings.Contains(shown.String(), fakeToken) {
		t.Fatal("the token was shown")
	}
}

func TestLoginGivesASavedDeviceWithoutATokenATokenForItself(t *testing.T) {
	s, url := startAuthServer(t, "local")
	res, err := Login(context.Background(), LoginOptions{Server: url, Name: "pc", Existing: &Config{Server: url, DeviceID: "dev_old"}})
	if err != nil {
		t.Fatal(err)
	}
	if !res.Rekeyed || res.Config.DeviceID != "dev_old" || res.Config.DeviceToken != fakeToken {
		t.Fatalf("login = %+v", res)
	}
	// --force registers a new device instead, and a saved login of another server is not reused.
	for _, opt := range []LoginOptions{
		{Server: url, Name: "pc", Existing: &Config{Server: url, DeviceID: "dev_old"}, Force: true},
		{Server: url, Name: "pc", Existing: &Config{Server: "http://elsewhere", DeviceID: "dev_old"}},
	} {
		res, err := Login(context.Background(), opt)
		if err != nil || res.Rekeyed || res.Config.DeviceID != "dev_new" {
			t.Fatalf("login %+v = %+v, %v", opt, res, err)
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if strings.Join(s.seen, "\n") == "" {
		t.Fatal("no request")
	}
}

func TestLoginOnAServerFromBeforeTokensRegistersAsBefore(t *testing.T) {
	_, url := startAuthServer(t, "")
	res, err := Login(context.Background(), LoginOptions{Server: url, Name: "pc", Existing: &Config{Server: url, DeviceID: "dev_gone"}})
	if err != nil {
		t.Fatal(err)
	}
	if res.Config.DeviceID != "dev_new" || res.Config.DeviceToken != "" {
		t.Fatalf("login = %+v", res)
	}
}

func TestLoginOnARequiredServerShowsTheCodeAndWaitsForTheApproval(t *testing.T) {
	_, url := startAuthServer(t, "required", "authorization_pending", "slow_down", "")
	var shown bytes.Buffer
	var waits []time.Duration
	res, err := Login(context.Background(), LoginOptions{
		Server: url, Name: "pc", OS: "windows", Existing: &Config{Server: url, DeviceID: "dev_old"}, Show: &shown,
		Sleep: func(_ context.Context, d time.Duration) error { waits = append(waits, d); return nil },
	})
	if err != nil {
		t.Fatal(err)
	}
	if res.Config != (Config{url, "dev_old", fakeToken}) || !res.Rekeyed || res.Mode != "required" {
		t.Fatalf("login = %+v", res)
	}
	out := shown.String()
	for _, want := range []string{url + "/#me?device_login=BCDF-GHJK", "코드: BCDF-GHJK", "연결 허락"} {
		if !strings.Contains(out, want) {
			t.Errorf("shown lacks %q:\n%s", want, out)
		}
	}
	if strings.Contains(out, fakeToken) || strings.Contains(out, "zmbc_") {
		t.Fatal("a secret was shown")
	}
	// RFC 8628 3.5: slow_down adds five seconds to the interval.
	if len(waits) != 3 || waits[0] != 2*time.Second || waits[1] != 2*time.Second || waits[2] != 7*time.Second {
		t.Fatalf("waits = %v", waits)
	}
}

func TestLoginOnARequiredServerStopsWhenDeniedOrExpired(t *testing.T) {
	for code, want := range map[string]string{"access_denied": "거절", "expired_token": "기한", "invalid_grant": "invalid_grant"} {
		_, url := startAuthServer(t, "required", code)
		_, err := Login(context.Background(), LoginOptions{
			Server: url, Name: "pc", Sleep: func(context.Context, time.Duration) error { return nil },
		})
		if err == nil || !strings.Contains(err.Error(), want) {
			t.Errorf("%s: err = %v", code, err)
		}
	}
}

func TestTheDeviceTokenGoesOnTheDevicesCallsAndNeverInPlaceOfASessionToken(t *testing.T) {
	s, url := startAuthServer(t, "required")
	client, err := ClientFor(Config{Server: url, DeviceID: "dev_new", DeviceToken: fakeToken}, time.Second)
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	_, _ = client.Register(ctx, RegisterRequest{DeviceID: "dev_new", Executor: "claude_code", ExecutorSessionID: "s"})
	_, _ = client.Send(ctx, "ses_1", "zmbs_session", nil)
	_, _ = client.AddRepository(ctx, "dev_new", LocalRepo{Key: "git:abc", Name: "demo"})
	var sink bytes.Buffer
	_, _ = client.Export(ctx, &sink)
	plain, err := NewClient(url, time.Second)
	if err != nil {
		t.Fatal(err)
	}
	_, _ = plain.Register(ctx, RegisterRequest{DeviceID: "dev_new", Executor: "claude_code", ExecutorSessionID: "s"})
	s.mu.Lock()
	defer s.mu.Unlock()
	want := []string{
		"POST /api/sessions Bearer " + fakeToken,
		"POST /api/sessions/ses_1/events Bearer zmbs_session",
		"POST /api/devices/dev_new/repositories Bearer " + fakeToken,
		"GET /api/export Bearer " + fakeToken,
		"POST /api/sessions ",
	}
	if strings.Join(s.seen, "\n") != strings.Join(want, "\n") {
		t.Fatalf("requests:\n%s\nwant:\n%s", strings.Join(s.seen, "\n"), strings.Join(want, "\n"))
	}
}

func TestConfigKeepsTheTokenAndReadsAConfigFromBeforeTokens(t *testing.T) {
	dir := t.TempDir()
	if err := SaveConfig(dir, Config{Server: "http://127.0.0.1:18081", DeviceID: "dev_a", DeviceToken: fakeToken}); err != nil {
		t.Fatal(err)
	}
	got, err := LoadConfig(dir)
	if err != nil || got.DeviceToken != fakeToken {
		t.Fatalf("load = %+v, %v", got, err)
	}
	if err := writeFileAtomic(dir+"/config.json", []byte(`{"server":"http://127.0.0.1:18081","device_id":"dev_old"}`)); err != nil {
		t.Fatal(err)
	}
	got, err = LoadConfig(dir)
	if err != nil || got.DeviceID != "dev_old" || got.DeviceToken != "" {
		t.Fatalf("old config = %+v, %v", got, err)
	}
}

func TestLoginWithAPasswordRegistersTheDeviceInThePersonsNameAndSignsOut(t *testing.T) {
	s, url := startAuthServer(t, "required")
	s.password = "synthetic password 1"
	asked := 0
	ask := func() (string, string, error) { asked++; return "owner", "synthetic password 1", nil }
	var shown bytes.Buffer
	res, err := Login(context.Background(), LoginOptions{Server: url, Name: "pc", OS: "windows", Show: &shown, Password: ask})
	if err != nil {
		t.Fatal(err)
	}
	if res.Config != (Config{url, "dev_new", fakeToken}) || res.Rekeyed || asked != 1 || !s.signedOut {
		t.Fatalf("login = %+v, asked %d, signed out %v", res, asked, s.signedOut)
	}
	if strings.Contains(shown.String(), "device_login") || strings.Join(s.seen, "\n") != strings.Join([]string{
		"GET /api/auth/state ", "POST /api/auth/login ", "POST /api/devices ", "POST /api/auth/logout ",
	}, "\n") {
		t.Fatalf("calls:\n%s\nshown: %s", strings.Join(s.seen, "\n"), shown.String())
	}

	// A saved device without a token gets one for itself, in the person's name.
	s.seen, s.signedOut = nil, false
	res, err = Login(context.Background(), LoginOptions{Server: url, Name: "pc", Existing: &Config{Server: url, DeviceID: "dev_old"}, Password: ask})
	if err != nil || res.Config != (Config{url, "dev_old", fakeToken}) || !res.Rekeyed || !s.signedOut {
		t.Fatalf("rekey = %+v, %v, signed out %v", res, err, s.signedOut)
	}
}

func TestAWrongPasswordStopsBeforeAnyDeviceCallAndIsNotTakenForADeviceTokenProblem(t *testing.T) {
	s, url := startAuthServer(t, "required")
	s.password = "synthetic password 1"
	_, err := Login(context.Background(), LoginOptions{
		Server: url, Name: "pc", Password: func() (string, string, error) { return "owner", "wrong", nil },
	})
	var status *StatusError
	if err == nil || !strings.Contains(err.Error(), "로그인하지 못했다: 아이디나 비밀번호가 맞지 않다") || errors.As(err, &status) {
		t.Fatalf("err = %v", err)
	}
	for _, call := range s.seen {
		if strings.Contains(call, "/api/devices") {
			t.Fatalf("a device call after a refused sign-in: %v", s.seen)
		}
	}
}

func TestALocalServerAsksNoPassword(t *testing.T) {
	_, url := startAuthServer(t, "local")
	res, err := Login(context.Background(), LoginOptions{
		Server: url, Name: "pc", Password: func() (string, string, error) { t.Fatal("asked a password"); return "", "", nil },
	})
	if err != nil || res.Config.DeviceID != "dev_new" {
		t.Fatalf("login = %+v, %v", res, err)
	}
}

func TestASignInRedirectIsNotFollowedSoThePasswordGoesNowhereElse(t *testing.T) {
	other, otherURL := startAuthServer(t, "required")
	s, url := startAuthServer(t, "required")
	s.password, s.redirectTo = "synthetic password 1", otherURL
	_, err := Login(context.Background(), LoginOptions{
		Server: url, Name: "pc", Password: func() (string, string, error) { return "owner", "synthetic password 1", nil },
	})
	if err == nil || !strings.Contains(err.Error(), "307") {
		t.Fatalf("err = %v", err)
	}
	if len(other.seen) != 0 {
		t.Fatalf("the redirect target was called: %v", other.seen)
	}
}

func TestAPasswordGoesOverPlainHTTPToThisPCOnly(t *testing.T) {
	for base, want := range map[string]bool{
		"http://127.0.0.1:18081": true, "http://localhost:18081": true, "http://[::1]:18081": true,
		"https://baton.example.org": true, "http://baton.example.org": false, "http://192.168.0.10:18081": false,
	} {
		if got := safeForPassword(base); got != want {
			t.Errorf("safeForPassword(%s) = %v", base, got)
		}
	}
}

func TestAFailedSignOutIsSaidAndTheTokenIsKept(t *testing.T) {
	s, url := startAuthServer(t, "required")
	s.password, s.logoutFails = "synthetic password 1", true
	var shown bytes.Buffer
	res, err := Login(context.Background(), LoginOptions{
		Server: url, Name: "pc", Show: &shown, Password: func() (string, string, error) { return "owner", "synthetic password 1", nil },
	})
	if err != nil || res.Config.DeviceToken != fakeToken || !strings.Contains(shown.String(), "로그아웃하지 못했다") {
		t.Fatalf("login = %+v, %v, shown %q", res, err, shown.String())
	}
}
