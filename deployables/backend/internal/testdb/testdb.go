// Package testdb gives a test its own postgres database, migrated and dropped again afterwards.
//
//	docker compose ... up -d db   (task db:up)
//	TEST_DATABASE_URL=postgres://aime:changeme@localhost:5432/aime?sslmode=disable go test ./...
//
// the user in the url must be allowed to create databases; the database in it is not touched
package testdb

import (
	"context"
	"crypto/rand"
	"database/sql"
	"net/url"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
	_ "github.com/jackc/pgx/v5/stdlib"
	"github.com/pressly/goose/v3"

	"github.com/rapierxbox/aime/backend/internal/store"
)

const envURL = "TEST_DATABASE_URL"

// Create makes an empty database and returns its url. without TEST_DATABASE_URL the test is skipped,
// except in ci, where a missing database must not look like a pass
func Create(t testing.TB) string {
	t.Helper()
	admin := os.Getenv(envURL)
	if admin == "" {
		if os.Getenv("CI") != "" {
			t.Fatal(envURL + " not set")
		}
		t.Skip(envURL + " not set, skipping tests that need postgres")
	}
	u, err := url.Parse(admin)
	if err != nil {
		t.Fatalf("%s is not a url: %v", envURL, err)
	}
	name := "aime_test_" + strings.ToLower(rand.Text()[:12])
	exec(t, admin, "CREATE DATABASE "+name)
	t.Cleanup(func() { exec(t, admin, "DROP DATABASE "+name+" WITH (FORCE)") })
	u.Path = "/" + name
	return u.String()
}

func exec(t testing.TB, dbURL, query string) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	conn, err := pgx.Connect(ctx, dbURL)
	if err != nil {
		t.Fatalf("connecting to %s: %v", envURL, err)
	}
	defer func() { _ = conn.Close(ctx) }()
	if _, err := conn.Exec(ctx, query); err != nil {
		t.Fatal(err)
	}
}

// Migrate runs the server migrations up to version, 0 means all of them
func Migrate(t testing.TB, dbURL string, version int64) {
	t.Helper()
	db, err := sql.Open("pgx", dbURL)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = db.Close() }()
	_, self, _, _ := runtime.Caller(0)
	dir := filepath.Join(filepath.Dir(self), "..", "..", "cmd", "server", "migrations")
	p, err := goose.NewProvider(goose.DialectPostgres, db, os.DirFS(dir))
	if err != nil {
		t.Fatal(err)
	}
	if version == 0 {
		_, err = p.Up(context.Background())
	} else {
		_, err = p.UpTo(context.Background(), version)
	}
	if err != nil {
		t.Fatal(err)
	}
}

// Open returns a store on a fresh migrated database plus a pool for looking behind it
func Open(t testing.TB) (*store.Store, *pgxpool.Pool) {
	t.Helper()
	dbURL := Create(t)
	Migrate(t, dbURL, 0)
	st, err := store.Open(context.Background(), dbURL)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(st.Close)
	pool, err := pgxpool.New(context.Background(), dbURL)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(pool.Close)
	return st, pool
}
