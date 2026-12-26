package httpapi

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/cloudflare/circl/sign/mldsa/mldsa65"
	"github.com/jackc/pgx/v5/pgxpool"
	"golang.org/x/time/rate"

	"github.com/rapierxbox/aime/backend/internal/auth"
	"github.com/rapierxbox/aime/backend/internal/billing"
	"github.com/rapierxbox/aime/backend/internal/blobs"
	"github.com/rapierxbox/aime/backend/internal/config"
	"github.com/rapierxbox/aime/backend/internal/encode"
	"github.com/rapierxbox/aime/backend/internal/metrics"
	"github.com/rapierxbox/aime/backend/internal/testdb"
)

const testPassword = "correct horse battery"

type logBuffer struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (l *logBuffer) Write(p []byte) (int, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.b.Write(p)
}

func (l *logBuffer) String() string {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.b.String()
}

type testAPI struct {
	*Server
	t       *testing.T
	url     string
	db      *pgxpool.Pool
	logs    *logBuffer
	blobDir string
}

// newTestAPI is the whole api on a fresh database, with the stub encoder and without rate limits
func newTestAPI(t *testing.T, change func(*config.Config)) *testAPI {
	t.Helper()
	st, pool := testdb.Open(t)
	cfg := &config.Config{
		MaxBackupMB: 1, BackupMaxVersions: 10, BackupTimeout: time.Minute, BackupConcurrency: 4,
		AuthConcurrency: 4, InferConcurrency: 2, InferTimeout: 10 * time.Second,
	}
	if change != nil {
		change(cfg)
	}
	enc, err := encode.Open(encode.Config{Backend: "stub"})
	if err != nil {
		t.Fatal(err)
	}
	blobDir := t.TempDir()
	dir, err := blobs.Open(blobDir)
	if err != nil {
		t.Fatal(err)
	}
	logs := &logBuffer{}
	s := New(cfg, st, slog.New(slog.NewJSONHandler(logs, nil)), metrics.New(), enc, billing.NewLedger(st, billing.DefaultPricing, cfg.BillingEnforce), dir)
	s.limitAuth, s.limitPublic = newIPLimiter(rate.Inf, 1), newIPLimiter(rate.Inf, 1)
	srv := httptest.NewServer(s.AccessLog(s.Recover(s.Routes())))
	t.Cleanup(srv.Close)
	return &testAPI{Server: s, t: t, url: srv.URL, db: pool, logs: logs, blobDir: blobDir}
}

type obj map[string]any

// do sends body as json, or as it is when it is a []byte
func (a *testAPI) do(method, path, token string, body any, headers ...string) (int, obj) {
	a.t.Helper()
	raw, ok := body.([]byte)
	if !ok && body != nil {
		var err error
		if raw, err = json.Marshal(body); err != nil {
			a.t.Fatal(err)
		}
	}
	req, err := http.NewRequest(method, a.url+path, bytes.NewReader(raw))
	if err != nil {
		a.t.Fatal(err)
	}
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	for i := 0; i+1 < len(headers); i += 2 {
		req.Header.Set(headers[i], headers[i+1])
	}
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		a.t.Error(err)
		return 0, nil
	}
	defer func() { _ = res.Body.Close() }()
	out, _ := io.ReadAll(res.Body)
	var m obj
	_ = json.Unmarshal(out, &m)
	return res.StatusCode, m
}

func (a *testAPI) want(status int, method, path, token string, body any, headers ...string) obj {
	a.t.Helper()
	got, res := a.do(method, path, token, body, headers...)
	if got != status {
		a.t.Fatalf("%s %s: got %d %v, want %d", method, path, got, res, status)
	}
	return res
}

func (a *testAPI) exec(query string, args ...any) {
	a.t.Helper()
	if _, err := a.db.Exec(context.Background(), query, args...); err != nil {
		a.t.Fatal(err)
	}
}

func (a *testAPI) blobFiles() []string {
	a.t.Helper()
	files, err := filepath.Glob(filepath.Join(a.blobDir, "*", "*"))
	if err != nil {
		a.t.Fatal(err)
	}
	return files
}

func (a *testAPI) balance(id int64) (balance int64) {
	a.t.Helper()
	if err := a.db.QueryRow(context.Background(), "SELECT balance_microcredits FROM accounts WHERE id = $1", id).Scan(&balance); err != nil {
		a.t.Fatal(err)
	}
	return balance
}

// --- accounts and devices ---

type testDevice struct {
	account int64
	email   string
	id      int64
	key     *mldsa65.PrivateKey
	token   string // a session
}

func (a *testAPI) enrollmentToken(email, password string) string {
	a.t.Helper()
	res := a.want(200, "POST", "/v1/auth/password", "", obj{"email": email, "password": password})
	return res["enrollment_token"].(string)
}

func newDeviceKey(t *testing.T) ([]byte, *mldsa65.PrivateKey) {
	t.Helper()
	pub, key, err := mldsa65.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	raw, err := pub.MarshalBinary()
	if err != nil {
		t.Fatal(err)
	}
	return raw, key
}

// signUp creates an account and logs its first device in
func (a *testAPI) signUp() testDevice {
	a.t.Helper()
	email := strings.ToLower(rand.Text()) + "@example.com"
	res := a.want(201, "POST", "/v1/accounts", "", obj{"email": email, "password": testPassword})
	d := testDevice{account: int64(res["account_id"].(float64)), email: email}
	return a.addDevice(d)
}

func (a *testAPI) addDevice(d testDevice) testDevice {
	a.t.Helper()
	pub, key := newDeviceKey(a.t)
	res := a.want(201, "POST", "/v1/devices", "", obj{"enrollment_token": a.enrollmentToken(d.email, testPassword), "name": "laptop", "public_key": pub})
	d.id, d.key = int64(res["device_id"].(float64)), key
	d.token = a.want(200, "POST", "/v1/auth/verify", "", a.solve(d))["token"].(string)
	return d
}

// solve asks for a challenge and returns the verify request for it
func (a *testAPI) solve(d testDevice) obj {
	a.t.Helper()
	res := a.want(201, "POST", "/v1/auth/challange", "", obj{"device_id": d.id})
	var nonce []byte
	if err := json.Unmarshal(fmt.Appendf(nil, "%q", res["nonce"]), &nonce); err != nil {
		a.t.Fatal(err)
	}
	return obj{"challange_id": res["challange_id"], "nonce": nonce, "signature": sign(a.t, d.key, nonce)}
}

func sign(t *testing.T, key *mldsa65.PrivateKey, nonce []byte) []byte {
	t.Helper()
	sig := make([]byte, mldsa65.SignatureSize)
	if err := mldsa65.SignTo(key, nonce, []byte(auth.ChallengeContext), true, sig); err != nil {
		t.Fatal(err)
	}
	return sig
}

// parallel runs fn n times at once and counts the statuses
func parallel(n int, fn func() int) map[int]int {
	var mu sync.Mutex
	var wg sync.WaitGroup
	start := make(chan struct{})
	got := map[int]int{}
	for range n {
		wg.Go(func() {
			<-start
			status := fn()
			mu.Lock()
			got[status]++
			mu.Unlock()
		})
	}
	close(start)
	wg.Wait()
	return got
}
