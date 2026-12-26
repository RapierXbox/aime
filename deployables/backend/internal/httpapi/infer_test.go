package httpapi

import (
	"context"
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/rapierxbox/aime/backend/internal/config"
	"github.com/rapierxbox/aime/backend/internal/encode"
)

// slowEncoder takes a while per call and reports half of the work when it is stopped
type slowEncoder struct {
	encode.Encoder
	delay   time.Duration
	started chan struct{}
}

func (e *slowEncoder) Embed(ctx context.Context, texts []string) (encode.EmbedResult, error) {
	if e.started != nil {
		e.started <- struct{}{}
	}
	select {
	case <-time.After(e.delay):
		return e.Encoder.Embed(ctx, texts)
	case <-ctx.Done():
		return encode.EmbedResult{Usage: encode.Usage{InputTokens: 500}}, ctx.Err()
	}
}

func enforceBilling(c *config.Config) { c.BillingEnforce = true }

func TestInferenceCostsCredits(t *testing.T) {
	a := newTestAPI(t, enforceBilling)
	d := a.signUp()
	body := obj{"texts": []string{"one two three"}}
	a.want(402, "POST", "/v1/embed", d.token, body)

	a.exec("UPDATE accounts SET balance_microcredits = 1000 WHERE id = $1", d.account)
	usage := a.want(200, "POST", "/v1/embed", d.token, body)["usage"].(map[string]any)
	cost, left := int64(usage["cost_microcredits"].(float64)), int64(usage["balance_microcredits"].(float64))
	if cost != 80 || left != 920 || a.balance(d.account) != 920 { // 4 tokens
		t.Errorf("cost %d, balance %d, in the database %d; want 80, 920, 920", cost, left, a.balance(d.account))
	}
}

func TestStartCredits(t *testing.T) {
	a := newTestAPI(t, func(c *config.Config) { c.BillingEnforce, c.StartCredits = true, 2 })
	d := a.signUp()
	if b := a.want(200, "GET", "/v1/account", d.token, nil)["balance_microcredits"]; b != 2e6 {
		t.Errorf("a new account has %v, want 2000000", b)
	}
	a.want(200, "POST", "/v1/embed", d.token, obj{"texts": []string{"one two three"}}) // 4 tokens
	if b := a.balance(d.account); b != 2_000_000-80 {
		t.Errorf("the balance is %d, want 1999920", b)
	}
	used := a.want(200, "GET", "/v1/account/usage", d.token, nil)
	if total := used["total"].(map[string]any); len(used["rows"].([]any)) != 1 || total["calls"] != 1.0 || total["cost_microcredits"] != 80.0 {
		t.Errorf("one call was made, the usage is %v", used)
	}
}

func TestParallelCallsCannotOverdraw(t *testing.T) {
	a := newTestAPI(t, func(c *config.Config) { c.BillingEnforce, c.InferConcurrency = true, 2 })
	d := a.signUp()
	a.exec("UPDATE accounts SET balance_microcredits = 1 WHERE id = $1", d.account)
	a.Encoder = &slowEncoder{Encoder: a.Encoder, delay: 20 * time.Millisecond}

	got := parallel(30, func() int {
		status, _ := a.do("POST", "/v1/embed", d.token, obj{"texts": []string{"hello"}})
		return status
	})
	if got[200] < 1 || got[200] > 2 || got[200]+got[402] != 30 {
		t.Errorf("30 calls on a balance of 1: %v, want at most 2 served (INFER_CONCURRENCY)", got)
	}
}

func TestQueueWaitCountsForTheTimeout(t *testing.T) {
	a := newTestAPI(t, func(c *config.Config) { c.InferConcurrency, c.InferTimeout = 1, 100*time.Millisecond })
	d := a.signUp()
	a.inferSem <- struct{}{} // someone else is running
	a.want(504, "POST", "/v1/embed", d.token, obj{"texts": []string{"hello"}})
	<-a.inferSem
	a.want(200, "POST", "/v1/embed", d.token, obj{"texts": []string{"hello"}})
}

func TestHangingUpPaysForTheFinishedPart(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	enc := &slowEncoder{Encoder: a.Encoder, delay: 30 * time.Second, started: make(chan struct{}, 1)}
	a.Encoder = enc

	ctx, cancel := context.WithCancel(context.Background())
	req, _ := http.NewRequestWithContext(ctx, "POST", a.url+"/v1/embed", strings.NewReader(`{"texts":["hello"]}`))
	req.Header.Set("Authorization", "Bearer "+d.token)
	go func() {
		<-enc.started
		cancel()
	}()
	if res, err := http.DefaultClient.Do(req); err == nil {
		_ = res.Body.Close()
		t.Fatal("the request should have been cancelled")
	}
	deadline := time.Now().Add(5 * time.Second)
	for a.balance(d.account) != -10_000 && time.Now().Before(deadline) {
		time.Sleep(20 * time.Millisecond)
	}
	if b := a.balance(d.account); b != -10_000 { // 500 tokens
		t.Errorf("balance is %d, want -10000", b)
	}
	if len(a.inferSem) != 0 {
		t.Error("the slot is still taken")
	}
}
