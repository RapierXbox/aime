// Package llm passes chat calls on to model servers. what a client asks for and gets back has the same
// shape for every one of them, and Model knows what a call costs.
package llm

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"net"
	"net/http"
	"slices"
	"time"

	"github.com/rapierxbox/aime/backend/internal/config"
)

const (
	RoleUser      = "user"
	RoleAssistant = "assistant"
)

// Message is one turn, either a plain Text or Blocks
type Message struct {
	Role   string
	Text   string
	Blocks []Block
}

// content is the same for both kinds of messages
func (m Message) content() []Block {
	if m.Blocks == nil {
		return []Block{{Type: BlockText, Text: m.Text}}
	}
	return m.Blocks
}

const (
	BlockText             = "text"
	BlockThinking         = "thinking"
	BlockRedactedThinking = "redacted_thinking"
	BlockToolCall         = "tool_call"
	BlockToolResult       = "tool_result"
)

// Block is one part of a message. which fields are set depends on the Type
type Block struct {
	Type      string
	Text      string          // text, thinking
	Signature string          // thinking, the backend only takes it back unchanged
	Data      string          // redacted_thinking, the same
	ID        string          // tool_call and the tool_result that belongs to it
	Name      string          // tool_call
	Input     json.RawMessage // tool_call, a json object
	Content   string          // tool_result
	IsError   bool            // tool_result
}

// Tool is something the model can ask for. running it is up to the client
type Tool struct {
	Name        string
	Description string
	InputSchema json.RawMessage // a json object
}

type Request struct {
	System    string
	Tools     []Tool
	Messages  []Message // user and assistant take turns, a user is first and last
	MaxTokens int64     // thinking counts as well
	Profile   string    // who is asking, see Profiles. empty = the backend is not told
}

// Piece is the next part of an answer, only one of the fields is set
type Piece struct {
	Text     string
	Thinking string     // only to look at, what has to be sent back comes as a Block
	Start    *ToolStart // the model began to write a call. no Block follows if it never got to the end
	Block    *Block     // complete, and never a text: that one is already out. calls only count with StopToolUse
}

type ToolStart struct {
	ID   string
	Name string
}

// Stop says why an answer ended
type Stop string

const (
	StopEnd         Stop = "end"
	StopToolUse     Stop = "tool_use" // it waits for the results of its calls
	StopMaxTokens   Stop = "max_tokens"
	StopContextFull Stop = "context_full"
	StopRefusal     Stop = "refusal" // what was written before it should not be used
	StopOther       Stop = "other"
)

// Usage is counted by the backend. thinking is part of Output, and Input is only what the cache had
// nothing to do with. a field stays 0 when the backend did not report it
type Usage struct {
	Input, Output, CacheRead, CacheWrite int64
}

func (u Usage) input() int64 { return u.Input + u.CacheRead + u.CacheWrite }

func (u Usage) Total() int64 { return u.input() + u.Output }

// Result is what is known about a call when it is over, also about one that failed
type Result struct {
	Stop    Stop
	Usage   Usage
	Started bool // the model wrote something, even if it was only thinking
	Free    bool // the backend does not bill this one
}

// what can go wrong, always inside an *Error
var (
	ErrBusy        = errors.New("backend is busy")
	ErrRejected    = errors.New("backend did not accept the request")
	ErrUnavailable = errors.New("backend cannot be used") // a wrong key or model name, no money left. only the operator can help
	ErrFailed      = errors.New("backend failed")
	ErrTimeout     = errors.New("backend took too long")
)

// Error never carries a text of the backend: that one can quote the prompt, and it would end up in the log
type Error struct {
	Kind       error
	Status     int
	Detail     string        // our own words, the type or the request id of the backend
	RetryAfter time.Duration // 0 = it did not say
}

func (e *Error) Error() string {
	msg := e.Kind.Error()
	if e.Status != 0 {
		msg += fmt.Sprintf(", status %d", e.Status)
	}
	if e.Detail != "" {
		msg += ", " + e.Detail
	}
	return msg
}

func (e *Error) Unwrap() error { return e.Kind }

// backend is one model server
type backend interface {
	// chat hands the answer to emit while it is written. the Result counts even with an error, which is
	// an *Error or anything else that broke the connection
	chat(ctx context.Context, m *Model, req Request, emit func(Piece)) (Result, error)
}

