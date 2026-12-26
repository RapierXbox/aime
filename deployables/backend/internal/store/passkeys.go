package store

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/jackc/pgx/v5"
)

var (
	// ErrPasskeyFlowInvalid does not say if the flow is unknown, used, expired or of another account
	ErrPasskeyFlowInvalid = errors.New("passkey flow invalid or expired")
	ErrPasskeyExists      = errors.New("passkey already registered")
	ErrPasskeyLimit       = errors.New("too many passkeys")
	// ErrPasskeyCounter: the key signed with a counter it was past already, so there may be a copy of it
	ErrPasskeyCounter = errors.New("passkey counter went back")
)

// PasskeyCredential is what the authenticator made
type PasskeyCredential struct {
	ID             []byte
	PublicKey      []byte
	Transports     []string
	SignCount      uint32
	BackupEligible bool
}

type Passkey struct {
	ID         int64
	Name       string
	Credential PasskeyCredential
	CreatedAt  time.Time
	LastUsed   *time.Time
}

// PasskeyUser is the account as an authenticator sees it
type PasskeyUser struct {
	Handle []byte
	Email  string
}

// --- passkeys ---

func (s *Store) ListPasskeys(ctx context.Context, accountID int64) ([]Passkey, error) {
	rows, err := s.pool.Query(ctx,
		`SELECT id, name, credential_id, public_key, transports, sign_count, backup_eligible, created_at, last_used
		 FROM passkeys
		 WHERE account_id = $1
		 ORDER BY created_at, id`,
		accountID,
	)
	if err != nil {
		return nil, err
	}
	return pgx.CollectRows(rows, func(row pgx.CollectableRow) (p Passkey, err error) {
		c := &p.Credential
		err = row.Scan(&p.ID, &p.Name, &c.ID, &c.PublicKey, &c.Transports, &c.SignCount, &c.BackupEligible, &p.CreatedAt, &p.LastUsed)
		return p, err
	})
}

func (s *Store) PasskeyByCredentialID(ctx context.Context, credentialID []byte) (Passkey, PasskeyUser, error) {
	p, u := Passkey{Credential: PasskeyCredential{ID: credentialID}}, PasskeyUser{}
	c := &p.Credential
	err := s.pool.QueryRow(ctx,
		`SELECT p.id, p.name, p.public_key, p.transports, p.sign_count, p.backup_eligible, p.created_at, p.last_used, a.passkey_user_id, a.email
		 FROM passkeys p JOIN accounts a ON a.id = p.account_id
		 WHERE p.credential_id = $1`,
		credentialID,
	).Scan(&p.ID, &p.Name, &c.PublicKey, &c.Transports, &c.SignCount, &c.BackupEligible, &p.CreatedAt, &p.LastUsed, &u.Handle, &u.Email)
	if errors.Is(err, pgx.ErrNoRows) {
		return Passkey{}, PasskeyUser{}, ErrNotFound
	}
	return p, u, err
}

func (s *Store) PasskeyUser(ctx context.Context, accountID int64) (PasskeyUser, error) {
	var u PasskeyUser
	err := s.pool.QueryRow(ctx, `SELECT passkey_user_id, email FROM accounts WHERE id = $1`, accountID).Scan(&u.Handle, &u.Email)
	if errors.Is(err, pgx.ErrNoRows) {
		return PasskeyUser{}, ErrNotFound
	}
	return u, err
}

func (s *Store) RenamePasskey(ctx context.Context, accountID, id int64, name string) error {
	tag, err := s.pool.Exec(ctx, `UPDATE passkeys SET name = $3 WHERE id = $1 AND account_id = $2`, id, accountID, name)
	if err != nil {
		return err
	}
	if tag.RowsAffected() == 0 {
		return ErrNotFound
	}
	return nil
}

// deletePasskey also ends logins with it that did not enroll their device yet: the flows go by fk cascade
func (s *Store) DeletePasskey(ctx context.Context, accountID, id int64) error {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return err
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit

	tag, err := tx.Exec(ctx, `DELETE FROM passkeys WHERE id = $1 AND account_id = $2`, id, accountID)
	if err != nil {
		return err
	}
	if tag.RowsAffected() == 0 {
		return ErrNotFound
	}
	if _, err := tx.Exec(ctx, `DELETE FROM enrollment_tokens WHERE account_id = $1 AND source = 'passkey'`, accountID); err != nil {
		return err
	}
	return tx.Commit(ctx)
}

