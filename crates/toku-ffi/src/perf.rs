//! N-06 responsiveness baseline (#279): every library operation the apps call, timed through
//! the C ABI (including JSON encoding) on the performance fixture of 5,000 books and 50,000
//! progress entries. Ignored by default; run in release mode:
//!
//! ```sh
//! cargo test -p toku-ffi --release --lib perf -- --ignored --nocapture
//! ```

use std::ffi::{CStr, CString, c_char};
use std::time::{Duration, Instant};

use super::*;
use crate::covers::toku_cover_states;
use crate::edit::toku_edit_book;

/// N-06's budget for one operation.
const BUDGET: Duration = Duration::from_millis(100);
const RUNS: usize = 15;

fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}

/// Call `f` with an out-string pointer, check the status, and return the JSON.
fn json_out(f: impl FnOnce(*mut *mut c_char) -> TokuStatus) -> String {
    let mut out: *mut c_char = std::ptr::null_mut();
    let status = f(&mut out);
    assert!(
        matches!(status, TokuStatus::Ok),
        "status {}: {}",
        status as i32,
        last_error()
    );
    let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap().to_string();
    unsafe { toku_free_string(out) };
    json
}

fn ok(status: TokuStatus) {
    assert!(
        matches!(status, TokuStatus::Ok),
        "status {}: {}",
        status as i32,
        last_error()
    );
}

