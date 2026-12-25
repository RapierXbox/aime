-- +goose Up
-- deleting a device cascades to its sessions, without this every delete scans the whole table
CREATE INDEX ON sessions (device_id);

-- storage is booked in mb hours, a big account that was not settled for a while leaves the int4 range
-- and could then never upload, delete or be billed again
ALTER TABLE usage_events ALTER COLUMN quantity TYPE BIGINT;

-- +goose Down
ALTER TABLE usage_events ALTER COLUMN quantity TYPE INTEGER;
DROP INDEX sessions_device_id_idx;
