package llm

import (
	"context"
	"errors"
	"net/http"
	"strconv"
	"time"

	"github.com/anthropics/anthropic-sdk-go/v2"
	"github.com/anthropics/anthropic-sdk-go/v2/option"

	"github.com/rapierxbox/aime/backend/internal/config"
)

// stallTimeout ends an answer that started and then sends nothing at all any more. a model that thinks for
// long is no problem, the backends send something in between
const stallTimeout = 2 * time.Minute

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
	params := anthropic.MessageNewParams{Model: anthropic.Model(m.ID), MaxTokens: req.MaxTokens}
	if req.System != "" {
		params.System = []anthropic.TextBlockParam{{Text: req.System}}
	}
	for _, msg := range req.Messages {
		if msg.Role == RoleAssistant {
			params.Messages = append(params.Messages, anthropic.NewAssistantMessage(anthropic.NewTextBlock(msg.Text)))
		} else {
			params.Messages = append(params.Messages, anthropic.NewUserMessage(anthropic.NewTextBlock(msg.Text)))
		}
	}
	// writing to the cache costs extra, that only pays off when the same text comes again: in a conversation
	if len(req.Messages) > 1 {
		params.CacheControl = anthropic.NewCacheControlEphemeralParam()
	}
	if m.Effort != "" {
		params.OutputConfig.Effort = anthropic.OutputConfigEffort(m.Effort)
	}
	if req.Profile != "" {
		params.UserProfileID = anthropic.String(req.Profile)
	}

	stream := b.client.Messages.NewStreaming(ctx, params)
	defer func() { _ = stream.Close() }()
	var res Result
	for stream.Next() {
		switch ev := stream.Current().AsAny().(type) {
		case anthropic.MessageStartEvent:
			// the output is not final here, message_delta has it
			u := ev.Message.Usage
			res.Usage = Usage{Input: u.InputTokens, CacheRead: u.CacheReadInputTokens, CacheWrite: u.CacheCreationInputTokens}
		case anthropic.ContentBlockStartEvent:
			res.Started = true
		case anthropic.ContentBlockDeltaEvent:
			if text, ok := ev.Delta.AsAny().(anthropic.TextDelta); ok && text.Text != "" {
				emit(Piece{Text: text.Text})
			}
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
			res.Free = res.Stop == StopRefusal && !res.Started && !billedRefusal(ev.Delta.StopDetails.Category)
		}
	}
	if err := stream.Err(); err != nil && res.Stop == "" {
		return res, anthropicError(err)
	}
	return res, nil // whatever breaks after the stop reason, the answer is complete
}

func anthropicStop(reason anthropic.StopReason) Stop {
	switch reason {
	case anthropic.StopReasonEndTurn, anthropic.StopReasonStopSequence:
		return StopEnd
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
