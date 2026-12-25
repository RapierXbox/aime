package httpapi

import (
	"context"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func (a *testAPI) metrics() string {
	a.t.Helper()
	res, err := http.Get(a.url + "/metrics")
	if err != nil {
		a.t.Fatal(err)
	}
	defer func() { _ = res.Body.Close() }()
	raw, err := io.ReadAll(res.Body)
	if err != nil {
		a.t.Fatal(err)
	}
	return string(raw)
}

func TestMadeUpMethodsDoNotGrowTheMetrics(t *testing.T) {
	a := newTestAPI(t, nil)
	a.do("MADEUP", "/v1/account", "", nil)
	a.metrics() // the first scrape adds its own route
	before := strings.Count(a.metrics(), "\n")
	for i := range 50 {
		a.do(fmt.Sprintf("MADEUP%d", i), "/v1/account", "", nil)
	}
	if after := strings.Count(a.metrics(), "\n"); after > before+20 {
		t.Errorf("50 made up methods grew /metrics from %d to %d lines", before, after)
	}
}

func TestContentStaysOutOfTheLog(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	for _, body := range []string{
		`{"dear mr topsecret": 1}`,
		`{"texts": ["topsecret"], "topsecret": 1}`,
		`{"texts": "topsecret"}`,
		`{"texts": ["topsecret"}`,
		`{"texts": ["topsecret"]} topsecret`,
	} {
		a.want(400, "POST", "/v1/embed", d.token, []byte(body))
	}
	a.want(200, "POST", "/v1/embed", d.token, obj{"texts": []string{"topsecret"}})
	a.want(200, "POST", "/v1/rerank", d.token, obj{"query": "topsecret", "docs": []string{"topsecret"}})
	a.want(400, "POST", "/v1/auth/challange", "", []byte(`{"device_id": 471147114711471147114711}`))

	logs := a.logs.String()
	for _, secret := range []string{"topsecret", "471147114711", d.email, d.token, testPassword} {
		if strings.Contains(logs, secret) {
			t.Errorf("%q is in the log", secret)
		}
	}
}

func TestReadyIgnoresACallerWhoHangsUp(t *testing.T) {
	a := newTestAPI(t, nil)
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	a.handleReady(httptest.NewRecorder(), httptest.NewRequest("GET", "/readyz", nil).WithContext(ctx))
	a.want(200, "GET", "/readyz", "", nil) // served from the cache of the call before
}
