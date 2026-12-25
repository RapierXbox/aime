package httpapi

import (
	"bufio"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"golang.org/x/time/rate"

	"github.com/rapierxbox/aime/backend/internal/config"
	"github.com/rapierxbox/aime/backend/internal/llm/llmtest"
	"github.com/rapierxbox/aime/backend/internal/store"
	"github.com/rapierxbox/aime/backend/internal/testdb"
)

const (
	llmKey    = "llm-key-of-the-server"
	secretAsk = "the question nobody may log"
)

// dozens of calls that queue for the same account are slow on a slow machine
func init() { holdTimeout = time.Minute }

// the database takes the hold, but the server never hears that it did
func TestHoldWithALostAnswerIsGivenBack(t *testing.T) {
	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Text: []string{"hi"}, Input: 1, Output: 1}))
	a := newTestAPI(t, withLLM(srv, nil, nil))
	d := a.signUp()
	url, loseNextCommit := testdb.LoseCommit(t, a.db.Config().ConnString())
	st, err := store.Open(t.Context(), url)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(st.Close)
	a.Store = st

	loseNextCommit()
	a.want(500, "POST", "/v1/chat", d.token, question("standard", false))
	if b := a.balance(d.account); b != 1_000_000 || len(srv.Calls()) != 0 {
		t.Errorf("the balance is %d after %d calls", b, len(srv.Calls()))
	}
	a.checkChat()
}

// withLLM has two models on the two formats: "standard" and "small". a token costs 1 uC on the way in and 10
// on the way out, so an answer of at most 100 tokens has about 1000 + 1100 uC on hold
func withLLM(anthropic, openai *llmtest.Server, change func(*config.LLM)) func(*config.Config) {
	return func(c *config.Config) {
		l := &config.LLM{
			Backends: map[string]config.LLMBackend{}, Models: map[string]config.LLMModel{},
			AccountDayCredits: 1000, DayCredits: 1000, MonthCredits: 1000,
			Concurrency: 100, AccountConcurrency: 100, AccountPerMinute: 1000, MaxBodyKB: 16, Timeout: 20 * time.Second,
		}
		model := config.LLMModel{ID: "provider-model", ContextTokens: 10_000, MaxTokens: 100, InputPrice: 1e6, OutputPrice: 10e6, CacheReadPrice: 1e5, CacheWritePrice: 1e6}
		if anthropic != nil {
			l.Backends["claude"] = config.LLMBackend{Type: config.LLMAnthropic, URL: anthropic.URL, Key: llmKey, External: true}
			model.Backend = "claude"
			l.Models["standard"] = model
		}
		if openai != nil {
			l.Backends["own"] = config.LLMBackend{Type: config.LLMOpenAI, URL: openai.URL, Key: llmKey}
			model.Backend = "own"
			l.Models["small"] = model
		}
		if change != nil {
			change(l)
		}
		c.LLM, c.StartCredits = l, 1
	}
}

func question(model string, stream bool) obj {
	return obj{"model": model, "system": "be nice", "stream": stream, "messages": []obj{{"role": "user", "content": secretAsk}}}
}

type sseEvent struct {
	name string
	data obj
}

// chat reads a stream to its end. the names of the heartbeats are ":"
func (a *testAPI) chat(ctx context.Context, token string, body obj) (int, []sseEvent) {
	a.t.Helper()
	raw, _ := json.Marshal(body)
	req, err := http.NewRequestWithContext(ctx, "POST", a.url+"/v1/chat", strings.NewReader(string(raw)))
	if err != nil {
		a.t.Fatal(err)
	}
	req.Header.Set("Authorization", "Bearer "+token)
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		a.t.Error(err)
		return 0, nil
	}
	defer func() { _ = res.Body.Close() }()
	if res.StatusCode == 200 && res.Header.Get("Content-Type") != "text/event-stream" {
		a.t.Errorf("the stream has the type %s", res.Header.Get("Content-Type"))
	}
	var events []sseEvent
	var name string
	lines := bufio.NewScanner(res.Body)
	for lines.Scan() {
		line := lines.Text()
		if strings.HasPrefix(line, ":") {
			events = append(events, sseEvent{name: ":"})
		} else if n, ok := strings.CutPrefix(line, "event: "); ok {
			name = n
		} else if d, ok := strings.CutPrefix(line, "data: "); ok {
			ev := sseEvent{name: name}
			if err := json.Unmarshal([]byte(d), &ev.data); err != nil {
				a.t.Errorf("bad event %q", d)
			}
			events = append(events, ev)
		}
	}
	return res.StatusCode, events
}

