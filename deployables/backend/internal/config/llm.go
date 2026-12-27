package config

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/url"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"
)

// LLM is what /v1/chat works with, see internal/llm. it spends real money, so none of its limits depend on
// BILLING_ENFORCE and none of them can be switched off
type LLM struct {
	Backends map[string]LLMBackend
	Models   map[string]LLMModel // by our own name, the only one a client sees

	AccountDayCredits  int64 // whole credits, per account and utc day
	DayCredits         int64 // all accounts together
	MonthCredits       int64
	Concurrency        int // calls at once, whole server
	AccountConcurrency int // calls at once per account
	AccountPerMinute   int
	MaxBodyKB          int64
	Timeout            time.Duration // one call from start to end
}

const (
	LLMAnthropic = "anthropic"
	LLMOpenAI    = "openai" // the chat completions format: llama.cpp, vllm, ollama and others
)

type LLMBackend struct {
	Type     string
	URL      string
	Key      string
	External bool // the text leaves our own server

	UserProfiles bool // anthropic only, tell it which calls belong to the same account
}

type LLMModel struct {
	Backend string
	ID      string // what the backend calls it
	Effort  string // anthropic only, empty = what the model does by default
	NoTools bool   // it cannot call tools

	ContextTokens int64
	MaxTokens     int64 // longest answer, thinking included

	// microcredits per million tokens
	InputPrice, OutputPrice, CacheReadPrice, CacheWritePrice int64
}

// as they are written in LLM_BACKENDS and LLM_MODELS. pointers, a price that was forgotten must not mean free
// and tools are on without a word about them
type (
	llmBackendSetting struct {
		Type     string `json:"type"`
		URL      string `json:"url"`
		External *bool  `json:"external"`

		UserProfiles bool `json:"user_profiles"`
	}
	llmModelSetting struct {
		Backend         string `json:"backend"`
		Model           string `json:"model"`
		Effort          string `json:"effort"`
		Tools           *bool  `json:"tools"`
		ContextTokens   int64  `json:"context_tokens"`
		MaxTokens       int64  `json:"max_tokens"`
		InputPrice      *int64 `json:"input_price"`
		OutputPrice     *int64 `json:"output_price"`
		CacheReadPrice  *int64 `json:"cache_read_price"`
		CacheWritePrice *int64 `json:"cache_write_price"`
	}
)

const (
	credit = 1_000_000 // in microcredits

	// both keep every price times its tokens far inside an int64
	maxLLMPrice  = 100_000 * credit
	maxLLMTokens = 2_000_000
)

var (
	llmName    = regexp.MustCompile(`^[a-z0-9][a-z0-9._-]{0,63}$`)
	llmEfforts = []string{"", "low", "medium", "high", "xhigh", "max"}
)

// loadLLM gives nil while the proxy is off. the errors never quote LLM_API_KEYS
func loadLLM() (*LLM, error) {
	l := &LLM{Backends: map[string]LLMBackend{}, Models: map[string]LLMModel{}}
	for _, n := range []struct {
		key      string
		fallback string
		max      int64
		out      func(int64)
	}{
		{"LLM_ACCOUNT_DAY_CREDITS", "100", 1_000_000_000, func(n int64) { l.AccountDayCredits = n }},
		{"LLM_DAY_CREDITS", "1000", 1_000_000_000, func(n int64) { l.DayCredits = n }},
		{"LLM_MONTH_CREDITS", "10000", 1_000_000_000, func(n int64) { l.MonthCredits = n }},
		{"LLM_CONCURRENCY", "16", 10_000, func(n int64) { l.Concurrency = int(n) }},
		{"LLM_ACCOUNT_CONCURRENCY", "2", 10_000, func(n int64) { l.AccountConcurrency = int(n) }},
		{"LLM_ACCOUNT_PER_MINUTE", "10", 10_000, func(n int64) { l.AccountPerMinute = int(n) }},
		{"LLM_MAX_BODY_KB", "128", 4096, func(n int64) { l.MaxBodyKB = n }}, // caddy stops at 8 MB
	} {
		value, err := strconv.ParseInt(getenv(n.key, n.fallback), 10, 64)
		if err != nil || value < 1 || value > n.max {
			return nil, fmt.Errorf("%s invalid: %s (need an integer from 1 to %d)", n.key, getenv(n.key, ""), n.max)
		}
		n.out(value)
	}
	timeout, err := time.ParseDuration(getenv("LLM_TIMEOUT", "10m"))
	if err != nil || timeout < time.Second || timeout > 30*time.Minute {
		return nil, fmt.Errorf("LLM_TIMEOUT invalid: %s (need a duration from 1s to 30m)", getenv("LLM_TIMEOUT", ""))
	}
	l.Timeout = timeout

	var backends map[string]llmBackendSetting
	if err := readSetting("LLM_BACKENDS", &backends); err != nil {
		return nil, fmt.Errorf("LLM_BACKENDS invalid: %w", err)
	}
	var models map[string]llmModelSetting
	if err := readSetting("LLM_MODELS", &models); err != nil {
		return nil, fmt.Errorf("LLM_MODELS invalid: %w", err)
	}
	var keys map[string]string
	if err := readSetting("LLM_API_KEYS", &keys); err != nil {
		return nil, errors.New(`LLM_API_KEYS invalid, need json like {"name of the backend": "key"}`)
	}
	if len(backends) == 0 && len(models) == 0 && len(keys) == 0 {
		return nil, nil
	}
	if len(backends) == 0 || len(models) == 0 {
		return nil, errors.New("LLM_BACKENDS and LLM_MODELS only work together, set both or none (and no LLM_API_KEYS then)")
	}

	for name := range keys {
		if _, ok := backends[name]; !ok {
			return nil, errors.New("LLM_API_KEYS has a key for a backend that is not in LLM_BACKENDS")
		}
	}
	for name, b := range backends {
		backend, err := b.check(name, keys[name])
		if err != nil {
			return nil, fmt.Errorf("LLM_BACKENDS invalid: %q %w", name, err)
		}
		l.Backends[name] = backend
	}
	for name, m := range models {
		backend, ok := l.Backends[m.Backend]
		if !ok {
			return nil, fmt.Errorf("LLM_MODELS invalid: the backend of %q is not in LLM_BACKENDS", name)
		}
		model, err := m.check(name, backend)
		if err != nil {
			return nil, fmt.Errorf("LLM_MODELS invalid: %q %w", name, err)
		}
		if model.MaxTokens*model.OutputPrice/1_000_000 > l.AccountDayCredits*credit {
			return nil, fmt.Errorf("LLM_MODELS invalid: one answer of %q can cost more than LLM_ACCOUNT_DAY_CREDITS allows for a whole day, check its price and max_tokens", name)
		}
		l.Models[name] = model
	}
	return l, nil
}

