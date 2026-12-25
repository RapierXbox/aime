package httpapi

import (
	"context"
	"errors"
	"time"

	"github.com/rapierxbox/aime/backend/internal/llm"
	"github.com/rapierxbox/aime/backend/internal/store"
)

const (
	profileTimeout   = 5 * time.Second // the first call of an account waits for it
	profilePause     = time.Minute     // after an error, if the provider does not ask for more
	profileLostAfter = 10 * time.Minute
)

var (
	errProfileUnfinished = errors.New("it is being created, or the answer got lost")
	errProfilesPaused    = errors.New("creating profiles failed a moment ago")
)

// chatProfile gives what the provider knows the account by. it is created with the first call, so nobody is
// known there who never used it. empty = the call goes out without one: the user paid for it and cannot do
// anything about a problem between us and the provider
func (s *Server) chatProfile(ctx context.Context, accountID int64, m *llm.Model) string {
	if m.Profiles == nil {
		return ""
	}
	id, err := s.findOrCreateProfile(ctx, accountID, m)
	if err != nil {
		level := s.Log.Warn
		if errors.Is(err, llm.ErrUnavailable) {
			level = s.Log.Error // like a key without the role for it, no call gets a profile until that is fixed
		}
		level("chat call goes out without a user profile", "error", err, "backend", m.Backend)
		return ""
	}
	return id
}

// profileProblem looks at the profile of a call that was turned down. the error of the call does not say if
// the profile is why. the profile stays stored: without it the account would get around what the provider did
func (s *Server) profileProblem(ctx context.Context, accountID int64, m *llm.Model, profile string, callErr error) error {
	if profile == "" || !errors.Is(callErr, llm.ErrRejected) && !errors.Is(callErr, llm.ErrUnavailable) {
		return callErr
	}
	ctx, cancel := context.WithTimeout(ctx, profileTimeout)
	defer cancel()
	err := m.Profiles.CheckProfile(ctx, profile)
	if !errors.Is(err, llm.ErrProfileLimited) && !errors.Is(err, llm.ErrProfileGone) {
		return callErr
	}
	s.Log.Error("chat call failed because of its user profile", "error", err, "backend", m.Backend, "account_id", accountID, "profile", profile)
	return err
}

func (s *Server) findOrCreateProfile(ctx context.Context, accountID int64, m *llm.Model) (string, error) {
	createCtx, cancel := context.WithTimeout(ctx, profileTimeout)
	defer cancel()
	id, err := s.Store.LLMProfileID(createCtx, accountID, m.Backend)
	if err == nil && id == "" {
		return "", errProfileUnfinished
	}
	if !errors.Is(err, store.ErrNotFound) {
		return id, err
	}
	if s.profilesPaused(m.Backend) {
		return "", errProfilesPaused
	}
	claim, err := s.Store.ClaimLLMProfile(createCtx, accountID, m.Backend)
	if errors.Is(err, store.ErrNotFound) {
		return "", errProfileUnfinished
	}
	if err != nil {
		return "", err
	}

	id, err = m.Profiles.CreateProfile(createCtx, claim.Reference)
	saveCtx, cancelSave := context.WithTimeout(ctx, settleTimeout)
	defer cancelSave()
	if err == nil {
		return id, s.Store.SetLLMProfileID(saveCtx, claim.ID, id)
	}
	s.pauseProfiles(m.Backend, err)
	// turned down, so there is none and a later call may try again. after everything else there could be one,
	// SweepProfiles has a look
	var e *llm.Error
	if errors.As(err, &e) && e.Status/100 == 4 {
		return "", errors.Join(err, s.Store.DropLLMProfile(saveCtx, claim.ID))
	}
	return "", err
}

func (s *Server) profilesPaused(backend string) bool {
	s.chatMu.Lock()
	defer s.chatMu.Unlock()
	return time.Now().Before(s.profilesFrom[backend])
}

func (s *Server) pauseProfiles(backend string, err error) {
	pause := profilePause
	var e *llm.Error
	if errors.As(err, &e) {
		pause = max(pause, e.RetryAfter)
	}
	s.chatMu.Lock()
	defer s.chatMu.Unlock()
	s.profilesFrom[backend] = time.Now().Add(pause)
}

// SweepProfiles deletes the profiles of deleted accounts and finds out how creations ended that got lost
func (s *Server) SweepProfiles(ctx context.Context) {
	unfinished, err := s.Store.UnfinishedLLMProfiles(ctx, profileLostAfter)
	if err != nil {
		if ctx.Err() == nil {
			s.Log.Error("user profile sweep failed", "error", err)
		}
		return
	}
	byBackend := map[string][]store.LLMProfile{}
	for _, p := range unfinished {
		byBackend[p.Backend] = append(byBackend[p.Backend], p)
	}
	for backend, list := range byBackend {
		profiles := s.llm.Profiles(backend)
		if profiles == nil {
			s.Log.Warn("user profiles are left at a backend that is not set up any more", "backend", backend, "profiles", len(list))
			continue
		}
		if err := s.finishProfiles(ctx, profiles, list); err != nil && ctx.Err() == nil {
			s.Log.Error("user profile sweep failed", "error", err, "backend", backend)
		}
	}
}

func (s *Server) finishProfiles(ctx context.Context, profiles llm.Profiles, list []store.LLMProfile) error {
	var lost []string
	since := time.Now()
	for _, p := range list {
		if p.ProfileID == "" {
			lost = append(lost, p.Reference)
			if p.CreatedAt.Before(since) {
				since = p.CreatedAt
			}
		}
	}
	found := map[string]string{}
	if len(lost) > 0 {
		var err error
		if found, err = profiles.FindProfiles(ctx, lost, since.Add(-time.Hour)); err != nil { // their clock is not ours
			return err
		}
	}

	for _, p := range list {
		if p.ProfileID == "" {
			p.ProfileID = found[p.Reference]
			if p.ProfileID == "" { // never arrived, the next call makes a new one
				if err := s.Store.DropLLMProfile(ctx, p.ID); err != nil {
					return err
				}
				continue
			}
			if err := s.Store.SetLLMProfileID(ctx, p.ID, p.ProfileID); err != nil {
				return err
			}
		}
		if !p.Deleted {
			continue
		}
		err := profiles.DeleteProfile(ctx, p.ProfileID)
		if errors.Is(err, llm.ErrRejected) { // something about this one, the operator has to look into it
			s.Log.Error("the provider does not delete a user profile", "error", err, "backend", p.Backend, "profile", p.ProfileID)
			continue
		}
		if err != nil {
			return err
		}
		if err := s.Store.DropLLMProfile(ctx, p.ID); err != nil {
			return err
		}
		s.Metrics.AddPurged("llm_profiles", 1)
	}
	return nil
}
