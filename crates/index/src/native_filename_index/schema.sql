PRAGMA application_id = 1179471433;
PRAGMA user_version = 2;

CREATE TABLE snapshot (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    state TEXT NOT NULL
) STRICT;

CREATE TABLE nodes (
    id INTEGER PRIMARY KEY,
    parent INTEGER NOT NULL,
    name BLOB NOT NULL,
    folded TEXT NOT NULL,
    attributes INTEGER NOT NULL
) STRICT;

CREATE TABLE postings (
    gram INTEGER NOT NULL,
    node INTEGER NOT NULL,
    PRIMARY KEY (gram, node)
) WITHOUT ROWID, STRICT;

CREATE TABLE gram_counts (
    gram INTEGER PRIMARY KEY,
    hits INTEGER NOT NULL CHECK (hits >= 0)
) STRICT;
