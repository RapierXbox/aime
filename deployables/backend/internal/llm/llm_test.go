package llm

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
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
		{config.LLMOpenAI, "tool_calls", StopOther}, // there are none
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

func shortStall(t *testing.T) {
	old := stallTimeout
	stallTimeout = 100 * time.Millisecond
	t.Cleanup(func() { stallTimeout = old })
}

// ollama is silent while the model writes a call
func TestSilenceBeforeACallIsNoStall(t *testing.T) {
	shortStall(t)
	m := testModel(config.LLMOpenAI, llmtest.OpenAI(t, func(llmtest.Call) llmtest.Answer {
		wait := make(chan struct{})
		time.AfterFunc(4*stallTimeout, func() { close(wait) })
		calls := []llmtest.ToolCall{{ID: "call_1", Name: "read_mail", Input: `{"id":"1"}`}}
		return llmtest.Answer{Reasoning: []string{"hm"}, Wait: wait, Calls: calls, Input: 40, Output: 7}
	}).URL)
	got, res, err := pieces(t, m, askWithTools())
	if err != nil || res != (Result{Stop: StopToolUse, Started: true, Usage: Usage{Input: 40, Output: 7}}) {
		t.Errorf("got %+v, %v", res, err)
	}
	wantPieces(t, got, "thinking hm", "start call_1 read_mail", `tool_call call_1 read_mail    {"id":"1"}`)

	if _, _, err := run(t, m, ask("hello")); !errors.Is(err, ErrTimeout) {
		t.Errorf("without tools it is still one, got %v", err)
	}
}

