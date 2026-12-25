package store_test

import (
	"context"
	"errors"
	"fmt"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/rapierxbox/aime/backend/internal/store"
	"github.com/rapierxbox/aime/backend/internal/testdb"
)

var noCaps = store.LLMCaps{AccountDay: 1 << 40, Day: 1 << 40, Month: 1 << 40}

func hold(cost int64) store.NewHold {
	return store.NewHold{Model: "standard", Backend: "claude/m", CostMicrocredits: cost, Lifetime: time.Minute}
}

func richAccount(t *testing.T, st *store.Store, email string, credits int64) int64 {
	t.Helper()
	id, err := st.CreateAccount(context.Background(), email, []byte("hash"), []byte("salt"), credits)
	if err != nil {
		t.Fatal(err)
	}
	return id
}

func number(t *testing.T, db *pgxpool.Pool, query string, args ...any) (n int64) {
	t.Helper()
	if err := db.QueryRow(context.Background(), query, args...).Scan(&n); err != nil {
		t.Fatal(err)
	}
	return n
}

// checkBooks: the balance is the events and the holds added up, and llm_spend is what was booked and is on hold
func checkBooks(t *testing.T, db *pgxpool.Pool) {
	t.Helper()
	wrong := number(t, db, `SELECT count(*) FROM accounts a WHERE balance_microcredits <>
		- (SELECT coalesce(sum(cost_microcredits), 0) FROM usage_events WHERE account_id = a.id)
		- (SELECT coalesce(sum(cost_microcredits), 0) FROM llm_holds WHERE account_id = a.id)`)
	if wrong != 0 {
		t.Errorf("%d accounts have another balance than their entries", wrong)
	}
	spent := number(t, db, "SELECT coalesce(sum(cost_microcredits), 0)::bigint FROM llm_spend")
	booked := number(t, db, `SELECT (SELECT coalesce(sum(cost_microcredits), 0) FROM usage_events WHERE kind = 'llm')::bigint
		+ (SELECT coalesce(sum(cost_microcredits), 0) FROM llm_holds)::bigint`)
	if spent != booked {
		t.Errorf("llm_spend has %d, the entries say %d", spent, booked)
	}
}

func TestHoldIsSettled(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	id := richAccount(t, st, "a@example.com", 1000)

	h, err := st.OpenHold(ctx, id, hold(600), noCaps)
	if err != nil {
		t.Fatal(err)
	}
	if b := number(t, db, "SELECT balance_microcredits FROM accounts"); b != 400 {
		t.Errorf("the balance during the call is %d, want 400", b)
	}
	if _, err := st.OpenHold(ctx, id, hold(401), noCaps); !errors.Is(err, store.ErrNoCredits) {
		t.Errorf("the credits on hold were given out again: %v", err)
	}
	checkBooks(t, db)

	balance, err := st.SettleHold(ctx, id, h, 250, 77)
	if err != nil || balance != 750 {
		t.Errorf("settled to %d, %v; want 750", balance, err)
	}
	if _, err := st.SettleHold(ctx, id, h, 250, 77); !errors.Is(err, store.ErrNotFound) {
		t.Errorf("settled twice: %v", err)
	}
	checkBooks(t, db)

	rows, err := st.UsageSummary(ctx, id, time.Now().Add(-time.Hour))
	if err != nil || len(rows) != 1 || rows[0] != (store.UsageRow{Kind: "llm", Model: "standard", Unit: "tokens", Calls: 1, Quantity: 77, CostMicrocredits: 250}) {
		t.Errorf("usage is %+v, %v", rows, err)
	}

	// never more than the hold
	h, err = st.OpenHold(ctx, id, hold(100), noCaps)
	if err != nil {
		t.Fatal(err)
	}
	if balance, err := st.SettleHold(ctx, id, h, 5000, 1); err != nil || balance != 650 {
		t.Errorf("settled to %d, %v; want 650", balance, err)
	}

	// and a call that did not happen leaves nothing
	h, err = st.OpenHold(ctx, id, hold(650), noCaps)
	if err != nil {
		t.Fatal(err)
	}
	if err := st.ReleaseHold(ctx, id, h); err != nil {
		t.Fatal(err)
	}
	if events, _, balance := usage(t, db, id); events != 3 || balance != 650 {
		t.Errorf("%d events, balance %d; want 3, 650", events, balance)
	}
	checkBooks(t, db)
}

