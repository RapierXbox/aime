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
	if !c.BillingEnforce || c.StartCredits != 0 || c.TrustProxy || c.Passkeys != nil || c.LLM != nil || c.Backend != "onnx" || c.Env != "dev" || c.InferTimeout != 30*time.Second || c.BackupAccountGB != 5 || c.SignupsPerDay != 0 {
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
		{"BACKUP_ACCOUNT_CAP_GB", "-1"},
		{"BACKUP_TOTAL_CAP_GB", "-1"},
		{"BACKUP_ACCOUNT_CAP_GB", "8589934592"},
		{"BACKUP_TOTAL_CAP_GB", "8589934592"},
		{"AUTH_CONCURRENCY", "0"},
		{"INFER_CONCURRENCY", "0"},
		{"INFER_TIMEOUT", "0s"},
		{"START_CREDITS", "-1"},
		{"START_CREDITS", "2.5"},
		{"START_CREDITS", "1000001"},
		{"SIGNUPS_PER_DAY", "-1"},
		{"TRUST_PROXY", "maybe"},
		{"BILLING_ENFORCE", "maybe"},
		{"LLM_ACCOUNT_DAY_CREDITS", "0"},
		{"LLM_DAY_CREDITS", "0"},
		{"LLM_MONTH_CREDITS", "unlimited"},
		{"LLM_CONCURRENCY", "0"},
		{"LLM_ACCOUNT_CONCURRENCY", "0"},
		{"LLM_ACCOUNT_PER_MINUTE", "0"},
		{"LLM_MAX_BODY_KB", "9000"},
		{"LLM_TIMEOUT", "10"},
		{"LLM_TIMEOUT", "2h"},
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

func TestPasskeyConfig(t *testing.T) {
	for _, tc := range []struct {
		env, rpID, origins string
		problem            string // empty if it is fine
	}{
		{"prod", "", "", ""},
		{"prod", "example.com", "https://aime.example.com, https://example.com:8443", ""},
		{"dev", "localhost", "http://localhost:8080", ""},
		{"prod", "localhost", "http://localhost:8080", "PASSKEY_RP_ID"},
		{"dev", "aime.example.com", "", "set both"},
		{"dev", "", "https://aime.example.com", "set both"},
		{"dev", "https://aime.example.com", "https://aime.example.com", "PASSKEY_RP_ID"},
		{"dev", "aime.example.com:443", "https://aime.example.com", "PASSKEY_RP_ID"},
		{"dev", "AIME.example.com", "https://aime.example.com", "PASSKEY_RP_ID"},
		{"dev", "10.0.0.1", "https://10.0.0.1", "PASSKEY_RP_ID"},
		{"dev", "com", "https://aime.example.com", "PASSKEY_RP_ID"},
		{"dev", "aime.example.com", "http://aime.example.com", "needs https"},
		{"dev", "aime.example.com", "https://aime.example.com/", "PASSKEY_ORIGINS"},
		{"dev", "aime.example.com", "aime.example.com", "PASSKEY_ORIGINS"},
		{"dev", "aime.example.com", "https://aime.example.com,", "PASSKEY_ORIGINS"},
		{"dev", "aime.example.com", "https://evil-aime.example.com", "not on the domain"},
		{"dev", "aime.example.com", "https://example.com", "not on the domain"},
	} {
		t.Run(tc.env+" "+tc.rpID+" "+tc.origins, func(t *testing.T) {
			t.Setenv("DATABASE_URL", "postgres://x")
			t.Setenv("APP_ENV", tc.env)
			t.Setenv("PASSKEY_RP_ID", tc.rpID)
			t.Setenv("PASSKEY_ORIGINS", tc.origins)
			c, err := Load()
			switch {
			case tc.problem != "":
				if err == nil || !strings.Contains(err.Error(), tc.problem) {
					t.Errorf("got %v, want something about %s", err, tc.problem)
				}
			case err != nil:
				t.Error(err)
			case (c.Passkeys != nil) != (tc.rpID != ""):
				t.Errorf("passkeys are %v", c.Passkeys)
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