func TestServerThatNeverHangsUp(t *testing.T) {
	shortStall(t)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.Copy(io.Discard, r.Body) // or the server does not notice that the client is gone
		_, _ = io.WriteString(w, "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n")
		_ = http.NewResponseController(w).Flush()
		<-r.Context().Done()
	}))
	defer srv.Close()
	for _, req := range []Request{ask("hello"), askWithTools()} {
		ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
		start := time.Now()
		res, err := testModel(config.LLMOpenAI, srv.URL).Chat(ctx, req, func(Piece) {})
		cancel()
		if err != nil || res.Stop != StopEnd || time.Since(start) > 4*time.Second {
			t.Errorf("got %+v, %v after %s", res, err, time.Since(start))
		}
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

// what goes out for a request without tools must not change, the cache and the prices depend on it
func TestPlainTextStaysTheSame(t *testing.T) {
	want := map[string][]string{
		config.LLMAnthropic: {
			`{"max_tokens":100,"messages":[{"content":[{"text":"hello \u003cb\u003e \u0026 ü","type":"text"}],"role":"user"}],"model":"provider-model","system":[{"text":"be short","type":"text"}],"stream":true}`,
			`{"max_tokens":100,"messages":[{"content":[{"text":"hello \u003cb\u003e \u0026 ü","type":"text"}],"role":"user"},{"content":[{"text":"hi","type":"text"}],"role":"assistant"},{"content":[{"text":"again","type":"text"}],"role":"user"}],"model":"provider-model","cache_control":{"type":"ephemeral"},"system":[{"text":"be short","type":"text"}],"stream":true}`,
		},
		config.LLMOpenAI: {
			`{"model":"provider-model","messages":[{"role":"system","content":"be short"},{"role":"user","content":"hello \u003cb\u003e \u0026 ü"}],"max_tokens":100,"stream":true,"stream_options":{"include_usage":true}}`,
			`{"model":"provider-model","messages":[{"role":"system","content":"be short"},{"role":"user","content":"hello \u003cb\u003e \u0026 ü"},{"role":"assistant","content":"hi"},{"role":"user","content":"again"}],"max_tokens":100,"stream":true,"stream_options":{"include_usage":true}}`,
		},
	}
	bothFormats(t, llmtest.Answer{Text: []string{"ok"}, Input: 1, Output: 1}, func(t *testing.T, m *Model, srv *llmtest.Server) {
		req := ask("hello <b> & ü")
		_, _, _ = run(t, m, req)
		req.Messages = append(req.Messages, Message{Role: RoleAssistant, Text: "hi"}, Message{Role: RoleUser, Text: "again"})
		_, _, _ = run(t, m, req)
		if n := inputBound(req); n != 1101 {
			t.Errorf("the bound is %d", n)
		}
		for i, call := range srv.Calls() {
			if want := want[strings.TrimPrefix(t.Name(), "TestPlainTextStaysTheSame/")][i]; call.Raw != want {
				t.Errorf("sent %s\nwant %s", call.Raw, want)
			}
		}
	})
}

const readMailSchema = `{"type":"object","properties":{"id":{"type":"string"},"part":{"type":"integer"}},"required":["id"]}`

// askWithTools is the second step of an agent: it thought, said something, made two calls and has the results
func askWithTools() Request {
	req := ask("what is new?")
	req.Tools = []Tool{
		{Name: "list_mail", InputSchema: json.RawMessage(`{}`)},
		{Name: "read_mail", Description: "reads one mail", InputSchema: json.RawMessage(readMailSchema)},
	}
	req.Messages = append(req.Messages,
		Message{Role: RoleAssistant, Blocks: []Block{
			{Type: BlockThinking, Text: "hm", Signature: "c2ln"},
			{Type: BlockRedactedThinking, Data: "ZGF0YQ=="},
			{Type: BlockText, Text: "let me look"},
			{Type: BlockToolCall, ID: "call_1", Name: "read_mail", Input: json.RawMessage(`{"part":2,"id":"<a@b>"}`)},
			{Type: BlockToolCall, ID: "call_2", Name: "list_mail", Input: json.RawMessage(`{}`)},
		}},
		Message{Role: RoleUser, Blocks: []Block{
			{Type: BlockToolResult, ID: "call_2", IsError: true},
			{Type: BlockToolResult, ID: "call_1", Content: "Grüße"},
			{Type: BlockText, Text: "be quick"},
			{Type: BlockText, Text: "please"},
		}},
	)
	return req
}

// pieces runs a request and writes down everything that comes out
func pieces(t *testing.T, m *Model, req Request) ([]string, Result, error) {
	t.Helper()
	var out []string
	res, err := m.Chat(t.Context(), req, func(p Piece) {
		switch {
		case p.Text != "":
			out = append(out, "text "+p.Text)
		case p.Thinking != "":
			out = append(out, "thinking "+p.Thinking)
		case p.Start != nil:
			out = append(out, fmt.Sprintf("start %s %s", p.Start.ID, p.Start.Name))
		case p.Block != nil:
			b := p.Block
			out = append(out, strings.TrimSpace(strings.Join([]string{b.Type, b.ID, b.Name, b.Text, b.Signature, b.Data, string(b.Input)}, " ")))
		}
	})
	return out, res, err
}

func wantPieces(t *testing.T, got []string, want ...string) {
	t.Helper()
	if g, w := strings.Join(got, "\n"), strings.Join(want, "\n"); g != w {
		t.Errorf("got\n%s\nwant\n%s", g, w)
	}
}

func TestToolRoundTrip(t *testing.T) {
	want := map[string]string{
		config.LLMAnthropic: `{
			"model": "provider-model", "max_tokens": 100, "stream": true, "cache_control": {"type": "ephemeral"},
			"system": [{"type": "text", "text": "be short", "cache_control": {"type": "ephemeral"}}],
			"tools": [
				{"name": "list_mail", "input_schema": {"type": "object"}},
				{"name": "read_mail", "description": "reads one mail", "input_schema": ` + readMailSchema + `, "cache_control": {"type": "ephemeral"}}
			],
			"messages": [
				{"role": "user", "content": [{"type": "text", "text": "what is new?"}]},
				{"role": "assistant", "content": [
					{"type": "thinking", "thinking": "hm", "signature": "c2ln"},
					{"type": "redacted_thinking", "data": "ZGF0YQ=="},
					{"type": "text", "text": "let me look"},
					{"type": "tool_use", "id": "call_1", "name": "read_mail", "input": {"part": 2, "id": "<a@b>"}},
					{"type": "tool_use", "id": "call_2", "name": "list_mail", "input": {}}
				]},
				{"role": "user", "content": [
					{"type": "tool_result", "tool_use_id": "call_2", "is_error": true, "content": [{"type": "text", "text": "(empty)"}]},
					{"type": "tool_result", "tool_use_id": "call_1", "content": [{"type": "text", "text": "Grüße"}]},
					{"type": "text", "text": "be quick"},
					{"type": "text", "text": "please"}
				]}
			]
		}`,
		config.LLMOpenAI: `{
			"model": "provider-model", "max_tokens": 100, "stream": true, "stream_options": {"include_usage": true},
			"tools": [
				{"type": "function", "function": {"name": "list_mail", "parameters": {}}},
				{"type": "function", "function": {"name": "read_mail", "description": "reads one mail", "parameters": ` + readMailSchema + `}}
			],
			"messages": [
				{"role": "system", "content": "be short"},
				{"role": "user", "content": "what is new?"},
				{"role": "assistant", "content": "let me look", "tool_calls": [
					{"id": "call_1", "type": "function", "function": {"name": "read_mail", "arguments": "{\"part\":2,\"id\":\"<a@b>\"}"}},
					{"id": "call_2", "type": "function", "function": {"name": "list_mail", "arguments": "{}"}}
				]},
				{"role": "tool", "tool_call_id": "call_2", "content": ""},
				{"role": "tool", "tool_call_id": "call_1", "content": "Grüße"},
				{"role": "user", "content": "be quick\n\nplease"}
			]
		}`,
	}
	input := `{"id": "ü \" }", "part": [1, {"a": null}]}`
	answer := llmtest.Answer{
		Reasoning: []string{"so ", "what"}, Text: []string{"one ", "more"}, Input: 40, Output: 20,
		Calls: []llmtest.ToolCall{{ID: "call_3", Name: "read_mail", Input: input}, {ID: "call_4", Name: "list_mail"}},
	}
	bothFormats(t, answer, func(t *testing.T, m *Model, srv *llmtest.Server) {
		format := strings.TrimPrefix(t.Name(), "TestToolRoundTrip/")
		got, res, err := pieces(t, m, askWithTools())
		if err != nil {
			t.Fatal(err)
		}
		if res != (Result{Stop: StopToolUse, Started: true, Usage: Usage{Input: 40, Output: 20}}) {
			t.Errorf("got %+v", res)
		}
		one, two := "tool_call call_3 read_mail    "+input, "tool_call call_4 list_mail    {}"
		if format == config.LLMAnthropic {
			wantPieces(t, got, "thinking so ", "thinking what", "thinking   so what "+llmtest.Signature, "text one ", "text more",
				"start call_3 read_mail", one, "start call_4 list_mail", two)
		} else { // no thinking to send back
			wantPieces(t, got, "thinking so ", "thinking what", "text one ", "text more",
				"start call_3 read_mail", "start call_4 list_mail", one, two)
		}

		var body map[string]any
		if err := json.Unmarshal([]byte(want[format]), &body); err != nil {
			t.Fatal(err)
		}
		sent, _ := json.Marshal(srv.Calls()[0].Body)
		if want, _ := json.Marshal(body); string(sent) != string(want) {
			t.Errorf("sent %s\nwant %s", sent, want)
		}
		// the order inside a schema and an input is what the model reads, and what the cache depends on
		if raw := srv.Calls()[0].Raw; !strings.Contains(raw, `"properties":{"id":{"type":"string"},"part":{"type":"integer"}}`) {
			t.Errorf("the schema was changed: %s", raw)
		}
	})
}

// the app can change its system text while a call waits for the user
func TestThoughtsOfAnotherConversationAreLeftOut(t *testing.T) {
	srv := llmtest.Anthropic(t, func(c llmtest.Call) llmtest.Answer {
		if strings.Contains(c.Raw, `"signature"`) || strings.Contains(c.Raw, `"redacted_thinking"`) {
			return llmtest.Answer{Status: 400, Reason: "The block is bound to a different conversation. "}
		}
		return llmtest.Answer{Text: []string{"ok"}, Input: 1, Output: 1}
	})
	req := askWithTools()
	text, res, err := run(t, testModel(config.LLMAnthropic, srv.URL), req)
	if err != nil || text != "ok" || res.Stop != StopEnd {
		t.Errorf("got %q, %+v, %v", text, res, err)
	}
	calls := srv.Calls()
	if len(calls) != 2 || !strings.Contains(calls[1].Raw, "let me look") {
		t.Errorf("sent %d times, the last one was %s", len(calls), calls[len(calls)-1].Raw)
	}
	if len(req.Messages[1].Blocks) != 5 {
		t.Error("the request of the caller was changed")
	}
}

func TestRedactedThinkingIsPassedOn(t *testing.T) {
	answer := llmtest.Answer{Thinking: true, Redacted: "ZGF0YQ==", Text: []string{"ok"}, Input: 1, Output: 1}
	got, _, err := pieces(t, testModel(config.LLMAnthropic, llmtest.Anthropic(t, llmtest.Always(answer)).URL), askWithTools())
	if err != nil {
		t.Fatal(err)
	}
	wantPieces(t, got, "thinking    "+llmtest.Signature, "redacted_thinking     ZGF0YQ==", "text ok")
}

// the first step of an agent already writes to the cache, the second one follows right after it
func TestAgentsUseTheCache(t *testing.T) {
	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Text: []string{"ok"}, Input: 1, Output: 1}))
	req := askWithTools()
	req.Messages, req.System = req.Messages[:1], ""
	_, _, _ = run(t, testModel(config.LLMAnthropic, srv.URL), req)
	if raw := srv.Calls()[0].Raw; strings.Count(raw, `"cache_control"`) != 2 { // after the last tool and at the end
		t.Errorf("sent %s", raw)
	}
}

