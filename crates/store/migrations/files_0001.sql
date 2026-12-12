CREATE TABLE store_metadata (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    key_check BLOB NOT NULL
) STRICT;

CREATE TABLE files (
    file_id TEXT PRIMARY KEY NOT NULL,
    size INTEGER NOT NULL CHECK (size >= 0),
    wrapped_key BLOB NOT NULL,
    created_unix_ms INTEGER NOT NULL
) STRICT;
