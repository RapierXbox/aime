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

// perMBHour costs one microcredit per mb and hour, nothing is free
type perMBHour struct{}

func (perMBHour) StorageCost(bytes int64, d time.Duration) int64 {
	return int64(float64(bytes>>20) * d.Hours())
}

var quota = store.Quota{MaxVersions: 10, FreeBytes: 1 << 40}

func newAccount(t *testing.T, st *store.Store, email string) int64 {
	t.Helper()
	id, err := st.CreateAccount(context.Background(), email, []byte("hash"), []byte("salt"), 0)
	if err != nil {
		t.Fatal(err)
	}
	return id
}

func usage(t *testing.T, db *pgxpool.Pool, account int64) (events int, cost, balance int64) {
	t.Helper()
	err := db.QueryRow(context.Background(),
		`SELECT (SELECT count(*) FROM usage_events WHERE account_id = $1),
		        (SELECT coalesce(sum(cost_microcredits), 0) FROM usage_events WHERE account_id = $1),
		        balance_microcredits FROM accounts WHERE id = $1`, account).Scan(&events, &cost, &balance)
	if err != nil {
		t.Fatal(err)
	}
	return events, cost, balance
}

func TestStartCreditsAreAnEntryOfTheirOwn(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	id, err := st.CreateAccount(ctx, "a@example.com", []byte("hash"), []byte("salt"), 1000)
	if err != nil {
		t.Fatal(err)
	}
	if events, cost, balance := usage(t, db, id); events != 1 || cost != -1000 || balance != 1000 {
		t.Errorf("%d events, cost %d, balance %d; want 1, -1000, 1000", events, cost, balance)
	}
	if _, err := st.CreateAccount(ctx, "a@example.com", []byte("hash"), []byte("salt"), 1000); !errors.Is(err, store.ErrEmailTaken) {
		t.Errorf("got %v, want ErrEmailTaken", err)
	}

	if _, err := st.Charge(ctx, id, store.UsageEvent{Kind: "embed", Unit: "tokens", Quantity: 5, CostMicrocredits: 100}); err != nil {
		t.Fatal(err)
	}
	b, err := st.CreateBackup(ctx, id, quota, perMBHour{}, store.NewBackup{StoragePath: "1/a", SizeBytes: 100 << 20})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := st.SettleStorage(ctx, id, perMBHour{}, b.CreatedAt.Add(20*time.Hour)); err != nil {
		t.Fatal(err)
	}
	_, cost, balance := usage(t, db, id)
	if balance != -cost || balance >= 0 {
		t.Errorf("the balance is %d and the events add up to %d", balance, -cost)
	}

	// they are not a usage
	rows, err := st.UsageSummary(ctx, id, time.Now().Add(-time.Hour))
	if err != nil {
		t.Fatal(err)
	}
	if len(rows) != 2 || rows[0].Kind != "embed" || rows[1].Kind != "storage" || rows[0].CostMicrocredits+rows[1].CostMicrocredits != cost+1000 {
		t.Errorf("unexpected usage: %+v", rows)
	}

	if events, _, balance := usage(t, db, newAccount(t, st, "b@example.com")); events != 0 || balance != 0 {
		t.Errorf("without start credits: %d events, balance %d", events, balance)
	}
}

func TestParallelChargesAddUp(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	id := newAccount(t, st, "a@example.com")
	if _, err := st.AddCredits(ctx, id, 1000); err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	for range 50 {
		wg.Go(func() {
			if _, err := st.Charge(ctx, id, store.UsageEvent{Kind: "embed", Unit: "tokens", CostMicrocredits: 30}); err != nil {
				t.Error(err)
			}
		})
	}
	wg.Wait()
	if events, cost, balance := usage(t, db, id); events != 50 || cost != 1500 || balance != -500 {
		t.Errorf("%d events, cost %d, balance %d; want 50, 1500, -500", events, cost, balance)
	}
}

func TestStorageTimeIsBilledOnce(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	id := newAccount(t, st, "a@example.com")
	b, err := st.CreateBackup(ctx, id, quota, perMBHour{}, store.NewBackup{StoragePath: "1/a", SizeBytes: 100 << 20})
	if err != nil {
		t.Fatal(err)
	}
	start := b.CreatedAt

	settle := func(now time.Time) {
		t.Helper()
		if _, err := st.SettleStorage(ctx, id, perMBHour{}, now); err != nil {
			t.Fatal(err)
		}
	}
	settle(start.Add(10 * time.Hour))
	settle(start.Add(4 * time.Hour)) // a billing pass that started earlier and got here late
	settle(start.Add(10 * time.Hour))
	if _, cost, balance := usage(t, db, id); cost < 995 || cost > 1000 || balance != -cost {
		t.Errorf("10 hours cost %d (balance %d), want about 1000", cost, balance)
	}

	var wg sync.WaitGroup
	for range 8 {
		wg.Go(func() { settle(start.Add(20 * time.Hour)) })
	}
	wg.Wait()
	if _, cost, _ := usage(t, db, id); cost < 1995 || cost > 2000 {
		t.Errorf("8 parallel settlements: 20 hours cost %d, want about 2000", cost)
	}
}

