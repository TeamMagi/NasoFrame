CREATE TABLE store_metadata (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    key_check BLOB NOT NULL
) STRICT;

CREATE TABLE jobs (
    sequence INTEGER PRIMARY KEY,
    job_id TEXT NOT NULL UNIQUE,
    state INTEGER NOT NULL CHECK (state BETWEEN 0 AND 4),
    request BLOB NOT NULL,
    status BLOB NOT NULL,
    glb BLOB,
    CHECK ((state = 2) = (glb IS NOT NULL))
) STRICT;

CREATE INDEX jobs_active_order ON jobs (state, sequence) WHERE state = 0 OR state = 1;
