-- The safety copy of an item: whether its installed version is kept in full,
-- and the version of which that was last completed.
ALTER TABLE collections ADD COLUMN keep_copy INTEGER NOT NULL DEFAULT 0;
ALTER TABLE collections ADD COLUMN copied BLOB;
