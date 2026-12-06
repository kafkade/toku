-- Order-independent merge (#284): exactly-once apply, deferral, tombstones, field revisions,
-- and a durable clock watermark.

-- Remote ops are applied exactly once: `applied_at` marks a processed op (applied, skipped, or
-- dropped); `waiting_for` ("<type>:<id>") marks an op kept until that entity exists. Ops already
-- in the log were processed by the earlier engine (a library synced with the legacy relay is
-- reseeded when it enrolls in sync again).
ALTER TABLE sync_ops ADD COLUMN applied_at TEXT;
ALTER TABLE sync_ops ADD COLUMN waiting_for TEXT;
UPDATE sync_ops SET applied_at = created_at;
CREATE INDEX idx_sync_ops_waiting ON sync_ops(waiting_for) WHERE waiting_for IS NOT NULL;

-- A deleted entity, so a create or update that arrives later can't bring it back. `version` is
-- "<hlc> <op_id>" of the winning delete.
CREATE TABLE sync_tombstones (
    entity_type TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    version TEXT NOT NULL,
    device_id TEXT NOT NULL,
    PRIMARY KEY (entity_type, entity_id)
);

-- Every synced write to a book field (one row per op), and the revisions each write was based
-- on. The winner is the greatest (hlc, op_id); revisions no other revision is based on are the
-- concurrent heads offered for review.
CREATE TABLE sync_field_revisions (
    entity_type TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    field_name TEXT NOT NULL,
    op_id TEXT NOT NULL,
    hlc TEXT NOT NULL,
    device_id TEXT NOT NULL,
    value TEXT,
    PRIMARY KEY (entity_type, entity_id, field_name, op_id)
);

CREATE TABLE sync_field_bases (
    entity_type TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    field_name TEXT NOT NULL,
    op_id TEXT NOT NULL,
    base_op_id TEXT NOT NULL,
    PRIMARY KEY (entity_type, entity_id, field_name, op_id, base_op_id)
);
CREATE INDEX idx_sync_field_bases_base
    ON sync_field_bases(entity_type, entity_id, field_name, base_op_id);

-- The greatest HLC this library has seen; local ops are stamped after it. Filled on first use.
CREATE TABLE sync_clock (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    watermark TEXT NOT NULL
);

-- Book-field conflicts name both revisions by op, so two revisions with equal HLCs stay
-- distinct: the losing one (the row's key) and the current one (a row whose current value
-- changes is replaced).
ALTER TABLE sync_conflicts ADD COLUMN loser_op_id TEXT;
ALTER TABLE sync_conflicts ADD COLUMN winner_op_id TEXT;
DROP INDEX idx_sync_conflicts_dedup;
CREATE UNIQUE INDEX idx_sync_conflicts_dedup
    ON sync_conflicts(entity_type, entity_id, field_name, remote_hlc, COALESCE(loser_op_id, ''));
