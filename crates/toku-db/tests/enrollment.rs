//! Sync enrollment persistence (#273): the V27 table, one transaction per transition, and
//! enrollment staying out of backups.

use toku_core::Book;
use toku_core::sync_enrollment::{Enrollment, Event, State};
use toku_db::{
    BookRepository, Database, LibraryIo, apply_enrollment_event, library_has_books, load_enrollment,
};

fn db() -> Database {
    Database::open_in_memory().unwrap()
}

fn add_book(db: &Database, title: &str) -> uuid::Uuid {
    let book = Book::new(title);
    let id = book.id;
    BookRepository::new(db).create_book(&book).unwrap();
    id
}

#[test]
fn absent_row_is_off() {
    let db = db();
    let rows: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM sync_enrollment", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0);
    assert_eq!(load_enrollment(&db).unwrap(), Enrollment::default());
}

#[test]
fn migration_keeps_an_existing_library_and_starts_off() {
    let db = db();
    let id = add_book(&db, "Dune");
    assert_eq!(load_enrollment(&db).unwrap().state, State::Off);
    assert_eq!(
        BookRepository::new(&db).get_book(&id).unwrap().title,
        "Dune"
    );
}

#[test]
fn applying_an_event_persists_the_next_state() {
    let db = db();
    let applied = apply_enrollment_event(&db, &Event::TurnOn, None).unwrap();
    assert_eq!(applied.outcome.next.state, State::Checking);
    assert_eq!(load_enrollment(&db).unwrap().state, State::Checking);
}

#[test]
fn transition_is_atomic() {
    let db = db();
    // Make every write to the table fail after the transition is computed.
    db.conn
        .execute_batch(
            "CREATE TEMP TRIGGER fail_enrollment_insert BEFORE INSERT ON sync_enrollment
             BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        )
        .unwrap();
    assert!(apply_enrollment_event(&db, &Event::TurnOn, None).is_err());
    assert_eq!(load_enrollment(&db).unwrap(), Enrollment::default());
}

#[test]
fn constraints_reject_values_outside_the_data_model() {
    let db = db();
    let insert = |sql: &str| db.conn.execute(sql, []);
    assert!(
        insert("INSERT INTO sync_enrollment (id, state, updated_at) VALUES (1, 'bogus', 'x')")
            .is_err()
    );
    assert!(insert("INSERT INTO sync_enrollment (id, state, environment, updated_at) VALUES (1, 'off', 'staging', 'x')").is_err());
    assert!(insert("INSERT INTO sync_enrollment (id, state, pause_reason, updated_at) VALUES (1, 'paused', 'bored', 'x')").is_err());
    assert!(insert("INSERT INTO sync_enrollment (id, state) VALUES (1, 'off')").is_err());
    assert!(
        insert("INSERT INTO sync_enrollment (id, state, updated_at) VALUES (1, 'off', 'x')")
            .is_ok()
    );
    assert!(
        insert("INSERT INTO sync_enrollment (id, state, updated_at) VALUES (2, 'off', 'x')")
            .is_err()
    );
}

#[test]
fn enrollment_is_not_in_the_canonical_backup() {
    let db = db();
    add_book(&db, "Dune");
    apply_enrollment_event(&db, &Event::TurnOn, None).unwrap();
    let data = LibraryIo::new(&db).export_library().unwrap();
    let json = serde_json::to_string(&data).unwrap();
    assert!(!json.contains("sync_enrollment"));
    assert!(!json.contains("checking"));
}

/// R-11: only live books make a library "populated"; deleted ones don't block joining.
#[test]
fn library_has_books_ignores_deleted_books() {
    let db = db();
    assert!(!library_has_books(&db).unwrap());
    let gone = add_book(&db, "Deleted");
    assert!(BookRepository::new(&db).delete_book(&gone).unwrap());
    assert!(!library_has_books(&db).unwrap());
    add_book(&db, "Dune");
    assert!(library_has_books(&db).unwrap());
}

/// FR-011, research R10: turning off keeps the last bound library across a reopen, so turning
/// on again can rejoin it.
#[test]
fn turning_off_keeps_the_last_bound_library() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let library = "0b0b0b0b-0b0b-0b0b-0b0b-0b0b0b0b0b0b";
    {
        let db = Database::open(&path).unwrap();
        db.conn
            .execute(
                "INSERT INTO sync_enrollment (id, state, library_id, account_id, environment,
                     check_value, kit_confirmed_at, updated_at)
                 VALUES (1, 'enrolled', ?1, '_alice', 'production', 'kc1.x',
                     '2026-12-22T10:00:00Z', '2026-12-22T10:00:00Z')",
                [library],
            )
            .unwrap();
        let applied = apply_enrollment_event(&db, &Event::TurnOff, None).unwrap();
        assert_eq!(applied.outcome.next.state, State::Off);
    }
    let db = Database::open(&path).unwrap();
    let off = load_enrollment(&db).unwrap();
    assert_eq!(off.state, State::Off);
    assert_eq!(
        off.library_id.map(|l| l.to_string()).as_deref(),
        Some(library)
    );
    assert_eq!(off.check_value.as_deref(), Some("kc1.x"));
    let on = apply_enrollment_event(&db, &Event::TurnOn, None).unwrap();
    assert_eq!(on.outcome.next.library_id, off.library_id);
}
