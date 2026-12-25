// Package llm passes chat calls on to model servers. what a client asks for and gets back has the same
// shape for every one of them, and Model knows what a call costs.
package llm

import (
	"context"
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

// Message is one turn. text only for now, tool calls and their results would get fields of their own
type Message struct {
	Role string
	Text string
}

type Request struct {
	System    string
	Messages  []Message // user and assistant take turns, a user is first and last
	MaxTokens int64     // thinking counts as well
	Profile   string    // who is asking, see Profiles. empty = the backend is not told
}

// Piece is the next part of an answer
type Piece struct {
	Text string
}

// Stop says why an answer ended
type Stop string

const (
	StopEnd         Stop = "end"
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