func TestParallelHoldsNeverOverdraw(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	id := richAccount(t, st, "a@example.com", 1000)

	var mu sync.Mutex
	var open []int64
	var wg sync.WaitGroup
	for range 50 {
		wg.Go(func() {
			h, err := st.OpenHold(ctx, id, hold(90), noCaps)
			if err != nil {
				if !errors.Is(err, store.ErrNoCredits) {
					t.Error(err)
				}
				return
			}
			mu.Lock()
			defer mu.Unlock()
			open = append(open, h)
		})
	}
	wg.Wait()
	if len(open) != 11 { // 11 * 90 = 990
		t.Errorf("%d holds of 90 on a balance of 1000, want 11", len(open))
	}
	checkBooks(t, db)
	for _, h := range open {
		wg.Go(func() {
			if _, err := st.SettleHold(ctx, id, h, 90, 1); err != nil {
				t.Error(err)
			}
		})
	}
	wg.Wait()
	if b := number(t, db, "SELECT balance_microcredits FROM accounts"); b != 10 {
		t.Errorf("the balance is %d, want 10", b)
	}
	checkBooks(t, db)
}

func TestCaps(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	a, b := richAccount(t, st, "a@example.com", 1<<40), richAccount(t, st, "b@example.com", 1<<40)
	caps := store.LLMCaps{AccountDay: 100, Day: 150, Month: 400}
	open := func(id, cost int64) (int64, error) { return st.OpenHold(ctx, id, hold(cost), caps) }

	h, err := open(a, 100) // up to the cap is fine
	if err != nil {
		t.Fatal(err)
	}
	if _, err := open(a, 1); !errors.Is(err, store.ErrAccountCap) {
		t.Errorf("a hold counts as spent, got %v", err)
	}
	if _, err := open(b, 51); !errors.Is(err, store.ErrDayCap) {
		t.Errorf("got %v, want ErrDayCap", err)
	}
	if _, err := st.SettleHold(ctx, a, h, 30, 1); err != nil {
		t.Fatal(err)
	}
	if _, err := open(a, 71); !errors.Is(err, store.ErrAccountCap) {
		t.Errorf("30 are booked and 71 come, got %v", err)
	}
	if h, err = open(a, 70); err != nil {
		t.Errorf("what was not used has to be free again: %v", err)
	}
	if err := st.ReleaseHold(ctx, a, h); err != nil {
		t.Fatal(err)
	}

	// the money of a deleted account is still spent
	if _, err := st.DeleteAccount(ctx, a); err != nil {
		t.Fatal(err)
	}
	if spent := number(t, db, "SELECT cost_microcredits FROM llm_spend"); spent != 30 {
		t.Errorf("%d spent, want 30", spent)
	}

	// yesterday is over for the day caps and not for the month, unless it was the last of the month
	if _, err := db.Exec(ctx, `INSERT INTO llm_spend SELECT date_trunc('month', now() AT TIME ZONE 'utc')::date + d, 320 / 40
		FROM generate_series(0, 40) d ON CONFLICT (day) DO NOTHING`); err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(ctx, `DELETE FROM llm_spend WHERE day > date_trunc('month', now() AT TIME ZONE 'utc')::date + 30`); err != nil {
		t.Fatal(err)
	}
	spentMonth := number(t, db, "SELECT sum(cost_microcredits)::bigint FROM llm_spend")
	caps.Month = spentMonth + 20
	if _, err := open(b, 21); !errors.Is(err, store.ErrMonthCap) {
		t.Errorf("got %v, want ErrMonthCap", err)
	}
	if _, err := open(b, 20); err != nil {
		t.Errorf("the cap of the month has room for 20: %v", err)
	}
	if _, err := db.Exec(ctx, "UPDATE llm_spend SET day = day - 62"); err != nil {
		t.Fatal(err)
	}
	if _, err := open(b, 20); err != nil {
		t.Errorf("a new month starts at zero: %v", err)
	}
}