func textOf(events []sseEvent) (text string) {
	for _, ev := range events {
		if ev.name == "text" {
			text += ev.data["text"].(string)
		}
	}
	return text
}

func last(events []sseEvent) sseEvent {
	if len(events) == 0 {
		return sseEvent{}
	}
	return events[len(events)-1]
}

func (a *testAPI) count(query string, args ...any) (n int64) {
	a.t.Helper()
	if err := a.db.QueryRow(context.Background(), query, args...).Scan(&n); err != nil {
		a.t.Fatal(err)
	}
	return n
}

// checkChat: no credits are lost or made up, nothing is left on hold and nothing private is in the log
func (a *testAPI) checkChat() {
	a.t.Helper()
	if n := a.count("SELECT count(*) FROM llm_holds"); n != 0 {
		a.t.Errorf("%d holds are left", n)
	}
	if n := a.count("SELECT count(*) FROM accounts a WHERE balance_microcredits <> -(SELECT coalesce(sum(cost_microcredits), 0) FROM usage_events WHERE account_id = a.id)"); n != 0 {
		a.t.Errorf("%d accounts have another balance than their entries", n)
	}
	if n := a.count("SELECT (SELECT coalesce(sum(cost_microcredits), 0) FROM llm_spend)::bigint - (SELECT coalesce(sum(cost_microcredits), 0) FROM usage_events WHERE kind = 'llm')::bigint"); n != 0 {
		a.t.Errorf("llm_spend is off by %d", n)
	}
	a.chatMu.Lock() // a call that was hung up on may still be giving its place back
	if len(a.chatSem) != 0 || len(a.chatting) != 0 {
		a.t.Errorf("places are still taken: %d, %v", len(a.chatSem), a.chatting)
	}
	a.chatMu.Unlock()
	logs := a.logs.String()
	for _, secret := range []string{secretAsk, llmtest.Secret, llmKey, "be nice", "Grüße"} {
		if strings.Contains(logs, secret) {
			a.t.Errorf("%q is in the log: %s", secret, logs)
		}
	}
}

func TestChatIsOffByDefault(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	a.want(501, "POST", "/v1/chat", d.token, question("standard", false))
	a.want(501, "GET", "/v1/models", d.token, nil)
	a.want(401, "POST", "/v1/chat", "", question("standard", false))
	a.want(401, "GET", "/v1/models", "", nil)
}

func TestModels(t *testing.T) {
	answer := llmtest.Always(llmtest.Answer{})
	a := newTestAPI(t, withLLM(llmtest.Anthropic(t, answer), llmtest.OpenAI(t, answer), nil))
	res := a.want(200, "GET", "/v1/models", a.signUp().token, nil)
	raw, _ := json.Marshal(res)
	want := `{"max_body_bytes":16384,"models":[` +
		`{"context_tokens":10000,"external":false,"max_tokens":100,"microcredits_per_million_tokens":{"cache_read":100000,"cache_write":1000000,"input":1000000,"output":10000000},"model":"small"},` +
		`{"context_tokens":10000,"external":true,"max_tokens":100,"microcredits_per_million_tokens":{"cache_read":100000,"cache_write":1000000,"input":1000000,"output":10000000},"model":"standard"}]}`
	if string(raw) != want {
		t.Errorf("got  %s\nwant %s", raw, want)
	}
}

