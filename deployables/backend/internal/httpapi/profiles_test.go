package httpapi

import (
	"strings"
	"sync"
	"testing"

	"github.com/rapierxbox/aime/backend/internal/config"
	"github.com/rapierxbox/aime/backend/internal/llm/llmtest"
)

func withProfiles(l *config.LLM) {
	b := l.Backends["claude"]
	b.UserProfiles = true
	l.Backends["claude"] = b
}

func profileAPI(t *testing.T) (*testAPI, *llmtest.Server) {
	t.Helper()
	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Text: []string{"hi"}, Input: 1, Output: 1}))
	return newTestAPI(t, withLLM(srv, nil, withProfiles)), srv
}

// ask makes one call and gives the profile it went out with
func (a *testAPI) ask(srv *llmtest.Server, token string) string {
	a.t.Helper()
	a.want(200, "POST", "/v1/chat", token, question("standard", false))
	calls := srv.Calls()
	return calls[len(calls)-1].Header.Get("Anthropic-User-Profile-Id")
}

// later makes everything that waits for something 11 minutes older
func (a *testAPI) later() {
	a.t.Helper()
	a.exec("UPDATE llm_profiles SET created_at = created_at - interval '11 minutes'")
	clear(a.profilesFrom)
}

func TestEveryAccountHasItsOwnProfile(t *testing.T) {
	a, srv := profileAPI(t)
	one, two := a.signUp(), a.signUp()
	if n := len(srv.ProfileCreates()); n != 0 {
		t.Errorf("%d profiles for accounts that never asked anything", n)
	}

	var wg sync.WaitGroup
	for range 10 {
		wg.Go(func() { a.want(200, "POST", "/v1/chat", one.token, question("standard", false)) })
	}
	wg.Wait()
	if n := len(srv.ProfileCreates()); n != 1 {
		t.Fatalf("10 calls at once made %d profiles", n)
	}
	first := srv.Profiles()[0]
	for _, call := range srv.Calls() { // the others do not wait for the one that creates it
		if got := call.Header.Get("Anthropic-User-Profile-Id"); got != "" && got != first.ID {
			t.Errorf("a call went out as %s", got)
		}
	}
	if got := a.ask(srv, one.token); got != first.ID {
		t.Errorf("the next call went out as %q", got)
	}
	if got := a.ask(srv, two.token); got == "" || got == first.ID {
		t.Errorf("the other account went out as %q", got)
	}

	// what the client says about it does not count
	a.want(200, "POST", "/v1/chat", two.token, question("standard", false), "Anthropic-User-Profile-Id", first.ID)
	calls := srv.Calls()
	if got := calls[len(calls)-1].Header.Values("Anthropic-User-Profile-Id"); len(got) != 1 || got[0] == first.ID {
		t.Errorf("a client chose the profile %q", got)
	}
	for _, create := range srv.ProfileCreates() {
		if strings.Contains(create.Raw, "example.com") || strings.Count(create.Raw, ":") != 2 {
			t.Errorf("more than the reference was sent: %s", create.Raw)
		}
	}
	a.checkChat()
}

func TestNoProfilesWithoutTheSetting(t *testing.T) {
	srv := llmtest.Anthropic(t, llmtest.Always(llmtest.Answer{Text: []string{"hi"}, Input: 1, Output: 1}))
	a := newTestAPI(t, withLLM(srv, nil, nil))
	if got := a.ask(srv, a.signUp().token); got != "" || len(srv.ProfileCreates()) != 0 {
		t.Errorf("went out as %q, %d created", got, len(srv.ProfileCreates()))
	}
}

func TestLostProfileIsFoundAgain(t *testing.T) {
	a, srv := profileAPI(t)
	d := a.signUp()
	srv.BreakProfiles(500, true)
	for range 2 {
		if got := a.ask(srv, d.token); got != "" {
			t.Errorf("went out as %q", got)
		}
	}
	srv.BreakProfiles(0, false)
	clear(a.profilesFrom)
	a.SweepProfiles(t.Context()) // too early, it could still be on its way
	if got := a.ask(srv, d.token); got != "" || len(srv.ProfileCreates()) != 1 {
		t.Errorf("went out as %q, tried to create %d", got, len(srv.ProfileCreates()))
	}

	a.later()
	a.SweepProfiles(t.Context())
	if got := a.ask(srv, d.token); got != srv.Profiles()[0].ID || len(srv.Profiles()) != 1 {
		t.Errorf("went out as %q, there are %v", got, srv.Profiles())
	}
	a.checkChat()
}

