package main

import (
	"bytes"
	"context"
	"database/sql"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/pressly/goose/v3"

	"github.com/rapierxbox/aime/backend/internal/blobs"
	"github.com/rapierxbox/aime/backend/internal/metrics"
	"github.com/rapierxbox/aime/backend/internal/store"
	"github.com/rapierxbox/aime/backend/internal/testdb"
)

// a database from before the last migration keeps its data
func TestMigrateExistingData(t *testing.T) {
	ctx := context.Background()
	url := testdb.Create(t)
	testdb.Migrate(t, url, 1)
	db, err := pgx.Connect(ctx, url)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = db.Close(ctx) }()
	if _, err := db.Exec(ctx, `
		INSERT INTO accounts (id, email, balance_microcredits) VALUES (1, 'a@example.com', 500), (2, 'b@example.com', 0);
		INSERT INTO usage_events (account_id, kind, model, backend, input_tokens, cost_microcredits) VALUES (1, 'embed', 'm', 'b', 42, 840);
		INSERT INTO backups (account_id, version, storage_path, size_bytes, checksum, meta) VALUES (1, 7, '1/a', 10, 'c', '{"a": 1}');`); err != nil {
		t.Fatal(err)
	}

	if err := migrate(url); err != nil {
		t.Fatal(err)
	}
	var quantity int64
	var seq int
	var unit, kind string
	err = db.QueryRow(ctx, `SELECT u.quantity, u.unit, a.backup_version_seq, b.kind
		FROM accounts a JOIN usage_events u ON u.account_id = a.id JOIN backups b ON b.account_id = a.id`).Scan(&quantity, &unit, &seq, &kind)
	if err != nil {
		t.Fatal(err)
	}
	if quantity != 42 || unit != "tokens" || seq != 7 || kind != "full" {
		t.Errorf("got quantity %d %s, version counter %d, kind %s", quantity, unit, seq, kind)
	}
	var handles int
	if err := db.QueryRow(ctx, "SELECT count(DISTINCT passkey_user_id) FROM accounts").Scan(&handles); err != nil || handles != 2 {
		t.Errorf("2 accounts have %d different passkey user ids, %v", handles, err)
	}
	if err := migrate(url); err != nil { // every start runs it
		t.Errorf("second run: %v", err)
	}
}

// without the table nobody could give credits on hold back any more
func TestGoingBackReleasesTheHolds(t *testing.T) {
	ctx := context.Background()
	url := testdb.Create(t)
	if err := migrate(url); err != nil {
		t.Fatal(err)
	}
	db, err := sql.Open("pgx", url)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = db.Close() }()
	if _, err := db.ExecContext(ctx, `
		INSERT INTO accounts (id, email, balance_microcredits) VALUES (1, 'a@example.com', 300), (2, 'b@example.com', 5);
		INSERT INTO llm_holds (account_id, model, backend, cost_microcredits, day, expires_at)
		VALUES (1, 'm', 'b', 200, now(), now()), (1, 'm', 'b', 100, now(), now());`); err != nil {
		t.Fatal(err)
	}
	if err := goose.DownTo(db, "migrations", 5); err != nil {
		t.Fatal(err)
	}
	var one, two int64
	err = db.QueryRowContext(ctx, `SELECT (SELECT balance_microcredits FROM accounts WHERE id = 1), (SELECT balance_microcredits FROM accounts WHERE id = 2)`).Scan(&one, &two)
	if err != nil || one != 600 || two != 5 {
		t.Errorf("the balances are %d and %d (%v), want 600 and 5", one, two, err)
	}
	if err := migrate(url); err != nil {
		t.Errorf("and up again: %v", err)
	}
}

func TestSweepNeedsADatabaseThatKnowsBackups(t *testing.T) {
	st, _ := testdb.Open(t)
	ctx := context.Background()
	root := t.TempDir()
	dir, err := blobs.Open(root)
	if err != nil {
		t.Fatal(err)
	}
	put := func(name string) string {
		rel, _, _, err := dir.Write(1, strings.NewReader(name))
		if err != nil {
			t.Fatal(err)
		}
		old := time.Now().Add(-2 * time.Hour)
		if err := os.Chtimes(filepath.Join(root, rel), old, old); err != nil {
			t.Fatal(err)
		}
		return rel
	}
	exists := func(rel string) bool {
		_, err := os.Stat(filepath.Join(root, rel))
		return err == nil
	}
	var logs bytes.Buffer
	sweep := func() {
		sweepBackups(ctx, st, dir, time.Hour, metrics.New(), slog.New(slog.NewTextHandler(&logs, nil)))
	}

	// the volume with the backups on a new database, for example before the dump is restored
	backup, orphan := put("backup"), put("orphan")
	sweep()
	if !exists(backup) || !exists(orphan) {
		t.Fatal("an empty database made the sweep delete the backups")
	}
	if !strings.Contains(logs.String(), "sweep skipped") {
		t.Errorf("no word about it in the log: %s", logs.String())
	}

	id, err := st.CreateAccount(ctx, "a@example.com", []byte("h"), []byte("s"), 0)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := st.CreateBackup(ctx, id, store.Quota{MaxVersions: 1}, freeStorage{}, store.NewBackup{StoragePath: backup, SizeBytes: 6}); err != nil {
		t.Fatal(err)
	}
	sweep()
	if !exists(backup) || exists(orphan) {
		t.Errorf("backup exists: %v, orphan exists: %v", exists(backup), exists(orphan))
	}
}

type freeStorage struct{}

func (freeStorage) StorageCost(int64, time.Duration) int64 { return 0 }
