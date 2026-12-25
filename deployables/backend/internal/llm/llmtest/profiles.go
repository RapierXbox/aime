package llmtest

import (
	"cmp"
	"encoding/json"
	"fmt"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"time"
)

// Profile is a user profile the anthropic server has
type Profile struct {
	ID, Reference string
	CreatedAt     time.Time
	Status        string // enforcement_status, empty = unrestricted
}

type profileBook struct {
	list    []Profile // oldest first
	made    int
	creates []Call
	status  int
	lost    bool
}

// Profiles are the ones that exist, oldest first
func (s *Server) Profiles() []Profile {
	s.mu.Lock()
	defer s.mu.Unlock()
	return slices.Clone(s.profiles.list)
}

// ProfileCreates are all tries to create one
func (s *Server) ProfileCreates() []Call {
	s.mu.Lock()
	defer s.mu.Unlock()
	return slices.Clone(s.profiles.creates)
}

// BreakProfiles answers everything about profiles with this error. with lost it does what was asked all the
// same, as if only the answer got lost. 0 = works again
func (s *Server) BreakProfiles(status int, lost bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.profiles.status, s.profiles.lost = status, lost
}

// Ban is what the provider does to one of them
func (s *Server) Ban(id string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range s.profiles.list {
		if s.profiles.list[i].ID == id {
			s.profiles.list[i].Status = "banned"
		}
	}
}

// Forget deletes one behind the back of our server
func (s *Server) Forget(id string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.profiles.list = slices.DeleteFunc(s.profiles.list, func(p Profile) bool { return p.ID == id })
}

// AddProfile makes one behind the back of our server
func (s *Server) AddProfile(reference string, created time.Time) string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.profiles.add(reference, created).ID
}

func (b *profileBook) add(reference string, created time.Time) Profile {
	b.made++
	p := Profile{ID: fmt.Sprintf("uprof_%d", b.made), Reference: reference, CreatedAt: created}
	b.list = append(b.list, p)
	return p
}

func (p Profile) json() obj {
	status := cmp.Or(p.Status, "unrestricted")
	return obj{
		"type": "user_profile", "id": p.ID, "name": nil, "access_type": "application", "metadata": obj{}, "programs": obj{"cyber": nil},
		"external_user_details": obj{"reference_id": p.Reference, "onboarded_at": nil, "account_status": nil, "entity_type": nil, "country": nil, "name_hash": nil, "email_hash": nil},
		"enforcement_status":    status, "enforcement_actions": []any{}, "created_at": p.CreatedAt, "updated_at": p.CreatedAt,
	}
}

// profile answers what is about profiles, and calls with one that does not exist like the real server does
func (s *Server) profile(w http.ResponseWriter, r *http.Request, call Call) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	b := &s.profiles
	fail := func(status int) bool {
		w.Header().Set("Content-Type", "application/json")
		w.Header().Set("Request-Id", "req_test")
		w.WriteHeader(status)
		_ = json.NewEncoder(w).Encode(obj{"type": "error", "error": obj{"type": anthropicErrors[status], "message": Secret + ": " + call.Raw}, "request_id": "req_test"})
		return true
	}
	find := func(id string) int { return slices.IndexFunc(b.list, func(p Profile) bool { return p.ID == id }) }

	rest, ok := strings.CutPrefix(r.URL.Path, "/v1/user_profiles")
	if !ok {
		id, sent := r.Header["Anthropic-User-Profile-Id"]
		if sent && find(id[0]) < 0 {
			return fail(400)
		}
		if sent && b.list[find(id[0])].Status == "banned" {
			return fail(403)
		}
		return false
	}
	if r.Method == http.MethodPost {
		b.creates = append(b.creates, call)
	}
	if b.status != 0 && !b.lost {
		return fail(b.status)
	}
	var out any
	switch r.Method {
	case http.MethodPost:
		var body struct {
			Details struct {
				Reference string `json:"reference_id"`
			} `json:"external_user_details"`
		}
		_ = json.Unmarshal([]byte(call.Raw), &body)
		out = b.add(body.Details.Reference, time.Now()).json()
	case http.MethodGet:
		if id := strings.TrimPrefix(rest, "/"); id != "" { // one of them
			i := find(id)
			if i < 0 {
				return fail(404)
			}
			out = b.list[i].json()
			break
		}
		// newest first, two on a page
		from, _ := strconv.Atoi(r.URL.Query().Get("page"))
		page := []obj{}
		for i := len(b.list) - 1 - from; i >= 0 && len(page) < 2; i-- {
			page = append(page, b.list[i].json())
		}
		next := any(nil)
		if from+len(page) < len(b.list) {
			next = strconv.Itoa(from + len(page))
		}
		out = obj{"data": page, "next_page": next}
	case http.MethodDelete:
		id := strings.TrimPrefix(rest, "/")
		i := find(id)
		if i < 0 {
			return fail(404)
		}
		b.list = slices.Delete(b.list, i, i+1)
		out = obj{"type": "user_profile_deleted", "id": id, "user_profile_id": id}
	}
	if b.status != 0 {
		return fail(b.status)
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(out)
	return true
}