func TestCallsOfYesterdayDoNotCount(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	id := richAccount(t, st, "a@example.com", 1000)
	h, err := st.OpenHold(ctx, id, hold(100), noCaps)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := st.SettleHold(ctx, id, h, 100, 1); err != nil {
		t.Fatal(err)
	}
	caps := store.LLMCaps{AccountDay: 100, Day: 1000, Month: 1000}
	if _, err := st.OpenHold(ctx, id, hold(100), caps); !errors.Is(err, store.ErrAccountCap) {
		t.Errorf("got %v, want ErrAccountCap", err)
	}
	if _, err := db.Exec(ctx, "UPDATE usage_events SET created_at = date_trunc('day', now(), 'UTC') - interval '1 second'"); err != nil {
		t.Fatal(err)
	}
	if _, err := st.OpenHold(ctx, id, hold(100), caps); err != nil {
		t.Errorf("the day is over: %v", err)
	}
}

func TestParallelAccountsStayBelowTheServerCaps(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	for i, caps := range []store.LLMCaps{{AccountDay: 1000, Day: 100, Month: 1000}, {AccountDay: 1000, Day: 1000, Month: 100}} {
		if _, err := db.Exec(ctx, "DELETE FROM llm_spend"); err != nil {
			t.Fatal(err)
		}
		var ids []int64
		for n := range 50 {
			ids = append(ids, richAccount(t, st, fmt.Sprintf("%d-%d@example.com", i, n), 1000))
		}
		var wg sync.WaitGroup
		for _, id := range ids {
			wg.Go(func() {
				_, err := st.OpenHold(ctx, id, hold(10), caps)
				if err != nil && !errors.Is(err, store.ErrDayCap) && !errors.Is(err, store.ErrMonthCap) {
					t.Error(err)
				}
			})
		}
		wg.Wait()
		if spent := number(t, db, "SELECT sum(cost_microcredits)::bigint FROM llm_spend"); spent != 100 {
			t.Errorf("caps %+v: %d on hold, want 100", caps, spent)
		}
	}
}

func TestLostHoldsAreBookedInFull(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	id := richAccount(t, st, "a@example.com", 1000)
	sent, err := st.OpenHold(ctx, id, hold(300), noCaps)
	if err != nil {
		t.Fatal(err)
	}
	if err := st.MarkHoldSent(ctx, id, sent); err != nil {
		t.Fatal(err)
	}
	// and one that broke off before the call went out
	unsent, err := st.OpenHold(ctx, id, hold(100), noCaps)
	if err != nil {
		t.Fatal(err)
	}
	if n, _, _, err := st.SettleLostHolds(ctx); n != 0 || err != nil {
		t.Fatalf("a running call was settled: %d, %v", n, err)
	}
	if _, err := db.Exec(ctx, "UPDATE llm_holds SET expires_at = now() - interval '1 second'"); err != nil {
		t.Fatal(err)
	}

	// two servers at the same time (a restart) must not book it twice
	var wg sync.WaitGroup
	for range 4 {
		wg.Go(func() {
			if _, _, _, err := st.SettleLostHolds(ctx); err != nil {
				t.Error(err)
			}
		})
	}
	wg.Wait()
	if events, cost, balance := usage(t, db, id); events != 2 || cost != -700 || balance != 700 {
		t.Errorf("%d events, cost %d, balance %d; want 2, -700, 700", events, cost, balance)
	}
	if n := number(t, db, "SELECT count(*) FROM llm_holds"); n != 0 {
		t.Errorf("%d holds are left", n)
	}
	if err := st.MarkHoldSent(ctx, id, unsent); !errors.Is(err, store.ErrNotFound) {
		t.Errorf("a call could go out on a hold that was given back: %v", err)
	}
	checkBooks(t, db)
}

func TestFreeModelsWorkWithoutCredits(t *testing.T) {
	st, _ := testdb.Open(t)
	id := newAccount(t, st, "a@example.com")
	h, err := st.OpenHold(context.Background(), id, hold(0), noCaps)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := st.SettleHold(context.Background(), id, h, 0, 50); err != nil {
		t.Error(err)
	}
}

func TestAccountIsDeletedDuringACall(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	id := richAccount(t, st, "a@example.com", 1000)
	h, err := st.OpenHold(ctx, id, hold(300), noCaps)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := st.DeleteAccount(ctx, id); err != nil {
		t.Fatal(err)
	}
	if _, err := st.SettleHold(ctx, id, h, 10, 1); !errors.Is(err, store.ErrNotFound) {
		t.Errorf("got %v, want ErrNotFound", err)
	}
	if spent := number(t, db, "SELECT cost_microcredits FROM llm_spend"); spent != 300 {
		t.Errorf("%d spent, want the whole hold", spent)
	}
}
