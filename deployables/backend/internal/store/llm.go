package store

import (
	"context"
	"errors"
	"time"

	"github.com/jackc/pgx/v5"
)

const kindLLM = "llm"

var (
	ErrNoCredits  = errors.New("balance does not cover the call")
	ErrAccountCap = errors.New("account reached its cap for today")
	ErrDayCap     = errors.New("server reached its cap for today")
	ErrMonthCap   = errors.New("server reached its cap for this month")
)

const llmCapLock = 7_202 // advisory lock key, see totalCapLock

// LLMCaps are in microcredits and count holds as spent. days and months are utc
type LLMCaps struct {
	AccountDay, Day, Month int64
}

type NewHold struct {
	Model            string
	Backend          string
	CostMicrocredits int64         // the most the call can cost
	Lifetime         time.Duration // must be longer than the call can take
}

// OpenHold takes the most a call can cost out of the balance before it starts. the account lock keeps parallel
// calls of one account apart, the advisory lock the ones of different accounts at the server caps.
// an id together with an error means the commit failed and may have gone through all the same, release it
func (s *Store) OpenHold(ctx context.Context, accountID int64, h NewHold, caps LLMCaps) (int64, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, err
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit

	if err := lockAccount(ctx, tx, accountID); err != nil {
		return 0, err
	}
	var balance, today int64
	err = tx.QueryRow(ctx,
		`SELECT balance_microcredits,
		        (SELECT coalesce(sum(cost_microcredits), 0) FROM usage_events
		         WHERE account_id = a.id AND kind = $2 AND created_at >= date_trunc('day', now(), 'UTC'))::bigint
		      + (SELECT coalesce(sum(cost_microcredits), 0) FROM llm_holds WHERE account_id = a.id)::bigint
		 FROM accounts a WHERE id = $1`,
		accountID, kindLLM,
	).Scan(&balance, &today)
	if err != nil {
		return 0, err
	}
	// a free model also works on an empty balance
	if h.CostMicrocredits > 0 && balance < h.CostMicrocredits {
		return 0, ErrNoCredits
	}
	if today+h.CostMicrocredits > caps.AccountDay {
		return 0, ErrAccountCap
	}

	if _, err := tx.Exec(ctx, `SELECT pg_advisory_xact_lock($1)`, llmCapLock); err != nil {
		return 0, err
	}
	var day time.Time
	var spentDay, spentMonth int64
	err = tx.QueryRow(ctx,
		`SELECT t.day,
		        coalesce(sum(s.cost_microcredits) FILTER (WHERE s.day = t.day), 0)::bigint,
		        coalesce(sum(s.cost_microcredits), 0)::bigint
		 FROM (SELECT (now() AT TIME ZONE 'utc')::date AS day) t
		 LEFT JOIN llm_spend s ON s.day >= date_trunc('month', t.day)::date
		 GROUP BY t.day`,
	).Scan(&day, &spentDay, &spentMonth)
	if err != nil {
		return 0, err
	}
	if spentDay+h.CostMicrocredits > caps.Day {
		return 0, ErrDayCap
	}
	if spentMonth+h.CostMicrocredits > caps.Month {
		return 0, ErrMonthCap
	}

	_, err = tx.Exec(ctx,
		`INSERT INTO llm_spend (day, cost_microcredits) VALUES ($1, $2)
		 ON CONFLICT (day) DO UPDATE SET cost_microcredits = llm_spend.cost_microcredits + excluded.cost_microcredits`,
		day, h.CostMicrocredits,
	)
	if err != nil {
		return 0, err
	}
	_, err = tx.Exec(ctx, `UPDATE accounts SET balance_microcredits = balance_microcredits - $2 WHERE id = $1`, accountID, h.CostMicrocredits)
	if err != nil {
		return 0, err
	}
	var id int64
	err = tx.QueryRow(ctx,
		`INSERT INTO llm_holds (account_id, model, backend, cost_microcredits, day, expires_at)
		 VALUES ($1, $2, $3, $4, $5, now() + make_interval(secs => $6))
		 RETURNING id`,
		accountID, h.Model, h.Backend, h.CostMicrocredits, day, h.Lifetime.Seconds(),
	).Scan(&id)
	if err != nil {
		return 0, err
	}
	return id, tx.Commit(ctx)
}

