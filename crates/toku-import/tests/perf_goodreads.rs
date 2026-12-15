//! Timing for a 5,000-row Goodreads import (SC-004 in `specs/001-lossless-goodreads-import`).
//!
//! Ignored by default; run it in release mode on the same machine before and after a change:
//! `cargo test -p toku-import --release goodreads_5000_rows_timing -- --ignored --nocapture`.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use toku_db::{Database, SyncRepository};
use toku_import::{GoodreadsImportOptions, import_goodreads};

const ROWS: usize = 5_000;

fn write_csv(path: &Path) {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    writeln!(f, "Book Id,Title,Author,Author l-f,Additional Authors,ISBN,ISBN13,My Rating,Average Rating,Publisher,Binding,Number of Pages,Year Published,Original Publication Year,Date Read,Date Added,Bookshelves,Bookshelves with positions,Exclusive Shelf,My Review,Spoiler,Private Notes,Read Count,Owned Copies").unwrap();
    for i in 0..ROWS {
        let isbn13 = format!("979{:010}", i);
        let month = i % 12 + 1;
        let day = i % 28 + 1;
        let (shelf, read) = match i % 3 {
            0 => ("read", format!("20{:02}/{month:02}/{day:02}", 10 + i % 14)),
            1 => ("to-read", String::new()),
            _ => ("currently-reading", String::new()),
        };
        writeln!(
            f,
            r#"{id},Book number {i},Author {a},"{a}, Author",,,="{isbn13}",{rating},3.9,Publisher {p},Paperback,{pages},2010,2009,{read},2009/{month:02}/{day:02},"shelf-{s}, mood-{m}",,{shelf},"A review of book {i}.<br/><br/>It was &amp; is fine.",,"Private note {i}",{count},1"#,
            id = 100_000 + i,
            a = i % 900,
            rating = i % 6,
            p = i % 40,
            pages = 100 + i % 700,
            s = i % 25,
            m = i % 7,
            count = i % 4,
        )
        .unwrap();
    }
}

fn timed(db: &Database, csv: &Path, dry_run: bool) -> Duration {
    let start = Instant::now();
    import_goodreads(db, csv, &GoodreadsImportOptions { dry_run }, None).unwrap();
    start.elapsed()
}

#[test]
#[ignore]
fn goodreads_5000_rows_timing() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("goodreads_library_export.csv");
    write_csv(&csv);
    let db = Database::open(&dir.path().join("toku.db")).unwrap();
    SyncRepository::new(&db)
        .get_or_create_device("perf")
        .unwrap();

    let preview = timed(&db, &csv, true);
    let commit = timed(&db, &csv, false);
    let reimport = timed(&db, &csv, false);
    println!(
        "goodreads {ROWS} rows: preview {:.0} ms, commit {:.0} ms, re-import {:.0} ms",
        preview.as_secs_f64() * 1000.0,
        commit.as_secs_f64() * 1000.0,
        reimport.as_secs_f64() * 1000.0,
    );
}
