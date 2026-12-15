# Feature Specification: Lossless Goodreads import

**Feature Branch**: Not used (Spec Kit's Git extension is not installed; see `AGENTS.md`)

**Created**: 2026-12-13

**Status**: Accepted 2026-12-14 (decisions D1 to D10 recorded below). Implemented 2026-12-15 (merged in #331); the owner check on a real export (T044) is pending.

**Input**: User description: "Spec issue #293 "Lossless Goodreads import": import Date Read, Date Added, My Review, Private Notes, Read Count, and Publisher from the Goodreads CSV, emit sync ops for everything written, and remove the matching "isn't imported yet" preview warnings from #272. Trace to R-03, R-08, R-10, R-11, R-12 and R-13 (plus N-02 and N-03), ADR-005 and ADR-012; related #272 and #286. Current behavior: crates/toku-import/src/goodreads.rs reads these columns but drops them. It creates no reading sessions. books has no publisher column anywhere in core, db, or export. reading_sessions.started_at is NOT NULL. Re-import skips books whose goodreads_id exists. Keep preview identical to a rolled-back import, re-import idempotent, and user edits never overwritten. List these as decisions with a recommendation: (D1) backfill on re-import for already-imported books; (D2) unknown start date; (D3) Read Count > 1; (D4) Date Added storage; (D5) publisher field and sync/version safety; (D6) review HTML and the Spoiler column; (D7) where Private Notes go; (D8) date-only timezone handling; (D9) whether the app shows the new fields; (D10) whether this is in the Alpha milestone."

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Years of reading history arrive with the import (Priority: P1)

The reader imports their Goodreads export. Every book they finished on Goodreads with a recorded date shows that finish in its reading history, and this year's and past years' statistics count those books in the month and year they were finished.

**Why this priority**: Read dates are the core of a reading tracker's history. Today an imported multi-year history adds books marked "read" but no finishes, so yearly statistics (R-10) start empty and the books-per-month chart ignores everything read before toku. This is the main reason the import isn't lossless.

**Independent Test**: Import a CSV in which one book has Date Read 2024/03/15 into an empty library; the book's history shows one finished read on 15 March 2024, and the 2024 statistics count one finish in March and that book's pages.

**Acceptance Scenarios**:

1. **Given** an empty library and a row with Date Read 2024/03/15 on the "read" shelf, **When** the reader imports it, **Then** the book shows one finished read dated 15 March 2024, and 2024 statistics count it as one finish in March 2024 with the book's page count.
2. **Given** a row on the "read" shelf with no Date Read, **When** the reader imports it, **Then** the book is marked read with no dated finish, exactly as today, and statistics treat it as an undated read.
3. **Given** a row with Date Read on the "currently-reading" or "to-read" shelf (a past read of a book being reread or planned again), **When** the reader imports it, **Then** the book keeps the status from its shelf and its history also shows the past finished read.
4. **Given** a Date Read the importer can't parse, **When** the reader previews the import, **Then** the preview warns about the number of books with unreadable read dates, and those books import without a finished read.

---

### User Story 2 - Re-import fills in what an earlier import left behind (Priority: P1)

The reader already imported their Goodreads library with an earlier toku build that dropped read dates, reviews, notes, and publishers. They import the same (or a newer) export again. Books toku already has gain the missing history and fields, and nothing they changed in toku is undone.

**Why this priority**: The owner's library was imported before this feature. If a re-import stays a strict no-op for known books (today's behavior), the owner never gets their history without deleting and re-importing the library, which would lose their toku edits. See D1.

**Independent Test**: Import a CSV with an earlier build's behavior (no read dates), edit one book's title in toku, then re-import the same CSV with this feature: missing finished reads and fields are added, the edited title is unchanged, and a third import changes nothing.

**Acceptance Scenarios**:

1. **Given** a book imported earlier without its read date, **When** the reader re-imports a CSV whose row has Date Read 2024/03/15, **Then** the book gains one finished read on 15 March 2024 (subject to D1).
2. **Given** the reader changed a book's title or tags in toku, or a field (such as publisher) carries a user edit in its provenance, as a future editor or sync would leave it, **When** they re-import, **Then** none of those edits change.
3. **Given** a re-import that added missing data, **When** the reader imports the same file again, **Then** nothing changes and the preview reports no additions.
4. **Given** a book that already has a finished read on the same date (logged in toku), **When** the reader re-imports, **Then** no duplicate finish is added.

---

### User Story 3 - Reviews and private notes stay with the book, privately (Priority: P2)

Reviews and private notes the reader wrote on Goodreads come along with the import and stay attached to their books, readable as plain text and never shared with anyone.

**Why this priority**: Reviews and notes are the reader's own writing and can't be recreated. They're less central to statistics than read dates, so this is P2.

**Independent Test**: Import a row whose My Review contains line breaks exported as `<br/>`, and whose Private Notes is non-empty; both are stored on the book as plain text with the line breaks kept, and appear in an encrypted backup and its restore.

**Acceptance Scenarios**:

1. **Given** a row with a My Review containing `<br/>` line breaks and HTML entities, **When** the reader imports it, **Then** the stored review is plain text with line breaks where the `<br/>` were and entities decoded (subject to D6).
2. **Given** a row with Private Notes, **When** the reader imports it, **Then** the note is stored on the book (subject to D7).
3. **Given** a book whose review the reader has already written or changed in toku, **When** they re-import, **Then** the toku review is kept.

---

### User Story 4 - Publisher and date added match Goodreads (Priority: P2)

Each imported book shows the publisher from Goodreads, and the library's "Date Added" order matches when the reader added each book on Goodreads, not the day they ran the import.

**Why this priority**: Without the original Date Added, sorting by date added puts the whole imported library on one day. The publisher completes edition metadata. Both are useful but less critical than history.

**Independent Test**: Import two rows, Date Added 2022/06/15 and 2024/02/20, into an empty library; sorting by Date Added (newest first) lists the 2024 book first, and each book shows its Goodreads publisher with Goodreads import as its source.

**Acceptance Scenarios**:

1. **Given** rows with Date Added values, **When** the reader imports them, **Then** each book's date added is its Goodreads Date Added, and the library's Date Added sort follows those dates.
2. **Given** a row with Publisher "Ace", **When** the reader imports it, **Then** the book's publisher is "Ace", recorded as coming from the Goodreads import.
3. **Given** a row with no Date Added, **When** the reader imports it, **Then** the book's date added is the import time, as today.

---

### User Story 5 - Imported history syncs and survives backup (Priority: P2)

With sync turned on, everything the import adds appears on the reader's other device; and an encrypted backup restores it all.

**Why this priority**: R-11 requires every relationship the alpha writes to sync, and R-12 requires backups to be complete. Importing on one device must not leave the other device with a partial library.

**Independent Test**: On a device enrolled in sync, import the fixture; a second enrolled device that applies the resulting changes shows the same finished reads, reviews, notes, publishers, and dates added. Back up the first device and restore into an empty library; the same data appears.

**Acceptance Scenarios**:

1. **Given** two devices syncing, **When** the reader imports a CSV on one, **Then** after a foreground sync the other shows the same finished reads, reviews, notes, publishers, and dates added.
2. **Given** a library with imported history, **When** the reader backs it up and restores the backup, **Then** all imported fields are present after the restore.
3. **Given** a device enrolled in sync after the import already happened, **When** it seeds a fresh second device, **Then** the imported history reaches the second device too.

### Edge Cases

- **Date Read without the "read" shelf** (fixture row *Project Hail Mary*, on "currently-reading"): the finished read is recorded as a past read; the book's status still comes from its shelf, and no open reading attempt is created or closed.
- **Read Count 0 with a Date Read** (fixture rows *Project Hail Mary*, *Untitled Manuscript*): Goodreads' count isn't trusted over a present date; one finished read is recorded.
- **Read Count > 1 with one Date Read** (fixture row *Good Omens*, Read Count 2): Goodreads exports only the latest read date; handling per D3.
- **"read" shelf, Read Count 1, no Date Read** (fixture row *The Art of War*): no finished read; the book is an undated read, as today.
- **Malformed rows**: fixture row *Untitled Manuscript* is one column short, so "to-read" lands in "Bookshelves with positions" and Exclusive Shelf is empty. The importer must keep reading such rows by header name without crashing; the plan confirms whether that row is intentional.
- **A date that isn't YYYY/MM/DD**, or a date in the future: counted in a preview warning and not imported for that book; the rest of the row imports.
- **Empty review or whitespace-only notes**: nothing is stored.
- **A review that is only HTML** (for example `<br/>`): after conversion it's empty, so nothing is stored.
- **Very long reviews or notes**: stored in full; no truncation.
- **Re-import after the reader deleted an imported finished read in toku**: not possible today, because reading sessions can't be deleted (research R3). If deletion is added, it must leave a marker the importer consults so a re-import doesn't bring the read back (ADR-018, point 5). Deleted reviews and notes are already remembered through their tombstones.
- **A book already in the library by ISBN (added by hand)**, linked to the Goodreads id on import: same fill-only rule as D1; an existing finished read on the same calendar date prevents a duplicate.
- **Cancelling or failing mid-import**: everything rolls back, including new finished reads, notes, reviews, and their sync changes (today's single-transaction guarantee).
- **A preview (dry run)**: reports exactly what a commit would add, then leaves the library and sync log unchanged.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: A row's Date Read MUST become one finished reading session for that book, finished on that calendar date; the start date follows D2 and the time of day follows D8.
- **FR-002**: Finished reads created by the import MUST count in the statistics (books, pages, and books per month for the year and all time) the same way as finishes logged in the app (R-10).
- **FR-003**: Read Count MUST be handled per D3, and MUST NOT create finished reads without dates that the statistics would count.
- **FR-004**: A row's Date Added MUST set the book's date added, per D4, and the library's Date Added sort MUST follow it.
- **FR-005**: A row's Publisher MUST be stored as the book's publisher, with Goodreads import recorded as its source, per D5.
- **FR-006**: A row's My Review MUST be stored as the book's review as plain text, per D6.
- **FR-007**: A row's Private Notes MUST be stored as a private note, per D7.
- **FR-008**: Nothing imported MUST ever be shared, published, or sent anywhere except as end-to-end-encrypted sync changes when sync is on (no social features; N-02).
- **FR-009**: The preview MUST stay identical to a rolled-back import: the same counts, samples, and warnings as a commit of the same file, and no change to the library or the sync log.
- **FR-010**: The six "<field> on N books isn't imported yet" warnings MUST be removed for every field this feature imports; a Date Read or Date Added that can't be imported (unparseable or in the future) MUST keep an exact counted warning. Read Count is stored (D3 B) and the Spoiler column is dropped without a warning (D6 X), so neither produces a warning.
- **FR-011**: Re-importing MUST never overwrite or remove a value the reader set or changed in toku (title, tags, publisher, review, notes, sessions, dates), and MUST NOT add a finished read when the book already has one on the same calendar date.
- **FR-012**: For books already in the library (by Goodreads id or linked by ISBN), re-import behavior MUST follow D1; whatever D1 chooses, importing the same file twice in a row MUST change nothing the second time.
- **FR-013**: The preview and the import result MUST report what was added to books already in the library separately from newly imported books, if D1 allows adding to them.
- **FR-014**: Every record the import writes (books, publisher, date added, finished reads, reviews, notes) MUST produce sync changes inside the same all-or-nothing import, so a second device converges on the same library (R-11), and MUST be covered when sync is enabled after the import (seed and backfill).
- **FR-015**: An encrypted backup and its restore MUST carry every imported field (R-12); a backup from this build MUST either be readable by the previous build or be rejected by it with a clear message, never half-restored.
- **FR-016**: The JSON and CSV exports MUST include the publisher and date added (data ownership); exporting finished reads, reviews, and notes is out of scope (see Out of scope).
- **FR-017**: A device running an older build that receives sync changes carrying new fields MUST NOT lose or corrupt data, per D5 and R-13.
- **FR-018**: All parsing and mapping MUST live in the shared Rust core so the iPhone and the Mac import identically (N-03), and the import MUST work offline (N-02).
- **FR-019**: Display of the new data in the app MUST follow D9; finished reads already appear in the book's reading history (R-08) without app changes.

### Key Entities

- **Goodreads row**: one exported book with the columns above; identified by Book Id (the Goodreads id toku stores for dedup).
- **Finished read (reading session)**: one completed reading of a book, with a finish date, an optional start date (D2), optional rating and note. A re-import recognizes a book's existing reads by their finish date (ADR-018), not by a stored source.
- **Review**: the reader's own text about a book, at most one per book, private.
- **Note**: private free text attached to a book (or to a read, per D7).
- **Book publisher**: edition metadata, with a source and timestamp like other book fields.
- **Date added**: when the reader added the book to their library, used for "Date Added" sorting.
- **Read count**: how many times Goodreads says the book was read, per D3.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Importing the Goodreads fixture into an empty library leaves zero of the six fields (Date Read, Date Added, My Review, Private Notes, Read Count, Publisher) dropped without a counted warning: each value is either stored or named in an exact warning.
- **SC-002**: For the fixture, the number of finished reads per year and per month in the statistics equals the number of rows with a valid Date Read in that year and month (counting rereads per D3).
- **SC-003**: Importing the same file a second and a third time changes nothing: library contents, sync log, and the preview's additions are identical after each.
- **SC-004**: For a file of 5,000 rows, a preview and a commit still complete in the same order of time as today's import of that file (no more than 25% slower), so a multi-year history moves in seconds (product principle 3).
- **SC-005**: After syncing two devices, or after a backup and restore, the receiving library shows the same finished reads, reviews, notes, publishers, and dates added as the source, with no duplicates.
- **SC-006**: No user edit made in toku before a re-import differs after it.

## Assumptions

- Goodreads exports dates as `YYYY/MM/DD` without a time or time zone; other formats are treated as unreadable.
- Goodreads exports only the most recent Date Read even when Read Count is greater than 1.
- My Review is exported as HTML-like text where line breaks are `<br/>`; Private Notes is plain text.
- The Spoiler column only controls how Goodreads shows a review to other people; toku has no audience, so it carries no meaning here (D6).
- The owner's library was already imported by a build without this feature, which is why D1 matters.
- Statistics group finishes by UTC year and month today (`crates/toku-core/src/stats.rs`); this feature doesn't change that.
- Calibre and StoryGraph import are out of the alpha (`docs/release-alpha.md`); only the Goodreads importer changes.
- Today's single-transaction import (all or nothing, including sync changes) stays the mechanism.

## Traceability *(mandatory)*

- **Release requirements**: R-03 (Goodreads import, idempotent re-import, user edits never overwritten), R-08 (session history visible on the book), R-10 (yearly and all-time statistics), R-11 (every relationship the alpha writes syncs), R-12 (backup and restore), R-13 (version safety for new fields); N-02 (local-first), N-03 (shared core). Journey J2.
- **Issue**: #293 (follow-up from #272; related #286 sync coverage for relationships, #278 envelope version detection)
- **Related ADRs**: [ADR-005](../../docs/adr/005-import-architecture.md) (streaming, idempotent import with provenance), [ADR-012](../../docs/adr/012-canonical-lossless-backup.md) (canonical lossless backup, Proposed), [ADR-017](../../docs/adr/017-iphone-mac-first-product-direction.md) (alpha direction); sync merge rules in [ADR-006's amendment](../../docs/adr/006-sync-strategy.md); [`docs/sync-mutation-matrix.md`](../../docs/sync-mutation-matrix.md)

## Current behavior and evidence *(mandatory)*

| Surface | Current behavior | Source |
| --- | --- | --- |
| Goodreads column mapping | Reads Date Read, Date Added, My Review, Private Notes, Read Count, and Publisher column positions but only counts them; never stores them. The Spoiler column isn't read. | `crates/toku-import/src/goodreads.rs:200-211`, `:537-548` |
| Preview warnings | Counts each dropped field on newly imported books and warns "<field> on N books isn't imported yet"; Read Count only when > 1. | `goodreads.rs:115-140`, test `warns_about_fields_that_are_not_imported` (`:1059`) |
| Reading sessions | The Goodreads importer creates none. The StoryGraph importer does create sessions from its "Dates Read" column, but only with a full start date. | `goodreads.rs` (no session writes); `crates/toku-import/src/storygraph.rs:440-451` |
| Session start | `reading_sessions.started_at` is `NOT NULL`; the core model's `started_at` isn't optional; average days to finish uses `finished_at - started_at`. | `crates/toku-db/migrations/V3__reading_sessions.sql`, `crates/toku-core/src/book.rs:90-96`, `crates/toku-core/src/stats.rs:419-428` |
| Statistics | Year and month counts come only from finished sessions (UTC). Books marked read without a finish date are explicitly excluded from period finishes, "for example imported history". | `crates/toku-core/src/stats.rs:89-91`, `:469`; `crates/toku-ffi/src/lib.rs:2264-2275` |
| Rating | Goodreads My Rating (1-5) becomes the book's rating (2-10); the session's own rating isn't set. | `goodreads.rs:419-427` |
| Date added | `books.created_at` is set to the import time; it drives the Date Added sort (Mac table, library query) and travels in the Book sync op. | `goodreads.rs:441-462`; `crates/toku-db/src/library_query.rs:220`; `toku-apple/App/macOS/LibraryTableView.swift:174`; `crates/toku-db/src/repo.rs:2219` |
| Publisher | No publisher field in the core book model, database, sync op fields, JSON/CSV export, or provenance. | `grep publisher` over `toku-core`, `toku-db`, `toku-export` (no hits) |
| Notes and reviews | Tables `notes` and `reviews` exist (one review per book) with sync merge handlers; no alpha FFI path writes or shows them, and sync backfill doesn't cover them. Session notes (`reading_sessions.notes`) do show in the app's book detail. | `crates/toku-db/migrations/V15__notes_reviews_settings.sql`; `crates/toku-db/src/merge.rs:105-106`; `crates/toku-db/src/backfill.rs:7`; `crates/toku-ffi/src/lib.rs:2730-2740` |
| Re-import | Books whose Goodreads id is already in the library are skipped untouched; rows matching an existing book by ISBN link the Goodreads id and are otherwise left alone. Re-import emits no sync ops. | `goodreads.rs:33-40` (doc comment); test `import_goodreads_reimport_keeps_user_edits` (`:845`, asserts no sync ops at `:877`) |
| Preview | Runs the full import in one transaction and rolls it back; a test asserts preview and commit warnings match. | `goodreads.rs:52-110`; test `dry_run_matches_commit_and_writes_nothing` (`:1013`) |
| Sync on import | The importer emits Book Create and Goodreads identifier ops inside the import transaction. | `goodreads.rs:515-533` |
| Backup | The backup schema already has rows for reading sessions, notes, and reviews; it has no publisher. Backup format version is 2. | `crates/toku-core/src/backup_schema.rs:22`, `:190-192`, `:358-373` |
| JSON/CSV export | Exports book fields and `created_at`; no sessions, notes, reviews, or publisher. | `crates/toku-export/src/lib.rs:29-47`, `csv_export.rs:15-18` |
| Version safety | R-13 suspension isn't implemented yet (#278 open). A Book Create op is merged by reading known keys, so an older build would ignore an unknown `publisher` key on create; how it treats an unknown field in an update op is unverified. | `crates/toku-db/src/merge.rs:145-170`; issue #278 |
| Fixture | `crates/toku-import/tests/fixtures/goodreads/export.csv` has 8 rows covering Date Read on "read" and "currently-reading" shelves, Read Count 2, Date Added, Publisher, reviews with quotes and non-ASCII; no Private Notes, no Spoiler, no `<br/>`. One row (*Untitled Manuscript*) is one column short. Only one test reads it. | fixture; `goodreads.rs:1170` |

## Data, security, and recovery *(mandatory)*

- **Persisted data and migrations**: New book fields (publisher per D5, read count per D3) and a nullable session start (D2 A) need a `toku-db` migration that keeps every existing row; SQLite can't drop `NOT NULL` in place, so the migration rebuilds `reading_sessions` and keeps its foreign keys and the progress links from V21. The backup format stays at version 2 with additive fields, and an unknown start is encoded so the previous build can still read it (plan, research R1, ADR-018). Existing finished sessions, notes, and reviews are untouched.
- **Encryption, keys, and secrets**: Unchanged. Imported data is stored like other library data: plaintext in a plaintext library, inside SQLCipher in an encrypted one (R-02), and only inside encrypted envelopes in sync (N-01). The CSV file stays on the device.
- **Interruption and recovery**: Unchanged mechanism: the whole import, including new sessions, notes, reviews, and their sync changes, is one transaction; termination, cancellation, or an error rolls everything back, and the reader re-runs the import. A migration interrupted mid-way must leave the database openable and the migration re-runnable; whether refinery wraps each migration in a transaction is unverified and the plan must confirm it.
- **Privacy**: Reviews and private notes are the reader's own writing. They must not appear in logs, in error messages, in the preview samples (titles and authors only, as today), or in any network request; they leave the device only inside encrypted sync envelopes or an encrypted backup, or in an export the reader starts. Test fixtures use invented text only.

## Out of scope

- Calibre and StoryGraph importers (not in the alpha), including StoryGraph reviews.
- Exporting finished reads, reviews, and notes in JSON or CSV (FR-016 adds only publisher and date added); worth a follow-up issue for data ownership.
- Editing reviews, notes, publisher, or read count in the app, unless D9 brings display or editing in.
- Goodreads columns not listed in #293: Average Rating, Owned Copies, Bookshelves with positions (shelf order), Spoiler (D6).
- Inferring missing start dates from progress or from other books.
- Merging two Goodreads exports with conflicting values for the same book beyond the fill-only rule.
- Changing how statistics group dates (UTC) or how undated reads count.

## Decisions

### D1: Re-import for books already in the library

- **Options**: A: strict no-op, as #293's acceptance criterion says (known books are skipped; the owner's existing library never gains history without deleting and re-importing). B: fill-only backfill keyed by Goodreads id: add only what's missing (a finished read not present on that date, an empty publisher, a missing review or note, a date added for books whose creation came from a Goodreads import), never change a value that exists, and remember deletions so a removed read isn't re-added. C: a separate "Fill in from Goodreads" action, distinct from import.
- **Recommendation**: B. The owner's library was imported before this feature, so A delivers nothing to the primary user. B keeps the guarantee that matters (user edits never change, and a second identical import is a no-op) and needs no new UI. It does change #293's "re-import stays a no-op" wording, which the issue should then say.
- **Status**: Decided 2026-12-14: B (fill-only backfill). #293's acceptance criterion was reworded to match on 2026-12-14.

### D2: Unknown start date

- **Options**: A: make the session start optional (migration rebuilding `reading_sessions`, core model, sync op, backup, app display, and statistics that use the start skip unknown starts). B: set the start equal to the finish (a zero-length read; average days to finish drops toward 0 for imported reads unless excluded). C: set the start to Date Added (invents a start that's often years early). D: B plus a marker that the start is unknown, so statistics and display ignore it.
- **Recommendation**: A. It's the only option that stores what's known and nothing invented, which is the point of a lossless import. It's the largest change; if the plan finds it too wide for the alpha, D is the fallback, not B or C.
- **Status**: Decided 2026-12-14: A (session start becomes optional).

### D3: Read Count greater than 1

- **Options**: A: import one dated finished read and keep a counted warning that earlier reads have no dates. B: import one dated finished read and store the Goodreads read count on the book (new field with provenance, synced, backed up), not fed into dated statistics. C: create extra finished reads without dates (not representable today: a session without a finish is an open attempt, and undated finishes would distort statistics). D: append "Read N times on Goodreads" to the book's note.
- **Recommendation**: B. It keeps the number without inventing dates, and it can share D5's migration. Statistics stay honest because only dated finishes count by period.
- **Status**: Decided 2026-12-14: B (one dated finished read plus a stored read count).

### D4: Date Added storage

- **Options**: A: write Date Added into the book's existing date added (`created_at`, which the Date Added sort and the Book sync op already use) on insert. B: a new dedicated added-at field with provenance, leaving `created_at` as the row's creation time.
- **Recommendation**: A. `created_at` already means "date added" for sorting and sync; a second field would split that meaning. The plan confirms nothing else treats `created_at` as the record's creation time (for example sync conflict ordering).
- **Status**: Decided 2026-12-14: A (Date Added goes into the book's existing date added).

### D5: Publisher field and version safety

- **Options**: A: a new book publisher field across the core model, database, provenance, Book sync op fields, backup, and JSON/CSV export. B: keep publisher only as provenance metadata, not a book field.
- **Recommendation**: A. B isn't really storing it. Because R-13 suspension (#278) isn't in place yet, the plan must show what a device running the previous build does with a Book op that carries `publisher` (ignore safely, or reject), and add a test for it.
- **Status**: Decided 2026-12-14: A (new publisher book field, with an older-build compatibility test).

### D6: Review HTML and the Spoiler column

- **Options**: Review text: A: store the raw export text; B: convert to plain text (`<br/>` and `<br>` to line breaks, other tags removed, HTML entities decoded). Spoiler: X: drop it without a warning (it only controls what other Goodreads users see); Y: store it as a flag on the review; Z: drop it with a counted warning.
- **Recommendation**: B with X. toku shows text, not HTML; and with no audience, a spoiler flag has no meaning (no social features). Store the review in the book's review (one per book); the book's rating stays where it is today.
- **Status**: Decided 2026-12-14: B with X (plain-text review; the Spoiler column is dropped without a warning).

### D7: Where Private Notes go

- **Options**: A: a book note (`notes`, not tied to a read; not shown in the app today). B: the finished read's note (shown in the app today, R-08), only when the row has a Date Read; otherwise a book note. C: append to the book's description (mixes the reader's notes into metadata).
- **Recommendation**: A. Goodreads Private Notes belong to the book, not to one reading, and A works for books with no Date Read. Visibility is D9's question, not a reason to put notes in the wrong place.
- **Status**: Decided 2026-12-14: A (book note).

### D8: Time of day for date-only values

- **Options**: A: local midnight on the importing device (the same file gives different instants on devices in different time zones, and a UTC-based month can shift). B: 12:00 UTC on that date. C: 00:00 UTC.
- **Recommendation**: B. Statistics group by UTC year and month, and noon UTC keeps the same calendar date in every time zone from UTC-12 to UTC+11, so displays and statistics agree with Goodreads and two devices importing the same file produce the same values.
- **Status**: Decided 2026-12-14: B (12:00 UTC).

### D9: Whether the app shows the new fields

- **Options**: A: core only: finished reads appear through the existing reading history (R-08); publisher, review, notes, and read count are stored, synced, and backed up but not shown; a follow-up issue adds display. B: also show publisher, review, notes, and read count read-only in book detail on iPhone and Mac (FFI and SwiftUI changes, UI tests, accessibility audit). C: B plus editing.
- **Recommendation**: A for this spec, with a follow-up issue for B. It keeps this spec to the import and data, the riskier part, and finished reads (the main value) show without app work. The trade-off is that reviews and notes are invisible in the app until the follow-up.
- **Status**: Decided 2026-12-14: A (core only), with follow-up #330 for B (read-only display of publisher, review, notes, and read count).

### D10: Alpha milestone

- **Options**: A: add #293 to the *Alpha — toku iPhone + Mac (personal)* milestone (the target user has a multi-year Goodreads history, and R-10 statistics are thin without it). B: leave it out of the milestone and do it after the alpha gate.
- **Recommendation**: A. The alpha's target user and J2 both center on the Goodreads history, and the 14-day dogfood is more meaningful with real read dates. No change to R-xx IDs is needed: this strengthens R-03 and R-10 rather than adding scope.
- **Status**: Decided 2026-12-14: A (include #293 in the Alpha milestone).

## Approval

<!--
  Only the maintainer approves. Add a row only when the maintainer states the
  approval in the session, then update **Status** at the top
  (Draft → Accepted → Implemented). Accepting a spec doesn't authorize
  planning or implementation.
-->

| Date | Gate | Decision |
| --- | --- | --- |
| 2026-12-14 | Spec | Accepted, with D1: B, D2: A, D3: B, D4: A, D5: A, D6: B, D7: A, D8: B, D9: A (follow-up issue for B), D10: A. |
| 2026-12-14 | Spec (D6) | Spoiler sub-choice: X (drop without a warning), per the recommendation. |
| 2026-12-14 | Spec revision | FR-010 and the Key Entities sentence aligned with D3 B, D6 X, and ADR-018 (analysis F1, I1); requested by the maintainer. |
| 2026-12-14 | Spec revision | US2 scenario 2, the deleted-read edge case, and the persisted-data item updated to match the plan and ADR-018 (analysis U1, U2, S1); requested by the maintainer. |
