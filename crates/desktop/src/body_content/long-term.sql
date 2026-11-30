            WITH hits AS (
                SELECT rowid AS src_id, rank, snippet(files_fts, 0, '', '', '...', 32) AS snip
                FROM files_fts(@query)
                ORDER BY rank
                LIMIT @limit
            )
            SELECT f.id, f.path, hits.rank, hits.snip
            FROM hits JOIN files f ON f.id = hits.src_id
            UNION ALL
            SELECT f.id, f.path, hits.rank, hits.snip
            FROM hits JOIN files f ON f.content_ref = hits.src_id
            ORDER BY 3;
