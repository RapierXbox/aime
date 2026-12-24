package billing

import (
	"context"
	"io"
	"log/slog"
	"math"
	"testing"
	"time"

	"github.com/rapierxbox/aime/backend/internal/encode"
	"github.com/rapierxbox/aime/backend/internal/testdb"
)

func TestCostRoundsUp(t *testing.T) {
	p := Pricing{EmbedPer1kTokens: 20_000, RerankPer1kTokens: 1}
	for _, tc := range []struct {
		kind   encode.Kind
		tokens int
		want   int64
	}{
		{encode.KindEmbed, 0, 0},
		{encode.KindEmbed, -5, 0},
		{encode.KindEmbed, 1, 20},
		{encode.KindEmbed, 1000, 20_000},
		{encode.KindRerank, 1, 1}, // never free
		{encode.KindRerank, 1000, 1},
		{encode.KindRerank, 1001, 2},
		{encode.Kind("other"), 1000, 0},
		{encode.KindEmbed, math.MaxInt32, 42_949_672_940}, // more than int32
	} {
		if got := p.Cost(tc.kind, tc.tokens); got != tc.want {
			t.Errorf("Cost(%s, %d) = %d, want %d", tc.kind, tc.tokens, got, tc.want)
		}
	}
}

func TestStorageCost(t *testing.T) {
	p := DefaultPricing
	free := p.FreeStorageMB * mb
	for _, tc := range []struct {
		name  string
		bytes int64
		d     time.Duration
		want  int64
	}{
		{"free part", free, month, 0},
		{"one byte over", free + 1, month, 1},
		{"one gb for a month", free + gb, month, 500_000},
		{"one gb for a day", free + gb, 24 * time.Hour, 16_667},
		{"no time", free + gb, 0, 0},
		{"clock went back", free + gb, -time.Hour, 0},
	} {
		if got := p.StorageCost(tc.bytes, tc.d); got != tc.want {
			t.Errorf("%s: %d, want %d", tc.name, got, tc.want)
		}
	}
	// split into hours it must not get cheaper
	if hourly := 720 * p.StorageCost(free+gb, time.Hour); hourly < 500_000 {
		t.Errorf("billed hourly a month costs %d", hourly)
	}
}

func TestBillStorageGoesOnAfterABadAccount(t *testing.T) {
	st, db := testdb.Open(t)
	ctx := context.Background()
	// both store 10 GB since yesterday; the first one cannot be charged, its balance is at the end of int8
	_, err := db.Exec(ctx, `INSERT INTO accounts (id, email, balance_microcredits, storage_billed_at) VALUES
		(1, 'bad@example.com', -9223372036854775807, now() - interval '25 hours'),
		(2, 'good@example.com', 0, now() - interval '25 hours')`)
	if err != nil {
		t.Fatal(err)
	}
	_, err = db.Exec(ctx, `INSERT INTO backups (account_id, version, storage_path, size_bytes, checksum)
		SELECT id, 1, id || '/x', 10::bigint << 30, '' FROM accounts`)
	if err != nil {
		t.Fatal(err)
	}

	rep, err := NewLedger(st, DefaultPricing, true).BillStorage(ctx, time.Now(), slog.New(slog.NewTextHandler(io.Discard, nil)))
	if err == nil {
		t.Error("the failed account is not reported")
	}
	if rep.Accounts != 1 || rep.Microcredits == 0 {
		t.Errorf("report %+v, want the good account billed", rep)
	}
	if b, _ := st.Balance(ctx, 2); b != -rep.Microcredits {
		t.Errorf("good account has %d, want %d", b, -rep.Microcredits)
	}
}
