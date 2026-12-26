-- +goose Up
-- credits on hold for a chat call that is still running, in the size of the most it can cost. they are taken
-- out of the balance before the call, so calls at the same time can never spend them twice.
-- an account has: balance = -(all its usage_events) - (all its holds)
CREATE TABLE llm_holds (
    id BIGSERIAL PRIMARY KEY,
    account_id BIGINT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    model TEXT NOT NULL,
    backend TEXT NOT NULL,
    cost_microcredits BIGINT NOT NULL,
    day DATE NOT NULL,              -- the row in llm_spend it is part of
    expires_at TIMESTAMPTZ NOT NULL, -- the call is over by then. a hold that is left was lost on the way
    sent BOOLEAN NOT NULL DEFAULT false -- set right before the call goes out. a lost hold without it is free
);
CREATE INDEX ON llm_holds (account_id);

-- what the whole server spent on chat calls per utc day, holds included. not summed up from usage_events:
-- those go away with their account, the money does not come back
CREATE TABLE llm_spend (
    day DATE PRIMARY KEY,
    cost_microcredits BIGINT NOT NULL
);

-- +goose Down
UPDATE accounts a SET balance_microcredits = a.balance_microcredits + h.held
FROM (SELECT account_id, sum(cost_microcredits) AS held FROM llm_holds GROUP BY account_id) h
WHERE h.account_id = a.id;
DROP TABLE llm_spend;
DROP TABLE llm_holds;
