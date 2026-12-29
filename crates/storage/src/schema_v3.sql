-- What the add-ons of the active profile gave, where it is not what is recorded
-- as applied, because a program has changed files of theirs.
ALTER TABLE installations ADD COLUMN given_build BLOB;
