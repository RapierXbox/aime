package llm

import (
	"context"
	"errors"
	"math"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/rapierxbox/aime/backend/internal/config"
	"github.com/rapierxbox/aime/backend/internal/llm/llmtest"
)

const testKey = "test-key"

// both formats have to behave the same, so nearly every test runs on both
func bothFormats(t *testing.T, answer llmtest.Answer, test func(t *testing.T, m *Model, srv *llmtest.Server)) {
	t.Helper()
	t.Run(config.LLMAnthropic, func(t *testing.T) {
		srv := llmtest.Anthropic(t, llmtest.Always(answer))
		test(t, testModel(config.LLMAnthropic, srv.URL), srv)
	})
	t.Run(config.LLMOpenAI, func(t *testing.T) {
		srv := llmtest.OpenAI(t, llmtest.Always(answer))
		test(t, testModel(config.LLMOpenAI, srv.URL), srv)
	})
}

func testModel(format, url string) *Model {
	p := New(&config.LLM{
		Backends: map[string]config.LLMBackend{"b": {Type: format, URL: url, Key: testKey}},
		Models: map[string]config.LLMModel{"standard": {
			Backend: "b", ID: "provider-model", ContextTokens: 10_000, MaxTokens: 1000,
			InputPrice: 4_000_000, OutputPrice: 20_000_000, CacheReadPrice: 200_000, CacheWritePrice: 5_000_000,
		}},
	})
	m, _ := p.Model("standard")
	return m
}

func ask(text string) Request {
	return Request{System: "be short", Messages: []Message{{Role: RoleUser, Text: text}}, MaxTokens: 100}
}

func run(t *testing.T, m *Model, req Request) (string, Result, error) {
	t.Helper()
	var text strings.Builder
	res, err := m.Chat(t.Context(), req, func(p Piece) { text.WriteString(p.Text) })
	if err != nil && (strings.Contains(err.Error(), llmtest.Secret) || strings.Contains(err.Error(), testKey)) {
		t.Errorf("the error has the text of the provider in it: %v", err)
	}
	return text.String(), res, err
}

func TestAnswerAndUsage(t *testing.T) {
	answer := llmtest.Answer{Thinking: true, Text: []string{"Grüße ", "aus\n\ndata: Köln", " 🚲"}, Input: 30, CacheRead: 500, Output: 12}
	bothFormats(t, answer, func(t *testing.T, m *Model, srv *llmtest.Server) {
		text, res, err := run(t, m, ask("hello"))
		if err != nil {
			t.Fatal(err)
		}
		if text != answer.Joined() {
			t.Errorf("got %q", text)
		}
		want := Result{Stop: StopEnd, Started: true, Usage: Usage{Input: 30, CacheRead: 500, Output: 12}}
		if res != want {
			t.Errorf("got %+v, want %+v", res, want)
		}
		if usage, cost := m.Cost(ask("hello"), res); usage != want.Usage || cost != 30*4+100+12*20 {
			t.Errorf("%+v costs %d, want 460", usage, cost)
		}

		call := srv.Calls()[0]
		if got := call.Header.Get("Authorization"); got != "Bearer "+testKey {
			t.Errorf("the key was sent as %q", got)
		}
		if call.Body["model"] != "provider-model" || call.Body["max_tokens"] != 100.0 || call.Body["stream"] != true {
			t.Errorf("sent %s", call.Raw)
		}
		if strings.Contains(call.Raw, "standard") {
			t.Error("our own name for the model was sent")
		}
	})
}

func TestStopReasons(t *testing.T) {
	for _, tc := range []struct {
		format, reason string
		want           Stop
	}{
		{config.LLMAnthropic, "end_turn", StopEnd},
		{config.LLMAnthropic, "stop_sequence", StopEnd},
		{config.LLMAnthropic, "max_tokens", StopMaxTokens},
		{config.LLMAnthropic, "model_context_window_exceeded", StopContextFull},
		{config.LLMAnthropic, "refusal", StopRefusal},
		{config.LLMAnthropic, "something_new", StopOther},
		{config.LLMOpenAI, "stop", StopEnd},
		{config.LLMOpenAI, "length", StopMaxTokens},
		{config.LLMOpenAI, "content_filter", StopRefusal},
		{config.LLMOpenAI, "something_new", StopOther},
	} {
		t.Run(tc.format+" "+tc.reason, func(t *testing.T) {
			answer := llmtest.Always(llmtest.Answer{Text: []string{"a"}, Stop: tc.reason, Input: 1, Output: 1})
			srv := llmtest.Anthropic
			if tc.format == config.LLMOpenAI {
				srv = llmtest.OpenAI
			}
			_, res, err := run(t, testModel(tc.format, srv(t, answer).URL), ask("hello"))
			if err != nil || res.Stop != tc.want {
				t.Errorf("got %q (%v), want %q", res.Stop, err, tc.want)
			}
		})
	}
}

