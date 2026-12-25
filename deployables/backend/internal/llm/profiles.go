package llm

import (
	"context"
	"errors"
	"net/http"
	"slices"
	"time"

	"github.com/anthropics/anthropic-sdk-go/v2"
)

// what CheckProfile can find
var (
	ErrProfileLimited = errors.New("the provider limits this user profile")
	ErrProfileGone    = errors.New("the provider does not have this user profile")
)

// Profiles keeps our users apart at a provider. all of them share our key, and without this the provider could
// only block all of them for what one does. it gets a random reference for each and nothing else
type Profiles interface {
	// CreateProfile makes a new one every time, also for a reference it has seen before
	CreateProfile(ctx context.Context, reference string) (id string, err error)
	// FindProfiles gives the ids by reference, of those created after since
	FindProfiles(ctx context.Context, references []string, since time.Time) (map[string]string, error)
	// CheckProfile says why calls with this profile can fail: ErrProfileLimited, ErrProfileGone or nil
	CheckProfile(ctx context.Context, id string) error
	// DeleteProfile is fine with one that is gone already
	DeleteProfile(ctx context.Context, id string) error
}

// Profiles of a backend, nil if it is not set up or has none
func (p *Proxy) Profiles(backend string) Profiles {
	profiles, _ := p.backends[backend].(Profiles)
	return profiles
}

func (b *anthropicBackend) CreateProfile(ctx context.Context, reference string) (string, error) {
	profile, err := b.client.UserProfiles.New(ctx, anthropic.UserProfileNewParams{
		ExternalUserDetails: anthropic.UserProfileExternalUserDetailsParams{ReferenceID: anthropic.String(reference)},
	})
	if err != nil {
		return "", clean(ctx, anthropicError(err))
	}
	if profile.ID == "" {
		return "", &Error{Kind: ErrFailed, Detail: "the new profile has no id"}
	}
	return profile.ID, nil
}

func (b *anthropicBackend) FindProfiles(ctx context.Context, references []string, since time.Time) (map[string]string, error) {
	found := map[string]string{}
	// newest first. there is no way to ask for a reference
	pages := b.client.UserProfiles.ListAutoPaging(ctx, anthropic.UserProfileListParams{Limit: anthropic.Int(100)})
	for len(found) < len(references) && pages.Next() {
		profile := pages.Current()
		if profile.CreatedAt.Before(since) {
			break
		}
		if ref := profile.ExternalUserDetails.ReferenceID; slices.Contains(references, ref) {
			found[ref] = profile.ID
		}
	}
	if err := pages.Err(); err != nil {
		return nil, clean(ctx, anthropicError(err))
	}
	return found, nil
}

func (b *anthropicBackend) CheckProfile(ctx context.Context, id string) error {
	profile, err := b.client.UserProfiles.Get(ctx, id, anthropic.UserProfileGetParams{})
	if err != nil {
		var api *anthropic.Error
		if errors.As(err, &api) && api.StatusCode == http.StatusNotFound {
			return ErrProfileGone
		}
		return clean(ctx, anthropicError(err))
	}
	switch profile.EnforcementStatus {
	case anthropic.UserProfileEnforcementStatusRestricted, anthropic.UserProfileEnforcementStatusBanned:
		return ErrProfileLimited
	}
	return nil
}

func (b *anthropicBackend) DeleteProfile(ctx context.Context, id string) error {
	_, err := b.client.UserProfiles.Delete(ctx, id, anthropic.UserProfileDeleteParams{})
	if err == nil {
		return nil
	}
	var api *anthropic.Error
	if errors.As(err, &api) && api.StatusCode == http.StatusNotFound {
		return nil
	}
	return clean(ctx, anthropicError(err))
}
