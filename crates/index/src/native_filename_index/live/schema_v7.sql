CREATE TABLE IF NOT EXISTS live_format (id INTEGER PRIMARY KEY) STRICT;

CREATE TABLE IF NOT EXISTS snapshot (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    state TEXT NOT NULL
) STRICT;

CREATE TABLE packed_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    dir_blocks_end INTEGER NOT NULL,
    max_packed_id INTEGER NOT NULL,
    total_blocks INTEGER NOT NULL
) STRICT;

CREATE TABLE node_blocks (
    block_id INTEGER PRIMARY KEY,
    is_file INTEGER NOT NULL,
    first_id INTEGER NOT NULL,
    last_id INTEGER NOT NULL,
    first_parent INTEGER NOT NULL,
    last_parent INTEGER NOT NULL,
    data BLOB NOT NULL
) STRICT;

CREATE INDEX node_blocks_parent ON node_blocks (is_file, first_parent, block_id);
CREATE INDEX node_blocks_id ON node_blocks (first_id);

CREATE TABLE block_grams (
    gram INTEGER PRIMARY KEY,
    count INTEGER NOT NULL CHECK (count > 0),
    blocks BLOB NOT NULL
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS block_bloom (
    block_id INTEGER PRIMARY KEY,
    bloom BLOB NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS dir_frn_blocks (
    first_frn INTEGER PRIMARY KEY,
    data BLOB NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS live_dir_frns (
    frn INTEGER PRIMARY KEY,
    node_id INTEGER NOT NULL
) STRICT;

CREATE TABLE live_nodes (
    id INTEGER PRIMARY KEY,
    parent INTEGER NOT NULL,
    name BLOB NOT NULL,
    folded TEXT,
    attributes INTEGER NOT NULL,
    name_hash INTEGER NOT NULL
) STRICT;

CREATE INDEX live_nodes_children ON live_nodes (parent, name_hash);

CREATE TABLE live_tombstones (
    id INTEGER PRIMARY KEY
) STRICT;
