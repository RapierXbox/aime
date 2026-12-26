-- +goose Up
-- the user handle a passkey carries. random and not the account id: it is stored on the authenticator,
-- and after a database reset it must not replace the passkey of whoever had that id before
ALTER TABLE accounts ADD COLUMN passkey_user_id BYTEA NOT NULL DEFAULT uuid_send(gen_random_uuid());

CREATE TABLE passkeys (
    id BIGSERIAL PRIMARY KEY,
    account_id BIGINT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    credential_id BYTEA NOT NULL UNIQUE,
    public_key BYTEA NOT NULL, -- cose, carries its algorithm
    transports TEXT[] NOT NULL,
    sign_count BIGINT NOT NULL,
    backup_eligible BOOLEAN NOT NULL, -- synced between devices, those do not count
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used TIMESTAMPTZ
);

-- one trip from the app through the browser and back:
-- begin (the app) -> options -> finish (the browser page) -> redeem (the app)
CREATE TABLE passkey_flows (
    id BIGSERIAL PRIMARY KEY,
    account_id BIGINT REFERENCES accounts(id) ON DELETE CASCADE, -- gets a new passkey, null for a login
    ticket_hash BYTEA NOT NULL UNIQUE, -- what the page holds
    code_challenge BYTEA NOT NULL,     -- sha256 of what only the app holds
    redirect_port INTEGER NOT NULL,
    state TEXT NOT NULL,
    session JSONB,                     -- the open webauthn challenge
    answered BOOLEAN NOT NULL DEFAULT false,
    code_hash BYTEA UNIQUE,            -- set once the answer was right
    passkey_id BIGINT REFERENCES passkeys(id) ON DELETE CASCADE, -- login: the one that was used
    credential JSONB,                  -- new passkey: waits here until the app redeems the code
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX ON passkeys (account_id);
CREATE INDEX ON passkey_flows (account_id);
CREATE INDEX ON passkey_flows (passkey_id);

-- +goose Down
DROP TABLE passkey_flows;
DROP TABLE passkeys;
ALTER TABLE accounts DROP COLUMN passkey_user_id;