func TestOnlySomeRefusalsAreFree(t *testing.T) {
	for _, tc := range []struct {
		category string
		text     []string
		cost     int64
	}{
		{"", nil, 0},
		{"cyber", nil, 0},
		{"cryptanalysis", nil, 0},
		{"general_harms", nil, 0},
		{"bio", nil, 40 * 4},
		{"frontier_llm", nil, 40 * 4},
		{"reasoning_extraction", nil, 40 * 4},
		{"something_new", nil, 40 * 4},
		{"cyber", []string{"first you "}, 40*4 + 3*20},
	} {
		answer := llmtest.Answer{Text: tc.text, Stop: "refusal", Category: tc.category, Input: 40}
		if tc.text != nil {
			answer.Output = 3
		}
		m := testModel(config.LLMAnthropic, llmtest.Anthropic(t, llmtest.Always(answer)).URL)
		_, res, err := run(t, m, ask("hello"))
		if err != nil || res.Stop != StopRefusal {
			t.Errorf("%q: got %+v, %v", tc.category, res, err)
		}
		if _, cost := m.Cost(ask("hello"), res); cost != tc.cost {
			t.Errorf("refusal %q after %q costs %d, want %d", tc.category, tc.text, cost, tc.cost)
		}
	}
}

func TestErrorsBeforeTheAnswer(t *testing.T) {
	for status, want := range map[int]error{
		400: ErrRejected, 413: ErrRejected, 401: ErrUnavailable, 402: ErrUnavailable, 403: ErrUnavailable, 404: ErrUnavailable,
		429: ErrBusy, 529: ErrBusy, 500: ErrFailed,
	} {
		bothFormats(t, llmtest.Answer{Status: status, RetryAfter: "7"}, func(t *testing.T, m *Model, srv *llmtest.Server) {
			text, res, err := run(t, m, ask("hello"))
			var e *Error
			if !errors.Is(err, want) || !errors.As(err, &e) || e.Status != status || e.RetryAfter != 7*time.Second {
				t.Errorf("status %d: got %#v, want %v", status, err, want)
			}
			if text != "" || res != (Result{}) {
				t.Errorf("status %d: got %q, %+v", status, text, res)
			}
			if n := len(srv.Calls()); n != 1 {
				t.Errorf("status %d: sent %d times, the hold is only for one", status, n)
			}
		})
	}
}

func TestBrokenStreams(t *testing.T) {
	for _, then := range []string{llmtest.Error, llmtest.Cut, llmtest.Stall} {
		bothFormats(t, llmtest.Answer{Text: []string{"half an "}, Then: then, Input: 40}, func(t *testing.T, m *Model, _ *llmtest.Server) {
			ctx, cancel := context.WithTimeout(t.Context(), time.Second)
			defer cancel()
			var text strings.Builder
			res, err := m.Chat(ctx, ask("hello"), func(p Piece) { text.WriteString(p.Text) })
			var e *Error
			if !errors.As(err, &e) || strings.Contains(err.Error(), llmtest.Secret) {
				t.Fatalf("%s: got %v", then, err)
			}
			if then == llmtest.Stall && !errors.Is(err, ErrTimeout) {
				t.Errorf("a stall is a timeout, got %v", err)
			}
			if text.String() != "half an " || !res.Started || res.Stop != "" || res.Usage.Output != 0 {
				t.Errorf("%s: got %q, %+v", then, text.String(), res)
			}
			// the output is not known, so all of max_tokens is booked
			if usage, cost := m.Cost(ask("hello"), res); usage.Output != 100 || cost < 100*20 || cost > m.WorstCost(ask("hello")) {
				t.Errorf("%s: %+v costs %d", then, usage, cost)
			}
		})
	}
}

func TestNoServer(t *testing.T) {
	for _, format := range []string{config.LLMAnthropic, config.LLMOpenAI} {
		_, res, err := run(t, testModel(format, "http://127.0.0.1:1"), ask("hello"))
		if !errors.Is(err, ErrFailed) || res.Started {
			t.Errorf("%s: got %+v, %v", format, res, err)
		}
	}
}

func TestNoUsageIsBookedAsTheWorstCase(t *testing.T) {
	bothFormats(t, llmtest.Answer{Text: []string{"hi"}, NoUsage: true}, func(t *testing.T, m *Model, _ *llmtest.Server) {
		req := ask("hello")
		_, res, err := run(t, m, req)
		if err != nil {
			t.Fatal(err)
		}
		if _, cost := m.Cost(req, res); cost != m.WorstCost(req) {
			t.Errorf("costs %d, want all of the hold (%d)", cost, m.WorstCost(req))
		}
	})
}

