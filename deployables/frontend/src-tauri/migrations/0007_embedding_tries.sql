-- Tries that failed for a mail that the server cannot embed with this model. The row has no vector then
-- (dim 0). It is left out after a few, since each one costs credits.
ALTER TABLE message_embeddings ADD COLUMN tries INTEGER NOT NULL DEFAULT 0;
