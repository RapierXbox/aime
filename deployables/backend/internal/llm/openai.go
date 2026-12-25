package llm

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"net/http"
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
	return &openaiBackend{
		url: b.URL + "/chat/completions",
		key: b.Key,
		// a redirect would carry the prompt to a server that is not in the settings
		client: &http.Client{CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }},
	}
}

type openaiMessage struct {
	Role    string `json:"role"`
	Content string `json:"content"`
}

type openaiRequest struct {
	Model         string          `json:"model"`
	Messages      []openaiMessage `json:"messages"`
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
			ReasoningContent string `json:"reasoning_content"`
			Reasoning        string `json:"reasoning"`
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
		body.Messages = append(body.Messages, openaiMessage{Role: msg.Role, Content: msg.Text})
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

	var res Result
	res, err = readChunks(ctx, cancel, httpRes, emit)
	if res.Stop == "" {
		res.Usage.Output = 0 // some servers count along, but this is not the end
	}
	return res, err
}

func readChunks(ctx context.Context, cancel context.CancelFunc, httpRes *http.Response, emit func(Piece)) (Result, error) {
	var res Result
	// only from the first token on: a small server can take long to read the prompt
	stalled := time.AfterFunc(stallTimeout, cancel)
	stalled.Stop()
	defer stalled.Stop()

	lines := bufio.NewScanner(httpRes.Body)
	lines.Buffer(nil, maxEventLine)
	for lines.Scan() {
		if res.Started {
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
			res.Started = res.Started || d.Content != "" || d.ReasoningContent != "" || d.Reasoning != ""
			if d.Content != "" {
				emit(Piece{Text: d.Content})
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
	case "length":
		return StopMaxTokens
	case "content_filter":
		return StopRefusal
	default:
		return StopOther
	}
}
