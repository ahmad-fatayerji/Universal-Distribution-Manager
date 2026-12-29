-- The safety copy of an item: whether its installed version is to be stored in
-- full, the version that was last stored like that, and the one before it.
ALTER TABLE collections ADD COLUMN keep_copy INTEGER NOT NULL DEFAULT 0;
ALTER TABLE collections ADD COLUMN copied BLOB;
ALTER TABLE collections ADD COLUMN copied_before BLOB;
-- One that is not finished: the version, and the transaction that owns the
-- parts of it that are stored so far.
ALTER TABLE collections ADD COLUMN gathered BLOB;
ALTER TABLE collections ADD COLUMN gathered_by BLOB;
