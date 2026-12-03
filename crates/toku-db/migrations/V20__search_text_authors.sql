-- Rebuild search_text with author names for every book. V5 backfilled it without authors,
-- so libraries created before V5 (and books added by paths that skipped the refresh) could
-- not be found by author. Same expression as the backup restore (library_io.rs).
UPDATE books SET search_text = TRIM(
    COALESCE(title, '') || ' ' || COALESCE(subtitle, '') || ' ' ||
    COALESCE(description, '') || ' ' ||
    COALESCE((SELECT GROUP_CONCAT(a.name, ' ')
              FROM book_authors ba JOIN authors a ON a.id = ba.author_id
              WHERE ba.book_id = books.id), ''));
