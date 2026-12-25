-- Tries that failed for a mail that the server cannot embed with this model. The row has no vector then
-- (dim 0). It is left out after a few, since each one costs credits. retry_at is when the next one may
-- happen, in unix seconds, so that one bad hour of the server does not use them all up.
ALTER TABLE message_embeddings ADD COLUMN tries INTEGER NOT NULL DEFAULT 0;
ALTER TABLE message_embeddings ADD COLUMN retry_at INTEGER NOT NULL DEFAULT 0;
