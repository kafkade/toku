-- Link progress entries logged without a session (before the apps linked them) to the book's
-- reading session whose dates contain the entry; the most recently created session wins.
-- Entries outside every session stay unlinked. Reading tracking (#269) only counts linked
-- progress for the current reading.
UPDATE reading_progress
SET session_id = (
    SELECT s.id FROM reading_sessions s
    WHERE s.book_id = reading_progress.book_id
      AND s.started_at <= reading_progress.logged_at
      AND (s.finished_at IS NULL OR reading_progress.logged_at <= s.finished_at)
    ORDER BY s.created_at DESC, s.id DESC
    LIMIT 1
)
WHERE session_id IS NULL;