fn last_error() -> String {
    let p = unsafe { toku_last_error() };
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// Median and worst of `RUNS` timed calls of `f(run)`.
fn time(mut f: impl FnMut(usize)) -> (Duration, Duration) {
    f(0); // Warm the page cache and statement cache.
    let mut samples: Vec<Duration> = (1..=RUNS)
        .map(|run| {
            let start = Instant::now();
            f(run);
            start.elapsed()
        })
        .collect();
    samples.sort();
    (samples[RUNS / 2], samples[RUNS - 1])
}

/// Book ids with a given status, from a query.
fn ids(db: *mut TokuDb, query: &str) -> Vec<String> {
    let q = c(query);
    let json = json_out(|out| unsafe { toku_query_books(db, q.as_ptr(), out) });
    let page: serde_json::Value = serde_json::from_str(&json).unwrap();
    page["books"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
#[ignore = "performance baseline; run in release with --ignored"]
fn n06_library_operations_stay_under_100ms() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("perf.db");
    let started = Instant::now();
    toku_db::fixtures::create_perf_library(
        &path,
        chrono::Utc::now().date_naive(),
        toku_db::fixtures::PERF_BOOKS,
        toku_db::fixtures::PERF_PROGRESS,
    )
    .unwrap();
    println!("fixture: {:?}", started.elapsed());

    let p = c(path.to_str().unwrap());
    let mut db: *mut TokuDb = std::ptr::null_mut();
    ok(unsafe { toku_open(p.as_ptr(), &mut db) });

    let want = ids(db, r#"{"status":"want-to-read","limit":500}"#);
    let reading = ids(db, r#"{"status":"reading","limit":500}"#);
    let read = ids(db, r#"{"status":"read","limit":500}"#);
    // Distinct books for each write (start, delete, and rate skip the first RUNS + 1).
    assert!(want.len() > 2 * RUNS + 1 && reading.len() > RUNS && read.len() > 2 * RUNS + 1);

    let mut results: Vec<(&str, Duration, Duration)> = Vec::new();
    let mut measure = |name: &'static str, f: &mut dyn FnMut(usize)| {
        let (median, worst) = time(f);
        results.push((name, median, worst));
    };

    for (name, query) in [
        ("list: first page by title", r#"{}"#),
        ("list: first page by author", r#"{"sort":"author"}"#),
        (
            "list: first page by rating",
            r#"{"sort":"rating","descending":true}"#,
        ),
        (
            "list: first page by date added",
            r#"{"sort":"date_added","descending":true}"#,
        ),
        ("list: last page by title", r#"{"offset":4900}"#),
        ("list: status filter", r#"{"status":"read"}"#),
        ("list: tag filter", r#"{"tag":"fiction"}"#),
        ("list: shelf filter", r#"{"shelf":"Favorites"}"#),
        ("list: smart shelf", r#"{"shelf":"Loved"}"#),
        ("search: one word", r#"{"text":"river"}"#),
        ("search: prefix", r#"{"text":"gla"}"#),
        ("search: author", r#"{"text":"author 0042"}"#),
    ] {
        let q = c(query);
        measure(name, &mut |_| {
            json_out(|out| unsafe { toku_query_books(db, q.as_ptr(), out) });
        });
    }

    let detail_ids: Vec<CString> = read.iter().map(|id| c(id)).collect();
    measure("book detail (read book)", &mut |run| {
        json_out(|out| unsafe { toku_get_book_detail(db, detail_ids[run].as_ptr(), out) });
    });
    measure("stats: all time", &mut |_| {
        json_out(|out| unsafe { toku_get_stats(db, 0, out) });
    });
    let year = chrono::Datelike::year(&chrono::Utc::now());
    measure("stats: this year", &mut |_| {
        json_out(|out| unsafe { toku_get_stats(db, year, out) });
    });
    measure("filter menus: tags + shelves", &mut |_| {
        json_out(|out| unsafe { toku_list_tags(db, out) });
        json_out(|out| unsafe { toku_list_shelves(db, out) });
    });
    measure("reading screen", &mut |_| {
        json_out(|out| unsafe { toku_now_reading(db, year, 5, out) });
    });
    let page_ids = serde_json::to_string(&ids(db, "{}")).unwrap();
    let page_ids = c(&page_ids);
    measure("cover states: one page", &mut |_| {
        json_out(|out| unsafe { toku_cover_states(db, page_ids.as_ptr(), out) });
    });

    let reading_ids: Vec<CString> = reading.iter().map(|id| c(id)).collect();
    let page = c("page");
    measure("log progress", &mut |run| {
        ok(unsafe {
            toku_log_progress(
                db,
                reading_ids[run].as_ptr(),
                page.as_ptr(),
                10 + run as i32,
            )
        });
    });
    let rated: Vec<CString> = read.iter().skip(RUNS + 1).map(|id| c(id)).collect();
    measure("rate a book", &mut |run| {
        ok(unsafe { toku_update_book_rating(db, rated[run].as_ptr(), (run % 10) as i32 + 1) });
    });
    let starting: Vec<CString> = want.iter().map(|id| c(id)).collect();
    measure("start reading", &mut |run| {
        ok(unsafe { toku_start_reading(db, starting[run].as_ptr(), std::ptr::null()) });
    });
    // Seeded readings with logged progress, as the owner would finish them.
    measure("finish reading", &mut |run| {
        ok(unsafe {
            toku_finish_reading(
                db,
                reading_ids[run].as_ptr(),
                std::ptr::null(),
                8,
                std::ptr::null(),
            )
        });
    });
    let edit = c(
        r#"{"edit":{},"expected":{},"add_tags":["perf-edit"],"remove_tags":[],"join_shelves":[],"new_shelves":[],"remove_shelves":[]}"#,
    );
    measure("edit a book (tags)", &mut |run| {
        json_out(|out| unsafe { toku_edit_book(db, rated[run].as_ptr(), edit.as_ptr(), out) });
    });
    let deleting: Vec<CString> = want.iter().skip(RUNS + 1).map(|id| c(id)).collect();
    measure("delete a book", &mut |run| {
        ok(unsafe { toku_delete_book(db, deleting[run].as_ptr()) });
    });

    // Postconditions, outside the timings.
    let finished = ids(db, r#"{"status":"read","limit":500}"#);
    assert!(
        reading
            .iter()
            .take(RUNS + 1)
            .all(|id| finished.contains(id))
    );
    let started_now = ids(db, r#"{"status":"reading","limit":500}"#);
    assert!(
        want.iter()
            .take(RUNS + 1)
            .all(|id| started_now.contains(id))
    );

    unsafe { toku_close(db) };

    println!("\n{:<34} {:>10} {:>10}", "operation", "median", "worst");
    for (name, median, worst) in &results {
        println!("{name:<34} {:>8.1}ms {:>8.1}ms", ms(*median), ms(*worst));
    }
    let slow: Vec<_> = results
        .iter()
        .filter(|(_, median, _)| *median >= BUDGET)
        .collect();
    assert!(slow.is_empty(), "over the N-06 budget: {slow:?}");
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}
