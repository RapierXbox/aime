package httpapi

import (
	"bytes"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/rapierxbox/aime/backend/internal/config"
)

func (a *testAPI) upload(d testDevice, size int, parent int64) (int, obj) {
	a.t.Helper()
	var headers []string
	if parent != 0 {
		headers = []string{"X-Backup-Parent", fmt.Sprint(parent)}
	}
	return a.do("POST", "/v1/backups", d.token, bytes.Repeat([]byte("x"), size), headers...)
}

func (a *testAPI) mustUpload(d testDevice, parent int64) (id, version int64) {
	a.t.Helper()
	status, res := a.upload(d, 10, parent)
	if status != 201 {
		a.t.Fatalf("upload: %d %v", status, res)
	}
	return int64(res["id"].(float64)), int64(res["version"].(float64))
}

func TestBackupChain(t *testing.T) {
	a := newTestAPI(t, nil)
	d, stranger := a.signUp(), a.signUp()

	full, _ := a.mustUpload(d, 0)
	delta, _ := a.mustUpload(d, full)
	if status, _ := a.upload(d, 10, full); status != 409 {
		t.Errorf("delta on an old version: %d, want 409", status)
	}
	if status, _ := a.upload(stranger, 10, delta); status != 400 {
		t.Errorf("delta on a backup of someone else: %d, want 400", status)
	}
	a.want(404, "GET", fmt.Sprintf("/v1/backups/%d", full), stranger.token, nil)
	a.want(404, "DELETE", fmt.Sprintf("/v1/backups/%d", delta), stranger.token, nil)

	a.want(409, "DELETE", fmt.Sprintf("/v1/backups/%d", full), d.token, nil) // the delta needs it
	a.want(409, "DELETE", "/v1/backups?before_version=2", d.token, nil)      // would leave a delta without its base
	a.want(404, "DELETE", "/v1/backups?before_version=99", d.token, nil)
	a.want(400, "DELETE", "/v1/backups?before_version=3000000000", d.token, nil) // more than int4

	compact, version := a.mustUpload(d, 0)
	if version != 3 {
		t.Errorf("version is %d, want 3", version)
	}
	res := a.want(200, "DELETE", "/v1/backups?before_version=3", d.token, nil)
	if res["deleted"].(float64) != 2 || res["freed_bytes"].(float64) != 20 {
		t.Errorf("prune: %v", res)
	}
	a.want(204, "DELETE", fmt.Sprintf("/v1/backups/%d", compact), d.token, nil)
	if _, version := a.mustUpload(d, 0); version != 4 {
		t.Errorf("version %d was handed out twice", version)
	}
	if files := a.blobFiles(); len(files) != 1 {
		t.Errorf("one backup is left but there are %d files", len(files))
	}
}

func TestUploadForAVersion(t *testing.T) {
	a := newTestAPI(t, func(c *config.Config) { c.BackupTotalCapGB = 1 })
	d := a.signUp()
	next := func() float64 { return a.want(200, "GET", "/v1/backups", d.token, nil)["next_version"].(float64) }

	if got := next(); got != 1 {
		t.Fatalf("next_version of a new account is %v", got)
	}
	a.want(409, "POST", "/v1/backups", d.token, []byte("data"), "X-Backup-Version", "2")
	a.want(400, "POST", "/v1/backups", d.token, []byte("data"), "X-Backup-Version", "0")
	got := parallel(6, func() int {
		status, _ := a.do("POST", "/v1/backups", d.token, []byte("data"), "X-Backup-Version", "1")
		return status
	})
	if got[201] != 1 || got[201]+got[409]+got[429] != 6 {
		t.Errorf("6 uploads for the same version: %v, want exactly one 201", got)
	}
	if files := a.blobFiles(); len(files) != 1 {
		t.Errorf("%d files, want 1", len(files))
	}
	// a full server is refused as such and does not use up the number
	a.exec("UPDATE backups SET size_bytes = 1 << 30")
	a.want(507, "POST", "/v1/backups", d.token, []byte("data"), "X-Backup-Version", "2")
	if got := next(); got != 2 {
		t.Errorf("next_version is %v, want 2", got)
	}
}

func TestParallelDeltasMakeOneChain(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	full, _ := a.mustUpload(d, 0)
	got := parallel(6, func() int {
		status, _ := a.upload(d, 10, full)
		return status
	})
	if got[201] != 1 || got[201]+got[409]+got[429] != 6 {
		t.Errorf("6 deltas on the same parent: %v, want exactly one 201", got)
	}
	if files := a.blobFiles(); len(files) != 2 {
		t.Errorf("%d files, want 2", len(files))
	}
}