func TestOnlyAToolCallIsAnAnswer(t *testing.T) {
	calls := []llmtest.ToolCall{{ID: "call_1", Name: "read_mail", Input: `{"id":"1"}`}}
	bothFormats(t, llmtest.Answer{Calls: calls, Then: llmtest.Cut, Input: 40}, func(t *testing.T, m *Model, _ *llmtest.Server) {
		got, res, err := pieces(t, m, askWithTools())
		if err == nil || !res.Started || res.Stop != "" {
			t.Fatalf("got %+v, %v", res, err)
		}
		wantPieces(t, got, "start call_1 read_mail") // it never got to the end
		if usage, _ := m.Cost(askWithTools(), res); usage.Output != 100 {
			t.Errorf("%+v is booked, want all of max_tokens", usage)
		}
	})
}

func TestBrokenToolCalls(t *testing.T) {
	stops := map[string]string{config.LLMAnthropic: "max_tokens", config.LLMOpenAI: "length"}
	for _, input := range []string{`{"id": "<private>`, `["<private>"]`, `"<private>"`, `{} {}`, `null`} {
		answer := llmtest.Answer{Calls: []llmtest.ToolCall{{ID: "call_1", Name: "read_mail", Input: input}}, Input: 40, Output: 7}
		bothFormats(t, answer, func(t *testing.T, m *Model, _ *llmtest.Server) {
			got, res, err := pieces(t, m, askWithTools())
			if !errors.Is(err, ErrFailed) || strings.Contains(err.Error(), "private") {
				t.Errorf("%s: got %v", input, err)
			}
			wantPieces(t, got, "start call_1 read_mail")
			// the backend said what it cost, so nothing has to be guessed
			if usage, _ := m.Cost(askWithTools(), res); usage != (Usage{Input: 40, Output: 7}) {
				t.Errorf("%s: %+v is booked", input, usage)
			}
		})
		// the same is no surprise when there was no room for more
		for _, format := range []string{config.LLMAnthropic, config.LLMOpenAI} {
			answer.Stop = stops[format]
			start := llmtest.Anthropic
			if format == config.LLMOpenAI {
				start = llmtest.OpenAI
			}
			got, res, err := pieces(t, testModel(format, start(t, llmtest.Always(answer)).URL), askWithTools())
			if err != nil || res.Stop != StopMaxTokens {
				t.Errorf("%s %s: got %+v, %v", format, input, res, err)
			}
			wantPieces(t, got, "start call_1 read_mail")
		}
	}
}