func TestChat(t *testing.T) {
	answer := llmtest.Answer{Thinking: true, Text: []string{"Grüße\n\n", "event: done\n", "🚲"}, Input: 30, CacheRead: 50, Output: 7}
	a := newTestAPI(t, withLLM(llmtest.Anthropic(t, llmtest.Always(answer)), llmtest.OpenAI(t, llmtest.Always(answer)), nil))
	d := a.signUp()
	left := 1_000_000.0
	for _, model := range []string{"standard", "small"} {
		left -= 105 // 30 + 50/10 + 7*10
		res := a.want(200, "POST", "/v1/chat", d.token, question(model, false))
		want := obj{
			"model": model, "stop_reason": "end", "message": obj{"role": "assistant", "content": answer.Joined()},
			"usage": obj{"input_tokens": 30, "output_tokens": 7, "cache_read_tokens": 50, "cache_write_tokens": 0, "cost_microcredits": 105, "balance_microcredits": left},
		}
		if got, want := asJSON(res), asJSON(want); got != want {
			t.Errorf("got  %s\nwant %s", got, want)
		}

		left -= 105
		status, events := a.chat(t.Context(), d.token, question(model, true))
		if status != 200 || textOf(events) != answer.Joined() {
			t.Fatalf("got %d %v", status, events)
		}
		delete(want, "message")
		want["usage"].(obj)["balance_microcredits"] = left
		if done := last(events); done.name != "done" || asJSON(done.data) != asJSON(want) {
			t.Errorf("the last event is %v", done)
		}
	}
	if b := a.balance(d.account); float64(b) != left {
		t.Errorf("the balance is %d, want %v", b, left)
	}
	used := a.want(200, "GET", "/v1/account/usage", d.token, nil)
	want := `[{"calls":2,"cost_microcredits":210,"kind":"llm","model":"small","quantity":174,"unit":"tokens"},{"calls":2,"cost_microcredits":210,"kind":"llm","model":"standard","quantity":174,"unit":"tokens"}]`
	if got := asJSON(used["rows"]); got != want {
		t.Errorf("usage is %s", got)
	}
	a.checkChat()
}

func asJSON(v any) string {
	raw, _ := json.Marshal(v)
	return string(raw)
}

func TestBadChatRequests(t *testing.T) {
	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Text: []string{"no"}}))
	a := newTestAPI(t, withLLM(srv, nil, nil))
	d := a.signUp()
	user, assistant := obj{"role": "user", "content": "a"}, obj{"role": "assistant", "content": "b"}
	for name, body := range map[string]obj{
		"unknown model":     {"model": "provider-model", "messages": []obj{user}},
		"no messages":       {"model": "standard"},
		"assistant first":   {"model": "standard", "messages": []obj{assistant, user}},
		"assistant last":    {"model": "standard", "messages": []obj{user, assistant}},
		"two users":         {"model": "standard", "messages": []obj{user, user, user}},
		"system as message": {"model": "standard", "messages": []obj{{"role": "system", "content": "a"}}},
		"empty message":     {"model": "standard", "messages": []obj{{"role": "user", "content": " \n"}}},
		"too many tokens":   {"model": "standard", "messages": []obj{user}, "max_tokens": 101},
		"negative tokens":   {"model": "standard", "messages": []obj{user}, "max_tokens": -1},
		"unknown field":     {"model": "standard", "messages": []obj{user}, "temperature": 1},
	} {
		if status, res := a.do("POST", "/v1/chat", d.token, body); status != 400 {
			t.Errorf("%s: got %d %v", name, status, res)
		}
	}
	a.want(413, "POST", "/v1/chat", d.token, obj{"model": "standard", "messages": []obj{{"role": "user", "content": strings.Repeat("a", 17<<10)}}})
	if n := len(srv.Calls()); n != 0 {
		t.Errorf("%d bad requests reached the model", n)
	}
	a.checkChat()
}

func TestChatErrors(t *testing.T) {
	for status, want := range map[int]int{400: 400, 401: 502, 429: 503, 500: 502, 529: 503} {
		answer := llmtest.Always(llmtest.Answer{Status: status, RetryAfter: "33"})
		a := newTestAPI(t, withLLM(llmtest.Anthropic(t, answer), llmtest.OpenAI(t, answer), nil))
		d := a.signUp()
		for _, model := range []string{"standard", "small"} {
			for _, stream := range []bool{false, true} { // nothing was sent yet, so a stream has a status too
				res := a.want(want, "POST", "/v1/chat", d.token, question(model, stream))
				if msg := asJSON(res); strings.Contains(msg, llmtest.Secret) || strings.Contains(msg, secretAsk) || res["usage"] != nil {
					t.Errorf("status %d: got %s", status, msg)
				}
			}
		}
		if b := a.balance(d.account); b != 1_000_000 {
			t.Errorf("status %d: a failed call was charged, the balance is %d", status, b)
		}
		a.checkChat()
	}
}

