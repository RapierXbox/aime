CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- One vector per mail for the semantic search. Rows with a vector all belong to the same model,
-- vectors of different models cannot be compared.
CREATE TABLE message_embeddings (
    account_id INTEGER NOT NULL,
    provider_msg_id TEXT NOT NULL,
    model TEXT NOT NULL,
    dim INTEGER NOT NULL, -- 0 for a mail without any text
    vector BLOB NOT NULL, -- dim little endian f32, length 1
    PRIMARY KEY (account_id, provider_msg_id),
    FOREIGN KEY (account_id, provider_msg_id) REFERENCES messages(account_id, provider_msg_id) ON DELETE CASCADE
);

-- a vector does not outlive the text it was made from, whoever changes that
CREATE TRIGGER message_subject_changed AFTER UPDATE OF subject, from_addr ON messages
WHEN old.subject IS NOT new.subject OR old.from_addr IS NOT new.from_addr
BEGIN
    DELETE FROM message_embeddings
    WHERE account_id = new.account_id AND provider_msg_id = new.provider_msg_id;
END;
CREATE TRIGGER message_body_changed AFTER UPDATE OF body ON message_contents
WHEN old.body IS NOT new.body
BEGIN
    DELETE FROM message_embeddings
    WHERE account_id = new.account_id AND provider_msg_id = new.provider_msg_id;
END;
CREATE TRIGGER message_body_added AFTER INSERT ON message_contents
BEGIN
    DELETE FROM message_embeddings
    WHERE account_id = new.account_id AND provider_msg_id = new.provider_msg_id;
END;