func TestProfileThatNeverArrived(t *testing.T) {
	a, srv := profileAPI(t)
	d := a.signUp()
	srv.BreakProfiles(500, false)
	a.ask(srv, d.token)
	a.later()
	a.SweepProfiles(t.Context()) // cannot look, so it must not decide anything
	if n := a.count("SELECT count(*) FROM llm_profiles"); n != 1 {
		t.Errorf("%d rows after a sweep that failed", n)
	}
	srv.BreakProfiles(0, false)
	a.SweepProfiles(t.Context())
	if got := a.ask(srv, d.token); got == "" || len(srv.Profiles()) != 1 {
		t.Errorf("went out as %q, there are %v", got, srv.Profiles())
	}
	a.checkChat()
}

func TestProfileErrorsDoNotStopACall(t *testing.T) {
	for _, status := range []int{400, 403, 429} {
		a, srv := profileAPI(t)
		d := a.signUp()
		srv.BreakProfiles(status, false)
		for range 3 {
			if got := a.ask(srv, d.token); got != "" {
				t.Errorf("status %d: went out as %q", status, got)
			}
		}
		if n := len(srv.ProfileCreates()); n != 1 {
			t.Errorf("status %d: asked %d times in a row", status, n)
		}
		srv.BreakProfiles(0, false)
		a.later()
		if got := a.ask(srv, d.token); got == "" { // no sweep needed, there is certainly none
			t.Errorf("status %d: still no profile", status)
		}
		a.checkChat()
	}
}

func TestProfileTheProviderDoesNotServe(t *testing.T) {
	a, srv := profileAPI(t)
	banned, gone := a.signUp(), a.signUp()
	ban, lose := a.ask(srv, banned.token), a.ask(srv, gone.token)
	srv.Ban(ban)
	srv.Forget(lose)

	for d, want := range map[string]int{banned.token: 403, gone.token: 502} {
		for _, stream := range []bool{false, true} {
			before := len(srv.Calls())
			a.want(want, "POST", "/v1/chat", d, question("standard", stream))
			for _, call := range srv.Calls()[before:] { // never again without it
				if call.Header.Get("Anthropic-User-Profile-Id") == "" {
					t.Error("went out without a profile")
				}
			}
		}
	}
	if n := len(srv.ProfileCreates()); n != 2 {
		t.Errorf("%d profiles were made", n)
	}
	a.checkChat()
}

func TestDeletedAccountTakesItsProfileAlong(t *testing.T) {
	a, srv := profileAPI(t)
	stays, goes, unknown := a.signUp(), a.signUp(), a.signUp()
	kept := a.ask(srv, stays.token)
	a.ask(srv, goes.token)
	srv.BreakProfiles(500, true)
	a.ask(srv, unknown.token) // nobody knows its id
	for _, d := range []testDevice{goes, unknown} {
		a.exec("DELETE FROM accounts WHERE id = $1", d.account)
	}
	a.later()

	srv.BreakProfiles(500, false)
	a.SweepProfiles(t.Context())
	if n := a.count("SELECT count(*) FROM llm_profiles WHERE account_id IS NULL"); n != 2 || len(srv.Profiles()) != 3 {
		t.Errorf("%d rows to delete after a failed sweep, %d profiles", n, len(srv.Profiles()))
	}
	srv.BreakProfiles(0, false)
	a.SweepProfiles(t.Context())
	if left := srv.Profiles(); len(left) != 1 || left[0].ID != kept {
		t.Errorf("left are %v, want only %s", left, kept)
	}
	if n := a.count("SELECT count(*) FROM llm_profiles"); n != 1 {
		t.Errorf("%d rows are left", n)
	}
	if got := a.ask(srv, stays.token); got != kept {
		t.Errorf("the other account went out as %q", got)
	}
}
