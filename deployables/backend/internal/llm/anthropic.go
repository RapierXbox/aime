package llm

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/anthropics/anthropic-sdk-go/v2"
	"github.com/anthropics/anthropic-sdk-go/v2/option"

	"github.com/rapierxbox/aime/backend/internal/config"
)

// stallTimeout ends an answer that started and then sends nothing at all any more. a model that thinks for
// long is no problem, the backends send something in between. a variable for the tests
var stallTimeout = 2 * time.Minute

type anthropicBackend struct {
	client anthropic.Client
}

func newAnthropic(b config.LLMBackend) *anthropicBackend {
	opts := []option.RequestOption{
		// only the key from our settings. without this the sdk also takes a login, a base url or headers
		// that lie around in the environment
		option.WithoutEnvironmentDefaults(),
		option.WithAPIKey(b.Key),
		option.WithHTTPClient(httpClient),
		option.WithMaxRetries(0), // see Model.Chat
		option.WithStreamIdleTimeout(stallTimeout),
	}
	if b.URL != "" {
		opts = append(opts, option.WithBaseURL(b.URL))
	}
	return &anthropicBackend{client: anthropic.NewClient(opts...)}
}

func (b *anthropicBackend) chat(ctx context.Context, m *Model, req Request, emit func(Piece)) (Result, error) {
	res, err := b.answer(ctx, anthropicParams(m, req), emit)
	// the client changed its system text or a tool in the middle of a turn, for example with an update of
	// the app. the thoughts only count for what the model saw back then, without them it thinks again
	if isOtherConversation(err) {
		res, err = b.answer(ctx, anthropicParams(m, req.withoutThoughts()), emit)
	}
	if err != nil {
		return res, anthropicError(err)
	}
	return res, nil
}

// https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/fix-bound-to-a-different-conversation
func isOtherConversation(err error) bool {
	var api *anthropic.Error
	return errors.As(err, &api) && api.StatusCode == http.StatusBadRequest &&
		strings.Contains(api.RawJSON(), "bound to a different conversation")
}

func (r Request) withoutThoughts() Request {
	messages := make([]Message, len(r.Messages))
	for i, msg := range r.Messages {
		msg.Blocks = slices.DeleteFunc(slices.Clone(msg.Blocks), func(b Block) bool {
			return b.Type == BlockThinking || b.Type == BlockRedactedThinking
		})
		messages[i] = msg
	}
	r.Messages = messages
	return r
}

func (b *anthropicBackend) answer(ctx context.Context, params anthropic.MessageNewParams, emit func(Piece)) (Result, error) {
	stream := b.client.Messages.NewStreaming(ctx, params)
	defer func() { _ = stream.Close() }()
	var res Result
	blocks := anthropicReader{open: map[int64]*Block{}, emit: emit}
	for stream.Next() {
		switch ev := stream.Current().AsAny().(type) {
		case anthropic.MessageStartEvent:
			// the output is not final here, message_delta has it
			u := ev.Message.Usage
			res.Usage = Usage{Input: u.InputTokens, CacheRead: u.CacheReadInputTokens, CacheWrite: u.CacheCreationInputTokens}
		case anthropic.ContentBlockStartEvent:
			res.Started = true
			blocks.start(ev)
		case anthropic.ContentBlockDeltaEvent:
			blocks.delta(ev)
		case anthropic.ContentBlockStopEvent:
			blocks.stop(ev)
		case anthropic.MessageDeltaEvent:
			if ev.Delta.StopReason == "" {
				continue
			}
			// the counts are cumulative, the input ones can be left out
			u := ev.Usage
			res.Usage.Output = u.OutputTokens
			res.Usage.Input = max(res.Usage.Input, u.InputTokens)
			res.Usage.CacheRead = max(res.Usage.CacheRead, u.CacheReadInputTokens)
			res.Usage.CacheWrite = max(res.Usage.CacheWrite, u.CacheCreationInputTokens)
			res.Stop = anthropicStop(ev.Delta.StopReason)
			blocks.release(res.Stop)
			res.Free = res.Stop == StopRefusal && !res.Started && !billedRefusal(ev.Delta.StopDetails.Category)
		}
	}
	if err := stream.Err(); err != nil && res.Stop == "" {
		return res, err
	}
	if blocks.broken {
		return res, brokenCall(res.Stop)
	}
	return res, nil // whatever breaks after the stop reason, the answer is complete
}

