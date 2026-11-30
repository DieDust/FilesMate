                CREATE TABLE IF NOT EXISTS files (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    path TEXT UNIQUE NOT NULL,
                    last_modified INTEGER NOT NULL,
                    file_size INTEGER NOT NULL,
                    indexed_at INTEGER NOT NULL,
                    failed_at INTEGER,
                    content_hash TEXT,
                    content_ref INTEGER,
                    missing_count INTEGER NOT NULL DEFAULT 0
                );

                CREATE INDEX IF NOT EXISTS idx_files_path ON files(path);

                CREATE VIRTUAL TABLE IF NOT EXISTS files_fts USING fts5(
                    content,
                    tokenize = 'trigram'
                );

                CREATE TABLE IF NOT EXISTS index_state (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    initial_index_completed INTEGER NOT NULL
                );
                INSERT OR IGNORE INTO index_state VALUES (1, EXISTS(SELECT 1 FROM files));
