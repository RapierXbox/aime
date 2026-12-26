-- Mails that an older version stored with encoded names or without a body. A full sync does not fetch
-- them again, so they are queued once, here. A row goes when its mail was fetched, mails that only
-- have attachments too, so nothing is fetched over and over.
CREATE TABLE message_refetch (
    account_id INTEGER NOT NULL,
    provider_msg_id TEXT NOT NULL,
    tries INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, provider_msg_id),
    FOREIGN KEY (account_id, provider_msg_id) REFERENCES messages(account_id, provider_msg_id) ON DELETE CASCADE
);

INSERT INTO message_refetch (account_id, provider_msg_id)
SELECT account_id, provider_msg_id FROM messages AS m
WHERE internal_date IS NOT NULL AND (
    instr(from_addr, '=?') > 0
    OR instr(to_addrs, '=?') > 0
    OR instr(cc_addrs, '=?') > 0
    OR NOT EXISTS (
        SELECT 1 FROM message_contents AS c
        WHERE c.account_id = m.account_id AND c.provider_msg_id = m.provider_msg_id
    )
);