func TestErrorInTheMiddleIsBooked(t *testing.T) {
	for _, then := range []string{llmtest.Error, llmtest.Cut, llmtest.Stall} {
		answer := llmtest.Always(llmtest.Answer{Text: []string{"half"}, Then: then, Input: 30})
		a := newTestAPI(t, withLLM(llmtest.Anthropic(t, answer), llmtest.OpenAI(t, answer), func(l *config.LLM) { l.Timeout = time.Second }))
		d := a.signUp()
		for _, model := range []string{"standard", "small"} {
			before := a.balance(d.account)
			_, events := a.chat(t.Context(), d.token, question(model, true))
			end := last(events)
			if textOf(events) != "half" || end.name != "error" || end.data["error"] == nil || end.data["usage"] == nil {
				t.Errorf("%s %s: got %v", model, then, events)
			}
			// all of max_tokens, nobody knows how much it was
			if cost := before - a.balance(d.account); cost < 1000 || cost > 3000 {
				t.Errorf("%s %s: %d booked", model, then, cost)
			}
			status, res := a.do("POST", "/v1/chat", d.token, question(model, false))
			if status < 500 || res["message"] != nil || res["usage"] == nil {
				t.Errorf("%s %s: without stream got %d %v", model, then, status, res)
			}
		}
		a.checkChat()
	}
}

func TestStallBeforeTheAnswerIsFree(t *testing.T) {
	answer := llmtest.Always(llmtest.Answer{Wait: make(chan struct{}), Text: []string{"never"}})
	a := newTestAPI(t, withLLM(nil, llmtest.OpenAI(t, answer), func(l *config.LLM) { l.Timeout = 200 * time.Millisecond }))
	d := a.signUp()
	a.want(504, "POST", "/v1/chat", d.token, question("small", true))
	if b := a.balance(d.account); b != 1_000_000 {
		t.Errorf("the balance is %d", b)
	}
	a.checkChat()
}

func TestRefusalIsPassedOn(t *testing.T) {
	a := newTestAPI(t, withLLM(llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Stop: "refusal", Category: "cyber", Input: 30})), nil, nil))
	d := a.signUp()
	res := a.want(200, "POST", "/v1/chat", d.token, question("standard", false))
	if res["stop_reason"] != "refusal" || a.balance(d.account) != 1_000_000 {
		t.Errorf("got %v, balance %d", res, a.balance(d.account))
	}
	a.checkChat()
}

// the limits do not care that billing is not enforced
func TestParallelChatsNeverOverdraw(t *testing.T) {
	answer := llmtest.Always(llmtest.Answer{Text: []string{"hi"}, Input: 1000, Output: 100})
	a := newTestAPI(t, withLLM(llmtest.Anthropic(t, answer), nil, nil))
	d := a.signUp()
	a.exec("UPDATE accounts SET balance_microcredits = 10000")
	a.exec("UPDATE usage_events SET cost_microcredits = -10000")

	got := parallel(50, func() int {
		status, _ := a.do("POST", "/v1/chat", d.token, question("standard", false))
		return status
	})
	b := a.balance(d.account)
	if b < 0 || got[200] < 1 || got[200]+got[402] != 50 || int64(got[200])*2000 != 10_000-b {
		t.Errorf("50 calls of 2000 on a balance of 10000: %v, %d left", got, b)
	}
	a.checkChat()
}

