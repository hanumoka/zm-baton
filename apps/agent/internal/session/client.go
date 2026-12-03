package session

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"
)

// ProtocolVersion of the session API (contract v1, "바꾸는 방법").
const ProtocolVersion = 2

// Client talks to the zm-baton server's session API.
type Client struct {
	base string
	http *http.Client
	// deviceToken is sent as `Authorization: Bearer` on the calls that carry no session token: the
	// device's own calls (registering a session, its repositories, import, export). Empty for a device
	// registered before tokens (docs/stage1/auth.md).
	deviceToken string
	// csrf is the CSRF token of a person's sign-in (SignIn), sent on every changing request while it lasts.
	csrf string
}

// NewClient checks the server URL. Credentials in the URL are refused so they never reach logs,
// and no error repeats the URL: url.Parse quotes its input, which may carry them.
func NewClient(server string, timeout time.Duration) (*Client, error) {
	u, err := url.Parse(server)
	if err != nil {
		return nil, errors.New("server URL is not a valid URL; run zm-baton login again")
	}
	if (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" {
		return nil, errors.New("server URL must look like http://host:port")
	}
	if u.User != nil || u.RawQuery != "" || u.Fragment != "" {
		return nil, errors.New("server URL must not carry user info, a query or a fragment")
	}
	return &Client{base: strings.TrimRight(u.String(), "/"), http: &http.Client{Timeout: timeout}}, nil
}

// RepositoryInfo is what the server learns about the repository: never an absolute path.
type RepositoryInfo struct {
	RepoKey string `json:"repo_key,omitempty"`
	Remote  string `json:"remote,omitempty"`
	Prefix  string `json:"prefix"`
	Branch  string `json:"branch,omitempty"`
}

// RegisterRequest is the body of POST /api/sessions.
type RegisterRequest struct {
	ProtocolVersion   int             `json:"protocol_version"`
	DeviceID          string          `json:"device_id"`
	Executor          string          `json:"executor"`
	ExecutorVersion   string          `json:"executor_version,omitempty"`
	ExecutorSessionID string          `json:"executor_session_id"`
	Repository        *RepositoryInfo `json:"repository,omitempty"`
}

// Registered is the server's answer to a registration.
type Registered struct {
	SessionID  string `json:"session_id"`
	Token      string `json:"token"`
	Reused     bool   `json:"reused"`
	StatusCard string `json:"status_card"`
	// RelayEnabled is the server's relay switch (ZM_BATON_RELAY). Off when a server leaves it out.
	RelayEnabled bool `json:"relay_enabled"`
}

// Event is one session event (contract "세션이 보내는 사건").
type Event struct {
	EventID  string         `json:"event_id"`
	LocalSeq int64          `json:"local_seq"`
	Kind     string         `json:"kind"`
	Payload  map[string]any `json:"payload"`
}

// Result counts what the server did with one batch; Reasons explain rejected events.
type Result struct {
	Stored     int      `json:"stored"`
	Duplicates int      `json:"duplicates"`
	Rejected   int      `json:"rejected"`
	Reasons    []string `json:"reasons"`
}

// StatusError is a non-2xx answer. Message is the server's reason when it gave one.
type StatusError struct {
	Op      string
	Status  int
	Message string
}

func (e *StatusError) Error() string {
	if e.Message != "" {
		return fmt.Sprintf("%s: server answered HTTP %d: %s", e.Op, e.Status, e.Message)
	}
	return fmt.Sprintf("%s: server answered HTTP %d", e.Op, e.Status)
}

// DeviceLogin is what a server gives a device that logs in: its id and its device token. An older
// server gives no token.
type DeviceLogin struct {
	DeviceID    string `json:"device_id"`
	DeviceToken string `json:"device_token"`
}

// RegisterDevice is `zm-baton login` on a server in local mode: a new device and its token.
func (c *Client) RegisterDevice(ctx context.Context, name, osName string) (DeviceLogin, error) {
	var out DeviceLogin
	err := c.do(ctx, http.MethodPost, "/api/devices", "", map[string]string{"name": name, "os": osName}, http.StatusCreated, &out, "register device")
	return out, err
}

// Register registers (or re-registers) an executor session.
func (c *Client) Register(ctx context.Context, req RegisterRequest) (Registered, error) {
	req.ProtocolVersion = ProtocolVersion
	var out Registered
	err := c.do(ctx, http.MethodPost, "/api/sessions", "", req, http.StatusCreated, &out, "register session")
	return out, err
}

// Send posts session events with the session token.
func (c *Client) Send(ctx context.Context, sessionID, token string, events []Event) (Result, error) {
	var out Result
	body := map[string]any{"protocol_version": ProtocolVersion, "events": events}
	err := c.do(ctx, http.MethodPost, "/api/sessions/"+url.PathEscape(sessionID)+"/events", token, body, http.StatusOK, &out, "send events")
	return out, err
}

// StatusCard reads the session's current status card.
func (c *Client) StatusCard(ctx context.Context, sessionID, token string) (string, error) {
	var out struct {
		StatusCard string `json:"status_card"`
	}
	err := c.do(ctx, http.MethodGet, "/api/sessions/"+url.PathEscape(sessionID)+"/status-card", token, nil, http.StatusOK, &out, "read status card")
	return out.StatusCard, err
}

// Health checks that the server answers. It sends no token: the health check needs none.
func (c *Client) Health(ctx context.Context) error {
	plain := *c
	plain.deviceToken = ""
	return plain.do(ctx, http.MethodGet, "/actuator/health", "", nil, http.StatusOK, nil, "health")
}

func (c *Client) do(ctx context.Context, method, path, token string, in any, want int, out any, op string) error {
	var body io.Reader
	if in != nil {
		data, err := json.Marshal(in)
		if err != nil {
			return fmt.Errorf("encode request: %w", err)
		}
		body = bytes.NewReader(data)
	}
	req, err := http.NewRequestWithContext(ctx, method, c.base+path, body)
	if err != nil {
		return err
	}
	req.Header.Set("Accept", "application/json")
	if in != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if token == "" {
		token = c.deviceToken
	}
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	if c.csrf != "" && method != http.MethodGet && method != http.MethodHead {
		req.Header.Set("X-CSRF-Token", c.csrf)
	}
	resp, err := c.http.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if err != nil {
		return fmt.Errorf("%s: read answer: %w", op, err)
	}
	if resp.StatusCode != want {
		// The server's own refusals carry a reason written for a person; nothing else is kept.
		var refusal struct {
			Message string `json:"message"`
		}
		_ = json.Unmarshal(data, &refusal)
		return &StatusError{Op: op, Status: resp.StatusCode, Message: oneLine(refusal.Message, 300)}
	}
	if out != nil {
		if err := json.Unmarshal(data, out); err != nil {
			return fmt.Errorf("%s: decode answer: %w", op, err)
		}
	}
	return nil
}

// oneLine keeps a server message on one line and at most max runes, so it cannot fake output.
func oneLine(s string, max int) string {
	s = strings.Join(strings.Fields(s), " ")
	if r := []rune(s); len(r) > max {
		return string(r[:max-1]) + "…"
	}
	return s
}
