package store

import (
	"context"
	"errors"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

var (
	ErrEnrollmentInvalid = errors.New("enrollment invalid")
)

// createEnrollmentToken: verified is the password hash the caller just checked, nil if no password was
// involved. a password change in between gives ErrNotFound; the row lock makes the two wait for each other
func (s *Store) CreateEnrollmentToken(ctx context.Context, accountID int64, verified, tokenHash []byte, source string, ttl time.Duration) error {
	return createEnrollmentToken(ctx, s.pool, accountID, verified, tokenHash, source, ttl)
}

// the pool or a transaction
type execer interface {
	Exec(ctx context.Context, sql string, args ...any) (pgconn.CommandTag, error)
}

func createEnrollmentToken(ctx context.Context, db execer, accountID int64, verified, tokenHash []byte, source string, ttl time.Duration) error {
	tag, err := db.Exec(ctx,
		`INSERT INTO enrollment_tokens (account_id, token_hash, source, expires_at)
		 SELECT id, $3, $4, now() + make_interval(secs => $5)
		 FROM accounts
		 WHERE id = $1 AND ($2::bytea IS NULL OR password_hash = $2)
		 FOR SHARE`,
		accountID, verified, tokenHash, source, ttl.Seconds(),
	)
	if err != nil {
		return err
	}
	if tag.RowsAffected() == 0 {
		return ErrNotFound
	}
	return nil
}

// enrollDevice redeems the token and creates the device in one statement, so a failed insert
// does not burn the token
func (s *Store) EnrollDevice(ctx context.Context, tokenHash []byte, name, pqAlg string, publicKey []byte) (int64, error) {
	var id int64
	err := s.pool.QueryRow(ctx,
		`WITH token AS (
			UPDATE enrollment_tokens
			SET used = true
			WHERE token_hash = $1 AND NOT used AND expires_at > now()
			RETURNING account_id
		 )
		 INSERT INTO devices (account_id, name, pq_alg, public_key)
		 SELECT account_id, $2, $3, $4 FROM token
		 RETURNING id`,
		tokenHash, name, pqAlg, publicKey,
	).Scan(&id)
	if errors.Is(err, pgx.ErrNoRows) {
		return 0, ErrEnrollmentInvalid
	}
	return id, err
}
