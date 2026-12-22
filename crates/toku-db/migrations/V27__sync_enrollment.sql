-- Sync enrollment (#273, specs/002-sync-key-enrollment/data-model.md "Enrollment state"):
-- one row per library database; no row means sync has never been turned on. Holds no key.
-- Not part of the canonical backup or the exports.
CREATE TABLE sync_enrollment (
    id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    state TEXT NOT NULL CHECK (state IN (
        'off', 'checking', 'creating', 'awaiting_kit_confirmation', 'enrolled',
        'awaiting_key', 'join_refused', 'paused'
    )),
    library_id TEXT,
    account_id TEXT,
    environment TEXT CHECK (environment IN ('development', 'production')),
    check_value TEXT,
    attempt_id TEXT,
    kit_confirmed_at TEXT,
    pause_reason TEXT CHECK (pause_reason IN (
        'account_unavailable', 'account_changed', 'library_missing'
    )),
    observed_account_id TEXT,
    updated_at TEXT NOT NULL
);