// no input looks like a call of a tool without parameters, but this one was going to have some
func TestCallThatWasCutOffBeforeItsInput(t *testing.T) {
	calls := []llmtest.ToolCall{{ID: "call_1", Name: "list_mail"}, {ID: "call_2", Name: "read_mail"}}
	t.Run(config.LLMAnthropic, func(t *testing.T) {
		answer := llmtest.Answer{Calls: calls, Stop: "max_tokens", Input: 40, Output: 7}
		got, res, err := pieces(t, testModel(config.LLMAnthropic, llmtest.Anthropic(t, llmtest.Always(answer)).URL), askWithTools())
		if err != nil || res.Stop != StopMaxTokens {
			t.Errorf("got %+v, %v", res, err)
		}
		// the first one is complete, or there would not be a second one
		wantPieces(t, got, "start call_1 list_mail", "tool_call call_1 list_mail    {}", "start call_2 read_mail")
	})
	t.Run(config.LLMOpenAI, func(t *testing.T) {
		answer := llmtest.Answer{Calls: calls, Stop: "length", Input: 40, Output: 7}
		got, res, err := pieces(t, testModel(config.LLMOpenAI, llmtest.OpenAI(t, llmtest.Always(answer)).URL), askWithTools())
		if err != nil || res.Stop != StopMaxTokens {
			t.Errorf("got %+v, %v", res, err)
		}
		wantPieces(t, got, "start call_1 list_mail", "start call_2 read_mail")
	})
}

