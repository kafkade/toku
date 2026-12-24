//! Sync enrollment persistence (#273): the one-row `sync_enrollment` table (V27) and applying
//! an event in one transaction. The decisions are `toku_core::sync_enrollment`'s; this module
//! loads the row, supplies the facts the machine needs, and saves the result.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use toku_core::SyncKey;
use toku_core::sync_enrollment::{
    Context, Enrollment, Environment, Event, KeyChange, Outcome, PauseReason, State, random_id,
    transition,
};
use uuid::Uuid;

use crate::{Database, DbError};

/// The result of applying one event.
#[derive(Debug)]
pub struct AppliedEvent {
    pub outcome: Outcome,
    /// The key generated for a new library ([`KeyChange::GenerateNew`]); the caller holds it
    /// and stores it in the Keychain. Never persisted here.
    pub new_key: Option<SyncKey>,
}

/// The current enrollment; no row means sync has never been on (R-01).
pub fn load_enrollment(db: &Database) -> Result<Enrollment, DbError> {
    let row = db
        .conn
        .query_row(
            "SELECT state, library_id, account_id, environment, check_value, attempt_id,
                    kit_confirmed_at, pause_reason, observed_account_id
             FROM sync_enrollment WHERE id = 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                ))
            },
        )
        .optional()?;
    let Some((state, library, account, env, check, attempt, confirmed, pause, observed)) = row
    else {
        return Ok(Enrollment::default());
    };
    Ok(Enrollment {
        state: State::parse(&state).map_err(invalid)?,
        library_id: library.as_deref().map(parse_uuid).transpose()?,
        account_id: account,
        environment: env
            .as_deref()
            .map(Environment::parse)
            .transpose()
            .map_err(invalid)?,
        check_value: check,
        attempt_id: attempt.as_deref().map(parse_uuid).transpose()?,
        kit_confirmed_at: confirmed
            .as_deref()
            .map(|t| {
                DateTime::parse_from_rfc3339(t)
                    .map(|t| t.with_timezone(&Utc))
                    .map_err(|e| DbError::InvalidOperation(format!("bad timestamp {t}: {e}")))
            })
            .transpose()?,
        pause_reason: pause
            .as_deref()
            .map(PauseReason::parse)
            .transpose()
            .map_err(invalid)?,
        observed_account_id: observed,
    })
}

/// Apply one enrollment event in one transaction: load the row, compute the transition, create
/// a key if the transition creates a library, and save. On any error nothing changes. `key` is
/// the key that came with the event (a Keychain read or a decoded kit), if any.
pub fn apply_enrollment_event(
    db: &Database,
    event: &Event,
    key: Option<&SyncKey>,
) -> Result<AppliedEvent, DbError> {
    let tx = db.conn.unchecked_transaction()?;
    let current = load_enrollment(db)?;
    let ctx = Context {
        library_has_books: library_has_books(db)?,
        fresh_library_id: random_id().map_err(core_error)?,
        fresh_attempt_id: random_id().map_err(core_error)?,
        now: Utc::now(),
    };
    let mut outcome = transition(&current, event, &ctx, key);
    let new_key = if outcome.key == KeyChange::GenerateNew {
        let key = SyncKey::generate().map_err(core_error)?;
        outcome.attach_new_key(&key).map_err(core_error)?;
        Some(key)
    } else {
        None
    };
    if outcome.next != current {
        save(db, &outcome.next, &ctx.now)?;
    }
    tx.commit()?;
    Ok(AppliedEvent { outcome, new_key })
}

/// Whether the library holds at least one book that isn't deleted (the "populated" check, R-11).
pub fn library_has_books(db: &Database) -> Result<bool, DbError> {
    Ok(db.conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM books WHERE deleted_at IS NULL)",
        [],
        |r| r.get(0),
    )?)
}

fn save(db: &Database, e: &Enrollment, now: &DateTime<Utc>) -> Result<(), DbError> {
    db.conn.execute(
        "INSERT INTO sync_enrollment (id, state, library_id, account_id, environment, check_value,
             attempt_id, kit_confirmed_at, pause_reason, observed_account_id, updated_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (id) DO UPDATE SET
             state = excluded.state, library_id = excluded.library_id,
             account_id = excluded.account_id, environment = excluded.environment,
             check_value = excluded.check_value, attempt_id = excluded.attempt_id,
             kit_confirmed_at = excluded.kit_confirmed_at, pause_reason = excluded.pause_reason,
             observed_account_id = excluded.observed_account_id, updated_at = excluded.updated_at",
        params![
            e.state.as_str(),
            e.library_id.map(|id| id.to_string()),
            e.account_id,
            e.environment.map(Environment::as_str),
            e.check_value,
            e.attempt_id.map(|id| id.to_string()),
            e.kit_confirmed_at.map(|t| t.to_rfc3339()),
            e.pause_reason.map(PauseReason::as_str),
            e.observed_account_id,
            now.to_rfc3339(),
        ],
    )?;
    Ok(())
}

fn parse_uuid(value: &str) -> Result<Uuid, DbError> {
    Uuid::parse_str(value).map_err(|e| DbError::InvalidOperation(format!("bad id {value}: {e}")))
}

fn invalid(error: toku_core::TokuError) -> DbError {
    DbError::InvalidOperation(error.to_string())
}

fn core_error(error: toku_core::TokuError) -> DbError {
    DbError::Encryption(error.to_string())
}