func TestChatCaps(t *testing.T) {
	answer := llmtest.Always(llmtest.Answer{Text: []string{"hi"}, Input: 90_000, Output: 1_000}) // costs all of its hold
	for name, tc := range map[string]struct {
		change func(*config.LLM)
		status int
		text   string
	}{
		"account": {func(l *config.LLM) { l.AccountDayCredits = 1 }, 429, "this account reached its limit for today"},
		"day":     {func(l *config.LLM) { l.DayCredits = 1 }, 503, "the server reached its limit for today"},
		"month":   {func(l *config.LLM) { l.MonthCredits = 1 }, 503, "the server reached its limit for this month"},
	} {
		t.Run(name, func(t *testing.T) {
			srv := llmtest.Anthropic(t, answer)
			a := newTestAPI(t, withLLM(srv, nil, func(l *config.LLM) {
				tc.change(l)
				m := l.Models["standard"]
				m.InputPrice, m.OutputPrice, m.CacheWritePrice = 100e6, 1000e6, 100e6 // a hold is about 0.2 credits
				l.Models["standard"] = m
			}))
			d := a.signUp()
			a.exec("UPDATE accounts SET balance_microcredits = 100000000")
			a.exec("UPDATE usage_events SET cost_microcredits = -100000000")
			got := parallel(50, func() int {
				status, res := a.do("POST", "/v1/chat", d.token, question("standard", false))
				if status != 200 && (status != tc.status || res["error"] != tc.text) {
					t.Errorf("got %d %v", status, res)
				}
				return status
			})
			spent := a.count("SELECT sum(cost_microcredits)::bigint FROM llm_spend")
			if got[200] < 1 || got[200]+got[tc.status] != 50 || spent > 1_000_000 || len(srv.Calls()) != got[200] {
				t.Errorf("%v, %d calls, %d spent; the cap is 1000000", got, len(srv.Calls()), spent)
			}
			a.checkChat()
		})
	}
}

func TestChatLimits(t *testing.T) {
	wait := make(chan struct{})
	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Wait: wait, Text: []string{"hi"}, Input: 1, Output: 1}))
	a := newTestAPI(t, withLLM(srv, nil, func(l *config.LLM) { l.AccountConcurrency, l.Concurrency = 2, 3 }))
	one, two := a.signUp(), a.signUp()

	results := make(chan int, 3)
	start := func(d testDevice) {
		n := len(srv.Calls())
		go func() {
			status, _ := a.do("POST", "/v1/chat", d.token, question("standard", false))
			results <- status
		}()
		for len(srv.Calls()) == n {
			time.Sleep(5 * time.Millisecond)
		}
	}
	start(one)
	start(one)
	a.want(429, "POST", "/v1/chat", one.token, question("standard", false)) // its third
	start(two)
	a.want(503, "POST", "/v1/chat", two.token, question("standard", false)) // the fourth of all
	close(wait)
	for range 3 {
		if status := <-results; status != 200 {
			t.Errorf("got %d", status)
		}
	}
	a.want(200, "POST", "/v1/chat", one.token, question("standard", false))
	a.checkChat()

	a.limitChat = newIPLimiter(rate.Every(time.Minute), 2)
	a.want(200, "POST", "/v1/chat", one.token, question("standard", false))
	a.want(200, "POST", "/v1/chat", one.token, question("standard", false))
	a.want(429, "POST", "/v1/chat", one.token, question("standard", false))
	a.want(200, "POST", "/v1/chat", two.token, question("standard", false))
}

func TestHangingUpPaysForTheWholeAnswer(t *testing.T) {
	wait := make(chan struct{})
	answer := llmtest.Always(llmtest.Answer{Thinking: true, Wait: wait, Text: []string{"Grüße"}, Input: 30, Output: 70})
	anthropic, openai := llmtest.Anthropic(t, answer), llmtest.OpenAI(t, answer)
	a := newTestAPI(t, withLLM(anthropic, openai, nil))
	d := a.signUp()

	for i, tc := range []struct {
		model  string
		stream bool
		srv    *llmtest.Server
	}{{"standard", true, anthropic}, {"small", true, openai}, {"standard", false, anthropic}} {
		calls := len(tc.srv.Calls())
		raw, _ := json.Marshal(question(tc.model, tc.stream))
		ctx, cancel := context.WithCancel(t.Context())
		req, _ := http.NewRequestWithContext(ctx, "POST", a.url+"/v1/chat", strings.NewReader(string(raw)))
		req.Header.Set("Authorization", "Bearer "+d.token)
		go func() {
			for len(tc.srv.Calls()) == calls {
				time.Sleep(5 * time.Millisecond)
			}
			cancel()
		}()
		if res, err := http.DefaultClient.Do(req); err == nil {
			_, _ = io.Copy(io.Discard, res.Body)
			_ = res.Body.Close()
		}
		// the call goes on, its place and its credits stay taken
		if n := a.count("SELECT count(*) FROM llm_holds"); n != int64(i+1) {
			t.Errorf("%d holds after hanging up %d times", n, i+1)
		}
	}
	close(wait)
	want := int64(1_000_000 - 3*(30+700))
	for deadline := time.Now().Add(5 * time.Second); a.balance(d.account) != want && time.Now().Before(deadline); {
		time.Sleep(20 * time.Millisecond)
	}
	if b := a.balance(d.account); b != want {
		t.Errorf("the balance is %d, want %d", b, want)
	}
	for deadline := time.Now().Add(5 * time.Second); len(a.chatSem) > 0 && time.Now().Before(deadline); {
		time.Sleep(20 * time.Millisecond)
	}
	a.checkChat()
}

