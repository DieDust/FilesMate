CREATE TABLE live_format (id INTEGER PRIMARY KEY) STRICT;

CREATE TABLE snapshot (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    state TEXT NOT NULL
) STRICT;

CREATE TABLE nodes (
    id INTEGER PRIMARY KEY,
    parent INTEGER NOT NULL,
    name BLOB NOT NULL,
    folded TEXT,
    attributes INTEGER NOT NULL,
    name_hash INTEGER NOT NULL
) STRICT;

CREATE TABLE gram_blocks (
    gram INTEGER NOT NULL,
    bucket INTEGER NOT NULL,
    ids BLOB NOT NULL,
    PRIMARY KEY (gram, bucket)
) WITHOUT ROWID, STRICT;

CREATE TABLE gram_counts (
    gram INTEGER PRIMARY KEY,
    hits INTEGER NOT NULL CHECK (hits >= 0)
) STRICT;
