-- the mail list reads a mailbox newest first. without this every page sorts all mails of the folder
CREATE INDEX idx_messages_list ON messages (account_id, internal_date DESC, provider_msg_id DESC);
