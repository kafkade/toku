//! Migration V26 (lossless Goodreads import, ADR-018) keeps every reading session and every
//! progress entry's link to its session, although it rebuilds `reading_sessions` while foreign
//! keys are on (dropping the old table would otherwise null `reading_progress.session_id`).

use rusqlite::Connection;
use toku_db::Database;

mod embedded {
    refinery::embed_migrations!("migrations");
}

fn rows(conn: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = conn.prepare(sql).unwrap();
    let n = stmt.column_count();
    stmt.query_map([], |r| {
        (0..n)
            .map(|i| {
                r.get::<_, Option<String>>(i)
                    .map(|v| v.unwrap_or_else(|| "∅".into()))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|v| v.join(" | "))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

const SESSIONS: &str = "SELECT id, book_id, started_at, finished_at, CAST(start_page AS TEXT),
    CAST(end_page AS TEXT), CAST(rating AS TEXT), notes, created_at
    FROM reading_sessions ORDER BY id";
const PROGRESS: &str = "SELECT id, session_id FROM reading_progress ORDER BY id";

#[test]
fn v26_keeps_sessions_and_progress_links() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("toku.db");

    // A library at V25, written the way `Database::open` writes it (foreign keys on).
    let (sessions, progress) = {
        let mut conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        embedded::migrations::runner()
            .set_target(refinery::Target::Version(25))
            .run(&mut conn)
            .unwrap();
        conn.execute_batch(
            "INSERT INTO books (id, title, created_at, updated_at)
                 VALUES ('b1', 'Dune', '2024-01-01T00:00:00Z', '2024-01-01T00:00:00Z');
             INSERT INTO reading_sessions (id, book_id, started_at, finished_at, start_page,
                 end_page, rating, notes, created_at)
             VALUES ('s1', 'b1', '2024-01-02T00:00:00Z', '2024-02-01T00:00:00Z', 1, 896, 9,
                     'Great ending.', '2024-01-02T00:00:00Z'),
                    ('s2', 'b1', '2024-03-01T00:00:00Z', NULL, NULL, NULL, NULL, NULL,
                     '2024-03-01T00:00:00Z');
             INSERT INTO reading_progress (id, book_id, session_id, progress_type, value,
                 logged_at, created_at)
             VALUES ('p1', 'b1', 's1', 'page', 100, '2024-01-10T00:00:00Z', '2024-01-10T00:00:00Z'),
                    ('p2', 'b1', 's2', 'page', 50, '2024-03-02T00:00:00Z', '2024-03-02T00:00:00Z'),
                    ('p3', 'b1', NULL, 'page', 10, '2023-12-01T00:00:00Z', '2023-12-01T00:00:00Z');",
        )
        .unwrap();
        (rows(&conn, SESSIONS), rows(&conn, PROGRESS))
    };
    assert_eq!(progress, ["p1 | s1", "p2 | s2", "p3 | ∅"]);

    let db = Database::open(&path).unwrap();

    assert_eq!(rows(&db.conn, SESSIONS), sessions);
    assert_eq!(rows(&db.conn, PROGRESS), progress);
    assert_eq!(
        rows(
            &db.conn,
            "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'reading_sessions'
             AND name NOT LIKE 'sqlite_%'"
        ),
        ["idx_reading_sessions_book"]
    );
    let fk_violations: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_violations, 0);

    // The start is now optional, and the new book columns exist with their check.
    db.conn
        .execute(
            "INSERT INTO reading_sessions (id, book_id, started_at, finished_at, created_at)
             VALUES ('s3', 'b1', NULL, '2023-06-01T12:00:00Z', '2023-06-01T12:00:00Z')",
            [],
        )
        .unwrap();
    db.conn
        .execute(
            "UPDATE books SET publisher = 'Ace', read_count = 2 WHERE id = 'b1'",
            [],
        )
        .unwrap();
    assert!(
        db.conn
            .execute("UPDATE books SET read_count = 0 WHERE id = 'b1'", [])
            .is_err()
    );
    // Deleting a book still removes its sessions (the rebuilt table keeps ON DELETE CASCADE).
    db.conn.execute("DELETE FROM reading_progress", []).unwrap();
    db.conn
        .execute("DELETE FROM books WHERE id = 'b1'", [])
        .unwrap();
    assert!(rows(&db.conn, SESSIONS).is_empty());
}