func TestThinkingThatWasCutOffIsNoBlock(t *testing.T) {
	var raw strings.Builder
	for _, event := range [][2]string{
		{"message_start", `"message":{"usage":{"input_tokens":5,"output_tokens":1}}`},
		{"content_block_start", `"index":0,"content_block":{"type":"thinking","thinking":"","signature":""}`},
		{"content_block_delta", `"index":0,"delta":{"type":"thinking_delta","thinking":"well"}`},
		{"content_block_stop", `"index":0`},
		{"message_delta", `"delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":9}`},
	} {
		fmt.Fprintf(&raw, "event: %s\ndata: {\"type\":%q,%s}\n\n", event[0], event[0], event[1])
	}
	got, res, err := pieces(t, testModel(config.LLMAnthropic, llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Raw: raw.String()})).URL), askWithTools())
	if err != nil || res.Stop != StopMaxTokens || res.Usage.Output != 9 {
		t.Fatalf("got %+v, %v", res, err)
	}
	wantPieces(t, got, "thinking well")
}

// completions is an answer of a server with a style of its own
func completions(reason string, deltas ...string) string {
	var raw strings.Builder
	for _, delta := range deltas {
		fmt.Fprintf(&raw, "data: {\"choices\":[{\"delta\":%s,\"finish_reason\":null}]}\n\n", delta)
	}
	fmt.Fprintf(&raw, "data: {\"choices\":[{\"delta\":{},\"finish_reason\":%q}]}\n\n", reason)
	return raw.String() + "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":4}}\n\ndata: [DONE]\n\n"
}

func TestCallsNobodyAskedFor(t *testing.T) {
	for _, tc := range []struct {
		reason, arguments string
		want              Stop
	}{
		{"stop", `{\"a\"`, StopEnd},
		{"stop", `{}`, StopEnd},
		{"tool_calls", `{}`, StopOther},
	} {
		raw := completions(tc.reason, `{"content":"hi"}`, `{"tool_calls":[{"index":0,"id":"a","function":{"name":"read_mail","arguments":"`+tc.arguments+`"}}]}`)
		got, res, err := pieces(t, testModel(config.LLMOpenAI, llmtest.OpenAI(t, llmtest.Always(llmtest.Answer{Raw: raw})).URL), ask("hello"))
		if err != nil || res.Stop != tc.want {
			t.Errorf("%s %s: got %+v, %v", tc.reason, tc.arguments, res, err)
		}
		wantPieces(t, got, "text hi")
	}
}

