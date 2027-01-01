package llm

import (
	"bufio"
	"bytes"
	"cmp"
	"context"
	"crypto/rand"
	"encoding/json"
	"net/http"
	"strings"
	"time"

	"github.com/rapierxbox/aime/backend/internal/config"
)

const maxEventLine = 1 << 20

// openaiBackend talks to every server with the chat completions format. only what llama.cpp, vllm and
// ollama all know is used
type openaiBackend struct {
	url    string
	key    string
	client *http.Client
}

func newOpenAI(b config.LLMBackend) *openaiBackend {
	return &openaiBackend{url: b.URL + "/chat/completions", key: b.Key, client: httpClient}
}

type openaiMessage struct {
	Role       string       `json:"role"`
	Content    string       `json:"content"` // also with calls, not every server can do without
	ToolCalls  []openaiCall `json:"tool_calls,omitempty"`
	ToolCallID string       `json:"tool_call_id,omitempty"`
}

type openaiCall struct {
	Index    int    `json:"index,omitempty"` // only in a stream
	ID       string `json:"id"`
	Type     string `json:"type"`
	Function struct {
		Name      string `json:"name"`
		Arguments string `json:"arguments"` // json inside a string
	} `json:"function"`
}

type openaiTool struct {
	Type     string         `json:"type"`
	Function openaiFunction `json:"function"`
}

type openaiFunction struct {
	Name        string          `json:"name"`
	Description string          `json:"description,omitempty"`
	Parameters  json.RawMessage `json:"parameters"`
}

type openaiRequest struct {
	Model         string          `json:"model"`
	Messages      []openaiMessage `json:"messages"`
	Tools         []openaiTool    `json:"tools,omitempty"`
	MaxTokens     int64           `json:"max_tokens"`
	Stream        bool            `json:"stream"`
	StreamOptions struct {
		IncludeUsage bool `json:"include_usage"`
	} `json:"stream_options"`
}

type openaiChunk struct {
	Choices []struct {
		Delta struct {
			Content string `json:"content"`
			// thinking, the name depends on the server
			ReasoningContent string       `json:"reasoning_content"`
			Reasoning        string       `json:"reasoning"`
			ToolCalls        []openaiCall `json:"tool_calls"`
		} `json:"delta"`
		FinishReason string `json:"finish_reason"`
	} `json:"choices"`
	Usage *struct {
		PromptTokens        int64 `json:"prompt_tokens"`
		CompletionTokens    int64 `json:"completion_tokens"`
		PromptTokensDetails struct {
			CachedTokens int64 `json:"cached_tokens"`
		} `json:"prompt_tokens_details"`
	} `json:"usage"`
	Error json.RawMessage `json:"error"`
}

func (b *openaiBackend) chat(ctx context.Context, m *Model, req Request, emit func(Piece)) (Result, error) {
	body := openaiRequest{Model: m.ID, MaxTokens: req.MaxTokens, Stream: true}
	body.StreamOptions.IncludeUsage = true
	if req.System != "" {
		body.Messages = append(body.Messages, openaiMessage{Role: "system", Content: req.System})
	}
	for _, msg := range req.Messages {
		body.Messages = append(body.Messages, openaiMessages(msg)...)
	}
	for _, t := range req.Tools {
		body.Tools = append(body.Tools, openaiTool{Type: "function", Function: openaiFunction{Name: t.Name, Description: t.Description, Parameters: t.InputSchema}})
	}
	raw, err := json.Marshal(body)
	if err != nil {
		return Result{}, err
	}

	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	httpReq, err := http.NewRequestWithContext(ctx, http.MethodPost, b.url, bytes.NewReader(raw))
	if err != nil {
		return Result{}, err
	}
	httpReq.Header.Set("Content-Type", "application/json")
	if b.key != "" {
		httpReq.Header.Set("Authorization", "Bearer "+b.key)
	}
	httpRes, err := b.client.Do(httpReq)
	if err != nil {
		return Result{}, err
	}
	defer func() { _ = httpRes.Body.Close() }()
	if httpRes.StatusCode != http.StatusOK {
		return Result{}, &Error{Kind: kindOf(httpRes.StatusCode), Status: httpRes.StatusCode, RetryAfter: retryAfter(httpRes.Header)}
	}

	calls := openaiReader{wanted: len(req.Tools) > 0, at: map[int]*Block{}, emit: emit}
	res, err := readChunks(ctx, cancel, httpRes, &calls, emit)
	if res.Stop == "" {
		res.Usage.Output = 0 // some servers count along, but this is not the end
		return res, err
	}
	if err != nil {
		return res, err
	}
	return calls.finish(res)
}

// openaiMessages: every result is a message of its own there. thinking is left out, these servers do not
// take it back
func openaiMessages(msg Message) []openaiMessage {
	var out []openaiMessage
	var text []string
	rest := openaiMessage{Role: msg.Role}
	for _, b := range msg.content() {
		switch b.Type {
		case BlockText:
			text = append(text, b.Text)
		case BlockToolCall:
			call := openaiCall{ID: b.ID, Type: "function"}
			call.Function.Name, call.Function.Arguments = b.Name, string(b.Input)
			rest.ToolCalls = append(rest.ToolCalls, call)
		case BlockToolResult:
			out = append(out, openaiMessage{Role: "tool", Content: b.Content, ToolCallID: b.ID})
		}
	}
	if len(out) > 0 && len(text) == 0 {
		return out
	}
	rest.Content = strings.Join(text, "\n\n")
	return append(out, rest)
}

