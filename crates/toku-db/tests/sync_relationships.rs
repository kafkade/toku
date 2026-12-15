//! Relationship sync (#286): each row of the mutation matrix (`docs/sync-mutation-matrix.md`)
//! round-trips between two devices, and racing writes to identifiers and shelves agree.

mod common;

use common::{Device, Rng, assert_converged};
use toku_core::{Author, ContributorRole, SyncOp};
use toku_db::{
    BookRepository, Database, LibraryIo, NewBook, NewBookSource, RestoreMode, SyncRepository,
    add_book_full, backfill_sync_ops,
};
use uuid::Uuid;

/// Hand every new op of `from` to `to` (in a shuffled order) and back.
fn exchange(a: &mut Device, b: &mut Device, relay: &mut Vec<SyncOp>, rng: &mut Rng) {
    a.push(relay);
    b.push(relay);
    a.pull_all(relay, rng);
    b.pull_all(relay, rng);
}

fn pair() -> (Device, Device, Vec<SyncOp>, Rng) {
    (Device::new("a"), Device::new("b"), Vec::new(), Rng::new(29))
}

fn count(db: &Database, sql: &str) -> i64 {
    db.conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn provenance_source(db: &Database, book: Uuid, field: &str) -> Option<String> {
    db.conn
        .query_row(
            "SELECT source FROM metadata_provenance WHERE book_id = ?1 AND field_name = ?2",
            [book.to_string(), field.to_string()],
            |r| r.get(0),
        )
        .ok()
}

fn dune() -> NewBook {
    NewBook {
        title: "Dune".to_string(),
        authors: vec!["Frank Herbert".to_string(), "Brian Herbert".to_string()],
        isbns: vec!["9780441172719".to_string()],
        source: NewBookSource::OpenLibrary,
        ..Default::default()
    }
}

#[test]
fn add_syncs_authors_in_order_both_isbn_forms_and_search() {
    let (mut a, mut b, mut relay, mut rng) = pair();
    let book = add_book_full(&a.db, &dune()).unwrap().book_id;
    exchange(&mut a, &mut b, &mut relay, &mut rng);
    assert_converged(&[&a, &b], "add");

    let authors: Vec<String> = BookRepository::new(&b.db)
        .get_book_authors(&book)
        .unwrap()
        .into_iter()
        .map(|(author, _)| author.name)
        .collect();
    assert_eq!(authors, ["Frank Herbert", "Brian Herbert"]);
    assert_eq!(
        BookRepository::new(&b.db)
            .get_book_isbns(&book)
            .unwrap()
            .len(),
        2,
        "ISBN-13 and ISBN-10"
    );
    let hits = toku_db::find_owned_isbns(&b.db, &["0441172717".to_string()]).unwrap();
    assert_eq!(hits.get("0441172717"), Some(&book));
    let search: String =
        b.db.conn
            .query_row("SELECT search_text FROM books", [], |r| r.get(0))
            .unwrap();
    assert!(search.contains("Brian Herbert"), "{search}");
    // Where a field came from stays the adding device's; a peer records that it synced.
    assert_eq!(
        provenance_source(&a.db, book, "authors").as_deref(),
        Some("open_library")
    );
    assert_eq!(
        provenance_source(&b.db, book, "authors").as_deref(),
        Some("sync")
    );
    assert_eq!(
        provenance_source(&b.db, book, "isbns").as_deref(),
        Some("sync")
    );
}

#[test]
fn shelf_and_author_edits_round_trip() {
    let (mut a, mut b, mut relay, mut rng) = pair();
    let book = add_book_full(&a.db, &dune()).unwrap().book_id;
    exchange(&mut a, &mut b, &mut relay, &mut rng);

    let repo_a = BookRepository::new(&a.db);
    repo_a.add_book_to_shelf(&book, "Favorites").unwrap();
    repo_a.add_book_to_shelf(&book, "Later").unwrap();
    repo_a.create_shelf("Empty").unwrap();
    repo_a
        .add_book_author(
            &Author::new("Kevin J. Anderson"),
            &book,
            ContributorRole::Editor,
            2,
        )
        .unwrap();
    exchange(&mut a, &mut b, &mut relay, &mut rng);
    assert_converged(&[&a, &b], "shelves and authors added");
    assert_eq!(count(&b.db, "SELECT COUNT(*) FROM book_shelves"), 2);
    assert_eq!(count(&b.db, "SELECT COUNT(*) FROM shelves"), 3);

    // Edits on the other device come back.
    let repo_b = BookRepository::new(&b.db);
    repo_b.remove_book_from_shelf(&book, "Later").unwrap();
    repo_b.delete_shelf("Empty").unwrap();
    exchange(&mut a, &mut b, &mut relay, &mut rng);
    assert_converged(&[&a, &b], "shelf edits");
    assert_eq!(count(&a.db, "SELECT COUNT(*) FROM book_shelves"), 1);
    assert_eq!(count(&a.db, "SELECT COUNT(*) FROM shelves"), 2);
}

#[test]
fn a_deleted_shelf_comes_back_empty_when_made_again() {
    let (mut a, mut b, mut relay, _) = pair();
    let book = add_book_full(&a.db, &dune()).unwrap().book_id;
    let repo_a = BookRepository::new(&a.db);
    repo_a.add_book_to_shelf(&book, "Favorites").unwrap();
    repo_a.delete_shelf("Favorites").unwrap();
    repo_a.create_shelf("Favorites").unwrap();
    // b gets them newest first.
    a.push(&mut relay);
    for op in relay.iter().rev() {
        b.receive(op);
    }
    assert_converged(&[&a, &b], "shelf deleted and made again");
    assert_eq!(count(&b.db, "SELECT COUNT(*) FROM shelves"), 1);
    assert_eq!(count(&b.db, "SELECT COUNT(*) FROM book_shelves"), 0);
}

#[test]
fn a_membership_added_while_the_shelf_was_deleted_elsewhere_agrees() {
    let (mut a, mut b, mut relay, mut rng) = pair();
    let book = add_book_full(&a.db, &dune()).unwrap().book_id;
    BookRepository::new(&a.db)
        .add_book_to_shelf(&book, "Favorites")
        .unwrap();
    exchange(&mut a, &mut b, &mut relay, &mut rng);
    BookRepository::new(&a.db)
        .delete_shelf("Favorites")
        .unwrap();
    BookRepository::new(&b.db)
        .add_book_to_shelf(&book, "Later")
        .unwrap();
    BookRepository::new(&b.db)
        .remove_book_from_shelf(&book, "Favorites")
        .unwrap();
    BookRepository::new(&b.db)
        .add_book_to_shelf(&book, "Favorites")
        .unwrap();
    exchange(&mut a, &mut b, &mut relay, &mut rng);
    assert_converged(&[&a, &b], "membership vs shelf delete");
}

#[test]
fn deleting_a_book_hands_its_isbn_to_the_book_that_replaces_it() {
    let (mut a, mut b, mut relay, _) = pair();
    let old = add_book_full(&a.db, &dune()).unwrap().book_id;
    BookRepository::new(&a.db).delete_book(&old).unwrap();
    let new = add_book_full(&a.db, &dune()).unwrap().book_id;
    assert_ne!(old, new);
    a.push(&mut relay);
    // Every order agrees: newest first, then oldest first.
    let mut c = Device::new("c");
    for op in relay.iter().rev() {
        b.receive(op);
    }
    for op in &relay {
        c.receive(op);
    }
    assert_converged(&[&a, &b, &c], "isbn handover");
    let hits = toku_db::find_owned_isbns(&b.db, &["9780441172719".to_string()]).unwrap();
    assert_eq!(hits.get("9780441172719"), Some(&new));
}

#[test]
fn two_devices_giving_one_isbn_to_different_books_agree_on_its_owner() {
    let (mut a, mut b, mut relay, mut rng) = pair();
    // Offline, each device adds its own copy.
    add_book_full(&a.db, &dune()).unwrap();
    add_book_full(&b.db, &dune()).unwrap();
    exchange(&mut a, &mut b, &mut relay, &mut rng);
    assert_converged(&[&a, &b], "isbn race");
    assert_eq!(count(&a.db, "SELECT COUNT(*) FROM isbns"), 2);
    assert_eq!(
        count(&a.db, "SELECT COUNT(DISTINCT book_id) FROM isbns"),
        1,
        "both forms stay together"
    );
}

#[test]
fn two_books_with_one_goodreads_id_agree_without_breaking_its_uniqueness() {
    let (mut a, mut b, mut relay, mut rng) = pair();
    for d in [&a, &b] {
        let book = toku_core::Book::new("Dune");
        BookRepository::new(&d.db).create_book(&book).unwrap();
        d.db.conn
            .execute(
                "UPDATE books SET goodreads_id = '3' WHERE id = ?1",
                [book.id.to_string()],
            )
            .unwrap();
        SyncRepository::new(&d.db)
            .emit_local_op(
                toku_core::EntityType::BookIdentifier,
                book.id,
                toku_core::OpType::Create,
                Some(toku_db::identifier_op_fields("goodreads", "3")),
            )
            .unwrap();
    }
    exchange(&mut a, &mut b, &mut relay, &mut rng);
    assert_converged(&[&a, &b], "goodreads id race");
    assert_eq!(
        count(&a.db, "SELECT COUNT(*) FROM books WHERE goodreads_id = '3'"),
        1
    );
}

/// A library made before sync, as enrolled: every relationship is backfilled once.
fn library_without_sync() -> (Database, Uuid) {
    let db = Database::open_in_memory().unwrap();
    let book = add_book_full(&db, &dune()).unwrap().book_id;
    let repo = BookRepository::new(&db);
    repo.add_book_to_shelf(&book, "Favorites").unwrap();
    repo.create_shelf("Empty").unwrap();
    repo.create_smart_shelf(
        "Long reads",
        &toku_core::SmartFilter::parse("pages:>500").unwrap(),
    )
    .unwrap();
    db.conn
        .execute(
            "UPDATE books SET goodreads_id = '3' WHERE id = ?1",
            [book.to_string()],
        )
        .unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM sync_ops"), 0);
    (db, book)
}

#[test]
fn enrolling_backfills_every_relationship_once() {
    let (db, book) = library_without_sync();
    let mut a = Device {
        db,
        seen: Default::default(),
    };
    SyncRepository::new(&a.db)
        .get_or_create_device("a")
        .unwrap();
    let counts = backfill_sync_ops(&a.db).unwrap();
    assert_eq!(
        (
            counts.authors,
            counts.identifiers,
            counts.shelves,
            counts.memberships
        ),
        (2, 3, 3, 1),
        "{counts:?}"
    );
    assert_eq!(backfill_sync_ops(&a.db).unwrap().total(), 0, "idempotent");

    let (_, mut b, mut relay, mut rng) = pair();
    exchange(&mut a, &mut b, &mut relay, &mut rng);
    assert_converged(&[&a, &b], "enroll");
    let goodreads: Option<String> =
        b.db.conn
            .query_row(
                "SELECT goodreads_id FROM books WHERE id = ?1",
                [book.to_string()],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(goodreads.as_deref(), Some("3"));
}

#[test]
fn a_restore_writes_no_ops_and_enrolling_afterwards_syncs_it_all() {
    let (source, _) = library_without_sync();
    let data = LibraryIo::new(&source).export_library().unwrap();

    let restored = Database::open_in_memory().unwrap();
    LibraryIo::new(&restored)
        .restore_library(&data, RestoreMode::Replace)
        .unwrap();
    assert_eq!(count(&restored, "SELECT COUNT(*) FROM sync_ops"), 0);

    let mut a = Device {
        db: restored,
        seen: Default::default(),
    };
    SyncRepository::new(&a.db)
        .get_or_create_device("a")
        .unwrap();
    backfill_sync_ops(&a.db).unwrap();
    let (_, mut b, mut relay, mut rng) = pair();
    exchange(&mut a, &mut b, &mut relay, &mut rng);
    assert_converged(&[&a, &b], "restore then enroll");
    assert_eq!(count(&b.db, "SELECT COUNT(*) FROM shelves"), 3);
}

#[test]
fn a_metadata_edit_with_authors_tags_and_shelves_round_trips() {
    let (mut a, mut b, mut relay, mut rng) = pair();
    let book = add_book_full(&a.db, &dune()).unwrap().book_id;
    BookRepository::new(&a.db)
        .add_tag_to_book(&book, "desert")
        .unwrap();
    exchange(&mut a, &mut b, &mut relay, &mut rng);

    let edit: toku_db::BookEdit = serde_json::from_value(serde_json::json!({
        "title": "Dune (Deluxe)",
        "page_count": 896,
        "authors": [{"name": "Frank Herbert"}, {"name": "John Schoenherr", "role": "illustrator"}],
    }))
    .unwrap();
    toku_db::update_book_metadata(&b.db, &book, &edit).unwrap();
    toku_db::set_book_tags(&b.db, &book, &["classic".to_string()]).unwrap();
    toku_db::set_book_shelves(&b.db, &book, &["Favorites".to_string()]).unwrap();
    exchange(&mut a, &mut b, &mut relay, &mut rng);
    assert_converged(&[&a, &b], "edit");

    let repo = BookRepository::new(&a.db);
    assert_eq!(repo.get_book(&book).unwrap().title, "Dune (Deluxe)");
    let authors: Vec<String> = repo
        .get_book_authors(&book)
        .unwrap()
        .into_iter()
        .map(|(author, _)| author.name)
        .collect();
    assert_eq!(
        authors,
        ["Frank Herbert", "John Schoenherr"],
        "Brian Herbert removed"
    );
    assert_eq!(count(&a.db, "SELECT COUNT(*) FROM book_tags"), 1);
    assert_eq!(count(&a.db, "SELECT COUNT(*) FROM book_shelves"), 1);
    assert_eq!(count(&a.db, "SELECT COUNT(*) FROM sync_conflicts"), 0);
}

/// Notes and reviews written before sync was turned on (a Goodreads import adds them, #293)
/// are backfilled once on enrollment and reach the other device; deleted ones aren't sent.
#[test]
fn sync_backfill_includes_notes_and_reviews() {
    let db = Database::open_in_memory().unwrap();
    let book = toku_core::Book::new("Dune");
    BookRepository::new(&db).create_book(&book).unwrap();
    let (note, review, gone) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    toku_db::insert_note(&db, &note, &book.id, "Reread before the film.").unwrap();
    toku_db::insert_review(&db, &review, &book.id, "Amazing book.").unwrap();
    toku_db::insert_note(&db, &gone, &book.id, "Deleted.").unwrap();
    db.conn
        .execute(
            "UPDATE notes SET deleted_at = '2024-01-01T00:00:00+00:00' WHERE id = ?1",
            [gone.to_string()],
        )
        .unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM sync_ops"), 0);

    let mut a = Device {
        db,
        seen: Default::default(),
    };
    SyncRepository::new(&a.db)
        .get_or_create_device("a")
        .unwrap();
    let counts = backfill_sync_ops(&a.db).unwrap();
    assert_eq!((counts.notes, counts.reviews), (1, 1), "{counts:?}");
    assert_eq!(backfill_sync_ops(&a.db).unwrap().total(), 0, "idempotent");

    let (_, mut b, mut relay, mut rng) = pair();
    exchange(&mut a, &mut b, &mut relay, &mut rng);
    let rows = |db: &Database, sql: &str| -> Vec<String> {
        let mut stmt = db.conn.prepare(sql).unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        rows(&b.db, "SELECT id || ' ' || content FROM notes"),
        [format!("{note} Reread before the film.")]
    );
    assert_eq!(
        rows(&b.db, "SELECT id || ' ' || content FROM reviews"),
        [format!("{review} Amazing book.")]
    );
}
