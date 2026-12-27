package config

import (
	"strings"
	"testing"
	"time"
)

const (
	goodBackends = `{"claude": {"type": "anthropic"}, "own": {"type": "openai", "url": "http://llama:8080/v1/", "external": false}}`
	goodKeys     = `{"claude": "secret-key"}`
	goodModels   = `{
		"standard": {"backend": "claude", "model": "claude-opus-5-6", "effort": "medium", "context_tokens": 1000000, "max_tokens": 8192,
			"input_price": 400000000, "output_price": 2000000000, "cache_read_price": 20000000, "cache_write_price": 500000000},
		"small": {"backend": "own", "model": "tiny", "context_tokens": 8192, "max_tokens": 1024,
			"input_price": 0, "output_price": 0, "cache_read_price": 0, "cache_write_price": 0}
	}`
)

func loadWith(t *testing.T, backends, models, keys string) (*LLM, error) {
	t.Helper()
	t.Setenv("DATABASE_URL", "postgres://x")
	t.Setenv("LLM_BACKENDS", backends)
	t.Setenv("LLM_MODELS", models)
	t.Setenv("LLM_API_KEYS", keys)
	c, err := Load()
	if err != nil {
		if strings.Contains(err.Error(), "secret-key") {
			t.Errorf("the key is in the error: %v", err)
		}
		return nil, err
	}
	return c.LLM, nil
}

func TestLLMSettings(t *testing.T) {
	l, err := loadWith(t, goodBackends, goodModels, goodKeys)
	if err != nil {
		t.Fatal(err)
	}
	if b := l.Backends["claude"]; b != (LLMBackend{Type: "anthropic", Key: "secret-key", External: true}) {
		t.Errorf("claude is %+v", b)
	}
	if b := l.Backends["own"]; b != (LLMBackend{Type: "openai", URL: "http://llama:8080/v1"}) {
		t.Errorf("own is %+v", b)
	}
	want := LLMModel{
		Backend: "claude", ID: "claude-opus-5-6", Effort: "medium", ContextTokens: 1_000_000, MaxTokens: 8192,
		InputPrice: 400_000_000, OutputPrice: 2_000_000_000, CacheReadPrice: 20_000_000, CacheWritePrice: 500_000_000,
	}
	if m := l.Models["standard"]; m != want {
		t.Errorf("standard is %+v", m)
	}
	on, err := loadWith(t, strings.Replace(goodBackends, `"anthropic"`, `"anthropic", "user_profiles": true`, 1), goodModels, goodKeys)
	if err != nil || !on.Backends["claude"].UserProfiles {
		t.Errorf("no user profiles: %v", err)
	}
	for value, no := range map[string]bool{"true": false, "false": true} {
		l, err := loadWith(t, goodBackends, strings.Replace(goodModels, `"model": "tiny"`, `"model": "tiny", "tools": `+value, 1), goodKeys)
		if err != nil || l.Models["small"].NoTools != no {
			t.Errorf("tools: %s gives %+v, %v", value, l, err)
		}
	}
	if l.AccountDayCredits != 100 || l.DayCredits != 1000 || l.MonthCredits != 10_000 || l.Concurrency != 16 ||
		l.AccountConcurrency != 2 || l.AccountPerMinute != 10 || l.MaxBodyKB != 128 || l.Timeout != 10*time.Minute {
		t.Errorf("unexpected defaults: %+v", l)
	}
}

// compose passes empty variables, ansible an empty tree
func TestLLMIsOffWithoutSettings(t *testing.T) {
	for _, empty := range []string{"", " ", "{}"} {
		if l, err := loadWith(t, empty, empty, empty); l != nil || err != nil {
			t.Errorf("%q: got %v, %v", empty, l, err)
		}
	}
}