func TestLongUnsettledStorageCanBeBooked(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	id := newAccount(t, st, "a@example.com")
	b, err := st.CreateBackup(ctx, id, quota, perMBHour{}, store.NewBackup{StoragePath: "1/a", SizeBytes: 2 << 40})
	if err != nil {
		t.Fatal(err)
	}
	// 2 TB for 60 days are more mb hours than an int4 holds
	if _, err := st.SettleStorage(ctx, id, perMBHour{}, b.CreatedAt.Add(60*24*time.Hour)); err != nil {
		t.Fatal(err)
	}
	if events, _, _ := usage(t, db, id); events != 1 {
		t.Errorf("%d events, want 1", events)
	}
}

func TestQuotaSeesTheBalanceAfterTheSettlement(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	id := newAccount(t, st, "a@example.com")
	q := store.Quota{MaxVersions: 10, FreeBytes: 1 << 20, Enforce: true}
	if _, err := st.AddCredits(ctx, id, 5); err != nil {
		t.Fatal(err)
	}
	if _, err := st.CreateBackup(ctx, id, q, perMBHour{}, store.NewBackup{StoragePath: "1/a", SizeBytes: 100 << 20}); err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(ctx, "UPDATE accounts SET storage_billed_at = now() - interval '1 day'"); err != nil {
		t.Fatal(err)
	}
	_, err := st.CreateBackup(ctx, id, q, perMBHour{}, store.NewBackup{StoragePath: "1/b", SizeBytes: 100 << 20})
	if !errors.Is(err, store.ErrStorageQuota) {
		t.Errorf("the open storage bill eats the balance, got %v, want ErrStorageQuota", err)
	}
}

func TestParallelUploadsStayBelowTheServerCap(t *testing.T) {
	st, _ := testdb.Open(t)
	ctx := context.Background()
	q := store.Quota{MaxVersions: 10, FreeBytes: 1 << 40, TotalCapBytes: 100}
	var ids []int64
	for i := range 8 {
		ids = append(ids, newAccount(t, st, fmt.Sprintf("%d@example.com", i)))
	}
	for round := range 5 { // 5 * 8 uploads of 10 bytes, room for 10
		var wg sync.WaitGroup
		for _, id := range ids {
			wg.Go(func() {
				_, err := st.CreateBackup(ctx, id, q, perMBHour{}, store.NewBackup{StoragePath: fmt.Sprintf("%d/%d", id, round), SizeBytes: 10})
				if err != nil && !errors.Is(err, store.ErrStorageFull) {
					t.Error(err)
				}
			})
		}
		wg.Wait()
	}
	if total, err := st.TotalStored(ctx); err != nil || total != 100 {
		t.Errorf("%d bytes stored (%v), the cap is 100", total, err)
	}
}

func TestParallelUploadsStayBelowTheAccountCap(t *testing.T) {
	st, _ := testdb.Open(t)
	ctx := context.Background()
	q := store.Quota{MaxVersions: 100, FreeBytes: 1 << 40, AccountCapBytes: 100}
	id := newAccount(t, st, "a@example.com")
	var wg sync.WaitGroup
	for i := range 20 { // 10 bytes each, room for 10
		wg.Go(func() {
			_, err := st.CreateBackup(ctx, id, q, perMBHour{}, store.NewBackup{StoragePath: fmt.Sprint(i), SizeBytes: 10})
			if err != nil && !errors.Is(err, store.ErrAccountFull) {
				t.Error(err)
			}
		})
	}
	wg.Wait()
	if used, err := st.StorageUsed(ctx, id); err != nil || used != 100 {
		t.Errorf("%d bytes stored (%v), the cap is 100", used, err)
	}
}

func TestStalePasswordGetsNoEnrollmentToken(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	id := newAccount(t, st, "a@example.com")

	if err := st.CreateEnrollmentToken(ctx, id, []byte("hash"), []byte("t1"), "password", time.Minute); err != nil {
		t.Fatal(err)
	}
	if err := st.ChangePassword(ctx, id, []byte("hash"), []byte("hash2"), []byte("salt2"), []byte("session")); err != nil {
		t.Fatal(err)
	}
	// a login that checked the old password just before the change
	if err := st.CreateEnrollmentToken(ctx, id, []byte("hash"), []byte("t2"), "password", time.Minute); !errors.Is(err, store.ErrNotFound) {
		t.Errorf("got %v, want ErrNotFound", err)
	}
	// and a second change that started from the old password
	if err := st.ChangePassword(ctx, id, []byte("hash"), []byte("hash3"), []byte("salt3"), []byte("session")); !errors.Is(err, store.ErrNotFound) {
		t.Errorf("got %v, want ErrNotFound", err)
	}
	var tokens int
	if err := db.QueryRow(ctx, "SELECT count(*) FROM enrollment_tokens").Scan(&tokens); err != nil || tokens != 0 {
		t.Errorf("%d tokens are left (%v)", tokens, err)
	}
	if err := st.CreateEnrollmentToken(ctx, id, nil, []byte("t3"), "qr", time.Minute); err != nil {
		t.Errorf("without a password: %v", err)
	}
}