// openaiReader puts the calls of an answer together
type openaiReader struct {
	wanted bool           // the request has tools
	at     map[int]*Block // by index, the ones that still grow
	all    []*Block
	emit   func(Piece)
}

func (r *openaiReader) add(d openaiCall) {
	call := r.at[d.Index]
	if call == nil || startsAnother(call, d) {
		call = &Block{Type: BlockToolCall, ID: d.ID}
		if call.ID == "" {
			call.ID = "call_" + rand.Text()
		}
		r.at[d.Index] = call
		r.all = append(r.all, call)
	}
	if call.Name == "" && d.Function.Name != "" {
		call.Name = d.Function.Name
		r.emit(Piece{Start: &ToolStart{ID: call.ID, Name: call.Name}})
	}
	call.Input = append(call.Input, d.Function.Arguments...)
}

// startsAnother: some servers give every call the index 0, and some of them leave out the id as well. others
// repeat the name in every part of the same call
func startsAnother(call *Block, d openaiCall) bool {
	switch {
	case d.Function.Name == "":
		return false
	case d.ID != "":
		return d.ID != call.ID
	default:
		return call.Name != "" && (d.Function.Name != call.Name || IsObject(call.Input))
	}
}

// finish passes the calls on. nothing in the stream says when one is complete, only the end does
func (r *openaiReader) finish(res Result) (Result, error) {
	broken := false
	for _, call := range r.all {
		if !emitCall(call, res.Stop, r.emit) {
			broken = true
		}
	}
	switch {
	case broken:
		return res, brokenCall(res.Stop)
	case len(r.all) > 0 && res.Stop == StopEnd: // some servers always say stop
		res.Stop = StopToolUse
	case len(r.all) == 0 && res.Stop == StopToolUse:
		res.Stop = StopOther
	}
	return res, nil
}

func readChunks(ctx context.Context, cancel context.CancelFunc, httpRes *http.Response, calls *openaiReader, emit func(Piece)) (Result, error) {
	var res Result
	// only from the first token on: a small server can take long to read the prompt. and with tools only after
	// the stop reason: ollama sends nothing while the model writes a call, that can take long too
	stalled := time.AfterFunc(stallTimeout, cancel)
	stalled.Stop()
	defer stalled.Stop()

	lines := bufio.NewScanner(httpRes.Body)
	lines.Buffer(nil, maxEventLine)
	for lines.Scan() {
		if res.Started && (!calls.wanted || res.Stop != "") {
			stalled.Reset(stallTimeout)
		}
		name, data, _ := bytes.Cut(lines.Bytes(), []byte(":"))
		data = bytes.TrimSpace(data)
		if string(name) == "error" { // older llama.cpp
			return res, &Error{Kind: ErrFailed, Detail: "error in the stream"}
		}
		if string(name) != "data" || len(data) == 0 {
			continue
		}
		if string(data) == "[DONE]" {
			return res, nil
		}
		var chunk openaiChunk
		if err := json.Unmarshal(data, &chunk); err != nil {
			return res, &Error{Kind: ErrFailed, Detail: "it sent something that is not json"}
		}
		if len(chunk.Error) > 0 && string(chunk.Error) != "null" {
			return res, &Error{Kind: ErrFailed, Detail: "error in the stream"}
		}
		if u := chunk.Usage; u != nil {
			cached := min(u.PromptTokensDetails.CachedTokens, u.PromptTokens)
			res.Usage = Usage{Input: u.PromptTokens - cached, CacheRead: cached, Output: u.CompletionTokens}
		}
		for _, choice := range chunk.Choices {
			d := choice.Delta
			if !calls.wanted {
				d.ToolCalls = nil // nobody could run them
			}
			thinking := cmp.Or(d.ReasoningContent, d.Reasoning) // some send both, with the same text
			res.Started = res.Started || d.Content != "" || thinking != "" || len(d.ToolCalls) > 0
			if thinking != "" {
				emit(Piece{Thinking: thinking})
			}
			if d.Content != "" {
				emit(Piece{Text: d.Content})
			}
			for _, call := range d.ToolCalls {
				calls.add(call)
			}
			if choice.FinishReason != "" {
				res.Stop = openaiStop(choice.FinishReason)
			}
		}
	}
	if res.Stop != "" {
		return res, nil // the answer is complete, only the end of the stream is missing
	}
	if ctx.Err() != nil {
		return res, &Error{Kind: ErrTimeout}
	}
	if lines.Err() != nil {
		return res, lines.Err()
	}
	return res, nil
}

func openaiStop(reason string) Stop {
	switch reason {
	case "stop":
		return StopEnd
	case "tool_calls":
		return StopToolUse
	case "length":
		return StopMaxTokens
	case "content_filter":
		return StopRefusal
	default:
		return StopOther
	}
}