func TestBadLLMSettingsStopTheStart(t *testing.T) {
	backend := func(s string) string { return `{"claude": ` + s + `}` }
	// one good model on the backend claude with one part replaced
	model := func(old, with string) string {
		good := `{"standard": {"backend": "claude", "model": "m", "context_tokens": 1000, "max_tokens": 100, "input_price": 1, "output_price": 1, "cache_read_price": 1, "cache_write_price": 1}}`
		if !strings.Contains(good, old) {
			t.Fatalf("%s is not in the model", old)
		}
		return strings.Replace(good, old, with, 1)
	}
	good := model("m", "m")
	claude := backend(`{"type": "anthropic"}`)
	for name, tc := range map[string]struct{ backends, models, keys, problem string }{
		"only a key":            {"", "", goodKeys, "only work together"},
		"no models":             {claude, "", goodKeys, "only work together"},
		"no backends":           {"", good, "", "only work together"},
		"no key":                {claude, good, "", "no key in LLM_API_KEYS"},
		"key as plain text":     {claude, good, "secret-key", "LLM_API_KEYS invalid"},
		"key for nobody":        {claude, good, `{"claude": "secret-key", "secret-key": "x"}`, "not in LLM_BACKENDS"},
		"key with a line break": {claude, good, `{"claude": "secret-key\n"}`, "line breaks"},
		"no json":               {"claude", good, goodKeys, "LLM_BACKENDS invalid"},
		"two jsons":             {claude + claude, good, goodKeys, "LLM_BACKENDS invalid"},
		"unknown field":         {backend(`{"type": "anthropic", "key": "secret-key"}`), good, goodKeys, "LLM_BACKENDS invalid"},
		"unknown type":          {backend(`{"type": "claude"}`), good, goodKeys, "needs a type"},
		"bad backend name":      {`{"My Claude": {"type": "anthropic"}}`, good, `{"My Claude": "secret-key"}`, "not a good name"},
		"not our server":        {backend(`{"type": "anthropic", "external": false}`), good, goodKeys, "external"},
		"no url":                {backend(`{"type": "openai"}`), good, "", "needs an url"},
		"profiles elsewhere":    {backend(`{"type": "openai", "url": "https://example.com/v1", "user_profiles": true}`), good, "", "user_profiles"},
		"url without scheme":    {backend(`{"type": "openai", "url": "llama:8080/v1"}`), good, "", "bad url"},
		"login in the url":      {backend(`{"type": "openai", "url": "https://a:secret-key@llama/v1"}`), good, "", "bad url"},
		"mail over plain http":  {backend(`{"type": "openai", "url": "http://example.com/v1"}`), good, "", "plain http"},
		"unknown backend":       {claude, model("claude", "other"), goodKeys, "not in LLM_BACKENDS"},
		"bad model name":        {claude, model("standard", "Standard"), goodKeys, "not a good name"},
		"no model":              {claude, model(`"model": "m", `, ""), goodKeys, "needs model"},
		"no price":              {claude, model(`"output_price": 1, `, ""), goodKeys, "output_price"},
		"no cache price":        {claude, model(`, "cache_write_price": 1`, ""), goodKeys, "cache_write_price"},
		"free but external":     {claude, model(`"input_price": 1`, `"input_price": 0`), goodKeys, "input_price"},
		"negative price":        {claude, model(`"input_price": 1`, `"input_price": -1`), goodKeys, "input_price"},
		"price in credits":      {claude, model(`"input_price": 1`, `"input_price": 1.5`), goodKeys, "LLM_MODELS invalid"},
		"price above every cap": {claude, model(`"output_price": 1`, `"output_price": 100000000000`), goodKeys, "LLM_ACCOUNT_DAY_CREDITS"}, // 100 tokens cost 10 credits, see below
		"no max_tokens":         {claude, model(`"max_tokens": 100, `, ""), goodKeys, "max_tokens"},
		"more than fits":        {claude, model(`"max_tokens": 100`, `"max_tokens": 1001`), goodKeys, "max_tokens"},
		"tools as text":         {claude, model(`"model": "m"`, `"model": "m", "tools": "no"`), goodKeys, "LLM_MODELS invalid"},
		"bad effort":            {claude, model(`"model": "m"`, `"model": "m", "effort": "extreme"`), goodKeys, "effort"},
		"effort without claude": {backend(`{"type": "openai", "url": "https://example.com/v1"}`), model(`"model": "m"`, `"model": "m", "effort": "low"`), "", "effort"},
	} {
		t.Run(name, func(t *testing.T) {
			if name == "price above every cap" {
				t.Setenv("LLM_ACCOUNT_DAY_CREDITS", "9")
			}
			if _, err := loadWith(t, tc.backends, tc.models, tc.keys); err == nil || !strings.Contains(err.Error(), tc.problem) {
				t.Errorf("got %v, want something about %s", err, tc.problem)
			}
		})
	}
	if _, err := loadWith(t, claude, good, goodKeys); err != nil {
		t.Errorf("the settings the others are made of are bad: %v", err)
	}
}
