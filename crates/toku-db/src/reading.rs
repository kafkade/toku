//! Reading tracking (R-08): start, finish, put on hold, abandon, log progress, and delete a
//! mistaken progress entry, following the core reading state machine.
//!
//! Each action is atomic: lookup, validation, row writes, and sync-op emission run inside one
//! savepoint, so a failure at any step leaves nothing behind, whether or not the caller is
//! inside a transaction.
//!
//! Sessions: a book's **current attempt** is its most recently created session (creation
//! order, so a backdated start still counts as the newest attempt). Starting from
//! Want to Read or Read (a reread) always opens a new session; resuming from On Hold or
//! Abandoned continues the current attempt when it is still open. Finishing closes it. On Hold
//! and Abandoned leave it open, so they never count as finishes.
//!
//! Dates use one calendar, UTC, like the statistics: the apps send 12:00 UTC of the chosen day
//! and show dates in UTC; `None` means now. A date on a UTC day after today is rejected.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use toku_core::{
    Book, EntityType, OpType, ProgressType, ReadingProgress, ReadingSession, ReadingStatus,
};
use uuid::Uuid;

use crate::repo::{BookRepository, row_to_book, row_to_reading_session};
use crate::{Database, DbError, SyncRepository};

/// Options for finishing a book.
#[derive(Debug, Clone, Default)]
pub struct FinishInput {
    /// Finish date (default: now).
    pub at: Option<DateTime<Utc>>,
    /// Rating 0–10 (half stars). Mirrored to the book when given.
    pub rating: Option<i32>,
    /// Optional note on this reading.
    pub notes: Option<String>,
}

/// The Sync payload for a session that was finished: only the fields the finish changed.
pub fn session_finish_op_fields(session: &ReadingSession) -> serde_json::Value {
    serde_json::json!({
        "finished_at": session.finished_at.map(|d| d.to_rfc3339()),
        "rating": session.rating,
        "notes": session.notes,
    })
}

/// Statuses the state machine allows from `status`, in display order.
pub fn available_transitions(status: ReadingStatus) -> Vec<ReadingStatus> {
    [
        ReadingStatus::Reading,
        ReadingStatus::Read,
        ReadingStatus::OnHold,
        ReadingStatus::Abandoned,
        ReadingStatus::WantToRead,
    ]
    .into_iter()
    .filter(|target| status.can_transition_to(target))
    .collect()
}

/// Parse an RFC 3339 date from the FFI or CLI.
pub fn parse_date(value: &str) -> Result<DateTime<Utc>, DbError> {
    DateTime::parse_from_rfc3339(value)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|_| DbError::InvalidInput(format!("\"{value}\" isn't a valid date")))
}

/// Reading tracking for one library.
pub struct ReadingTracker<'a> {
    db: &'a Database,
}

