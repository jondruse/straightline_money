-- Where a record came from: csv, ofx, or a provider's name. The same transaction can arrive
-- from two sources with different IDs, and this is how the importer can tell.
ALTER TABLE imported_records ADD COLUMN source TEXT NOT NULL DEFAULT 'provider';

-- Files that are waiting for someone to check them. They are deleted once imported or
-- cancelled, and after a day otherwise.
CREATE TABLE uploads (
    id         INTEGER PRIMARY KEY,
    file_name  TEXT    NOT NULL,
    content    BLOB    NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
