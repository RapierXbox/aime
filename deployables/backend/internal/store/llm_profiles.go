package store

import (
	"context"
	"errors"
	"time"

	"github.com/jackc/pgx/v5"
)

// LLMProfile is one account at one provider, see the migration
type LLMProfile struct {
	ID        int64
	Backend   string
	Reference string // ours, the provider has it too
	ProfileID string // theirs. empty = nobody knows yet if it exists
	Deleted   bool   // the account is gone
	CreatedAt time.Time
}

// LLMProfileID gives ErrNotFound if there was no try to create one yet, and an empty id if there was one but
// its end is not known
func (s *Store) LLMProfileID(ctx context.Context, accountID int64, backend string) (string, error) {
	var id string
	err := s.pool.QueryRow(ctx,
		`SELECT coalesce(profile_id, '') FROM llm_profiles WHERE account_id = $1 AND backend = $2`,
		accountID, backend,
	).Scan(&id)
	if errors.Is(err, pgx.ErrNoRows) {
		return "", ErrNotFound
	}
	return id, err
}

// ClaimLLMProfile gives the right to create the profile to one of several calls, the others get ErrNotFound
func (s *Store) ClaimLLMProfile(ctx context.Context, accountID int64, backend string) (LLMProfile, error) {
	p := LLMProfile{Backend: backend}
	err := s.pool.QueryRow(ctx,
		`INSERT INTO llm_profiles (account_id, backend) VALUES ($1, $2)
		 ON CONFLICT (account_id, backend) DO NOTHING
		 RETURNING id, reference::text, created_at`,
		accountID, backend,
	).Scan(&p.ID, &p.Reference, &p.CreatedAt)
	if errors.Is(err, pgx.ErrNoRows) {
		return p, ErrNotFound
	}
	return p, err
}

func (s *Store) SetLLMProfileID(ctx context.Context, id int64, profileID string) error {
	_, err := s.pool.Exec(ctx, `UPDATE llm_profiles SET profile_id = $2 WHERE id = $1`, id, profileID)
	return err
}

func (s *Store) DropLLMProfile(ctx context.Context, id int64) error {
	_, err := s.pool.Exec(ctx, `DELETE FROM llm_profiles WHERE id = $1`, id)
	return err
}

// UnfinishedLLMProfiles are the ones of deleted accounts and the ones that are being created for longer than
// lostAfter
func (s *Store) UnfinishedLLMProfiles(ctx context.Context, lostAfter time.Duration) ([]LLMProfile, error) {
	rows, err := s.pool.Query(ctx,
		`SELECT id, backend, reference::text, coalesce(profile_id, ''), account_id IS NULL, created_at
		 FROM llm_profiles
		 WHERE (account_id IS NULL AND profile_id IS NOT NULL)
		    OR (profile_id IS NULL AND created_at < now() - make_interval(secs => $1))
		 ORDER BY id`,
		lostAfter.Seconds(),
	)
	if err != nil {
		return nil, err
	}
	return pgx.CollectRows(rows, pgx.RowToStructByPos[LLMProfile])
}
