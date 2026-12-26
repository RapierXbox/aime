-- the mail list reads a mailbox newest first. without this every page sorts all mails of the folder
CREATE INDEX idx_messages_list ON messages (account_id, internal_date DESC, provider_msg_id DESC);
-- and this one finds the label of a mail. the lookups for one mailbox stay close together, else a
-- page that has to walk the whole list, as for an empty mailbox, jumps all over the table
CREATE INDEX idx_message_has_label_label ON message_has_label (account_id, label_id, provider_msg_id);
