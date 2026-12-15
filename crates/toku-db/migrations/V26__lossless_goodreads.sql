-- Lossless Goodreads import (#293, specs/001-lossless-goodreads-import, ADR-018).
--
-- Like V13 and V14, this migration can't be re-run (ADD COLUMN and a table rebuild); refinery
-- applies each migration exactly once, which is how migrations here are idempotent.

-- Edition metadata imported from Goodreads, with provenance like other book fields.
ALTER TABLE books ADD COLUMN publisher TEXT;
ALTER TABLE books ADD COLUMN read_count INTEGER CHECK (read_count IS NULL OR read_count >= 1);

-- A reading session's start may be unknown (an imported finish date with no start). SQLite
-- can't drop NOT NULL in place, so the table is rebuilt with the same columns and index.
--
-- Foreign keys are on while migrations run, so dropping the old table would set every
-- reading_progress.session_id to NULL (ON DELETE SET NULL). The links are saved first and
-- restored after the rebuild.
CREATE TEMP TABLE v26_progress_links AS
    SELECT id, session_id FROM reading_progress WHERE session_id IS NOT NULL;

CREATE TABLE reading_sessions_new (
    id TEXT PRIMARY KEY NOT NULL,
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    started_at TEXT,
    finished_at TEXT,
    start_page INTEGER,
    end_page INTEGER,
    rating INTEGER CHECK (rating IS NULL OR (rating >= 0 AND rating <= 10)),
    notes TEXT,
    created_at TEXT NOT NULL
);
INSERT INTO reading_sessions_new (id, book_id, started_at, finished_at, start_page, end_page,
    rating, notes, created_at)
SELECT id, book_id, started_at, finished_at, start_page, end_page, rating, notes, created_at
FROM reading_sessions;
DROP TABLE reading_sessions;
ALTER TABLE reading_sessions_new RENAME TO reading_sessions;
CREATE INDEX idx_reading_sessions_book ON reading_sessions(book_id);

UPDATE reading_progress
SET session_id = (SELECT l.session_id FROM v26_progress_links l WHERE l.id = reading_progress.id)
WHERE id IN (SELECT id FROM v26_progress_links);
DROP TABLE v26_progress_links;