// MarkHoldSent has to succeed before the call goes to the backend, see SettleLostHolds
func (s *Store) MarkHoldSent(ctx context.Context, accountID, id int64) error {
	tag, err := s.pool.Exec(ctx, `UPDATE llm_holds SET sent = true WHERE id = $1 AND account_id = $2`, id, accountID)
	if err == nil && tag.RowsAffected() == 0 {
		return ErrNotFound
	}
	return err
}

// SettleHold books what the call really cost and gives the rest back. never more than the hold: that is what
// the balance and the caps were checked for. returns the new balance
func (s *Store) SettleHold(ctx context.Context, accountID, id, cost, tokens int64) (int64, error) {
	return s.closeHold(ctx, accountID, id, func(held int64) *UsageEvent {
		return &UsageEvent{Quantity: tokens, CostMicrocredits: min(cost, held)}
	})
}

// ReleaseHold gives everything back, the call did not happen
func (s *Store) ReleaseHold(ctx context.Context, accountID, id int64) error {
	_, err := s.closeHold(ctx, accountID, id, func(int64) *UsageEvent { return nil })
	return err
}

// closeHold books the event that book makes out of the amount on hold, nil books nothing
func (s *Store) closeHold(ctx context.Context, accountID, id int64, book func(held int64) *UsageEvent) (int64, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, err
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit

	// first the account, like everywhere else. also when it is deleted the holds go second
	if err := lockAccount(ctx, tx, accountID); err != nil {
		return 0, err
	}
	var held int64
	var day time.Time
	ev := UsageEvent{Kind: kindLLM, Unit: "tokens"}
	err = tx.QueryRow(ctx,
		`DELETE FROM llm_holds WHERE id = $1 AND account_id = $2 RETURNING cost_microcredits, day, model, backend`,
		id, accountID,
	).Scan(&held, &day, &ev.Model, &ev.Backend)
	if errors.Is(err, pgx.ErrNoRows) {
		return 0, ErrNotFound
	}
	if err != nil {
		return 0, err
	}
	var balance int64
	err = tx.QueryRow(ctx,
		`UPDATE accounts SET balance_microcredits = balance_microcredits + $2 WHERE id = $1 RETURNING balance_microcredits`,
		accountID, held,
	).Scan(&balance)
	if err != nil {
		return 0, err
	}
	if booked := book(held); booked != nil {
		ev.Quantity, ev.CostMicrocredits = booked.Quantity, booked.CostMicrocredits
		if balance, err = chargeTx(ctx, tx, accountID, ev); err != nil {
			return 0, err
		}
	}
	_, err = tx.Exec(ctx, `UPDATE llm_spend SET cost_microcredits = cost_microcredits - $2 WHERE day = $1`, day, held-ev.CostMicrocredits)
	if err != nil {
		return 0, err
	}
	return balance, tx.Commit(ctx)
}

// SettleLostHolds closes holds nobody came back for. a call that was sent is booked in full, the backend may
// send us a bill for it and nobody knows how high. one that was never sent costs nothing
func (s *Store) SettleLostHolds(ctx context.Context) (booked, cost, released int64, err error) {
	rows, err := s.pool.Query(ctx, `SELECT id, account_id, cost_microcredits, sent FROM llm_holds WHERE expires_at < now()`)
	if err != nil {
		return 0, 0, 0, err
	}
	type hold struct {
		ID, AccountID, Cost int64
		Sent                bool
	}
	lost, err := pgx.CollectRows(rows, pgx.RowToStructByPos[hold])
	if err != nil {
		return 0, 0, 0, err
	}
	var errs []error
	for _, h := range lost {
		var err error
		if h.Sent {
			_, err = s.SettleHold(ctx, h.AccountID, h.ID, h.Cost, 0)
		} else {
			err = s.ReleaseHold(ctx, h.AccountID, h.ID)
		}
		switch {
		case errors.Is(err, ErrNotFound): // closed or the account deleted just now
		case err != nil:
			errs = append(errs, err)
		case h.Sent:
			booked++
			cost += h.Cost
		default:
			released++
		}
	}
	return booked, cost, released, errors.Join(errs...)
}