// readSetting: compose passes variables that are not set as empty ones
func readSetting(key string, v any) error {
	raw := getenv(key, "")
	if strings.TrimSpace(raw) == "" {
		return nil
	}
	dec := json.NewDecoder(strings.NewReader(raw))
	dec.DisallowUnknownFields()
	if err := dec.Decode(v); err != nil {
		return err
	}
	if _, err := dec.Token(); err != io.EOF {
		return errors.New("something follows after the json")
	}
	return nil
}

func (b llmBackendSetting) check(name, key string) (LLMBackend, error) {
	out := LLMBackend{Type: b.Type, URL: strings.TrimSuffix(b.URL, "/"), Key: key, External: b.External == nil || *b.External, UserProfiles: b.UserProfiles}
	if !llmName.MatchString(name) {
		return out, errors.New("is not a good name (lower case letters, digits, . _ -)")
	}
	switch b.Type {
	case LLMAnthropic:
		if key == "" {
			return out, errors.New("has no key in LLM_API_KEYS")
		}
		if b.URL == "" && !out.External {
			return out, errors.New("is not on our own server, external cannot be false")
		}
	case LLMOpenAI:
		if b.URL == "" {
			return out, errors.New("needs an url like http://llama:8080/v1")
		}
		if b.UserProfiles {
			return out, errors.New("cannot have user_profiles, only anthropic knows them")
		}
	default:
		return out, fmt.Errorf("needs a type, %s or %s", LLMAnthropic, LLMOpenAI)
	}
	if strings.ContainsFunc(key, func(r rune) bool { return r <= ' ' || r > '~' }) {
		return out, errors.New("has a key with spaces or line breaks in it")
	}
	if b.URL == "" {
		return out, nil
	}
	u, err := url.Parse(b.URL)
	if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" || u.User != nil || u.RawQuery != "" || u.Fragment != "" {
		return out, errors.New("has a bad url (need http or https, no login and no ? in it)")
	}
	if u.Scheme == "http" && out.External {
		return out, errors.New("would send mail over plain http. use https, or external: false if this server is ours")
	}
	return out, nil
}

func (m llmModelSetting) check(name string, backend LLMBackend) (LLMModel, error) {
	out := LLMModel{Backend: m.Backend, ID: m.Model, Effort: m.Effort, NoTools: m.Tools != nil && !*m.Tools, ContextTokens: m.ContextTokens, MaxTokens: m.MaxTokens}
	if !llmName.MatchString(name) {
		return out, errors.New("is not a good name (lower case letters, digits, . _ -)")
	}
	if m.Model == "" {
		return out, errors.New("needs model, the name the backend has for it")
	}
	if !slices.Contains(llmEfforts, m.Effort) || (m.Effort != "" && backend.Type != LLMAnthropic) {
		return out, errors.New("has a bad effort (low, medium, high, xhigh or max, and only for anthropic)")
	}
	if m.ContextTokens < 1 || m.ContextTokens > maxLLMTokens || m.MaxTokens < 1 || m.MaxTokens > m.ContextTokens {
		return out, fmt.Errorf("needs context_tokens up to %d and max_tokens that fit into them", maxLLMTokens)
	}
	for _, p := range []struct {
		name  string
		price *int64
		out   *int64
	}{
		{"input_price", m.InputPrice, &out.InputPrice},
		{"output_price", m.OutputPrice, &out.OutputPrice},
		{"cache_read_price", m.CacheReadPrice, &out.CacheReadPrice},
		{"cache_write_price", m.CacheWritePrice, &out.CacheWritePrice},
	} {
		// a model of our own may be free, one that sends us a bill never
		if p.price == nil || *p.price < 0 || *p.price > maxLLMPrice || (*p.price == 0 && backend.External) {
			return out, fmt.Errorf("needs %s in microcredits per million tokens, at most %d and 0 only on our own server", p.name, int64(maxLLMPrice))
		}
		*p.out = *p.price
	}
	return out, nil
}