// a server that dies between the hold and the booking
func TestCrashDuringAChat(t *testing.T) {
	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Text: []string{"hi"}, Input: 30, Output: 5}))
	a := newTestAPI(t, withLLM(srv, nil, nil))
	d := a.signUp()
	// the hold is gone from the balance, the call is made and then nothing can be booked any more
	a.exec("ALTER TABLE usage_events RENAME TO away")
	a.exec("CREATE TABLE usage_events (LIKE away)")
	a.exec("ALTER TABLE usage_events ADD CHECK (kind <> 'llm')")
	a.want(200, "POST", "/v1/chat", d.token, question("standard", false))
	a.exec("DROP TABLE usage_events")
	a.exec("ALTER TABLE away RENAME TO usage_events")

	held := a.count("SELECT cost_microcredits FROM llm_holds")
	if b := a.balance(d.account); held < 1000 || b != 1_000_000-held {
		t.Errorf("%d on hold, the balance is %d", held, b)
	}
	a.exec("UPDATE llm_holds SET expires_at = now() - interval '1 second'")
	if n, cost, _, err := a.Store.SettleLostHolds(t.Context()); n != 1 || cost != held || err != nil {
		t.Errorf("settled %d for %d, %v", n, cost, err)
	}
	a.checkChat()
}

func TestHeartbeatWhileTheModelThinks(t *testing.T) {
	old := chatHeartbeat
	chatHeartbeat = 20 * time.Millisecond
	t.Cleanup(func() { chatHeartbeat = old })

	srv := llmtest.OpenAI(t, func(llmtest.Call) llmtest.Answer {
		time.Sleep(300 * time.Millisecond)
		return llmtest.Answer{Text: []string{"done"}, Input: 1, Output: 1}
	})
	a := newTestAPI(t, withLLM(nil, srv, nil))
	d := a.signUp()

	// the timeouts of the real server are for short requests and must not cut a stream
	slow := httptest.NewUnstartedServer(a.AccessLog(a.Recover(a.Routes())))
	slow.Config.WriteTimeout, slow.Config.ReadTimeout = 100*time.Millisecond, 100*time.Millisecond
	slow.Start()
	t.Cleanup(slow.Close)
	a.url = slow.URL

	status, events := a.chat(t.Context(), d.token, question("small", true))
	if status != 200 || len(events) < 5 || events[0].name != ":" || textOf(events) != "done" || last(events).name != "done" {
		t.Errorf("got %d %v", status, events)
	}
	a.want(200, "POST", "/v1/chat", d.token, question("small", false))
	a.checkChat()
}

type deadlines struct {
	*httptest.ResponseRecorder
	write []time.Time
}

func (d *deadlines) SetReadDeadline(time.Time) error { return nil }

func (d *deadlines) SetWriteDeadline(t time.Time) error {
	d.write = append(d.write, t)
	return nil
}

func TestSlowReaderCannotHoldACallPastItsEnd(t *testing.T) {
	w := &deadlines{ResponseRecorder: httptest.NewRecorder()}
	until := time.Now().Add(time.Second)
	c := &chatWriter{w: w, rc: http.NewResponseController(w), stream: true, until: until}
	c.event("text", map[string]string{"text": "a"})
	c.until = time.Now().Add(time.Hour)
	c.event("text", map[string]string{"text": "b"})
	if len(w.write) != 2 || !w.write[0].Equal(until) || time.Until(w.write[1]) > chatWriteTimeout {
		t.Errorf("write deadlines %v, the call ends at %v", w.write, until)
	}
}