// Proxy has all models that are set up
type Proxy struct {
	backends map[string]backend
	models   map[string]*Model
}

// a redirect would carry the prompt, and the key in a header of its own, to a server that is not in the settings
var httpClient = &http.Client{CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}

// New gives nil if there is nothing set up
func New(cfg *config.LLM) *Proxy {
	if cfg == nil {
		return nil
	}
	p := &Proxy{backends: map[string]backend{}, models: map[string]*Model{}}
	for name, b := range cfg.Backends {
		if b.Type == config.LLMAnthropic {
			p.backends[name] = newAnthropic(b)
		} else {
			p.backends[name] = newOpenAI(b)
		}
	}
	for name, m := range cfg.Models {
		model := &Model{LLMModel: m, Name: name, External: cfg.Backends[m.Backend].External, backend: p.backends[m.Backend]}
		if cfg.Backends[m.Backend].UserProfiles {
			model.Profiles = p.Profiles(m.Backend)
		}
		p.models[name] = model
	}
	return p
}

func (p *Proxy) Model(name string) (*Model, bool) {
	m, ok := p.models[name]
	return m, ok
}

// Models is sorted by name
func (p *Proxy) Models() []*Model {
	list := make([]*Model, 0, len(p.models))
	for _, name := range slices.Sorted(maps.Keys(p.models)) {
		list = append(list, p.models[name])
	}
	return list
}

type Model struct {
	config.LLMModel
	Name     string
	External bool     // the text leaves our own server
	Profiles Profiles // nil = its calls go out without one
	backend  backend
}

// Chat runs one call and never repeats it: the credits on hold are for one, and one that got lost on the
// way may be on the bill all the same
func (m *Model) Chat(ctx context.Context, req Request, emit func(Piece)) (Result, error) {
	res, err := m.backend.chat(ctx, m, req, emit)
	if err == nil && res.Stop == "" {
		err = &Error{Kind: ErrFailed, Detail: "the answer has no end"}
	}
	if err != nil {
		return res, clean(ctx, err)
	}
	return res, nil
}

// IsObject tells a json object from everything else, also from broken json
func IsObject(raw json.RawMessage) bool {
	return bytes.HasPrefix(bytes.TrimSpace(raw), []byte("{")) && json.Valid(raw)
}

// emitCall reports false for a call that cannot be used
func emitCall(call *Block, stop Stop, emit func(Piece)) bool {
	// no input is normal for a tool without parameters, but only if the model was not cut off before it
	if len(bytes.TrimSpace(call.Input)) == 0 && (stop == StopToolUse || stop == StopEnd) {
		call.Input = json.RawMessage("{}")
	}
	if call.Name == "" || !IsObject(call.Input) {
		return false
	}
	emit(Piece{Block: call})
	return true
}

// brokenCall is the error for an answer with such a call. nil if the answer was cut off in the middle of it,
// the reason to stop says enough then
func brokenCall(stop Stop) error {
	switch stop {
	case StopMaxTokens, StopContextFull, StopRefusal:
		return nil
	default:
		return &Error{Kind: ErrFailed, Detail: "a tool call without a name or a json object"}
	}
}

// clean makes an *Error out of everything and drops texts that are not ours
func clean(ctx context.Context, err error) error {
	var known *Error
	var netErr *net.OpError
	var dnsErr *net.DNSError
	switch {
	case errors.As(err, &known):
		return known
	case ctx.Err() != nil, errors.Is(err, context.DeadlineExceeded):
		return &Error{Kind: ErrTimeout}
	case errors.As(err, &dnsErr):
		return &Error{Kind: ErrFailed, Detail: "its name was not found"}
	case errors.As(err, &netErr):
		return &Error{Kind: ErrFailed, Detail: "connection problem at " + netErr.Op}
	default:
		return &Error{Kind: ErrFailed, Detail: "connection problem"}
	}
}

// kindOf is the same for both formats
func kindOf(status int) error {
	switch status {
	case 400, 413, 422:
		return ErrRejected
	case 429, 503, 529:
		return ErrBusy
	case 401, 402, 403, 404, 405:
		return ErrUnavailable
	default:
		return ErrFailed
	}
}
