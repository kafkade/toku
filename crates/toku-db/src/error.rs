#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("migration error: {0}")]
    Migration(#[from] kafkade_store::StoreError),

    /// A file with an earlier build's migration history that can't be carried over: made by a
    /// newer build (`found` is its step), or not this migration set's file (`found` is `None`).
    /// Nothing was changed.
    #[error("migration error: migration set {set}: {}", legacy_reason(*.found))]
    LegacyHistory {
        set: &'static str,
        found: Option<u32>,
    },

    #[error("I/O error: {0}")]
    Io(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("invalid operation: {0}")]
    InvalidOperation(String),

    /// A request the user can correct (for example a status change the reading state machine
    /// doesn't allow, or a finish date before the start date). The message is user-facing.
    #[error("{0}")]
    InvalidInput(String),

    #[error("encryption error: {0}")]
    Encryption(String),

    /// The data changed since the user last saw it (for example a sync pull while an edit was
    /// open); nothing was written. The message is user-facing.
    #[error("{0}")]
    Conflict(String),
}

fn legacy_reason(found: Option<u32>) -> String {
    match found {
        Some(step) => format!("an earlier history at step {step}, past this build's last step"),
        None => "an unmarked file whose history isn't this set's".to_string(),
    }
}