// --- the way through the browser ---

// NewPasskeyFlow is what the app starts with. the verifier behind CodeChallenge stays in the app
type NewPasskeyFlow struct {
	TicketHash    []byte
	CodeChallenge []byte
	RedirectPort  int
	State         string
}

type PasskeyFlow struct {
	ID           int64
	AccountID    *int64 // gets a new passkey, nil for a login
	Session      []byte
	RedirectPort int
	State        string
}

func (s *Store) CreatePasskeyLogin(ctx context.Context, f NewPasskeyFlow, ttl time.Duration) error {
	_, err := s.pool.Exec(ctx,
		`INSERT INTO passkey_flows (ticket_hash, code_challenge, redirect_port, state, expires_at)
		 VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))`,
		f.TicketHash, f.CodeChallenge, f.RedirectPort, f.State, ttl.Seconds(),
	)
	return err
}

// createPasskeyRegistration: verified is the password hash the caller just checked, see CreateEnrollmentToken
func (s *Store) CreatePasskeyRegistration(ctx context.Context, accountID int64, verified []byte, f NewPasskeyFlow, ttl time.Duration) error {
	tag, err := s.pool.Exec(ctx,
		`INSERT INTO passkey_flows (account_id, ticket_hash, code_challenge, redirect_port, state, expires_at)
		 SELECT id, $3, $4, $5, $6, now() + make_interval(secs => $7)
		 FROM accounts
		 WHERE id = $1 AND password_hash = $2
		 FOR SHARE`,
		accountID, verified, f.TicketHash, f.CodeChallenge, f.RedirectPort, f.State, ttl.Seconds(),
	)
	if err != nil {
		return err
	}
	if tag.RowsAffected() == 0 {
		return ErrNotFound
	}
	return nil
}

// openPasskeyFlow is for the page asking what to do, nothing is used up yet
func (s *Store) OpenPasskeyFlow(ctx context.Context, ticketHash []byte) (PasskeyFlow, error) {
	return s.passkeyFlow(ctx,
		`SELECT id, account_id, session, redirect_port, state
		 FROM passkey_flows
		 WHERE ticket_hash = $1 AND NOT answered AND expires_at > now()`, ticketHash)
}

// setPasskeySession replaces the challenge of an earlier load of the page, only the last one can be answered
func (s *Store) SetPasskeySession(ctx context.Context, id int64, session []byte) error {
	tag, err := s.pool.Exec(ctx, `UPDATE passkey_flows SET session = $2 WHERE id = $1 AND NOT answered`, id, session)
	if err != nil {
		return err
	}
	if tag.RowsAffected() == 0 {
		return ErrPasskeyFlowInvalid
	}
	return nil
}

// answerPasskeyFlow uses the challenge up, right answer or not. one row level step like ConsumeChallenge
func (s *Store) AnswerPasskeyFlow(ctx context.Context, ticketHash []byte) (PasskeyFlow, error) {
	return s.passkeyFlow(ctx,
		`UPDATE passkey_flows
		 SET answered = true
		 WHERE ticket_hash = $1 AND NOT answered AND session IS NOT NULL AND expires_at > now()
		 RETURNING id, account_id, session, redirect_port, state`, ticketHash)
}

func (s *Store) passkeyFlow(ctx context.Context, query string, ticketHash []byte) (PasskeyFlow, error) {
	var f PasskeyFlow
	err := s.pool.QueryRow(ctx, query, ticketHash).Scan(&f.ID, &f.AccountID, &f.Session, &f.RedirectPort, &f.State)
	if errors.Is(err, pgx.ErrNoRows) {
		return PasskeyFlow{}, ErrPasskeyFlowInvalid
	}
	return f, err
}

// approvePasskeyLogin books the signature counter and hands out the code. synced passkeys do not count
// (always 0) or count per device, so for them it says nothing. a key that cannot leave its device has to
// count up, the condition in the update also stops two answers with the same count
func (s *Store) ApprovePasskeyLogin(ctx context.Context, flowID, passkeyID int64, signCount uint32, codeHash []byte, ttl time.Duration) error {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return err
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit

	tag, err := tx.Exec(ctx,
		`UPDATE passkeys
		 SET sign_count = greatest(sign_count, $2), last_used = now()
		 WHERE id = $1 AND (backup_eligible OR $2 > sign_count OR (sign_count = 0 AND $2 = 0))`,
		passkeyID, int64(signCount),
	)
	if err != nil {
		return err
	}
	if tag.RowsAffected() == 0 {
		return ErrPasskeyCounter
	}
	if _, err := tx.Exec(ctx,
		`UPDATE passkey_flows
		 SET passkey_id = $2, code_hash = $3, session = NULL, expires_at = now() + make_interval(secs => $4)
		 WHERE id = $1`,
		flowID, passkeyID, codeHash, ttl.Seconds(),
	); err != nil {
		return err
	}
	return tx.Commit(ctx)
}

