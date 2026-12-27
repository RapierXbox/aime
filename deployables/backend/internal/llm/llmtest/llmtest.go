// Package llmtest has model servers for tests. they speak the two formats like the real ones and send every
// answer in small parts, cut without looking at lines or letters
package llmtest

import (
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
)

// Secret is in every error text of the servers, it must not show up anywhere
const Secret = "text of the provider"

// what happens after the text of an Answer
const (
	End   = ""
	Error = "error" // an error in the middle of the stream
	Cut   = "cut"   // the connection is closed
	Stall = "stall" // nothing comes any more
)

type Answer struct {
	Status     int    // not 0 = this error and no answer
	Reason     string // of the error (anthropic)
	RetryAfter string

	Thinking  bool     // before the text
	Reasoning []string // the same, but with a text that is visible
	Redacted  string   // anthropic only, after the thinking
	Text      []string
	Calls     []ToolCall      // after the text
	Wait      <-chan struct{} // before the text
	Then      string
	Raw       string // instead of all this, for a server with a style of its own

	Stop     string // in the words of the format, empty = finished
	Category string // of a refusal (anthropic)

	Input, Output, CacheRead, CacheWrite int64 // Input without the cached ones
	NoUsage                              bool
}

// ToolCall is one the model makes. Input is sent as it is and does not have to be json
type ToolCall struct {
	ID, Name, Input string
}

// Signature is the one of all thinking (anthropic)
const Signature = "EqQBCgIYAhIM"

type Call struct {
	Path   string
	Header http.Header
	Raw    string
	Body   map[string]any
}

type Server struct {
	URL string

	t      *testing.T
	answer func(Call) Answer
	closed chan struct{}

	mu       sync.Mutex
	calls    []Call
	profiles profileBook
}

// Anthropic speaks the messages api
func Anthropic(t *testing.T, answer func(Call) Answer) *Server {
	return start(t, answer, writeAnthropic)
}

// OpenAI speaks chat completions, URL ends with /v1
func OpenAI(t *testing.T, answer func(Call) Answer) *Server {
	s := start(t, answer, writeOpenAI)
	s.URL += "/v1"
	return s
}

// Always gives the same answer to everybody
func Always(a Answer) func(Call) Answer { return func(Call) Answer { return a } }

func (s *Server) Calls() []Call {
	s.mu.Lock()
	defer s.mu.Unlock()
	return append([]Call(nil), s.calls...)
}

func start(t *testing.T, answer func(Call) Answer, write func(*stream, Call, Answer)) *Server {
	t.Helper()
	s := &Server{t: t, answer: answer, closed: make(chan struct{})}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		raw, _ := io.ReadAll(r.Body)
		call := Call{Path: r.URL.Path, Header: r.Header.Clone(), Raw: string(raw)}
		if s.profile(w, r, call) {
			return
		}
		if err := json.Unmarshal(raw, &call.Body); err != nil {
			t.Errorf("the request is not json: %v", err)
		}
		s.mu.Lock()
		s.calls = append(s.calls, call)
		s.mu.Unlock()
		write(&stream{w: w, r: r, closed: s.closed}, call, s.answer(call))
	}))
	t.Cleanup(func() {
		close(s.closed) // the stalled ones
		srv.Close()
	})
	s.URL = srv.URL
	return s
}

type stream struct {
	w      http.ResponseWriter
	r      *http.Request
	closed chan struct{}
}

func (s *stream) send(text string) {
	const part = 7 // shorter than every field name, and it cuts umlauts in half
	for len(text) > 0 {
		n := min(part, len(text))
		if _, err := io.WriteString(s.w, text[:n]); err != nil {
			return
		}
		_ = http.NewResponseController(s.w).Flush()
		text = text[n:]
	}
}

func (s *stream) event(name string, v any) {
	data, _ := json.Marshal(v)
	if name != "" {
		s.send("event: " + name + "\n")
	}
	s.send("data: " + string(data) + "\n\n")
}

func (s *stream) wait(c <-chan struct{}) {
	if c == nil {
		return
	}
	select {
	case <-c:
	case <-s.r.Context().Done():
	case <-s.closed:
	}
}

func (s *stream) fail(a Answer, body any) {
	if a.RetryAfter != "" {
		s.w.Header().Set("Retry-After", a.RetryAfter)
	}
	s.w.Header().Set("Content-Type", "application/json")
	s.w.Header().Set("Request-Id", "req_test")
	s.w.WriteHeader(a.Status)
	_ = json.NewEncoder(s.w).Encode(body)
}

// broken does the Then of an answer and reports if that was the end
func (s *stream) broken(a Answer, sendError func()) bool {
	switch a.Then {
	case Error:
		sendError()
	case Cut:
		panic(http.ErrAbortHandler)
	case Stall:
		s.wait(make(chan struct{}))
	default:
		return false
	}
	return true
}

type obj = map[string]any

var anthropicErrors = map[int]string{
	400: "invalid_request_error", 401: "authentication_error", 402: "billing_error", 403: "permission_error",
	404: "not_found_error", 413: "invalid_request_error", 429: "rate_limit_error", 500: "api_error", 529: "overloaded_error",
}