// not every server that speaks chat completions does it like openai
func TestOddChatCompletions(t *testing.T) {
	for name, tc := range map[string]struct {
		raw  string
		want []string // ID is one that was made up
	}{
		"whole calls, always index 0": {
			completions("tool_calls", `{"tool_calls":[{"index":0,"id":"a","function":{"name":"list_mail","arguments":"{}"}},{"index":0,"id":"b","function":{"name":"read_mail","arguments":"{\"id\":1}"}}]}`),
			[]string{"start a list_mail", "start b read_mail", "tool_call a list_mail    {}", `tool_call b read_mail    {"id":1}`},
		},
		"no id, no index and it says stop": {
			completions("stop", `{"tool_calls":[{"function":{"name":"read_mail","arguments":""}}]}`, `{"tool_calls":[{"function":{"arguments":"{\"id\""}}]}`, `{"tool_calls":[{"function":{"arguments":":1}"}}]}`),
			[]string{"start ID read_mail", `tool_call ID read_mail    {"id":1}`},
		},
		"two whole calls without id and index, the first has no input": {
			completions("tool_calls", `{"tool_calls":[{"function":{"name":"list_mail","arguments":""}},{"function":{"name":"read_mail","arguments":"{\"id\":1}"}}]}`),
			[]string{"start ID list_mail", "start ID read_mail", "tool_call ID list_mail    {}", `tool_call ID read_mail    {"id":1}`},
		},
		"the same with an empty object": {
			completions("tool_calls", `{"tool_calls":[{"function":{"name":"list_mail","arguments":"{}"}},{"function":{"name":"read_mail","arguments":"{\"id\":1}"}}]}`),
			[]string{"start ID list_mail", "start ID read_mail", "tool_call ID list_mail    {}", `tool_call ID read_mail    {"id":1}`},
		},
		"the same tool twice without id and index": {
			completions("stop", `{"tool_calls":[{"function":{"name":"read_mail","arguments":"{\"id\":1}"}}]}`, `{"tool_calls":[{"function":{"name":"read_mail","arguments":"{\"id\":2}"}}]}`),
			[]string{"start ID read_mail", "start ID read_mail", `tool_call ID read_mail    {"id":1}`, `tool_call ID read_mail    {"id":2}`},
		},
		"one call without id, but with its name every time": {
			completions("stop", `{"tool_calls":[{"function":{"name":"read_mail","arguments":""}}]}`, `{"tool_calls":[{"function":{"name":"read_mail","arguments":"{\"id\""}}]}`, `{"tool_calls":[{"function":{"name":"read_mail","arguments":":1}"}}]}`),
			[]string{"start ID read_mail", `tool_call ID read_mail    {"id":1}`},
		},
		"two calls mixed, id and name every time": {
			completions("stop", `{"tool_calls":[{"index":0,"id":"a","function":{"name":"read_mail","arguments":"{\"id\":"}},{"index":1,"id":"b","function":{"name":"read_mail","arguments":"{\"id\":"}}]}`,
				`{"tool_calls":[{"index":1,"id":"b","function":{"name":"read_mail","arguments":"2}"}},{"index":0,"id":"a","function":{"name":"read_mail","arguments":"1}"}}]}`),
			[]string{"start a read_mail", "start b read_mail", `tool_call a read_mail    {"id":1}`, `tool_call b read_mail    {"id":2}`},
		},
		"thinking under both names": {
			completions("tool_calls", `{"reasoning":"hm","reasoning_content":"hm"}`, `{"reasoning":"so"}`, `{"content":null,"tool_calls":[{"index":0,"id":"a","function":{"name":"list_mail","arguments":" "}}]}`),
			[]string{"thinking hm", "thinking so", "start a list_mail", "tool_call a list_mail    {}"},
		},
	} {
		t.Run(name, func(t *testing.T) {
			got, res, err := pieces(t, testModel(config.LLMOpenAI, llmtest.OpenAI(t, llmtest.Always(llmtest.Answer{Raw: tc.raw})).URL), askWithTools())
			if err != nil || res != (Result{Stop: StopToolUse, Started: true, Usage: Usage{Input: 3, Output: 4}}) {
				t.Fatalf("got %+v, %v", res, err)
			}
			for i := range got {
				if _, id, ok := strings.Cut(got[i], " call_"); ok {
					id, _, _ = strings.Cut(id, " ")
					got[i] = strings.Replace(got[i], "call_"+id, "ID", 1)
				}
			}
			wantPieces(t, got, tc.want...)
		})
	}
}

