-- Yalnız satır kimlikleri açıktır; sorgulanan alanlar da şifreli yükte kalır.
CREATE TABLE store_metadata (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    key_check BLOB NOT NULL
) STRICT;

CREATE TABLE server_identity (
    id TEXT PRIMARY KEY NOT NULL CHECK (id = 'identity'),
    payload BLOB NOT NULL
) STRICT;

CREATE TABLE devices (
    id TEXT PRIMARY KEY NOT NULL CHECK (length(id) = 32),
    payload BLOB NOT NULL
) STRICT;

CREATE TABLE uploads (
    id TEXT PRIMARY KEY NOT NULL CHECK (length(id) = 32),
    payload BLOB NOT NULL
) STRICT;
