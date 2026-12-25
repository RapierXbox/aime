-- +goose Up
-- what a provider tells our users apart by, so that it can block one of them and not our whole key. it gets
-- only the reference, which is random and says nothing about the account.
-- a row is there before its profile is: whoever puts it in creates the profile, and only once
CREATE TABLE llm_profiles (
    id BIGSERIAL PRIMARY KEY,
    account_id BIGINT REFERENCES accounts(id) ON DELETE SET NULL, -- null = deleted, the profile has to go too
    backend TEXT NOT NULL,
    reference UUID NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    profile_id TEXT, -- null = being created, or the answer got lost
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (account_id, backend)
);

-- +goose Down
-- the profiles stay at the provider, nobody knows their ids after this
DROP TABLE llm_profiles;