// approvePasskeyRegistration keeps the new passkey aside, it only works once the app redeemed the code
func (s *Store) ApprovePasskeyRegistration(ctx context.Context, flowID int64, c PasskeyCredential, codeHash []byte, ttl time.Duration) error {
	credential, err := json.Marshal(c)
	if err != nil {
		return err
	}
	_, err = s.pool.Exec(ctx,
		`UPDATE passkey_flows
		 SET credential = $2, code_hash = $3, session = NULL, expires_at = now() + make_interval(secs => $4)
		 WHERE id = $1`,
		flowID, credential, codeHash, ttl.Seconds(),
	)
	return err
}

// redeemPasskeyLogin trades the code for an enrollment token, once and only with the verifier of the app
// that started the login
func (s *Store) RedeemPasskeyLogin(ctx context.Context, codeHash, codeChallenge, tokenHash []byte, ttl time.Duration) error {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return err
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit

	var accountID int64
	err = tx.QueryRow(ctx,
		`DELETE FROM passkey_flows f
		 USING passkeys p
		 WHERE p.id = f.passkey_id AND f.code_hash = $1 AND f.code_challenge = $2 AND f.expires_at > now()
		 RETURNING p.account_id`,
		codeHash, codeChallenge,
	).Scan(&accountID)
	if errors.Is(err, pgx.ErrNoRows) {
		return ErrPasskeyFlowInvalid
	}
	if err != nil {
		return err
	}
	if err := createEnrollmentToken(ctx, tx, accountID, nil, tokenHash, "passkey", ttl); err != nil {
		return err
	}
	return tx.Commit(ctx)
}

// redeemPasskeyRegistration adds the passkey to the account that asked for it
func (s *Store) RedeemPasskeyRegistration(ctx context.Context, accountID int64, codeHash, codeChallenge []byte, name string, limit int) (Passkey, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return Passkey{}, err
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit

	// first, so a password change either sees the passkey or takes the flow away, and the count holds
	if _, err := tx.Exec(ctx, `SELECT 1 FROM accounts WHERE id = $1 FOR UPDATE`, accountID); err != nil {
		return Passkey{}, err
	}

	p := Passkey{Name: name}
	var credential []byte
	err = tx.QueryRow(ctx,
		`DELETE FROM passkey_flows
		 WHERE account_id = $1 AND credential IS NOT NULL AND code_hash = $2 AND code_challenge = $3 AND expires_at > now()
		 RETURNING credential`,
		accountID, codeHash, codeChallenge,
	).Scan(&credential)
	if errors.Is(err, pgx.ErrNoRows) {
		return Passkey{}, ErrPasskeyFlowInvalid
	}
	if err != nil {
		return Passkey{}, err
	}
	if err := json.Unmarshal(credential, &p.Credential); err != nil {
		return Passkey{}, err
	}

	var passkeys int
	if err := tx.QueryRow(ctx, `SELECT count(*) FROM passkeys WHERE account_id = $1`, accountID).Scan(&passkeys); err != nil {
		return Passkey{}, err
	}
	if passkeys >= limit {
		return Passkey{}, ErrPasskeyLimit
	}

	c := p.Credential
	err = tx.QueryRow(ctx,
		`INSERT INTO passkeys (account_id, name, credential_id, public_key, transports, sign_count, backup_eligible)
		 VALUES ($1, $2, $3, $4, $5, $6, $7)
		 ON CONFLICT (credential_id) DO NOTHING
		 RETURNING id, created_at`,
		accountID, name, c.ID, c.PublicKey, c.Transports, int64(c.SignCount), c.BackupEligible,
	).Scan(&p.ID, &p.CreatedAt)
	if errors.Is(err, pgx.ErrNoRows) {
		return Passkey{}, ErrPasskeyExists
	}
	if err != nil {
		return Passkey{}, err
	}
	return p, tx.Commit(ctx)
}