impl<'a> ReadingTracker<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { db }
    }

    /// Start reading: from Want to Read or Read (opens a new session), or resume from On Hold
    /// or Abandoned (continues the open session).
    pub fn start(&self, book_id: &Uuid, at: Option<DateTime<Utc>>) -> Result<(), DbError> {
        self.atomically(|| {
            let book = self.live_book(book_id)?;
            self.check_transition(&book, ReadingStatus::Reading)?;
            let at = self.date_or_now(at)?;
            let resume = matches!(
                book.status,
                ReadingStatus::OnHold | ReadingStatus::Abandoned
            );
            let open = self
                .current_attempt(book_id)?
                .filter(|s| s.finished_at.is_none());
            if !(resume && open.is_some()) {
                let mut session = ReadingSession::new(*book_id);
                session.started_at = Some(at);
                self.repo().create_reading_session(&session)?;
            }
            self.set_status_row(book_id, ReadingStatus::Reading)
        })
    }

    /// Finish the current reading: Reading → Read, closing the open session with the finish
    /// date, an optional rating, and an optional note.
    pub fn finish(&self, book_id: &Uuid, input: FinishInput) -> Result<(), DbError> {
        self.atomically(|| {
            let book = self.live_book(book_id)?;
            self.check_transition(&book, ReadingStatus::Read)?;
            let at = self.date_or_now(input.at)?;
            if let Some(r) = input.rating
                && !(0..=10).contains(&r)
            {
                return Err(DbError::InvalidInput(format!(
                    "A rating must be between 0 and 10 (half stars), not {r}."
                )));
            }
            let notes = input
                .notes
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(str::to_string);

            // Entries logged up to the end of the finish day belong to this reading.
            let until = next_utc_midnight(at);
            if self
                .current_attempt(book_id)?
                .filter(|s| s.finished_at.is_none())
                .is_none()
                && self.has_unlinked_progress(book_id, Some(until))?
            {
                self.ensure_open_attempt(book_id, Some(until), None)?;
            }
            match self
                .current_attempt(book_id)?
                .filter(|s| s.finished_at.is_none())
            {
                Some(mut session) => {
                    // Dates are UTC days: a finish on the start's day ends no earlier than
                    // the start.
                    if session
                        .started_at
                        .is_some_and(|start| at.date_naive() < start.date_naive())
                    {
                        return Err(DbError::InvalidInput(
                            "The finish date can't be before the start date.".to_string(),
                        ));
                    }
                    // ...and no earlier than the reading's last progress entry.
                    let last_logged: Option<String> = self.db.conn.query_row(
                        "SELECT MAX(logged_at) FROM reading_progress WHERE session_id = ?1",
                        [session.id.to_string()],
                        |r| r.get(0),
                    )?;
                    let last_logged = last_logged.as_deref().and_then(|d| parse_date(d).ok());
                    if let Some(last) = last_logged
                        && last.date_naive() > at.date_naive()
                    {
                        return Err(DbError::InvalidInput(format!(
                            "You logged progress on {}; finish on or after that day.",
                            last.format("%Y-%m-%d")
                        )));
                    }
                    let at = session
                        .started_at
                        .map_or(at, |start| at.max(start))
                        .max(last_logged.unwrap_or(at));
                    session.finished_at = Some(at);
                    session.rating = input.rating;
                    // A note given earlier on this reading (when it was abandoned) stays unless a
                    // new one replaces it, here and on other devices: without a new note the
                    // sync update leaves `notes` out.
                    let new_note = notes.is_some();
                    session.notes = notes.or(session.notes);
                    self.db.conn.execute(
                        "UPDATE reading_sessions SET finished_at = ?1, rating = ?2, notes = ?3
                         WHERE id = ?4",
                        params![
                            at.to_rfc3339(),
                            session.rating,
                            session.notes,
                            session.id.to_string()
                        ],
                    )?;
                    let mut fields = session_finish_op_fields(&session);
                    if !new_note && let Some(obj) = fields.as_object_mut() {
                        obj.remove("notes");
                    }
                    self.sync().emit_local_op(
                        EntityType::Session,
                        session.id,
                        OpType::Update,
                        Some(fields),
                    )?;
                }
                None => {
                    // No open session (for example a book marked Reading before sessions
                    // existed): record the reading as starting and ending on the finish date.
                    let mut session = ReadingSession::new(*book_id);
                    session.started_at = Some(at);
                    session.finished_at = Some(at);
                    session.rating = input.rating;
                    session.notes = notes;
                    self.repo().create_reading_session(&session)?;
                }
            }
            if let Some(r) = input.rating {
                self.repo().update_book_rating(book_id, r)?;
            }
            self.set_status_row(book_id, ReadingStatus::Read)
        })
    }

    /// Change the status following the state machine. Reading starts (or resumes) and Read
    /// finishes without a rating or note; On Hold and Abandoned keep the session open.
    pub fn set_status(&self, book_id: &Uuid, target: ReadingStatus) -> Result<(), DbError> {
        match target {
            ReadingStatus::Reading => self.start(book_id, None),
            ReadingStatus::Read => self.finish(book_id, FinishInput::default()),
            _ => self.atomically(|| {
                let book = self.live_book(book_id)?;
                self.check_transition(&book, target)?;
                self.set_status_row(book_id, target)
            }),
        }
    }

    /// Abandon the book (Reading or On Hold → Abandoned), optionally saying why. The reading
    /// stays open, so it can resume; the note goes on it (replacing an earlier note only when a
    /// new one is given) and syncs like a finish note.
    pub fn abandon(&self, book_id: &Uuid, note: Option<&str>) -> Result<(), DbError> {
        self.atomically(|| {
            let book = self.live_book(book_id)?;
            self.check_transition(&book, ReadingStatus::Abandoned)?;
            if let Some(note) = note.map(str::trim).filter(|n| !n.is_empty()) {
                let session_id = self.ensure_open_attempt(book_id, None, None)?;
                self.db.conn.execute(
                    "UPDATE reading_sessions SET notes = ?1 WHERE id = ?2",
                    params![note, session_id.to_string()],
                )?;
                self.sync().emit_local_op(
                    EntityType::Session,
                    session_id,
                    OpType::Update,
                    Some(serde_json::json!({ "notes": note })),
                )?;
            }
            self.set_status_row(book_id, ReadingStatus::Abandoned)
        })
    }

    /// Log progress on the book being read: pages, percent, or minutes (or chapters).
    pub fn log_progress(
        &self,
        book_id: &Uuid,
        progress_type: ProgressType,
        value: i32,
        note: Option<String>,
    ) -> Result<Uuid, DbError> {
        self.atomically(|| {
            let book = self.live_book(book_id)?;
            if book.status != ReadingStatus::Reading {
                return Err(DbError::InvalidInput(format!(
                    "Progress can only be logged while reading; \"{}\" is {}.",
                    book.title,
                    status_name(book.status)
                )));
            }
            if value < 0 {
                return Err(DbError::InvalidInput(
                    "Progress can't be negative.".to_string(),
                ));
            }
            match progress_type {
                ProgressType::Percent if value > 100 => {
                    return Err(DbError::InvalidInput(
                        "A percentage must be between 0 and 100.".to_string(),
                    ));
                }
                ProgressType::Page => {
                    if let Some(pages) = book.page_count.filter(|p| *p > 0)
                        && value > pages
                    {
                        return Err(DbError::InvalidInput(format!(
                            "\"{}\" has {pages} pages.",
                            book.title
                        )));
                    }
                }
                _ => {}
            }
            let mut progress = ReadingProgress::new(*book_id, progress_type, value);
            progress.note = note.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
            progress.session_id =
                Some(self.ensure_open_attempt(book_id, None, Some(progress.logged_at))?);
            self.repo().log_progress(&progress)?;
            Ok(progress.id)
        })
    }

    /// Delete a mistaken progress entry.
    pub fn delete_progress(&self, progress_id: &Uuid) -> Result<(), DbError> {
        self.atomically(|| {
            let rows = self.db.conn.execute(
                "DELETE FROM reading_progress WHERE id = ?1",
                [progress_id.to_string()],
            )?;
            if rows == 0 {
                return Err(DbError::NotFound(format!("progress entry {progress_id}")));
            }
            self.sync()
                .emit_local_op(EntityType::Progress, *progress_id, OpType::Delete, None)
        })
    }

    // ── Helpers ──────────────────────────────────────────────────────────

    fn repo(&self) -> BookRepository<'a> {
        BookRepository::new(self.db)
    }

    fn sync(&self) -> SyncRepository<'a> {
        SyncRepository::new(self.db)
    }

    /// Run `f` in a savepoint: released on success; rolled back on an error, a failed release,
    /// or a panic (the guard rolls back when dropped). An outer transaction keeps its own work.
    fn atomically<T>(&self, f: impl FnOnce() -> Result<T, DbError>) -> Result<T, DbError> {
        let guard = SavepointGuard::begin(&self.db.conn)?;
        let value = f()?;
        guard.release()?;
        Ok(value)
    }

    fn live_book(&self, id: &Uuid) -> Result<Book, DbError> {
        self.db
            .conn
            .query_row(
                "SELECT id, title, subtitle, description, page_count, pub_date,
                 language, format, duration_minutes, cover_hash, work_id, status,
                 rating, created_at, updated_at, publisher, read_count
                 FROM books WHERE id = ?1 AND deleted_at IS NULL",
                [id.to_string()],
                |row| Ok(row_to_book(row)),
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("book {id}")))?
            .map_err(DbError::InvalidOperation)
    }

    /// The book's current attempt: its most recently created open session, or else its most
    /// recently created session. For readings logged in the app an open session is always the
    /// newest; a read imported later (a past Goodreads finish) must not hide one (#293).
    pub fn current_attempt(&self, book_id: &Uuid) -> Result<Option<ReadingSession>, DbError> {
        let row = self
            .db
            .conn
            .query_row(
                "SELECT id, book_id, started_at, finished_at, start_page, end_page,
                 rating, notes, created_at
                 FROM reading_sessions WHERE book_id = ?1
                 ORDER BY finished_at IS NULL DESC, created_at DESC, id DESC LIMIT 1",
                [book_id.to_string()],
                |row| Ok(row_to_reading_session(row)),
            )
            .optional()?;
        row.transpose().map_err(DbError::InvalidOperation)
    }

    /// The open reading's id, creating one when the book (marked Reading) has none: it starts
    /// at the earliest unlinked progress entry logged since the last finish (and before
    /// `until`, if given), or at `start_by` / now, whichever is earliest, and those entries are
    /// linked to it.
    fn ensure_open_attempt(
        &self,
        book_id: &Uuid,
        until: Option<DateTime<Utc>>,
        start_by: Option<DateTime<Utc>>,
    ) -> Result<Uuid, DbError> {
        if let Some(open) = self
            .current_attempt(book_id)?
            .filter(|s| s.finished_at.is_none())
        {
            return Ok(open.id);
        }
        let since = self.last_finish(book_id)?;
        let until = until.map(|u| u.to_rfc3339());
        let earliest: Option<String> = self.db.conn.query_row(
            &format!("SELECT MIN(logged_at) FROM reading_progress WHERE {UNLINKED_IN_RANGE}"),
            params![book_id.to_string(), since, until],
            |r| r.get(0),
        )?;
        let mut session = ReadingSession::new(*book_id);
        if let Some(d) = earliest.as_deref().and_then(|d| parse_date(d).ok()) {
            session.started_at = session.started_at.map(|s| s.min(d));
        }
        if let Some(d) = start_by {
            session.started_at = session.started_at.map(|s| s.min(d));
        }
        self.repo().create_reading_session(&session)?;
        let linked: Vec<String> = {
            let mut stmt = self.db.conn.prepare(&format!(
                "SELECT id FROM reading_progress WHERE {UNLINKED_IN_RANGE} ORDER BY id"
            ))?;
            stmt.query_map(params![book_id.to_string(), since, until], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        self.db.conn.execute(
            &format!("UPDATE reading_progress SET session_id = ?4 WHERE {UNLINKED_IN_RANGE}"),
            params![book_id.to_string(), since, until, session.id.to_string()],
        )?;
        // Other devices link the same entries (a device that hasn't synced them yet links
        // them when they arrive, as the link waits for the entry).
        for id in linked {
            let progress_id =
                Uuid::parse_str(&id).map_err(|e| DbError::InvalidOperation(e.to_string()))?;
            self.sync().emit_local_op(
                EntityType::Progress,
                progress_id,
                OpType::Update,
                Some(serde_json::json!({ "session_id": session.id.to_string() })),
            )?;
        }
        Ok(session.id)
    }

    /// The latest finish date of the book's readings (RFC 3339), if any.
    fn last_finish(&self, book_id: &Uuid) -> Result<Option<String>, DbError> {
        Ok(self.db.conn.query_row(
            "SELECT MAX(finished_at) FROM reading_sessions WHERE book_id = ?1",
            [book_id.to_string()],
            |r| r.get(0),
        )?)
    }

    fn has_unlinked_progress(
        &self,
        book_id: &Uuid,
        until: Option<DateTime<Utc>>,
    ) -> Result<bool, DbError> {
        let since = self.last_finish(book_id)?;
        let n: i64 = self.db.conn.query_row(
            &format!("SELECT COUNT(*) FROM reading_progress WHERE {UNLINKED_IN_RANGE}"),
            params![book_id.to_string(), since, until.map(|u| u.to_rfc3339())],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    fn check_transition(&self, book: &Book, target: ReadingStatus) -> Result<(), DbError> {
        if book.status.can_transition_to(&target) {
            return Ok(());
        }
        Err(DbError::InvalidInput(format!(
            "\"{}\" is {}, so it can't be marked {}.",
            book.title,
            status_name(book.status),
            status_name(target)
        )))
    }

    fn date_or_now(&self, at: Option<DateTime<Utc>>) -> Result<DateTime<Utc>, DbError> {
        let now = Utc::now();
        match at {
            None => Ok(now),
            Some(d) if d.date_naive() > now.date_naive() => Err(DbError::InvalidInput(
                "Reading dates can't be in the future.".to_string(),
            )),
            Some(d) => Ok(d),
        }
    }

    fn set_status_row(&self, book_id: &Uuid, status: ReadingStatus) -> Result<(), DbError> {
        self.repo().update_book_status(book_id, status).map(|_| ())
    }
}

/// SQL (with `?1` = book id) selecting the progress of the book's open attempt: the entries
/// linked to it (migration V21 linked older entries to their sessions). A book with no sessions
/// at all (marked Reading before sessions existed) shows its unlinked entries. Empty when the
/// current attempt is finished. The attempt is chosen like [`ReadingTracker::current_attempt`].
pub(crate) const OPEN_ATTEMPT_PROGRESS_SQL: &str = "
    WITH attempt AS (
        SELECT id, started_at, finished_at FROM reading_sessions WHERE book_id = ?1
        ORDER BY finished_at IS NULL DESC, created_at DESC, id DESC LIMIT 1
    )
    SELECT p.id, p.book_id, p.session_id, p.progress_type, p.value, p.note, p.logged_at,
           p.created_at
    FROM reading_progress p LEFT JOIN attempt a ON 1
    WHERE p.book_id = ?1
      AND ((a.id IS NOT NULL AND a.finished_at IS NULL AND p.session_id = a.id)
           OR (a.id IS NULL AND p.session_id IS NULL))
    ORDER BY p.logged_at DESC, p.id DESC";

/// Unlinked progress of book `?1` logged after `?2` (the last finish, or NULL) and before `?3`
/// (or NULL for no limit).
const UNLINKED_IN_RANGE: &str = "book_id = ?1 AND session_id IS NULL
    AND (?2 IS NULL OR logged_at > ?2) AND (?3 IS NULL OR logged_at < ?3)";

/// The first instant after `at`'s UTC day (the next UTC midnight).
fn next_utc_midnight(at: DateTime<Utc>) -> DateTime<Utc> {
    (at.date_naive() + chrono::Days::new(1))
        .and_hms_opt(0, 0, 0)
        .expect("valid time")
        .and_utc()
}

/// A savepoint that rolls back unless released, including when dropped during a panic.
pub(crate) struct SavepointGuard<'c> {
    conn: &'c rusqlite::Connection,
    done: bool,
}

impl<'c> SavepointGuard<'c> {
    pub(crate) fn begin(conn: &'c rusqlite::Connection) -> Result<Self, DbError> {
        conn.execute_batch("SAVEPOINT reading_action")?;
        Ok(Self { conn, done: false })
    }

    pub(crate) fn release(mut self) -> Result<(), DbError> {
        self.conn.execute_batch("RELEASE reading_action")?;
        self.done = true;
        Ok(())
    }
}

impl Drop for SavepointGuard<'_> {
    fn drop(&mut self) {
        if !self.done {
            let _ = self
                .conn
                .execute_batch("ROLLBACK TO reading_action; RELEASE reading_action");
        }
    }
}

fn status_name(status: ReadingStatus) -> &'static str {
    match status {
        ReadingStatus::WantToRead => "Want to Read",
        ReadingStatus::Reading => "Reading",
        ReadingStatus::Read => "Read",
        ReadingStatus::Abandoned => "Abandoned",
        ReadingStatus::OnHold => "On Hold",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::seed_demo_library;
    use chrono::{Datelike, NaiveDate, TimeZone};

    fn db_with_device() -> Database {
        let db = Database::open_in_memory().unwrap();
        SyncRepository::new(&db)
            .get_or_create_device("test")
            .unwrap();
        db
    }

    fn add(db: &Database, title: &str, status: ReadingStatus, pages: Option<i32>) -> Uuid {
        let mut book = Book::new(title);
        book.status = status;
        book.page_count = pages;
        BookRepository::new(db).create_book(&book).unwrap();
        book.id
    }

    fn status(db: &Database, id: &Uuid) -> ReadingStatus {
        BookRepository::new(db).get_book(id).unwrap().status
    }

    fn sessions(db: &Database, id: &Uuid) -> Vec<ReadingSession> {
        let mut stmt = db
            .conn
            .prepare(
                "SELECT id, book_id, started_at, finished_at, start_page, end_page, rating,
                 notes, created_at FROM reading_sessions WHERE book_id = ?1
                 ORDER BY started_at, created_at",
            )
            .unwrap();
        stmt.query_map([id.to_string()], |r| Ok(row_to_reading_session(r).unwrap()))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn ops(db: &Database) -> Vec<(EntityType, OpType, Option<serde_json::Value>)> {
        SyncRepository::new(db)
            .get_unpushed_ops()
            .unwrap()
            .into_iter()
            .map(|op| (op.entity_type, op.op_type, op.fields))
            .collect()
    }

    fn day(y: i32, m: u32, d: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, 20, 0, 0).unwrap()
    }

    /// A Goodreads re-import (#293) can add a past finished read to a book that is being read
    /// in toku. It's created after the open attempt, but the open attempt stays current: progress
    /// links to it, the open-attempt progress shows it, and finishing closes it.
    #[test]
    fn backfilled_read_does_not_hide_open_attempt() {
        let db = db_with_device();
        let id = add(&db, "Dune", ReadingStatus::WantToRead, Some(896));
        let t = ReadingTracker::new(&db);
        t.start(&id, Some(day(2026, 1, 2))).unwrap();
        let open = t.current_attempt(&id).unwrap().unwrap();

        let mut imported = ReadingSession::new(id);
        imported.started_at = None;
        imported.finished_at = Some(Utc.with_ymd_and_hms(2025, 3, 15, 12, 0, 0).unwrap());
        imported.created_at = Utc::now() + chrono::Duration::seconds(5);
        BookRepository::new(&db)
            .create_reading_session(&imported)
            .unwrap();

        assert_eq!(t.current_attempt(&id).unwrap().unwrap().id, open.id);
        let entry = t.log_progress(&id, ProgressType::Page, 120, None).unwrap();
        let linked: Option<String> = db
            .conn
            .query_row(
                "SELECT session_id FROM reading_progress WHERE id = ?1",
                [entry.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(linked, Some(open.id.to_string()));
        let shown: Vec<String> = db
            .conn
            .prepare(OPEN_ATTEMPT_PROGRESS_SQL)
            .unwrap()
            .query_map([id.to_string()], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(shown, [entry.to_string()]);

        t.finish(&id, FinishInput::default()).unwrap();
        let all = sessions(&db, &id);
        assert_eq!(
            all.len(),
            2,
            "finishing closes the open attempt, not a new one"
        );
        assert!(all.iter().all(|s| s.finished_at.is_some()));
        let closed = all.iter().find(|s| s.id == open.id).unwrap();
        assert_eq!(closed.started_at, Some(day(2026, 1, 2)));
        assert_eq!(status(&db, &id), ReadingStatus::Read);
    }

    #[test]
    fn transitions_follow_the_state_machine() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Dune", ReadingStatus::WantToRead, Some(600));
        for target in [
            ReadingStatus::Read,
            ReadingStatus::OnHold,
            ReadingStatus::Abandoned,
        ] {
            assert!(matches!(
                t.set_status(&id, target),
                Err(DbError::InvalidInput(_))
            ));
        }
        t.start(&id, None).unwrap();
        assert!(matches!(
            t.set_status(&id, ReadingStatus::WantToRead),
            Err(DbError::InvalidInput(m)) if m.contains("Want to Read")
        ));
        assert_eq!(status(&db, &id), ReadingStatus::Reading);
        assert_eq!(
            available_transitions(ReadingStatus::Reading),
            [
                ReadingStatus::Read,
                ReadingStatus::OnHold,
                ReadingStatus::Abandoned
            ]
        );
        assert_eq!(
            available_transitions(ReadingStatus::Read),
            [ReadingStatus::Reading]
        );
        assert!(matches!(
            t.start(&Uuid::now_v7(), None),
            Err(DbError::NotFound(_))
        ));
    }

    #[test]
    fn start_finish_records_dates_rating_note_and_ops() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Dune", ReadingStatus::WantToRead, Some(600));
        t.start(&id, Some(day(2026, 1, 2))).unwrap();
        t.finish(
            &id,
            FinishInput {
                at: Some(day(2026, 1, 20)),
                rating: Some(9),
                notes: Some("  Loved it.  ".into()),
            },
        )
        .unwrap();
        let s = sessions(&db, &id);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].started_at, Some(day(2026, 1, 2)));
        assert_eq!(s[0].finished_at, Some(day(2026, 1, 20)));
        assert_eq!(s[0].rating, Some(9));
        assert_eq!(s[0].notes.as_deref(), Some("Loved it."));
        let book = BookRepository::new(&db).get_book(&id).unwrap();
        assert_eq!(book.status, ReadingStatus::Read);
        assert_eq!(book.rating, Some(9));

        let ops = ops(&db);
        let session_ops: Vec<_> = ops
            .iter()
            .filter(|(e, _, _)| *e == EntityType::Session)
            .map(|(_, o, f)| (*o, f.clone()))
            .collect();
        assert_eq!(session_ops.len(), 2);
        assert_eq!(session_ops[0].0, OpType::Create);
        assert_eq!(session_ops[1].0, OpType::Update);
        let update = session_ops[1].1.as_ref().unwrap();
        assert_eq!(update["rating"], 9);
        assert_eq!(update["notes"], "Loved it.");
        assert!(
            update.get("book_id").is_none(),
            "the update carries only the changed fields"
        );
    }

    #[test]
    fn an_unrated_reread_keeps_the_book_rating_and_starts_clean() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Dune", ReadingStatus::WantToRead, Some(600));
        t.start(&id, Some(day(2025, 3, 1))).unwrap();
        t.log_progress(&id, ProgressType::Page, 500, None).unwrap();
        t.finish(
            &id,
            FinishInput {
                rating: Some(8),
                ..Default::default()
            },
        )
        .unwrap();

        t.start(&id, None).unwrap(); // Read again
        let s = sessions(&db, &id);
        assert_eq!(s.len(), 2, "a reread is a new session");
        assert!(s[1].finished_at.is_none());
        let fresh = t.current_attempt(&id).unwrap().unwrap();
        assert_eq!(fresh.id, s[1].id);
        let repo = BookRepository::new(&db);
        let details = repo.get_currently_reading_details().unwrap();
        assert!(
            details[0].1.is_none(),
            "the previous reading's page doesn't carry over"
        );

        t.finish(&id, FinishInput::default()).unwrap();
        let s = sessions(&db, &id);
        assert_eq!(s[1].rating, None);
        assert_eq!(repo.get_book(&id).unwrap().rating, Some(8));
    }

    #[test]
    fn abandoning_keeps_the_reading_open_with_its_note() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Slow Book", ReadingStatus::WantToRead, Some(500));
        t.start(&id, Some(day(2026, 2, 1))).unwrap();
        t.log_progress(&id, ProgressType::Page, 40, None).unwrap();

        t.abandon(&id, Some("  Lost interest after part one.  "))
            .unwrap();
        assert_eq!(status(&db, &id), ReadingStatus::Abandoned);
        let s = sessions(&db, &id);
        assert_eq!(s.len(), 1);
        assert!(s[0].finished_at.is_none(), "abandoning is not a finish");
        assert_eq!(s[0].notes.as_deref(), Some("Lost interest after part one."));
        let note_op = ops(&db)
            .into_iter()
            .rev()
            .find(|(e, o, _)| *e == EntityType::Session && *o == OpType::Update);
        assert_eq!(
            note_op.and_then(|(_, _, f)| f),
            Some(serde_json::json!({ "notes": "Lost interest after part one." }))
        );

        // Resuming continues the same reading; abandoning again without a note keeps it.
        t.start(&id, None).unwrap();
        t.abandon(&id, Some("   ")).unwrap();
        let s = sessions(&db, &id);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].notes.as_deref(), Some("Lost interest after part one."));

        // Finishing later without a note keeps the one given when abandoning, and the finish's
        // sync update leaves the note out (a device that hasn't seen it yet can't clear it).
        t.start(&id, None).unwrap();
        t.finish(&id, FinishInput::default()).unwrap();
        let s = sessions(&db, &id);
        assert_eq!(s.len(), 1);
        assert!(s[0].finished_at.is_some());
        assert_eq!(s[0].notes.as_deref(), Some("Lost interest after part one."));
        let finish_op = ops(&db)
            .into_iter()
            .rev()
            .find(|(e, o, _)| *e == EntityType::Session && *o == OpType::Update)
            .and_then(|(_, _, f)| f)
            .unwrap();
        assert!(finish_op.get("finished_at").is_some());
        assert!(finish_op.get("notes").is_none(), "{finish_op}");

        // Only a book being read (or on hold) can be abandoned.
        let unread = add(&db, "Unread", ReadingStatus::WantToRead, None);
        assert!(matches!(
            t.abandon(&unread, Some("why")),
            Err(DbError::InvalidInput(_))
        ));
        assert!(
            sessions(&db, &unread).is_empty(),
            "nothing written on failure"
        );
    }

    #[test]
    fn hold_and_abandon_keep_the_session_open_and_resume_continues_it() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Long Book", ReadingStatus::WantToRead, Some(900));
        t.start(&id, Some(day(2026, 2, 1))).unwrap();
        let first = t.current_attempt(&id).unwrap().unwrap().id;

        t.set_status(&id, ReadingStatus::OnHold).unwrap();
        t.start(&id, None).unwrap();
        t.set_status(&id, ReadingStatus::Abandoned).unwrap();
        assert!(
            BookRepository::new(&db)
                .get_currently_reading_details()
                .unwrap()
                .is_empty()
        );
        t.start(&id, None).unwrap();

        let s = sessions(&db, &id);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].id, first);
        assert!(s[0].finished_at.is_none(), "not a finish");
        t.log_progress(&id, ProgressType::Page, 10, None).unwrap();
    }

    #[test]
    fn finishing_without_an_open_session_creates_one() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Legacy", ReadingStatus::Reading, None);
        t.finish(
            &id,
            FinishInput {
                at: Some(day(2026, 4, 2)),
                rating: None,
                notes: None,
            },
        )
        .unwrap();
        let s = sessions(&db, &id);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].started_at, Some(day(2026, 4, 2)));
        assert_eq!(s[0].finished_at, Some(day(2026, 4, 2)));
        let session_ops: Vec<_> = ops(&db)
            .into_iter()
            .filter(|(e, _, _)| *e == EntityType::Session)
            .collect();
        assert_eq!(session_ops.len(), 1);
        assert_eq!(session_ops[0].1, OpType::Create);
        assert!(session_ops[0].2.as_ref().unwrap()["finished_at"].is_string());
    }

    #[test]
    fn dates_are_validated() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Dune", ReadingStatus::WantToRead, None);
        let tomorrow = Utc::now() + chrono::Duration::days(1);
        assert!(matches!(
            t.start(&id, Some(tomorrow)),
            Err(DbError::InvalidInput(_))
        ));
        t.start(&id, Some(day(2026, 3, 10))).unwrap();
        assert!(matches!(
            t.finish(&id, FinishInput { at: Some(day(2026, 3, 9)), ..Default::default() }),
            Err(DbError::InvalidInput(m)) if m.contains("before the start")
        ));
        assert!(matches!(
            t.finish(
                &id,
                FinishInput {
                    at: Some(tomorrow),
                    ..Default::default()
                }
            ),
            Err(DbError::InvalidInput(_))
        ));
        assert!(matches!(
            t.finish(
                &id,
                FinishInput {
                    rating: Some(11),
                    ..Default::default()
                }
            ),
            Err(DbError::InvalidInput(_))
        ));
        // Same day is fine.
        t.finish(
            &id,
            FinishInput {
                at: Some(day(2026, 3, 10)),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(matches!(
            parse_date("2026-13-01"),
            Err(DbError::InvalidInput(_))
        ));
        assert_eq!(
            parse_date("2026-03-10T12:00:00-08:00").unwrap(),
            day(2026, 3, 10)
        );
    }

    #[test]
    fn dates_use_the_utc_calendar() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(
            &db,
            "Last of the Year",
            ReadingStatus::WantToRead,
            Some(100),
        );
        t.start(&id, Some(day(2025, 12, 1))).unwrap();
        t.finish(
            &id,
            FinishInput {
                at: Some(parse_date("2025-12-31T12:00:00Z").unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        let finished = sessions(&db, &id)[0].finished_at.unwrap();
        assert_eq!(
            (finished.year(), finished.month(), finished.day()),
            (2025, 12, 31)
        );
        // A date on tomorrow's UTC day is rejected even if it is only minutes away.
        let next_day = (Utc::now().date_naive() + chrono::Days::new(1))
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc();
        let id2 = add(&db, "Next", ReadingStatus::WantToRead, None);
        assert!(matches!(
            t.start(&id2, Some(next_day)),
            Err(DbError::InvalidInput(_))
        ));
    }

    #[test]
    fn progress_needs_reading_and_valid_values() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Dune", ReadingStatus::WantToRead, Some(600));
        assert!(matches!(
            t.log_progress(&id, ProgressType::Page, 10, None),
            Err(DbError::InvalidInput(m)) if m.contains("while reading")
        ));
        t.start(&id, None).unwrap();
        for (kind, value) in [
            (ProgressType::Page, 601),
            (ProgressType::Page, -1),
            (ProgressType::Percent, 101),
        ] {
            assert!(matches!(
                t.log_progress(&id, kind, value, None),
                Err(DbError::InvalidInput(_))
            ));
        }
        let entry = t
            .log_progress(&id, ProgressType::Duration, 95, None)
            .unwrap();
        let session = t.current_attempt(&id).unwrap().unwrap();
        let logged = BookRepository::new(&db).get_reading_log(&id).unwrap();
        assert_eq!(logged[0].id, entry);
        assert_eq!(logged[0].session_id, Some(session.id));

        t.delete_progress(&entry).unwrap();
        assert!(
            BookRepository::new(&db)
                .get_reading_log(&id)
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            t.delete_progress(&entry),
            Err(DbError::NotFound(_))
        ));
        assert!(
            ops(&db)
                .iter()
                .any(|(e, o, f)| *e == EntityType::Progress && *o == OpType::Delete && f.is_none())
        );
    }

    #[test]
    fn a_backdated_reread_is_still_the_current_attempt() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Dune", ReadingStatus::WantToRead, Some(600));
        t.start(&id, Some(day(2026, 3, 1))).unwrap();
        t.finish(
            &id,
            FinishInput {
                at: Some(day(2026, 3, 20)),
                ..Default::default()
            },
        )
        .unwrap();
        // Read again, backdated before the previous finish.
        t.start(&id, Some(day(2026, 3, 5))).unwrap();
        t.log_progress(&id, ProgressType::Page, 100, None).unwrap();
        let open = t.current_attempt(&id).unwrap().unwrap();
        assert!(open.finished_at.is_none());
        assert_eq!(open.started_at, Some(day(2026, 3, 5)));
        let logged = BookRepository::new(&db).get_reading_log(&id).unwrap();
        assert_eq!(logged[0].session_id, Some(open.id));
        t.finish(&id, FinishInput::default()).unwrap();
        assert_eq!(sessions(&db, &id).len(), 2, "no extra session synthesized");
    }

    #[test]
    fn legacy_progress_stays_with_its_reading() {
        let db = Database::open_in_memory().unwrap();
        seed_demo_library(&db, Utc::now().date_naive()).unwrap();
        let repo = BookRepository::new(&db);
        let details = repo.get_currently_reading_details().unwrap();
        let (book, progress, _) = &details[0];
        assert_eq!(book.title, "Project Hail Mary");
        assert_eq!(progress.as_ref().map(|p| p.value), Some(250));

        // Finish it, then read again backdated before the page-250 entry: a clean start.
        let id = book.id;
        let t = ReadingTracker::new(&db);
        let first_log = repo.get_reading_log(&id).unwrap().last().unwrap().logged_at;
        t.finish(&id, FinishInput::default()).unwrap();
        t.start(&id, Some(first_log)).unwrap();
        assert!(repo.current_page_progress(&id).unwrap().is_none());
    }

    #[test]
    fn migration_links_unlinked_progress_to_its_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        {
            let mut conn = rusqlite::Connection::open(&path).unwrap();
            crate::database::migration_runner()
                .set_target(refinery::Target::Version(20))
                .run(&mut conn)
                .unwrap();
            conn.execute_batch(
                "INSERT INTO books (id, title, status, created_at, updated_at)
                     VALUES ('b', 'Old', 'reading', '2025-01-01T00:00:00+00:00', '2025-01-01T00:00:00+00:00');
                 INSERT INTO reading_sessions (id, book_id, started_at, finished_at, created_at)
                     VALUES ('s1', 'b', '2025-01-01T00:00:00+00:00', '2025-01-31T00:00:00+00:00', '2025-01-01T00:00:00+00:00'),
                            ('s2', 'b', '2025-03-01T00:00:00+00:00', NULL, '2025-03-01T00:00:00+00:00');
                 INSERT INTO reading_progress (id, book_id, progress_type, value, logged_at, created_at)
                     VALUES ('p1', 'b', 'page', 50, '2025-01-10T00:00:00+00:00', '2025-01-10T00:00:00+00:00'),
                            ('p2', 'b', 'page', 20, '2025-03-05T00:00:00+00:00', '2025-03-05T00:00:00+00:00'),
                            ('p3', 'b', 'page', 9, '2024-06-01T00:00:00+00:00', '2024-06-01T00:00:00+00:00');",
            )
            .unwrap();
        }
        let db = Database::open_existing(&path).unwrap();
        let link = |id: &str| -> Option<String> {
            db.conn
                .query_row(
                    "SELECT session_id FROM reading_progress WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(link("p1").as_deref(), Some("s1"));
        assert_eq!(link("p2").as_deref(), Some("s2"));
        assert_eq!(link("p3"), None, "outside every session");
    }

    #[test]
    fn a_reading_book_without_sessions_keeps_its_progress() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let repo = BookRepository::new(&db);
        let id = add(&db, "Legacy", ReadingStatus::Reading, Some(300));
        let mut old = ReadingProgress::new(id, ProgressType::Page, 40);
        old.logged_at = day(2026, 1, 5);
        repo.log_progress(&old).unwrap();
        assert_eq!(
            repo.current_page_progress(&id).unwrap().map(|p| p.value),
            Some(40)
        );

        t.log_progress(&id, ProgressType::Page, 60, None).unwrap();
        let s = sessions(&db, &id);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].started_at, Some(day(2026, 1, 5)));
        assert!(
            repo.get_reading_log(&id)
                .unwrap()
                .iter()
                .all(|p| p.session_id == Some(s[0].id))
        );
        assert_eq!(
            repo.current_page_progress(&id).unwrap().map(|p| p.value),
            Some(60)
        );
    }

    #[test]
    fn a_backdated_finish_adopts_only_earlier_progress() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let repo = BookRepository::new(&db);
        let log = |id: &Uuid, value: i32, at: DateTime<Utc>| {
            let mut p = ReadingProgress::new(*id, ProgressType::Page, value);
            p.logged_at = at;
            repo.log_progress(&p).unwrap();
        };
        // Earlier and later entries: only the earlier one joins the finished reading.
        let mixed = add(&db, "Mixed", ReadingStatus::Reading, None);
        log(&mixed, 10, day(2026, 1, 5));
        log(
            &mixed,
            15,
            Utc.with_ymd_and_hms(2026, 1, 20, 9, 0, 0).unwrap(),
        );
        log(
            &mixed,
            20,
            Utc.with_ymd_and_hms(2026, 1, 20, 18, 0, 0).unwrap(),
        );
        log(&mixed, 90, day(2026, 2, 5));
        t.finish(
            &mixed,
            FinishInput {
                at: Some(Utc.with_ymd_and_hms(2026, 1, 20, 12, 0, 0).unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        let s = sessions(&db, &mixed);
        assert_eq!((s.len(), s[0].started_at), (1, Some(day(2026, 1, 5))));
        assert_eq!(
            s[0].finished_at,
            Some(Utc.with_ymd_and_hms(2026, 1, 20, 18, 0, 0).unwrap()),
            "the finish isn't before the day's last entry"
        );
        let linked: Vec<(i32, Option<Uuid>)> = repo
            .get_reading_log(&mixed)
            .unwrap()
            .iter()
            .map(|p| (p.value, p.session_id))
            .collect();
        assert_eq!(
            linked,
            [
                (90, None),
                (20, Some(s[0].id)),
                (15, Some(s[0].id)),
                (10, Some(s[0].id))
            ]
        );

        // Progress already in the reading on a later day: the finish can't be earlier.
        let early = add(&db, "Early", ReadingStatus::WantToRead, None);
        t.start(&early, Some(day(2026, 1, 1))).unwrap();
        t.log_progress(&early, ProgressType::Page, 5, None).unwrap(); // today
        assert!(matches!(
            t.finish(&early, FinishInput { at: Some(day(2026, 1, 2)), ..Default::default() }),
            Err(DbError::InvalidInput(m)) if m.contains("logged progress")
        ));

        // Only later entries: a completed reading on the finish date.
        let later = add(&db, "Later", ReadingStatus::Reading, None);
        log(&later, 50, day(2026, 3, 1));
        t.finish(
            &later,
            FinishInput {
                at: Some(day(2026, 2, 1)),
                ..Default::default()
            },
        )
        .unwrap();
        let s = sessions(&db, &later);
        assert_eq!(s[0].started_at, Some(day(2026, 2, 1)));
        assert_eq!(repo.get_reading_log(&later).unwrap()[0].session_id, None);
    }

    #[test]
    fn a_same_day_finish_after_a_late_start_is_accepted() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Short", ReadingStatus::WantToRead, None);
        let start = Utc.with_ymd_and_hms(2026, 2, 3, 18, 0, 0).unwrap();
        t.start(&id, Some(start)).unwrap();
        t.finish(
            &id,
            FinishInput {
                at: Some(Utc.with_ymd_and_hms(2026, 2, 3, 12, 0, 0).unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(sessions(&db, &id)[0].finished_at, Some(start));
    }

    #[test]
    fn a_panic_or_nested_failure_rolls_back_only_the_action() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Dune", ReadingStatus::WantToRead, None);

        // A panic after a write: the guard rolls back and the connection is usable.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: Result<(), DbError> = t.atomically(|| {
                t.set_status_row(&id, ReadingStatus::Reading)?;
                panic!("boom");
            });
        }));
        assert!(result.is_err());
        assert!(db.conn.is_autocommit());
        assert_eq!(status(&db, &id), ReadingStatus::WantToRead);

        // Inside a caller's transaction, a failed action keeps the caller's earlier work.
        let other = add(&db, "Other", ReadingStatus::WantToRead, None);
        db.conn.execute_batch("BEGIN").unwrap();
        db.conn
            .execute(
                "UPDATE books SET title = 'Renamed' WHERE id = ?1",
                [other.to_string()],
            )
            .unwrap();
        assert!(t.set_status(&id, ReadingStatus::Read).is_err());
        db.conn.execute_batch("COMMIT").unwrap();
        assert_eq!(
            BookRepository::new(&db).get_book(&other).unwrap().title,
            "Renamed"
        );
        assert_eq!(status(&db, &id), ReadingStatus::WantToRead);
    }

    #[test]
    fn the_first_log_of_a_sessionless_book_falls_in_its_reading() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Legacy", ReadingStatus::Reading, None);
        t.log_progress(&id, ProgressType::Percent, 10, None)
            .unwrap();
        let session = t.current_attempt(&id).unwrap().unwrap();
        let entry = &BookRepository::new(&db).get_reading_log(&id).unwrap()[0];
        assert!(session.started_at.is_some_and(|s| s <= entry.logged_at));
        assert_eq!(entry.session_id, Some(session.id));
    }

    #[test]
    fn a_failed_action_leaves_nothing_behind() {
        let db = db_with_device();
        let t = ReadingTracker::new(&db);
        let id = add(&db, "Dune", ReadingStatus::WantToRead, None);
        // Make op emission fail after the session and status writes.
        db.conn
            .execute_batch("ALTER TABLE sync_ops RENAME TO sync_ops_gone")
            .unwrap();
        assert!(t.start(&id, None).is_err());
        db.conn
            .execute_batch("ALTER TABLE sync_ops_gone RENAME TO sync_ops")
            .unwrap();
        assert_eq!(status(&db, &id), ReadingStatus::WantToRead);
        assert!(sessions(&db, &id).is_empty());
        assert!(db.conn.is_autocommit(), "the savepoint was released");
    }

    #[test]
    fn finishing_the_demo_reading_book_counts_this_year() {
        let db = Database::open_in_memory().unwrap();
        let today = Utc::now().date_naive();
        seed_demo_library(&db, today).unwrap();
        let id: String = db
            .conn
            .query_row(
                "SELECT id FROM books WHERE title = 'Project Hail Mary'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let id = Uuid::parse_str(&id).unwrap();
        let t = ReadingTracker::new(&db);
        let open = t.current_attempt(&id).unwrap().unwrap();
        t.finish(&id, FinishInput::default()).unwrap();
        let closed = t.current_attempt(&id).unwrap().unwrap();
        assert_eq!(open.id, closed.id, "the open session is the one finished");
        let first: NaiveDate = closed.finished_at.unwrap().date_naive();
        assert_eq!(first.year(), today.year());
    }
}