func writeAnthropic(s *stream, call Call, a Answer) {
	problem := func(kind string) obj {
		return obj{"type": "error", "error": obj{"type": kind, "message": Secret + ": " + a.Reason + call.Raw}, "request_id": "req_test"}
	}
	if a.Status != 0 {
		s.fail(a, problem(anthropicErrors[a.Status]))
		return
	}
	s.w.Header().Set("Content-Type", "text/event-stream; charset=utf-8")
	s.w.Header().Set("Request-Id", "req_test")
	if a.Raw != "" {
		s.send(a.Raw)
		return
	}
	usage := obj{"input_tokens": a.Input, "cache_creation_input_tokens": a.CacheWrite, "cache_read_input_tokens": a.CacheRead, "output_tokens": 1}
	if a.NoUsage {
		usage = obj{}
	}
	s.event("message_start", obj{"type": "message_start", "message": obj{
		"id": "msg_test", "type": "message", "role": "assistant", "model": call.Body["model"], "content": []any{},
		"stop_reason": nil, "stop_sequence": nil, "usage": usage,
	}})
	s.event("ping", obj{"type": "ping"})
	index, open := 0, false
	stop := func() {
		if open {
			s.event("content_block_stop", obj{"type": "content_block_stop", "index": index})
			index, open = index+1, false
		}
	}
	block := func(content obj, deltas ...obj) {
		stop() // the one before
		open = true
		s.event("content_block_start", obj{"type": "content_block_start", "index": index, "content_block": content})
		for _, delta := range deltas {
			s.event("content_block_delta", obj{"type": "content_block_delta", "index": index, "delta": delta})
		}
	}
	if a.Thinking || a.Reasoning != nil {
		deltas := deltasOf("thinking_delta", "thinking", a.Reasoning)
		block(obj{"type": "thinking", "thinking": "", "signature": ""}, append(deltas, obj{"type": "signature_delta", "signature": Signature})...)
	}
	if a.Redacted != "" {
		block(obj{"type": "redacted_thinking", "data": a.Redacted})
	}
	stop()
	s.wait(a.Wait)
	if len(a.Text) > 0 {
		block(obj{"type": "text", "text": ""}, deltasOf("text_delta", "text", a.Text)...)
	}
	for _, c := range a.Calls {
		content := obj{"type": "tool_use", "id": c.ID, "name": c.Name, "input": obj{}, "caller": obj{"type": "direct"}}
		block(content, deltasOf("input_json_delta", "partial_json", append([]string{""}, parts(c.Input)...))...)
	}
	if s.broken(a, func() { s.event("error", problem("overloaded_error")) }) {
		return
	}
	stop()
	reason, details := a.Stop, any(nil)
	if reason == "" {
		reason = "end_turn"
		if len(a.Calls) > 0 {
			reason = "tool_use"
		}
	}
	if reason == "refusal" {
		category := any(nil)
		if a.Category != "" {
			category = a.Category
		}
		details = obj{"type": "refusal", "category": category, "explanation": nil}
	}
	usage = obj{"output_tokens": a.Output}
	if a.NoUsage {
		usage = obj{}
	}
	s.event("message_delta", obj{"type": "message_delta", "delta": obj{"stop_reason": reason, "stop_sequence": nil, "stop_details": details}, "usage": usage})
	s.event("message_stop", obj{"type": "message_stop"})
}

// parts cuts the json of a call without looking what is in it
func parts(text string) (out []string) {
	for i, r := range text {
		if i%5 == 0 || out == nil {
			out = append(out, "")
		}
		out[len(out)-1] += string(r)
	}
	return out
}

func deltasOf(kind, field string, texts []string) []obj {
	out := make([]obj, len(texts))
	for i, text := range texts {
		out[i] = obj{"type": kind, field: text}
	}
	return out
}

func writeOpenAI(s *stream, call Call, a Answer) {
	problem := obj{"error": obj{"code": a.Status, "message": Secret + ": " + call.Raw, "type": "server_error"}}
	if a.Status != 0 {
		s.fail(a, problem)
		return
	}
	s.w.Header().Set("Content-Type", "text/event-stream")
	if a.Raw != "" {
		s.send(a.Raw)
		return
	}
	chunk := func(delta obj, finish any) {
		s.event("", obj{
			"id": "chatcmpl-test", "object": "chat.completion.chunk", "created": 1, "model": call.Body["model"],
			"choices": []any{obj{"index": 0, "delta": delta, "finish_reason": finish}}, "usage": nil,
		})
	}
	s.send(": ping\r\n\r\n")
	chunk(obj{"role": "assistant", "content": nil}, nil)
	if a.Thinking {
		chunk(obj{"reasoning_content": "hm"}, nil)
	}
	for _, text := range a.Reasoning {
		chunk(obj{"reasoning_content": text}, nil)
	}
	s.wait(a.Wait)
	for _, text := range a.Text {
		chunk(obj{"content": text}, nil)
	}
	for i, c := range a.Calls {
		chunk(obj{"tool_calls": []any{obj{"index": i, "id": c.ID, "type": "function", "function": obj{"name": c.Name, "arguments": ""}}}}, nil)
		for _, part := range parts(c.Input) {
			chunk(obj{"tool_calls": []any{obj{"index": i, "function": obj{"arguments": part}}}}, nil)
		}
	}
	if s.broken(a, func() { s.event("", problem) }) {
		return
	}
	stop := a.Stop
	if stop == "" {
		stop = "stop"
		if len(a.Calls) > 0 {
			stop = "tool_calls"
		}
	}
	chunk(obj{}, stop)
	if !a.NoUsage {
		s.event("", obj{
			"id": "chatcmpl-test", "object": "chat.completion.chunk", "created": 1, "model": call.Body["model"], "choices": []any{},
			"usage": obj{
				"prompt_tokens": a.Input + a.CacheRead, "completion_tokens": a.Output, "total_tokens": a.Input + a.CacheRead + a.Output,
				"prompt_tokens_details": obj{"cached_tokens": a.CacheRead},
			},
		})
	}
	s.send("data: [DONE]\n\n")
}

// Joined is the whole text of an answer
func (a Answer) Joined() string { return strings.Join(a.Text, "") }

func (c Call) String() string { return fmt.Sprintf("%s %s", c.Path, c.Raw) }
