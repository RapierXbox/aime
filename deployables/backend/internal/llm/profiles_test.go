package llm

import (
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/rapierxbox/aime/backend/internal/config"
	"github.com/rapierxbox/aime/backend/internal/llm/llmtest"
)

func profileProxy(format, url string, on bool) *Proxy {
	return New(&config.LLM{
		Backends: map[string]config.LLMBackend{"b": {Type: format, URL: url, Key: testKey, UserProfiles: on}},
		Models:   map[string]config.LLMModel{"standard": {Backend: "b", ID: "provider-model", MaxTokens: 1000}},
	})
}

func TestProfiles(t *testing.T) {
	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Text: []string{"hi"}, Input: 1, Output: 1}))
	proxy := profileProxy(config.LLMAnthropic, srv.URL, true)
	profiles := proxy.Profiles("b")

	id, err := profiles.CreateProfile(t.Context(), "ref-1")
	if err != nil || id != "uprof_1" {
		t.Fatalf("got %q, %v", id, err)
	}
	create := srv.ProfileCreates()[0]
	if create.Raw != `{"external_user_details":{"reference_id":"ref-1"}}` || create.Header.Get("Authorization") != "Bearer "+testKey {
		t.Errorf("sent %s", create.Raw)
	}
	if beta := create.Header.Get("Anthropic-Beta"); beta != "" {
		t.Errorf("the profile was made with the beta %s", beta)
	}

	m, _ := proxy.Model("standard")
	if m.Profiles == nil {
		t.Error("the model does not know that its backend has profiles")
	}
	for _, profile := range []string{id, ""} {
		req := ask("hello")
		req.Profile = profile
		if _, _, err := run(t, m, req); err != nil {
			t.Error(err)
		}
	}
	calls := srv.Calls()
	if got := calls[0].Header.Values("Anthropic-User-Profile-Id"); len(got) != 1 || got[0] != id {
		t.Errorf("the profile was sent as %q", got)
	}
	if got := calls[1].Header.Values("Anthropic-User-Profile-Id"); len(got) != 0 {
		t.Errorf("a call without a profile has the header %q", got)
	}

	if err := profiles.CheckProfile(t.Context(), id); err != nil {
		t.Error(err)
	}
	srv.Ban(id)
	if err := profiles.CheckProfile(t.Context(), id); !errors.Is(err, ErrProfileLimited) {
		t.Errorf("banned gives %v", err)
	}
	if err := profiles.CheckProfile(t.Context(), "uprof_9"); !errors.Is(err, ErrProfileGone) {
		t.Errorf("unknown gives %v", err)
	}

	for range 2 { // the second time it is gone already
		if err := profiles.DeleteProfile(t.Context(), id); err != nil {
			t.Error(err)
		}
	}
	if left := srv.Profiles(); len(left) != 0 {
		t.Errorf("%v are left", left)
	}
}

func TestFindProfiles(t *testing.T) {
	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{}))
	profiles := profileProxy(config.LLMAnthropic, srv.URL, true).Profiles("b")
	now := time.Now()
	srv.AddProfile("too old", now.Add(-2*time.Hour))
	want := srv.AddProfile("lost", now.Add(-20*time.Minute))
	for range 4 { // more than one page
		srv.AddProfile("others", now)
	}
	found, err := profiles.FindProfiles(t.Context(), []string{"lost", "too old", "never made"}, now.Add(-time.Hour))
	if err != nil || len(found) != 1 || found["lost"] != want {
		t.Errorf("got %v, %v", found, err)
	}
}

func TestProfileErrors(t *testing.T) {
	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{}))
	profiles := profileProxy(config.LLMAnthropic, srv.URL, true).Profiles("b")
	for status, kind := range map[int]error{400: ErrRejected, 403: ErrUnavailable, 429: ErrBusy, 500: ErrFailed} {
		srv.BreakProfiles(status, false)
		before := len(srv.ProfileCreates())
		_, create := profiles.CreateProfile(t.Context(), "private")
		_, find := profiles.FindProfiles(t.Context(), []string{"private"}, time.Time{})
		for _, err := range []error{create, find, profiles.DeleteProfile(t.Context(), "uprof_1")} {
			if !errors.Is(err, kind) || strings.Contains(err.Error(), llmtest.Secret) || strings.Contains(err.Error(), "private") {
				t.Errorf("status %d: got %v", status, err)
			}
		}
		if n := len(srv.ProfileCreates()) - before; n != 1 {
			t.Errorf("status %d: tried %d times, a second try can make a second profile", status, n)
		}
	}
}

func TestNoProfiles(t *testing.T) {
	answer := llmtest.Always(llmtest.Answer{})
	off := profileProxy(config.LLMAnthropic, llmtest.Anthropic(t, answer).URL, false)
	if m, _ := off.Model("standard"); m.Profiles != nil {
		t.Error("the setting is off")
	}
	if off.Profiles("b") == nil {
		t.Error("the profiles from before can still be deleted")
	}
	if off.Profiles("other") != nil || profileProxy(config.LLMOpenAI, llmtest.OpenAI(t, answer).URL, false).Profiles("b") != nil {
		t.Error("only anthropic has profiles")
	}
}
