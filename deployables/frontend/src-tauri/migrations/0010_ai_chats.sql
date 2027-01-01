-- A place models are served from. The key is in the keyring, never here.
CREATE TABLE ai_providers (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    base_url TEXT,
    created_at INTEGER NOT NULL
);

CREATE TABLE chats (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('ReadOnly', 'Ask', 'Auto')),
    status TEXT NOT NULL DEFAULT 'Idle' CHECK (status IN ('Idle', 'Working', 'NeedsApproval')),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX chats_recent ON chats(updated_at DESC);

-- One row per message of the user and per step of the model, `data` is an ai::chat::ChatMessage
CREATE TABLE chat_messages (
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    data TEXT NOT NULL,
    PRIMARY KEY (chat_id, seq)
);

-- The model only knows a mail as "m<n>". A chat outlives its mails, so messages are not referenced.
CREATE TABLE chat_mails (
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    n INTEGER NOT NULL,
    account_id INTEGER NOT NULL REFERENCES email_accounts(id) ON DELETE CASCADE,
    provider_msg_id TEXT NOT NULL,
    subject TEXT,
    from_addr TEXT,
    internal_date INTEGER,
    used INTEGER NOT NULL DEFAULT 0, -- mentioned or read, not only seen in a list
    PRIMARY KEY (chat_id, n),
    UNIQUE (chat_id, account_id, provider_msg_id)
);

-- "d<n>" for the model
CREATE TABLE chat_drafts (
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    n INTEGER NOT NULL,
    draft_id TEXT NOT NULL REFERENCES drafts(id) ON DELETE CASCADE,
    written TEXT NOT NULL, -- the fields as the model left them, other fields were changed by the user
    PRIMARY KEY (chat_id, n),
    UNIQUE (chat_id, draft_id)
);