func TestRefusedUploadsLeaveNoFile(t *testing.T) {
	a := newTestAPI(t, func(c *config.Config) { c.BackupMaxVersions = 1 })
	d := a.signUp()
	a.want(400, "POST", "/v1/backups", d.token, []byte("data"), "X-Backup-Checksum", strings.Repeat("0", 64))
	a.want(400, "POST", "/v1/backups", d.token, []byte("data"), "X-Backup-Parent", "123")
	a.want(400, "POST", "/v1/backups", d.token, []byte("data"), "X-Backup-Meta", "[1]")
	a.want(413, "POST", "/v1/backups", d.token, make([]byte, 1<<20+1))
	if files := a.blobFiles(); len(files) != 0 {
		t.Errorf("refused uploads left %v", files)
	}
	a.mustUpload(d, 0)
	if status, _ := a.upload(d, 10, 0); status != 409 {
		t.Errorf("over the version limit: %d, want 409", status)
	}
}

func TestStorageQuotaNeedsCredits(t *testing.T) {
	a := newTestAPI(t, enforceBilling)
	d := a.signUp()
	a.mustUpload(d, 0)
	a.exec("UPDATE backups SET size_bytes = 500 << 20") // the free part is used up
	if status, _ := a.upload(d, 10, 0); status != 402 {
		t.Errorf("over the free storage without credits: %d, want 402", status)
	}
	a.exec("UPDATE accounts SET balance_microcredits = 1000000 WHERE id = $1", d.account)
	a.mustUpload(d, 0)
}

func TestAccountStorageLimit(t *testing.T) {
	a := newTestAPI(t, func(c *config.Config) { c.BackupAccountGB = 1 })
	d, other := a.signUp(), a.signUp()
	list := func() obj { return a.want(200, "GET", "/v1/backups", d.token, nil) }
	full := func(d testDevice) {
		t.Helper()
		status, res := a.upload(d, 10, 0)
		if msg, _ := res["error"].(string); status != 409 || !strings.HasPrefix(msg, "backup limit of 1 GB") {
			t.Errorf("got %d %v, want 409 and the limit", status, res)
		}
	}

	first, _ := a.mustUpload(d, 0)
	a.exec("UPDATE backups SET size_bytes = (1 << 30) - 10")
	second, _ := a.mustUpload(d, 0) // fits to the byte
	if res := list(); res["storage_limit_bytes"].(float64) != 1<<30 || res["storage_used_bytes"].(float64) != 1<<30 {
		t.Errorf("list: %v", res)
	}
	full(d)
	if files := a.blobFiles(); len(files) != 2 {
		t.Errorf("%d files, want 2", len(files))
	}
	a.mustUpload(other, 0) // has a limit of its own

	// far above it, like an account from before there was a limit: everything but uploading works
	a.exec("UPDATE backups SET size_bytes = 5::bigint << 30 WHERE account_id = $1", d.account)
	full(d)
	a.want(200, "GET", fmt.Sprintf("/v1/backups/%d", second), d.token, nil)
	a.want(204, "DELETE", fmt.Sprintf("/v1/backups/%d", first), d.token, nil)
	full(d)
	a.want(204, "DELETE", fmt.Sprintf("/v1/backups/%d", second), d.token, nil)
	a.mustUpload(d, 0)
}

func TestNoLimitsMeansNoLimit(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	a.mustUpload(d, 0)
	a.exec("UPDATE backups SET size_bytes = 1::bigint << 50")
	a.mustUpload(d, 0)
	if limit, ok := a.want(200, "GET", "/v1/backups", d.token, nil)["storage_limit_bytes"]; ok {
		t.Errorf("there is a limit of %v", limit)
	}
}

func TestLimitsAreCheckedBeforeTheUpload(t *testing.T) {
	for _, tc := range []struct {
		name   string
		change func(*config.Config)
		size   int
		want   string
	}{
		{"server is full", func(c *config.Config) { c.BackupTotalCapGB = 1 }, 1 << 20, "507"},
		{"account is full", func(c *config.Config) { c.BackupAccountGB = 1 }, 1 << 20, "409"},
		{"larger than an account may be", func(c *config.Config) { c.BackupAccountGB, c.MaxBackupMB = 1, 5000 }, 1<<30 + 1, "413"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			a := newTestAPI(t, tc.change)
			d := a.signUp()
			a.mustUpload(d, 0)
			a.exec("UPDATE backups SET size_bytes = 1 << 30")

			// the answer must not wait for the whole body. a part of it is sent because some go versions
			// read up to 256 KiB before they answer
			conn := a.rawUpload(d, tc.size)
			defer func() { _ = conn.Close() }()
			go func() { _, _ = conn.Write(make([]byte, 300<<10)) }()
			if line := readStatus(t, conn, 5*time.Second); !strings.Contains(line, tc.want) {
				t.Errorf("got %q, want %s", line, tc.want)
			}
		})
	}
}

