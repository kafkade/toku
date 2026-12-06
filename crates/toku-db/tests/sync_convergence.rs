//! Order-independent sync merge (#284): every device that has received the same set of ops
//! holds the same library, whatever order (and however many times) the ops arrived in.
//!
//! The simulation drives real domain actions (`ReadingTracker`, `BookRepository`) on several
//! devices and delivers each device's ops to the others as random subsets in random order,
//! duplicates included. At the end every device has every op, and all must agree.

use std::collections::BTreeSet;

use toku_core::{EntityType, OpType, ProgressType, ReadingStatus, SyncOp, TagType};
use toku_db::{
    BookRepository, ConflictKeep, Database, FinishInput, ReadingTracker, SyncRepository,
};
use uuid::Uuid;

/// Small deterministic PRNG (xorshift64*), so failures replay from their seed.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i + 1);
            items.swap(i, j);
        }
    }
}

struct Device {
    db: Database,
    /// Ops this device has received from the others.
    seen: BTreeSet<Uuid>,
}

impl Device {
    fn new(name: &str) -> Self {
        let db = Database::open_in_memory().unwrap();
        SyncRepository::new(&db).get_or_create_device(name).unwrap();
        Self {
            db,
            seen: BTreeSet::new(),
        }
    }

    fn sync(&self) -> SyncRepository<'_> {
        SyncRepository::new(&self.db)
    }

    /// This device's new ops, handed to the relay.
    fn push(&mut self, relay: &mut Vec<SyncOp>) {
        let ops = self.sync().get_unpushed_ops().unwrap();
        let ids: Vec<Uuid> = ops.iter().map(|o| o.op_id).collect();
        self.sync().mark_ops_pushed(&ids).unwrap();
        for op in ops {
            self.seen.insert(op.op_id);
            relay.push(op);
        }
    }

    fn receive(&mut self, op: &SyncOp) {
        self.sync().apply_remote_op(op).unwrap();
        self.seen.insert(op.op_id);
    }

    /// Deliver some unseen relay ops in random order (sometimes again, as a duplicate).
    fn pull_some(&mut self, relay: &[SyncOp], rng: &mut Rng) {
        let mut ops: Vec<&SyncOp> = relay
            .iter()
            .filter(|o| (!self.seen.contains(&o.op_id) || rng.chance(5)) && rng.chance(60))
            .collect();
        rng.shuffle(&mut ops);
        for op in ops {
            self.receive(op);
        }
    }

    fn pull_all(&mut self, relay: &[SyncOp], rng: &mut Rng) {
        let mut ops: Vec<&SyncOp> = relay.iter().collect();
        rng.shuffle(&mut ops);
        for op in ops {
            self.receive(op);
        }
    }

    fn rows(&self, sql: &str) -> Vec<String> {
        let mut stmt = self.db.conn.prepare(sql).unwrap();
        let n = stmt.column_count();
        stmt.query_map([], |r| {
            Ok((0..n)
                .map(|i| {
                    r.get::<_, rusqlite::types::Value>(i)
                        .map(|v| format!("{v:?}"))
                        .unwrap()
                })
                .collect::<Vec<_>>()
                .join(" | "))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    /// Everything the user sees, and the conflict list. `updated_at` and tag/row ids are local
    /// bookkeeping (a tag's id is per device; tags are matched by name).
    fn projection(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (label, sql) in [
            (
                "book",
                "SELECT id, title, subtitle, status, rating, page_count, created_at,
                        deleted_at, deleted_by_device, search_text
                 FROM books ORDER BY id",
            ),
            (
                "session",
                "SELECT id, book_id, started_at, finished_at, rating, notes, created_at
                 FROM reading_sessions ORDER BY id",
            ),
            (
                "progress",
                "SELECT id, book_id, session_id, progress_type, value, note, logged_at, created_at
                 FROM reading_progress ORDER BY id",
            ),
            (
                "tag",
                "SELECT bt.book_id, t.name, t.tag_type FROM book_tags bt
                 JOIN tags t ON t.id = bt.tag_id ORDER BY bt.book_id, lower(t.name), t.tag_type",
            ),
            (
                "tag row",
                "SELECT name, tag_type, created_at FROM tags ORDER BY lower(name), tag_type",
            ),
            (
                "conflict",
                "SELECT entity_type, entity_id, field_name, local_value, remote_value, local_hlc,
                        remote_hlc, loser_op_id, winner_op_id
                 FROM sync_conflicts WHERE resolved = 0
                 ORDER BY entity_id, field_name, loser_op_id",
            ),
        ] {
            out.extend(self.rows(sql).into_iter().map(|r| format!("{label}: {r}")));
        }
        out
    }
}

fn assert_converged(devices: &[&Device], context: &str) {
    let first = devices[0].projection();
    for (i, d) in devices.iter().enumerate().skip(1) {
        let other = d.projection();
        if other != first {
            let only_a: Vec<_> = first.iter().filter(|r| !other.contains(r)).collect();
            let only_b: Vec<_> = other.iter().filter(|r| !first.contains(r)).collect();
            panic!(
                "{context}: device 0 and {i} differ\n0 only: {only_a:#?}\n{i} only: {only_b:#?}"
            );
        }
    }
    for d in devices {
        assert_eq!(
            d.sync().count_deferred_ops().unwrap(),
            0,
            "{context}: ops left waiting"
        );
    }
}

fn random_id(db: &Database, sql: &str, rng: &mut Rng) -> Option<Uuid> {
    let mut stmt = db.conn.prepare(sql).unwrap();
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    (!ids.is_empty()).then(|| Uuid::parse_str(&ids[rng.below(ids.len())]).unwrap())
}

/// One random user action on `device`. Invalid actions for the device's current state (a
/// transition it doesn't allow, progress on a book that isn't being read) are refused by the
/// domain layer before anything is written, exactly as in the app.
fn act(device: &Device, books: &[Uuid], rng: &mut Rng) {
    let db = &device.db;
    let tracker = ReadingTracker::new(db);
    let repo = BookRepository::new(db);
    let book = books[rng.below(books.len())];
    let _ = match rng.below(12) {
        0 => tracker.start(&book, None),
        1 => tracker.finish(
            &book,
            FinishInput {
                rating: Some(rng.below(11) as i32),
                notes: rng.chance(50).then(|| format!("note {}", rng.below(100))),
                ..Default::default()
            },
        ),
        2 => {
            let status = [
                ReadingStatus::OnHold,
                ReadingStatus::Abandoned,
                ReadingStatus::WantToRead,
            ][rng.below(3)];
            tracker.set_status(&book, status)
        }
        3 | 4 => {
            let kind = [ProgressType::Page, ProgressType::Percent][rng.below(2)];
            tracker
                .log_progress(&book, kind, rng.below(100) as i32, None)
                .map(|_| ())
        }
        5 => match random_id(db, "SELECT id FROM reading_progress", rng) {
            Some(id) => tracker.delete_progress(&id),
            None => Ok(()),
        },
        6 => repo
            .update_book_rating(&book, rng.below(11) as i32)
            .map(|_| ()),
        7 | 8 => {
            let title = ["Dune", "Dune Messiah", "Children of Dune", "Arrakis"][rng.below(4)];
            device.sync().emit_local_op(
                EntityType::Book,
                book,
                OpType::Update,
                Some(serde_json::json!({ "title": title })),
            )
        }
        9 => {
            let tag = ["SciFi", "scifi", "SCIFI", "Épico", "classic"][rng.below(5)];
            repo.add_typed_tag_to_book(&book, tag, TagType::General)
        }
        10 => {
            let tag = ["SciFi", "classic", "Épico"][rng.below(3)];
            repo.remove_tag_from_book(&book, tag)
        }
        _ => {
            if rng.chance(15) {
                repo.delete_book(&book).map(|_| ())
            } else {
                Ok(())
            }
        }
    };
}

fn simulate(seed: u64, devices: usize, steps: usize) {
    let mut rng = Rng::new(seed);
    let mut relay: Vec<SyncOp> = Vec::new();
    let mut fleet: Vec<Device> = (0..devices)
        .map(|i| Device::new(&format!("device-{i}")))
        .collect();

    // Two books, created on device 0; the others may not have them when they first act.
    let repo = BookRepository::new(&fleet[0].db);
    let books: Vec<Uuid> = ["Dune", "Hyperion"]
        .iter()
        .map(|t| {
            let mut book = toku_core::Book::new(*t);
            book.page_count = Some(400);
            repo.create_book(&book).unwrap();
            book.id
        })
        .collect();
    fleet[0].push(&mut relay);

    for _ in 0..steps {
        let i = rng.below(devices);
        if rng.chance(45) {
            fleet[i].pull_some(&relay, &mut rng);
        } else {
            // A device acts only on books it has.
            let known: Vec<Uuid> = books
                .iter()
                .copied()
                .filter(|b| BookRepository::new(&fleet[i].db).get_book(b).is_ok())
                .collect();
            if !known.is_empty() {
                act(&fleet[i], &known, &mut rng);
            }
            fleet[i].push(&mut relay);
        }
    }
    for d in &mut fleet {
        d.pull_all(&relay, &mut rng);
    }
    if std::env::var_os("TOKU_SIM_STATS").is_some() {
        let count =
            |sql: &str| -> i64 { fleet[0].db.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        eprintln!(
            "seed {seed}: ops {} conflicts {} sessions {} progress {} tags {} deleted {} tombstones {}",
            relay.len(),
            count("SELECT COUNT(*) FROM sync_conflicts WHERE resolved = 0"),
            count("SELECT COUNT(*) FROM reading_sessions"),
            count("SELECT COUNT(*) FROM reading_progress"),
            count("SELECT COUNT(*) FROM book_tags"),
            count("SELECT COUNT(*) FROM books WHERE deleted_at IS NOT NULL"),
            count("SELECT COUNT(*) FROM sync_tombstones"),
        );
    }
    assert_converged(&fleet.iter().collect::<Vec<_>>(), &format!("seed {seed}"));
}

#[test]
fn devices_converge_whatever_the_delivery_order() {
    for seed in 1..=60 {
        simulate(seed, 3, 80);
    }
}

/// Every permutation-ish delivery of one op set, with duplicates, gives one state.
#[test]
fn shuffled_delivery_of_the_same_ops_gives_identical_libraries() {
    let mut rng = Rng::new(7);
    let mut relay = Vec::new();
    let mut a = Device::new("a");
    let mut b = Device::new("b");
    let book = toku_core::Book::new("Dune");
    BookRepository::new(&a.db).create_book(&book).unwrap();
    a.push(&mut relay);
    b.pull_all(&relay, &mut rng);
    for step in 0..40 {
        let d = if step % 2 == 0 { &mut a } else { &mut b };
        act(d, &[book.id], &mut rng);
        d.push(&mut relay);
    }

    let mut replicas: Vec<Device> = (0..6).map(|i| Device::new(&format!("r{i}"))).collect();
    for r in &mut replicas {
        let mut ops: Vec<&SyncOp> = relay.iter().chain(relay.iter().take(10)).collect();
        rng.shuffle(&mut ops);
        for op in ops {
            r.receive(op);
        }
    }
    assert_converged(&replicas.iter().collect::<Vec<_>>(), "replicas");
}

fn book_update(device: &Device, book: Uuid, fields: serde_json::Value) -> SyncOp {
    device
        .sync()
        .emit_local_op(EntityType::Book, book, OpType::Update, Some(fields))
        .unwrap();
    device.sync().get_unpushed_ops().unwrap().pop().unwrap()
}

fn title(db: &Database, book: Uuid) -> String {
    BookRepository::new(db)
        .get_book_including_deleted(&book)
        .unwrap()
        .title
}

/// Two devices, both with the book.
fn pair() -> (Device, Device, Uuid, Vec<SyncOp>) {
    let mut relay = Vec::new();
    let mut a = Device::new("a");
    let mut b = Device::new("b");
    let book = toku_core::Book::new("Dune");
    BookRepository::new(&a.db).create_book(&book).unwrap();
    a.push(&mut relay);
    let create = relay[0].clone();
    b.receive(&create);
    (a, b, book.id, relay)
}

#[test]
fn concurrent_edits_record_the_same_conflict_in_either_order() {
    let (a, b, book, relay) = pair();
    let from_a = book_update(&a, book, serde_json::json!({ "title": "From A" }));
    let from_b = book_update(&b, book, serde_json::json!({ "title": "From B" }));
    a.sync().apply_remote_op(&from_b).unwrap();
    b.sync().apply_remote_op(&from_a).unwrap();

    let fresh = Device::new("c");
    for op in [&from_b, &from_a, &relay[0]] {
        fresh.sync().apply_remote_op(op).unwrap();
    }
    let devices = [a, b, fresh];
    assert_converged(
        &devices.iter().collect::<Vec<_>>(),
        "concurrent title edits",
    );
    let conflicts = devices[0].sync().list_unresolved_conflicts().unwrap();
    assert_eq!(conflicts.len(), 1);
    let winner = if from_a.hlc > from_b.hlc {
        "From A"
    } else {
        "From B"
    };
    assert_eq!(title(&devices[0].db, book), winner);
    assert_eq!(conflicts[0].local_value.as_deref(), Some(winner));
}

#[test]
fn an_edit_made_after_seeing_another_is_not_a_conflict() {
    let (a, b, book, relay) = pair();
    let first = book_update(&a, book, serde_json::json!({ "title": "First" }));
    b.sync().apply_remote_op(&first).unwrap();
    let second = book_update(&b, book, serde_json::json!({ "title": "Second" }));

    // A third device gets them newest first.
    let c = Device::new("c");
    for op in [&second, &first, &relay[0]] {
        c.sync().apply_remote_op(op).unwrap();
    }
    a.sync().apply_remote_op(&second).unwrap();
    for d in [&a, &b, &c] {
        assert_eq!(title(&d.db, book), "Second");
        assert_eq!(d.sync().count_unresolved_conflicts().unwrap(), 0);
    }
}

#[test]
fn a_chain_of_edits_delivered_out_of_order_shows_no_conflict() {
    // A → B → C, each made after seeing the previous; delivered as A, C, B.
    let (a, b, book, relay) = pair();
    let c = Device::new("c");
    c.sync().apply_remote_op(&relay[0]).unwrap();
    let op_a = book_update(&a, book, serde_json::json!({ "title": "A" }));
    b.sync().apply_remote_op(&op_a).unwrap();
    let op_b = book_update(&b, book, serde_json::json!({ "title": "B" }));
    c.sync().apply_remote_op(&op_a).unwrap();
    c.sync().apply_remote_op(&op_b).unwrap();
    let op_c = book_update(&c, book, serde_json::json!({ "title": "C" }));

    let d = Device::new("d");
    for op in [&relay[0], &op_a, &op_c] {
        d.sync().apply_remote_op(op).unwrap();
    }
    // B is unknown yet but named as C's base: the A-vs-C pair isn't shown as a conflict.
    assert_eq!(d.sync().count_unresolved_conflicts().unwrap(), 0);
    d.sync().apply_remote_op(&op_b).unwrap();
    assert_eq!(d.sync().count_unresolved_conflicts().unwrap(), 0);
    assert_eq!(title(&d.db, book), "C");
}

#[test]
fn resolving_a_book_conflict_clears_it_on_every_device() {
    let (a, b, book, _) = pair();
    let from_a = book_update(&a, book, serde_json::json!({ "title": "From A" }));
    let from_b = book_update(&b, book, serde_json::json!({ "title": "From B" }));
    a.sync().apply_remote_op(&from_b).unwrap();
    b.sync().apply_remote_op(&from_a).unwrap();

    let conflict = a.sync().list_unresolved_conflicts().unwrap().remove(0);
    let loser = conflict.remote_value.clone().unwrap();
    assert!(
        a.sync()
            .resolve_conflict(&conflict.id, ConflictKeep::Remote)
            .unwrap()
    );
    assert_eq!(title(&a.db, book), loser);
    assert_eq!(a.sync().count_unresolved_conflicts().unwrap(), 0);

    let resolution = a.sync().get_unpushed_ops().unwrap().pop().unwrap();
    b.sync().apply_remote_op(&resolution).unwrap();
    assert_eq!(title(&b.db, book), loser);
    assert_eq!(b.sync().count_unresolved_conflicts().unwrap(), 0);
}

#[test]
fn an_update_that_arrives_before_its_book_waits_for_it() {
    let (a, _, book, relay) = pair();
    let edit = book_update(&a, book, serde_json::json!({ "title": "Edited" }));
    let c = Device::new("c");
    let report = c.sync().apply_remote_op(&edit).unwrap();
    assert!(matches!(
        report.outcome,
        toku_core::merge::MergeOutcome::Deferred { .. }
    ));
    assert_eq!(c.sync().count_deferred_ops().unwrap(), 1);
    let report = c.sync().apply_remote_op(&relay[0]).unwrap();
    assert_eq!(report.replayed, 1);
    assert_eq!(title(&c.db, book), "Edited");
    assert_eq!(c.sync().count_deferred_ops().unwrap(), 0);
    // Seen before: does nothing.
    assert!(c.sync().apply_remote_op(&edit).unwrap().duplicate);
}

#[test]
fn a_delete_that_arrives_before_its_create_wins() {
    let (a, _, book, relay) = pair();
    BookRepository::new(&a.db).delete_book(&book).unwrap();
    let delete = a.sync().get_unpushed_ops().unwrap().pop().unwrap();
    let c = Device::new("c");
    c.sync().apply_remote_op(&delete).unwrap();
    c.sync().apply_remote_op(&relay[0]).unwrap();
    assert!(BookRepository::new(&c.db).get_book(&book).is_err());
    assert!(
        BookRepository::new(&c.db)
            .get_book_including_deleted(&book)
            .is_ok()
    );
    assert_converged(&[&a, &c], "delete before create");
}

#[test]
fn tags_match_by_name_ignoring_ascii_case() {
    let (mut a, mut b, book, mut relay) = pair();
    BookRepository::new(&a.db)
        .add_typed_tag_to_book(&book, "SciFi", TagType::General)
        .unwrap();
    BookRepository::new(&b.db)
        .add_typed_tag_to_book(&book, "scifi", TagType::General)
        .unwrap();
    BookRepository::new(&a.db)
        .add_typed_tag_to_book(&book, "É", TagType::General)
        .unwrap();
    BookRepository::new(&b.db)
        .add_typed_tag_to_book(&book, "é", TagType::General)
        .unwrap();
    a.push(&mut relay);
    b.push(&mut relay);
    let mut rng = Rng::new(3);
    a.pull_all(&relay, &mut rng);
    b.pull_all(&relay, &mut rng);
    let devices = [a, b];
    assert_converged(&devices.iter().collect::<Vec<_>>(), "tags");
    let names: Vec<String> = BookRepository::new(&devices[0].db)
        .get_book_tags(&book)
        .unwrap()
        .into_iter()
        .map(|t| t.name)
        .collect();
    // One SciFi tag (latest spelling); É and é are different names (only ASCII folds).
    assert_eq!(names.len(), 3, "{names:?}");
}

#[test]
fn progress_link_and_delete_agree_in_any_order() {
    let mut relay = Vec::new();
    let mut a = Device::new("a");
    let mut book = toku_core::Book::new("Dune");
    book.page_count = Some(400);
    BookRepository::new(&a.db).create_book(&book).unwrap();
    let tracker = ReadingTracker::new(&a.db);
    tracker.start(&book.id, None).unwrap();
    let progress = tracker
        .log_progress(&book.id, ProgressType::Page, 50, None)
        .unwrap();
    tracker.finish(&book.id, FinishInput::default()).unwrap();
    tracker.delete_progress(&progress).unwrap();
    a.push(&mut relay);

    let mut forward = Device::new("forward");
    let mut backward = Device::new("backward");
    for op in &relay {
        forward.receive(op);
    }
    for op in relay.iter().rev() {
        backward.receive(op);
    }
    assert_converged(&[&a, &forward, &backward], "progress");
}

#[test]
fn concurrent_finish_and_hold_converge_and_reading_can_resume() {
    let (mut a, mut b, book, mut relay) = pair();
    ReadingTracker::new(&a.db).start(&book, None).unwrap();
    a.push(&mut relay);
    let mut rng = Rng::new(11);
    b.pull_all(&relay, &mut rng);

    ReadingTracker::new(&a.db)
        .finish(&book, FinishInput::default())
        .unwrap();
    ReadingTracker::new(&b.db)
        .set_status(&book, ReadingStatus::OnHold)
        .unwrap();
    a.push(&mut relay);
    b.push(&mut relay);
    a.pull_all(&relay, &mut rng);
    b.pull_all(&relay, &mut rng);
    assert_converged(&[&a, &b], "finish vs hold");

    // Whichever status won, reading can start again.
    let status = BookRepository::new(&a.db).get_book(&book).unwrap().status;
    let tracker = ReadingTracker::new(&a.db);
    match status {
        ReadingStatus::OnHold | ReadingStatus::Read => tracker.start(&book, None).unwrap(),
        other => panic!("unexpected status {other:?}"),
    }
    let open = tracker.current_attempt(&book).unwrap().unwrap();
    assert!(open.finished_at.is_none());
}

#[test]
fn a_failed_apply_leaves_nothing_and_the_retry_applies_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let (a, _, book, relay) = pair();
    let edit = book_update(
        &a,
        book,
        serde_json::json!({ "rating": 7, "title": "Edited" }),
    );
    {
        let db = Database::open(&path).unwrap();
        SyncRepository::new(&db).apply_remote_op(&relay[0]).unwrap();
        // Fail on the second field write (fields apply in name order: rating, then title).
        db.conn
            .execute_batch(
                "CREATE TRIGGER fail_title BEFORE INSERT ON sync_field_revisions
                 WHEN NEW.field_name = 'title' AND NEW.op_id = '__EDIT__'
                 BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;"
                    .replace("__EDIT__", &edit.op_id.to_string())
                    .as_str(),
            )
            .unwrap();
        assert!(SyncRepository::new(&db).apply_remote_op(&edit).is_err());
        let logged: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sync_ops WHERE op_id = ?1",
                [edit.op_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(logged, 0, "the failed op must not be logged");
        let rating = BookRepository::new(&db).get_book(&book).unwrap().rating;
        assert_eq!(rating, None, "the first field write must be rolled back");
        db.conn.execute_batch("DROP TRIGGER fail_title").unwrap();
    }
    let db = Database::open(&path).unwrap();
    let report = SyncRepository::new(&db).apply_remote_op(&edit).unwrap();
    assert!(report.outcome.was_applied());
    assert!(
        SyncRepository::new(&db)
            .apply_remote_op(&edit)
            .unwrap()
            .duplicate
    );
    let saved = BookRepository::new(&db).get_book(&book).unwrap();
    assert_eq!((saved.rating, saved.title.as_str()), (Some(7), "Edited"));
    let revisions: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sync_field_revisions WHERE op_id = ?1",
            [edit.op_id.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(revisions, 2);
}

#[test]
fn a_local_edit_sorts_after_every_hlc_seen_even_past_a_four_digit_counter() {
    let (_, b, book, relay) = pair();
    let future = chrono::Utc::now() + chrono::Duration::days(1);
    // One device with a fast clock, writing twice (the second write replaces the first).
    let fast = Uuid::now_v7();
    let mut far: Vec<SyncOp> = Vec::new();
    for counter in [9_999, 10_000] {
        let hlc = toku_core::HlcTimestamp::new(future, counter, "ffffffffffff");
        let mut fields = serde_json::json!({ "subtitle": format!("counter {counter}") });
        let base = far.last().unwrap_or(&relay[0]).op_id.to_string();
        fields["_base"] = serde_json::json!({ "subtitle": [base] });
        let op = SyncOp::new(
            fast,
            hlc,
            EntityType::Book,
            book,
            OpType::Update,
            Some(fields),
        );
        b.sync().apply_remote_op(&op).unwrap();
        far.push(op);
    }
    // As on a library from before the watermark existed: it is rebuilt from what was seen.
    b.db.conn.execute("DELETE FROM sync_clock", []).unwrap();

    let local = book_update(&b, book, serde_json::json!({ "subtitle": "local" }));
    for op in &far {
        assert!(local.hlc > op.hlc, "{} <= {}", local.hlc, op.hlc);
    }
    let saved = BookRepository::new(&b.db).get_book(&book).unwrap();
    assert_eq!(saved.subtitle.as_deref(), Some("local"));
    assert_eq!(b.sync().count_unresolved_conflicts().unwrap(), 0);
}

/// A conflict on device `a` between its own title and `b`'s, plus the ops involved.
fn title_conflict() -> (Device, Device, Uuid, SyncOp, SyncOp) {
    let (a, b, book, _) = pair();
    let from_a = book_update(&a, book, serde_json::json!({ "title": "From A" }));
    let from_b = book_update(&b, book, serde_json::json!({ "title": "From B" }));
    a.sync().apply_remote_op(&from_b).unwrap();
    b.sync().apply_remote_op(&from_a).unwrap();
    assert_eq!(a.sync().count_unresolved_conflicts().unwrap(), 1);
    (a, b, book, from_a, from_b)
}

#[test]
fn a_failed_resolution_changes_nothing_and_publishes_nothing() {
    let (a, _, book, _, _) = title_conflict();
    let before = title(&a.db, book);
    let unpushed = a.sync().count_unpushed_ops().unwrap();
    let conflict = a.sync().list_unresolved_conflicts().unwrap().remove(0);
    a.db.conn
        .execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON sync_field_revisions
             BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
        )
        .unwrap();
    assert!(
        a.sync()
            .resolve_conflict(&conflict.id, ConflictKeep::Remote)
            .is_err()
    );
    assert!(
        a.sync()
            .resolve_all_conflicts(ConflictKeep::Remote)
            .is_err()
    );
    assert_eq!(title(&a.db, book), before);
    assert_eq!(a.sync().count_unpushed_ops().unwrap(), unpushed);
    assert_eq!(a.sync().count_unresolved_conflicts().unwrap(), 1);
}

#[test]
fn a_choice_made_on_an_outdated_conflict_does_nothing() {
    let (a, _, book, _, _) = title_conflict();
    let seen = a.sync().list_unresolved_conflicts().unwrap().remove(0);
    // A newer concurrent title arrives from a third device before the user taps.
    let newer = SyncOp::new(
        Uuid::now_v7(),
        toku_core::HlcTimestamp::new(
            chrono::Utc::now() + chrono::Duration::minutes(5),
            0,
            "cccccccccccc",
        ),
        EntityType::Book,
        book,
        OpType::Update,
        Some(serde_json::json!({ "title": "From C" })),
    );
    a.sync().apply_remote_op(&newer).unwrap();
    assert_eq!(title(&a.db, book), "From C");

    assert!(
        !a.sync()
            .resolve_conflict(&seen.id, ConflictKeep::Local)
            .unwrap(),
        "the row the user saw is gone"
    );
    assert_eq!(title(&a.db, book), "From C");
    assert!(a.sync().count_unresolved_conflicts().unwrap() >= 1);
}

#[test]
fn resolving_replaces_only_the_values_the_conflict_showed() {
    let (a, _, book, _, _) = title_conflict();
    let shown = a.sync().list_unresolved_conflicts().unwrap().remove(0);
    // An older concurrent title arrives: the current value doesn't change, so the shown row
    // stays, and a second row lists the new value.
    let older = SyncOp::new(
        Uuid::now_v7(),
        toku_core::HlcTimestamp::new(
            chrono::Utc::now() - chrono::Duration::days(1),
            0,
            "000000000000",
        ),
        EntityType::Book,
        book,
        OpType::Update,
        Some(serde_json::json!({ "title": "Older" })),
    );
    a.sync().apply_remote_op(&older).unwrap();
    assert_eq!(a.sync().count_unresolved_conflicts().unwrap(), 2);
    assert!(a.sync().get_conflict(&shown.id).unwrap().is_some());

    assert!(
        a.sync()
            .resolve_conflict(&shown.id, ConflictKeep::Remote)
            .unwrap()
    );
    assert_eq!(Some(title(&a.db, book)), shown.remote_value);
    let left = a.sync().list_unresolved_conflicts().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].remote_value.as_deref(), Some("Older"));
    assert_eq!(left[0].local_value, shown.remote_value);
}

#[test]
fn search_finds_a_book_by_its_synced_title() {
    let (a, b, book, _) = pair();
    let edit = book_update(
        &a,
        book,
        serde_json::json!({ "title": "Arrakis Chronicles" }),
    );
    b.sync().apply_remote_op(&edit).unwrap();
    for d in [&a, &b] {
        let text: String =
            d.db.conn
                .query_row(
                    "SELECT search_text FROM books WHERE id = ?1",
                    [book.to_string()],
                    |r| r.get(0),
                )
                .unwrap();
        assert!(text.contains("Arrakis Chronicles"), "{text}");
        assert!(!text.contains("Dune"), "{text}");
    }
}

#[test]
fn a_tag_dates_from_its_earliest_add_on_every_device() {
    let (mut a, mut b, book, mut relay) = pair();
    // b has seen a change from a device whose clock is a day ahead.
    let ahead = SyncOp::new(
        Uuid::now_v7(),
        toku_core::HlcTimestamp::new(
            chrono::Utc::now() + chrono::Duration::days(1),
            0,
            "ffffffffffff",
        ),
        EntityType::Book,
        book,
        OpType::Update,
        Some(
            serde_json::json!({ "rating": 6, "_base": { "rating": [relay[0].op_id.to_string()] } }),
        ),
    );
    b.sync().apply_remote_op(&ahead).unwrap();
    BookRepository::new(&b.db)
        .add_typed_tag_to_book(&book, "Desert", TagType::General)
        .unwrap();
    BookRepository::new(&b.db)
        .remove_tag_from_book(&book, "desert")
        .unwrap();
    b.push(&mut relay);
    relay.push(ahead);
    let mut rng = Rng::new(5);
    a.pull_all(&relay, &mut rng);
    b.pull_all(&relay, &mut rng);
    assert_converged(&[&a, &b], "tag metadata");
    let name: String =
        a.db.conn
            .query_row("SELECT name FROM tags", [], |r| r.get(0))
            .unwrap();
    assert_eq!(name, "Desert", "a removal doesn't respell the tag");
}

fn remote_title(book: Uuid, hlc: toku_core::HlcTimestamp, title: &str) -> SyncOp {
    SyncOp::new(
        Uuid::now_v7(),
        hlc,
        EntityType::Book,
        book,
        OpType::Update,
        Some(serde_json::json!({ "title": title })),
    )
}

#[test]
fn values_with_equal_hlcs_agree_on_the_current_one_and_stale_taps_do_nothing() {
    let (_, _, book, relay) = pair();
    let at = chrono::Utc::now() + chrono::Duration::minutes(1);
    let tied = toku_core::HlcTimestamp::new(at, 0, "dddddddddddd");
    let older = remote_title(
        book,
        toku_core::HlcTimestamp::new(at - chrono::Duration::minutes(5), 0, "eeeeeeeeeeee"),
        "Older",
    );
    let mut ties = [
        remote_title(book, tied.clone(), "Tie 1"),
        remote_title(book, tied, "Tie 2"),
    ];
    ties.sort_by_key(|o| o.op_id);
    let [low, high] = ties;

    let x = Device::new("x");
    let y = Device::new("y");
    for op in [&relay[0], &older, &low] {
        x.sync().apply_remote_op(op).unwrap();
    }
    // x shows "Tie 1" as current against "Older"; then the other tie (it wins by op id) arrives.
    let shown = x
        .sync()
        .list_unresolved_conflicts()
        .unwrap()
        .into_iter()
        .find(|c| c.remote_value.as_deref() == Some("Older"))
        .unwrap();
    assert_eq!(shown.local_value.as_deref(), Some("Tie 1"));
    x.sync().apply_remote_op(&high).unwrap();
    for op in [&relay[0], &high, &low, &older] {
        y.sync().apply_remote_op(op).unwrap();
    }
    assert_converged(&[&x, &y], "tied HLCs");
    assert_eq!(title(&x.db, book), "Tie 2");
    assert!(
        !x.sync()
            .resolve_conflict(&shown.id, ConflictKeep::Local)
            .unwrap()
    );
    assert_eq!(title(&x.db, book), "Tie 2");
}

#[test]
fn bulk_resolution_leaves_conflicts_that_were_not_shown() {
    let (a, _, book, _, _) = title_conflict();
    let shown: Vec<String> = a
        .sync()
        .list_unresolved_conflicts()
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    // Before the tap, another concurrent value arrives for a different field.
    let other = SyncOp::new(
        Uuid::now_v7(),
        toku_core::HlcTimestamp::new(
            chrono::Utc::now() - chrono::Duration::days(1),
            0,
            "000000000000",
        ),
        EntityType::Book,
        book,
        OpType::Update,
        Some(serde_json::json!({ "subtitle": "Unseen" })),
    );
    book_update(&a, book, serde_json::json!({ "subtitle": "Seen" }));
    a.sync().apply_remote_op(&other).unwrap();
    assert_eq!(a.sync().count_unresolved_conflicts().unwrap(), 2);

    let resolved = a
        .sync()
        .resolve_conflicts(&shown, ConflictKeep::Remote)
        .unwrap();
    assert_eq!(resolved, 1);
    let left = a.sync().list_unresolved_conflicts().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].field_name.as_deref(), Some("subtitle"));
}
