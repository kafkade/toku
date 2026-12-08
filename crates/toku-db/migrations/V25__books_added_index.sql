-- Catalogue numbers (a book's place in the order books were added) and the Date Added sort
-- read live books in (created_at, id) order; this index serves both without sorting (#279).
CREATE INDEX IF NOT EXISTS idx_books_added ON books(created_at, id) WHERE deleted_at IS NULL;