func anthropicParams(m *Model, req Request) anthropic.MessageNewParams {
	params := anthropic.MessageNewParams{Model: anthropic.Model(m.ID), MaxTokens: req.MaxTokens}
	if req.System != "" {
		params.System = []anthropic.TextBlockParam{{Text: req.System}}
	}
	for _, t := range req.Tools {
		params.Tools = append(params.Tools, anthropicTool(t))
	}
	for _, msg := range req.Messages {
		if msg.Role == RoleAssistant {
			params.Messages = append(params.Messages, anthropic.NewAssistantMessage(anthropicBlocks(msg)...))
		} else {
			params.Messages = append(params.Messages, anthropic.NewUserMessage(anthropicBlocks(msg)...))
		}
	}
	// writing to the cache costs extra, that only pays off when the same text comes again: in a conversation,
	// or right after the first tool call
	cache := anthropic.NewCacheControlEphemeralParam()
	if len(req.Messages) > 1 || len(req.Tools) > 0 {
		params.CacheControl = cache
	}
	// the prompt starts with the tools and the system text, and other chats have the same ones. marks of their
	// own let those read them too, and cost nothing extra
	if n := len(params.Tools); n > 0 {
		params.Tools[n-1].OfTool.CacheControl = cache
		if len(params.System) > 0 {
			params.System[0].CacheControl = cache
		}
	}
	if m.Effort != "" {
		params.OutputConfig.Effort = anthropic.OutputConfigEffort(m.Effort)
	}
	if req.Profile != "" {
		params.UserProfileID = anthropic.String(req.Profile)
	}
	return params
}

// anthropicReader puts the blocks of an answer together
type anthropicReader struct {
	open   map[int64]*Block // by index
	held   *Block           // the last call, see release
	broken bool             // there was a call that cannot be used
	emit   func(Piece)
}

func (r *anthropicReader) start(ev anthropic.ContentBlockStartEvent) {
	r.release(StopToolUse) // the model went on after it
	switch b := ev.ContentBlock.AsAny().(type) {
	case anthropic.ThinkingBlock:
		r.open[ev.Index] = &Block{Type: BlockThinking, Text: b.Thinking, Signature: b.Signature}
	case anthropic.RedactedThinkingBlock:
		r.open[ev.Index] = &Block{Type: BlockRedactedThinking, Data: b.Data}
	case anthropic.ToolUseBlock:
		r.open[ev.Index] = &Block{Type: BlockToolCall, ID: b.ID, Name: b.Name}
		r.emit(Piece{Start: &ToolStart{ID: b.ID, Name: b.Name}})
	}
}

func (r *anthropicReader) delta(ev anthropic.ContentBlockDeltaEvent) {
	block := r.open[ev.Index]
	if block == nil { // a text, it does not have to be collected
		block = &Block{}
	}
	switch d := ev.Delta.AsAny().(type) {
	case anthropic.TextDelta:
		if d.Text != "" {
			r.emit(Piece{Text: d.Text})
		}
	case anthropic.ThinkingDelta:
		block.Text += d.Thinking
		if d.Thinking != "" {
			r.emit(Piece{Thinking: d.Thinking})
		}
	case anthropic.SignatureDelta:
		block.Signature += d.Signature
	case anthropic.InputJSONDelta:
		block.Input = append(block.Input, d.PartialJSON...)
	}
}

func (r *anthropicReader) stop(ev anthropic.ContentBlockStopEvent) {
	block := r.open[ev.Index]
	delete(r.open, ev.Index)
	switch {
	case block == nil:
	case block.Type == BlockToolCall:
		r.held = block
	case block.Type == BlockThinking && block.Signature == "": // cut off, nobody would take it back
	default:
		r.emit(Piece{Block: block})
	}
}