func TestRunningUploadsCountForTheServerCap(t *testing.T) {
	a := newTestAPI(t, func(c *config.Config) { c.BackupTotalCapGB, c.MaxBackupMB = 1, 5000 })
	first, second := a.signUp(), a.signUp()

	running := a.rawUpload(first, 700<<20)
	defer func() { _ = running.Close() }()
	for deadline := time.Now().Add(5 * time.Second); len(a.uploadSem) == 0; time.Sleep(time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatal("the upload did not start")
		}
	}
	refused := a.rawUpload(second, 700<<20)
	defer func() { _ = refused.Close() }()
	go func() { _, _ = refused.Write(make([]byte, 300<<10)) }()
	if line := readStatus(t, refused, 5*time.Second); !strings.Contains(line, "507") {
		t.Errorf("got %q, want 507", line)
	}
	a.mustUpload(second, 0) // still fits next to the first one

	// a client that hangs up gives its space back
	_ = running.Close()
	for deadline := time.Now().Add(10 * time.Second); len(a.uploadSem) != 0; time.Sleep(time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatal("the upload did not end")
		}
	}
	a.uploadMu.Lock()
	defer a.uploadMu.Unlock()
	if len(a.uploading) != 0 {
		t.Errorf("still counted: %v", a.uploading)
	}
}

func TestTheDeclaredLengthIsAllThereIs(t *testing.T) {
	a := newTestAPI(t, func(c *config.Config) { c.BackupAccountGB = 1 })
	d := a.signUp()

	req, err := http.NewRequest("POST", a.url+"/v1/backups", io.MultiReader(strings.NewReader("no length, so it is sent in chunks")))
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Authorization", "Bearer "+d.token)
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = res.Body.Close()
	if res.StatusCode != 411 {
		t.Errorf("without a length: %d, want 411", res.StatusCode)
	}

	// the http server cuts the body off there, the handler must not rely on that
	req = httptest.NewRequest("POST", "/v1/backups", strings.NewReader(strings.Repeat("x", 1000)))
	req.ContentLength = 10
	req.Header.Set("Authorization", "Bearer "+d.token)
	rec := httptest.NewRecorder()
	a.Routes().ServeHTTP(rec, req)
	if rec.Code != 400 {
		t.Errorf("longer than declared: %d, want 400", rec.Code)
	}
	if files := a.blobFiles(); len(files) != 0 {
		t.Errorf("refused uploads left %v", files)
	}
}

// rawUpload announces size bytes and sends none of them
func (a *testAPI) rawUpload(d testDevice, size int) net.Conn {
	a.t.Helper()
	conn, err := net.Dial("tcp", strings.TrimPrefix(a.url, "http://"))
	if err != nil {
		a.t.Fatal(err)
	}
	if _, err := fmt.Fprintf(conn, "POST /v1/backups HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer %s\r\nContent-Length: %d\r\n\r\n", d.token, size); err != nil {
		a.t.Fatal(err)
	}
	return conn
}

func readStatus(t *testing.T, conn net.Conn, wait time.Duration) string {
	t.Helper()
	_ = conn.SetReadDeadline(time.Now().Add(wait))
	buf := make([]byte, 64)
	n, err := conn.Read(buf)
	if err != nil {
		t.Fatalf("no answer: %v", err)
	}
	line, _, _ := strings.Cut(string(buf[:n]), "\r\n")
	return line
}

func TestStalledUploadGivesTheSlotBack(t *testing.T) {
	idle, rate := uploadIdle, uploadMinRate
	uploadIdle, uploadMinRate = 500*time.Millisecond, 1000
	t.Cleanup(func() { uploadIdle, uploadMinRate = idle, rate }) // after the server is closed
	a := newTestAPI(t, nil)
	d := a.signUp()
	waitForUpload := func() {
		t.Helper()
		for deadline := time.Now().Add(5 * time.Second); len(a.uploadSem) == 0; time.Sleep(time.Millisecond) {
			if time.Now().After(deadline) {
				t.Fatal("the upload did not start")
			}
		}
	}

	conn := a.rawUpload(d, 1000)
	defer func() { _ = conn.Close() }()
	_, _ = conn.Write([]byte("some bytes and then nothing"))
	waitForUpload()
	if status, _ := a.upload(d, 10, 0); status != 429 {
		t.Fatalf("second upload while one is running: %d, want 429", status)
	}
	if line := readStatus(t, conn, 5*time.Second); !strings.Contains(line, "400") {
		t.Errorf("stalled upload got %q, want 400", line)
	}
	a.mustUpload(d, 0)

	// dripping keeps it from being idle but not from being too slow
	drip := a.rawUpload(d, 1000)
	defer func() { _ = drip.Close() }()
	waitForUpload()
	for start := time.Now(); len(a.uploadSem) != 0; time.Sleep(50 * time.Millisecond) {
		_, _ = drip.Write([]byte("x"))
		if time.Since(start) > 5*time.Second {
			t.Fatal("a dripping client keeps the slot")
		}
	}
	if files := a.blobFiles(); len(files) != 1 {
		t.Errorf("%d files, want only the complete one", len(files))
	}
}

func TestDownload(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	res := a.want(201, "POST", "/v1/backups", d.token, []byte(`{"it":"is opaque"}`), "X-Backup-Meta", `{ "nonce": "abc" }`)
	got := a.want(200, "GET", fmt.Sprintf("/v1/backups/%v", res["id"]), d.token, nil)
	if got["it"] != "is opaque" {
		t.Errorf("downloaded %v", got)
	}
}