func TestInputBoundOfTools(t *testing.T) {
	const n = 1000
	long := strings.Repeat("a", n)
	quoted := func(s string) json.RawMessage { return json.RawMessage(`{"a":"` + s + `"}`) }
	for name, tc := range map[string]struct {
		change func(*Request, string)
		plain  bool // no backend writes it as json
	}{
		"tool name":     {func(r *Request, s string) { r.Tools[1].Name += s }, true},
		"description":   {func(r *Request, s string) { r.Tools[1].Description += s }, false},
		"schema":        {func(r *Request, s string) { r.Tools[1].InputSchema = quoted(s) }, false},
		"thinking":      {func(r *Request, s string) { r.Messages[1].Blocks[0].Text += s }, true},
		"signature":     {func(r *Request, s string) { r.Messages[1].Blocks[0].Signature += s }, true},
		"redacted":      {func(r *Request, s string) { r.Messages[1].Blocks[1].Data += s }, true},
		"text":          {func(r *Request, s string) { r.Messages[1].Blocks[2].Text += s }, true},
		"id":            {func(r *Request, s string) { r.Messages[1].Blocks[3].ID += s }, true},
		"called name":   {func(r *Request, s string) { r.Messages[1].Blocks[3].Name += s }, true},
		"input":         {func(r *Request, s string) { r.Messages[1].Blocks[3].Input = quoted(s) }, false},
		"result":        {func(r *Request, s string) { r.Messages[2].Blocks[1].Content += s }, false},
		"id of results": {func(r *Request, s string) { r.Messages[2].Blocks[1].ID += s }, true},
	} {
		with := func(s string) int64 {
			req := askWithTools()
			tc.change(&req, s)
			return inputBound(req)
		}
		if got := with(long) - with(""); got != n {
			t.Errorf("%s: %d bytes more count %d", name, n, got)
		}
		if got := with(strings.Repeat(string(rune(0xFDFA)), n)) - with(""); got < 33*n {
			t.Errorf("%s: a text that grows by nfkc counts %d", name, got)
		}
		if got := with(strings.Repeat(`\n`, n)) - with(""); !tc.plain && got < 3*n { // \\n in a string in a string
			t.Errorf("%s: line breaks count %d", name, got)
		}
	}

	without := askWithTools()
	without.Tools = nil
	if got := inputBound(askWithTools()) - inputBound(without); got < 804+int64(len(readMailSchema)) {
		t.Errorf("the tools count %d, anthropic alone puts up to 804 tokens around them", got)
	}
}

// what a model gets to see can be a lot longer than the json we send
func TestJSONBoundCoversOtherSpellings(t *testing.T) {
	var many []string
	for i := range 200 {
		many = append(many, fmt.Sprintf(`"%c%d":{"a":[1,2],"ü":"<😀>"}`, 'a'+i%26, i))
	}
	raw := json.RawMessage("{" + strings.Join(many, ",") + "}")
	bound := jsonBound(raw)

	var ascii strings.Builder // like json.dumps in python, and with the spaces it adds
	for _, r := range string(raw) {
		switch {
		case r > 0xFFFF:
			ascii.WriteString(`\ud83d\ude00`)
		case r > 127:
			fmt.Fprintf(&ascii, `\u%04x`, r)
		case r == ',' || r == ':':
			ascii.WriteString(string(r) + " ")
		default:
			ascii.WriteRune(r)
		}
	}
	escaped, _ := json.Marshal(string(raw)) // a string in a string
	// every key as a tag: <parameter name="a">1</parameter> has up to 17 tokens around the name and the value
	tags := len(raw) + 17*strings.Count(string(raw), ":")/2
	for name, n := range map[string]int{"ascii": ascii.Len(), "escaped": len(escaped), "tags": tags} {
		if bound < n {
			t.Errorf("%s has %d bytes, the bound is %d", name, n, bound)
		}
	}
}
