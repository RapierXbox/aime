package store

import (
	"context"
	"errors"
	"time"

	"github.com/jackc/pgx/v5"
)

var (
	ErrEmailTaken = errors.New("email already taken")
)

type Account struct {
	ID           int64
	Email        string
	PasswordHash []byte
	PasswordSalt []byte
}

// createAccount also books the start credits (microcredits)
func (s *Store) CreateAccount(ctx context.Context, email string, hash, salt []byte, startCredits int64) (int64, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, err
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit

	var id int64
	// no unique violation on purpose: postgres would write the email into its own log
	err = tx.QueryRow(ctx,
		`INSERT INTO accounts (email, password_hash, password_salt)
		 VALUES ($1, $2, $3)
		 ON CONFLICT (email) DO NOTHING
		 RETURNING id`,
		email, hash, salt,
	).Scan(&id)
	if errors.Is(err, pgx.ErrNoRows) {
		return 0, ErrEmailTaken
	}
	if err != nil {
		return 0, err
	}
	if startCredits > 0 {
		if err := bookStartCredits(ctx, tx, id, startCredits); err != nil {
			return 0, err
		}
	}
	return id, tx.Commit(ctx)
}

func (s *Store) AccountByEmail(ctx context.Context, email string) (Account, error) {
	var a Account
	err := s.pool.QueryRow(ctx,
		`SELECT id, email, password_hash, password_salt
		 FROM accounts
		 WHERE email = $1`,
		email,
	).Scan(&a.ID, &a.Email, &a.PasswordHash, &a.PasswordSalt)
	if errors.Is(err, pgx.ErrNoRows) {
		return Account{}, ErrNotFound
	}
	return a, err
}

type AccountInfo struct {
	ID                  int64
	Email               string
	BalanceMicrocredits int64
	CreatedAt           time.Time
}

func (s *Store) AccountByID(ctx context.Context, id int64) (AccountInfo, error) {
	var a AccountInfo
	err := s.pool.QueryRow(ctx,
		`SELECT id, email, balance_microcredits, created_at
		 FROM accounts
		 WHERE id = $1`,
		id,
	).Scan(&a.ID, &a.Email, &a.BalanceMicrocredits, &a.CreatedAt)
	if errors.Is(err, pgx.ErrNoRows) {
		return AccountInfo{}, ErrNotFound
	}
	return a, err
}

// accountAuth is the credential view for password checks on an authenticated account
func (s *Store) AccountAuth(ctx context.Context, id int64) (Account, error) {
	var a Account
	err := s.pool.QueryRow(ctx,
		`SELECT id, email, password_hash, password_salt FROM accounts WHERE id = $1`,
		id,
	).Scan(&a.ID, &a.Email, &a.PasswordHash, &a.PasswordSalt)
	if errors.Is(err, pgx.ErrNoRows) {
		return Account{}, ErrNotFound
	}
	return a, err
}

// changePassword also ends every other session, every open enrollment token and passkey registration: whoever knew the old
// password must not be able to add a device with it. verified is the hash the caller just checked,
// if it is not the current one anymore nothing happens and ErrNotFound comes back
func (s *Store) ChangePassword(ctx context.Context, id int64, verified, hash, salt, keepSession []byte) error {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return err
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit

	tag, err := tx.Exec(ctx,
		`UPDATE accounts SET password_hash = $3, password_salt = $4 WHERE id = $1 AND password_hash = $2`,
		id, verified, hash, salt,
	)
	if err != nil {
		return err
	}
	if tag.RowsAffected() == 0 {
		return ErrNotFound
	}
	if _, err := tx.Exec(ctx, `DELETE FROM enrollment_tokens WHERE account_id = $1`, id); err != nil {
		return err
	}
	// a passkey that is being added was approved with the old password
	if _, err := tx.Exec(ctx, `DELETE FROM passkey_flows WHERE account_id = $1`, id); err != nil {
		return err
	}
	if _, err := tx.Exec(ctx, `DELETE FROM sessions WHERE account_id = $1 AND token_hash <> $2`, id, keepSession); err != nil {
		return err
	}
	return tx.Commit(ctx)
}

// deleteAccount cascades devices, sessions, tokens, usage and backup rows and returns
// the blob paths so the caller can remove the files; the sweep catches whatever fails
func (s *Store) DeleteAccount(ctx context.Context, id int64) ([]string, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit

	rows, err := tx.Query(ctx, `SELECT storage_path FROM backups WHERE account_id = $1`, id)
	if err != nil {
		return nil, err
	}
	paths := []string{}
	for rows.Next() {
		var p string
		if err := rows.Scan(&p); err != nil {
			rows.Close()
			return nil, err
		}
		paths = append(paths, p)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return nil, err
	}

	tag, err := tx.Exec(ctx, `DELETE FROM accounts WHERE id = $1`, id)
	if err != nil {
		return nil, err
	}
	if tag.RowsAffected() == 0 {
		return nil, ErrNotFound
	}
	return paths, tx.Commit(ctx)
}
