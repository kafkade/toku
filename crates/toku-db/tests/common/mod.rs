//! Shared harness for the sync convergence tests: a seeded PRNG, simulated devices that push to
//! and pull from a relay in any order, and the projection every device must agree on.
#![allow(dead_code)]

use std::collections::BTreeSet;

use toku_core::SyncOp;
use toku_db::{Database, SyncRepository};
use uuid::Uuid;

/// Small deterministic PRNG (xorshift64*), so failures replay from their seed.
pub struct Rng(pub u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i + 1);
            items.swap(i, j);
        }
    }
}

pub struct Device {
    pub db: Database,
    /// Ops this device has received from the others.
    pub seen: BTreeSet<Uuid>,
}

impl Device {
    pub fn new(name: &str) -> Self {
        let db = Database::open_in_memory().unwrap();
        SyncRepository::new(&db).get_or_create_device(name).unwrap();
        Self {
            db,
            seen: BTreeSet::new(),
        }
    }

    pub fn sync(&self) -> SyncRepository<'_> {
        SyncRepository::new(&self.db)
    }

    /// This device's new ops, handed to the relay.
    pub fn push(&mut self, relay: &mut Vec<SyncOp>) {
        let ops = self.sync().get_unpushed_ops().unwrap();
        let ids: Vec<Uuid> = ops.iter().map(|o| o.op_id).collect();
        self.sync().mark_ops_pushed(&ids).unwrap();
        for op in ops {
            self.seen.insert(op.op_id);
            relay.push(op);
        }
    }

    pub fn receive(&mut self, op: &SyncOp) {
        self.sync().apply_remote_op(op).unwrap();
        self.seen.insert(op.op_id);
    }

    /// Deliver some unseen relay ops in random order (sometimes again, as a duplicate).
    pub fn pull_some(&mut self, relay: &[SyncOp], rng: &mut Rng) {
        let mut ops: Vec<&SyncOp> = relay
            .iter()
            .filter(|o| (!self.seen.contains(&o.op_id) || rng.chance(5)) && rng.chance(60))
            .collect();
        rng.shuffle(&mut ops);
        for op in ops {
            self.receive(op);
        }
    }

    pub fn pull_all(&mut self, relay: &[SyncOp], rng: &mut Rng) {
        let mut ops: Vec<&SyncOp> = relay.iter().collect();
        rng.shuffle(&mut ops);
        for op in ops {
            self.receive(op);
        }
    }

    pub fn rows(&self, sql: &str) -> Vec<String> {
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
    pub fn projection(&self) -> Vec<String> {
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
                "author",
                "SELECT ba.book_id, a.name, a.sort_name, ba.role, ba.position
                 FROM book_authors ba JOIN authors a ON a.id = ba.author_id
                 ORDER BY ba.book_id, ba.role, a.name",
            ),
            ("isbn", "SELECT isbn, book_id FROM isbns ORDER BY isbn"),
            (
                "goodreads",
                "SELECT id, goodreads_id FROM books WHERE goodreads_id IS NOT NULL ORDER BY id",
            ),
            (
                "shelf",
                "SELECT name, is_smart, smart_filter, created_at FROM shelves ORDER BY name",
            ),
            (
                "membership",
                "SELECT bs.book_id, s.name FROM book_shelves bs JOIN shelves s ON s.id = bs.shelf_id
                 ORDER BY bs.book_id, s.name",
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

pub fn assert_converged(devices: &[&Device], context: &str) {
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

pub fn random_id(db: &Database, sql: &str, rng: &mut Rng) -> Option<Uuid> {
    let mut stmt = db.conn.prepare(sql).unwrap();
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    (!ids.is_empty()).then(|| Uuid::parse_str(&ids[rng.below(ids.len())]).unwrap())
}
