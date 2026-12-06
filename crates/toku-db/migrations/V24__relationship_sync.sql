-- Relationship sync (#286): the last write to each link of an entity (a book's author, a
-- book's identifier, a shelf, a book's shelf membership), kept whether or not the link is
-- currently shown, so every device derives the same rows whatever order the ops arrived in.
CREATE TABLE sync_links (
    kind TEXT NOT NULL,
    parent_id TEXT NOT NULL,
    link_key TEXT NOT NULL,
    version TEXT NOT NULL,
    device_id TEXT NOT NULL,
    present INTEGER NOT NULL CHECK (present IN (0, 1)),
    value TEXT,
    PRIMARY KEY (kind, parent_id, link_key)
);

CREATE INDEX idx_sync_links_key ON sync_links(kind, link_key);

-- The op log accepts the relationship entity types. SQLite can't change a CHECK in place, so
-- the table is rebuilt with the same columns and indexes.
CREATE TABLE sync_ops_new (
    op_id TEXT PRIMARY KEY NOT NULL,
    device_id TEXT NOT NULL,
    hlc TEXT NOT NULL,
    entity_type TEXT NOT NULL CHECK (entity_type IN ('book', 'session', 'progress', 'tag',
        'note', 'review', 'setting', 'device', 'book_author', 'book_identifier', 'shelf',
        'shelf_book')),
    entity_id TEXT NOT NULL,
    op_type TEXT NOT NULL CHECK (op_type IN ('create', 'update', 'delete')),
    fields_json TEXT,
    checksum TEXT NOT NULL,
    pushed_at TEXT,
    created_at TEXT NOT NULL,
    applied_at TEXT,
    waiting_for TEXT
);
INSERT INTO sync_ops_new (op_id, device_id, hlc, entity_type, entity_id, op_type, fields_json,
    checksum, pushed_at, created_at, applied_at, waiting_for)
SELECT op_id, device_id, hlc, entity_type, entity_id, op_type, fields_json, checksum,
    pushed_at, created_at, applied_at, waiting_for
FROM sync_ops;
DROP TABLE sync_ops;
ALTER TABLE sync_ops_new RENAME TO sync_ops;
CREATE INDEX idx_sync_ops_pushed ON sync_ops(pushed_at);
CREATE INDEX idx_sync_ops_entity ON sync_ops(entity_type, entity_id);
CREATE INDEX idx_sync_ops_hlc ON sync_ops(hlc);
CREATE INDEX idx_sync_ops_waiting ON sync_ops(waiting_for) WHERE waiting_for IS NOT NULL;
