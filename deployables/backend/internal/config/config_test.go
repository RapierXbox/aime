package config

import (
	"strings"
	"testing"
	"time"
)

func TestDefaults(t *testing.T) {
	t.Setenv("DATABASE_URL", "postgres://x")
	c, err := Load()
	if err != nil {
		t.Fatal(err)
	}
	if !c.BillingEnforce || c.StartCredits != 0 || c.TrustProxy || c.Backend != "onnx" || c.Env != "dev" || c.InferTimeout != 30*time.Second {
		t.Errorf("unexpected defaults: %+v", c)
	}
}

func TestBadValuesStopTheStart(t *testing.T) {
	for _, tc := range []struct{ key, value string }{
		{"APP_ENV", "staging"},
		{"EMBED_POOLING", "max"},
		{"MAX_BACKUP_MB", "0"},
		{"BACKUP_MAX_VERSIONS", "-1"},
		{"BACKUP_TIMEOUT", "30"},
		{"BACKUP_CONCURRENCY", "many"},
		{"BACKUP_TOTAL_CAP_GB", "-1"},
		{"AUTH_CONCURRENCY", "0"},
		{"INFER_CONCURRENCY", "0"},
		{"INFER_TIMEOUT", "0s"},
		{"START_CREDITS", "-1"},
		{"START_CREDITS", "2.5"},
		{"START_CREDITS", "1000001"},
		{"TRUST_PROXY", "maybe"},
		{"BILLING_ENFORCE", "maybe"},
	} {
		t.Run(tc.key, func(t *testing.T) {
			t.Setenv("DATABASE_URL", "postgres://x")
			t.Setenv(tc.key, tc.value)
			if _, err := Load(); err == nil || !strings.Contains(err.Error(), tc.key) {
				t.Errorf("%s=%s: got %v", tc.key, tc.value, err)
			}
		})
	}
}

func TestProdRefusesTheStub(t *testing.T) {
	t.Setenv("DATABASE_URL", "postgres://x")
	t.Setenv("APP_ENV", "prod")
	t.Setenv("BACKEND", "stub")
	if _, err := Load(); err == nil {
		t.Error("prod started with fake vectors")
	}
}