// release passes the last call on. a call that was cut off is stopped like a complete one, only what comes
// after it tells them apart
func (r *anthropicReader) release(stop Stop) {
	if r.held != nil && !emitCall(r.held, stop, r.emit) {
		r.broken = true
	}
	r.held = nil
}

func anthropicBlocks(msg Message) []anthropic.ContentBlockParamUnion {
	var out []anthropic.ContentBlockParamUnion
	for _, b := range msg.content() {
		switch b.Type {
		case BlockText:
			out = append(out, anthropic.NewTextBlock(b.Text))
		case BlockThinking:
			out = append(out, anthropic.NewThinkingBlock(b.Signature, b.Text))
		case BlockRedactedThinking:
			out = append(out, anthropic.NewRedactedThinkingBlock(b.Data))
		case BlockToolCall:
			out = append(out, anthropic.NewToolUseBlock(b.ID, b.Input, b.Name))
		case BlockToolResult:
			content := b.Content
			if strings.TrimSpace(content) == "" {
				content = "(empty)" // the api does not take a blank text
			}
			out = append(out, anthropic.NewToolResultBlock(b.ID, content, b.IsError))
		}
	}
	return out
}

// anthropicTool leaves eager_input_streaming off: a call is only passed on when it is complete, and without
// it the api checks the json
func anthropicTool(t Tool) anthropic.ToolUnionParam {
	var fields map[string]json.RawMessage
	_ = json.Unmarshal(t.InputSchema, &fields)
	schema := anthropic.ToolInputSchemaParam{ExtraFields: map[string]any{}} // adds the type if it is not there
	for name, value := range fields {
		schema.ExtraFields[name] = value
	}
	tool := anthropic.ToolUnionParamOfTool(schema, t.Name)
	if t.Description != "" {
		tool.OfTool.Description = anthropic.String(t.Description)
	}
	return tool
}

func anthropicStop(reason anthropic.StopReason) Stop {
	switch reason {
	case anthropic.StopReasonEndTurn, anthropic.StopReasonStopSequence:
		return StopEnd
	case anthropic.StopReasonToolUse:
		return StopToolUse
	case anthropic.StopReasonMaxTokens:
		return StopMaxTokens
	case anthropic.StopReasonModelContextWindowExceeded:
		return StopContextFull
	case anthropic.StopReasonRefusal:
		return StopRefusal
	default:
		return StopOther
	}
}

// billedRefusal is about a refusal before any output, one in the middle of an answer is always billed.
// the usage looks the same either way:
// https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/pricing
func billedRefusal(category anthropic.RefusalStopDetailsCategory) bool {
	switch category {
	case "", anthropic.RefusalStopDetailsCategoryCyber, anthropic.RefusalStopDetailsCategoryCryptanalysis, anthropic.RefusalStopDetailsCategoryGeneralHarms:
		return false
	default:
		return true
	}
}

func anthropicError(err error) error {
	var api *anthropic.Error
	if !errors.As(err, &api) {
		return err
	}
	// Error() and the dumps of the sdk quote the answer of the server, so only these fields
	out := &Error{Kind: kindOf(api.StatusCode), Status: api.StatusCode, Detail: "request " + api.RequestID}
	switch api.Type() { // an error in the middle of a stream has status 200
	case anthropic.ErrorTypeOverloadedError, anthropic.ErrorTypeRateLimitError:
		out.Kind = ErrBusy
	case anthropic.ErrorTypeBillingError, anthropic.ErrorTypeAuthenticationError, anthropic.ErrorTypePermissionError:
		out.Kind = ErrUnavailable
	}
	if api.Response != nil {
		out.RetryAfter = retryAfter(api.Response.Header)
	}
	return out
}

func retryAfter(h http.Header) time.Duration {
	seconds, err := strconv.Atoi(h.Get("Retry-After"))
	if err != nil || seconds < 0 || seconds > 24*60*60 {
		return 0
	}
	return time.Duration(seconds) * time.Second
}
