-- Device-local cover cache index (#267, R-06). Which key a book's cover was fetched by, and
-- whether it is cached, missing, or to be retried. Never synced, snapshotted, or backed up:
-- another device fetches covers by the book's own identifiers.
CREATE TABLE IF NOT EXISTS covers (
    book_id       TEXT PRIMARY KEY NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    -- Open Library cover ID from the edition the book was added from.
    cover_id_hint INTEGER,
    -- Key last fetched: id:<n> | olid:OL<n>M | isbn:<isbn>.
    source        TEXT,
    state         TEXT NOT NULL DEFAULT 'pending'
                  CHECK (state IN ('pending', 'cached', 'none', 'failed')),
    hash          TEXT,
    file_name     TEXT,
    -- JSON array of keys Open Library has no cover for.
    missed        TEXT NOT NULL DEFAULT '[]',
    checked_at    TEXT,
    retry_at      TEXT
);