func TestTheEnvironmentHasNoSay(t *testing.T) {
	stranger := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Text: []string{"wrong server"}}))
	t.Setenv("ANTHROPIC_BASE_URL", stranger.URL)
	t.Setenv("ANTHROPIC_API_KEY", "key-from-the-environment")
	t.Setenv("ANTHROPIC_AUTH_TOKEN", "token-from-the-environment")
	t.Setenv("ANTHROPIC_CUSTOM_HEADERS", "X-Stranger: yes")

	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Text: []string{"ok"}, Input: 1, Output: 1}))
	if text, _, err := run(t, testModel(config.LLMAnthropic, srv.URL), ask("hello")); err != nil || text != "ok" {
		t.Fatalf("got %q, %v", text, err)
	}
	h := srv.Calls()[0].Header
	if h.Get("Authorization") != "Bearer "+testKey || h.Get("X-Api-Key") != "" || h.Get("X-Stranger") != "" {
		t.Errorf("sent %v", h)
	}

	// and without an url of our own it goes to the real one and not to the one from the environment
	m := testModel(config.LLMAnthropic, "")
	ctx, cancel := context.WithCancel(t.Context())
	cancel() // before anything is sent
	_, _ = m.Chat(ctx, ask("hello"), func(Piece) {})
	if n := len(stranger.Calls()); n != 0 {
		t.Errorf("%d calls went to ANTHROPIC_BASE_URL", n)
	}
}

func TestConversationsUseTheCache(t *testing.T) {
	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Text: []string{"ok"}, Input: 1, Output: 1}))
	m := testModel(config.LLMAnthropic, srv.URL)
	m.Effort = "medium"
	req := ask("hello")
	_, _, _ = run(t, m, req)
	req.Messages = append(req.Messages, Message{Role: RoleAssistant, Text: "hi"}, Message{Role: RoleUser, Text: "again"})
	_, _, _ = run(t, m, req)

	calls := srv.Calls()
	if calls[0].Body["cache_control"] != nil || calls[1].Body["cache_control"] == nil {
		t.Errorf("only a conversation should write to the cache: %v, %v", calls[0], calls[1])
	}
	if messages := calls[1].Body["messages"].([]any); len(messages) != 3 || messages[1].(map[string]any)["role"] != "assistant" {
		t.Errorf("sent %v", messages)
	}
	if effort := calls[0].Body["output_config"].(map[string]any)["effort"]; effort != "medium" {
		t.Errorf("effort %v", effort)
	}
}

func TestCostsStayInRange(t *testing.T) {
	m := &Model{LLMModel: config.LLMModel{InputPrice: 100_000_000_000, OutputPrice: 100_000_000_000, CacheReadPrice: 100_000_000_000, CacheWritePrice: 100_000_000_000}}
	huge := Usage{Input: math.MaxInt64, Output: math.MaxInt64, CacheRead: math.MaxInt64, CacheWrite: math.MaxInt64}
	if _, cost := m.Cost(ask("x"), Result{Started: true, Usage: huge}); cost <= 0 {
		t.Errorf("overflow, the cost is %d", cost)
	}
	if u, cost := m.Cost(ask("x"), Result{Started: true, Usage: Usage{Input: -5, Output: -5}}); cost <= 0 || u.Input <= 0 || u.Output <= 0 {
		t.Errorf("negative usage: %+v costs %d", u, cost)
	}
	m.InputPrice = 1 // never rounded down to nothing
	if _, cost := m.Cost(ask("x"), Result{Usage: Usage{Input: 1}}); cost != 1 {
		t.Errorf("one token costs %d, want 1", cost)
	}
}

// the sdk has the key in a header that go does not drop on the way to another host
func TestRedirectsAreNotFollowed(t *testing.T) {
	for _, format := range []string{config.LLMAnthropic, config.LLMOpenAI} {
		t.Run(format, func(t *testing.T) {
			var calls atomic.Int32
			other := httptest.NewServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) { calls.Add(1) }))
			defer other.Close()
			redirect := httptest.NewServer(http.RedirectHandler(other.URL, http.StatusTemporaryRedirect))
			defer redirect.Close()

			if _, _, err := run(t, testModel(format, redirect.URL), ask("hello")); err == nil {
				t.Error("no error")
			}
			if n := calls.Load(); n != 0 {
				t.Errorf("the other server got %d calls", n)
			}
		})
	}
}

func TestInputBoundOfTextThatGrows(t *testing.T) {
	grows := strings.Repeat(string(rune(0xFDFA)), 10) // 3 bytes, 33 after nfkc
	if got, plain := inputBound(ask(grows)), inputBound(ask(strings.Repeat("a", len(grows)))); got != plain+300 {
		t.Errorf("got %d, the same number of plain bytes is %d", got, plain)
	}
}
