//! Open Library client tests against recorded fixtures served by a local HTTP server: ISBN-13
//! and ISBN-10 lookups through the redirect, editions that don't list the ISBN, work-author
//! fallback, edition-level search, and every failure class (not found, throttled, provider error,
//! malformed, timeout, offline), plus pacing of redirect hops.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use toku_core::Isbn;
use toku_meta::{IsbnMatch, MetaError, OpenLibrary, Pacer};

#[derive(Clone)]
struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: String,
    delay: Duration,
}

fn json(body: &str) -> Reply {
    Reply {
        status: 200,
        headers: vec![],
        body: body.to_string(),
        delay: Duration::ZERO,
    }
}

fn status(code: u16) -> Reply {
    Reply {
        status: code,
        headers: vec![],
        body: String::new(),
        delay: Duration::ZERO,
    }
}

fn redirect(to: &str) -> Reply {
    Reply {
        status: 302,
        headers: vec![("Location", to.to_string())],
        body: String::new(),
        delay: Duration::ZERO,
    }
}

/// A one-thread HTTP server answering by path (query string ignored) and recording request
/// paths with their arrival times.
struct Server {
    base: String,
    log: Arc<Mutex<Vec<(String, Instant)>>>,
}

fn serve(routes: HashMap<&'static str, Reply>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let log2 = log.clone();
    let routes: HashMap<String, Reply> = routes
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            // Drain headers.
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                    break;
                }
            }
            let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
            let path_only = path.split('?').next().unwrap().to_string();
            log2.lock()
                .unwrap()
                .push((path_only.clone(), Instant::now()));
            let reply = routes
                .get(&path_only)
                .cloned()
                .unwrap_or_else(|| status(404));
            std::thread::sleep(reply.delay);
            if reply.status == 0 {
                // Drop the connection without answering.
                continue;
            }
            let mut response = format!(
                "HTTP/1.1 {} X\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n",
                reply.status,
                reply.body.len()
            );
            for (k, v) in &reply.headers {
                response.push_str(&format!("{k}: {v}\r\n"));
            }
            response.push_str("\r\n");
            response.push_str(&reply.body);
            let _ = stream.write_all(response.as_bytes());
        }
    });
    Server { base, log }
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn client(server: &Server, interval_ms: u64) -> OpenLibrary {
    OpenLibrary::with_base_url(
        &server.base,
        Arc::new(Pacer::new(Duration::from_millis(interval_ms))),
    )
    .unwrap()
}

fn dune_routes() -> HashMap<&'static str, Reply> {
    HashMap::from([
        (
            "/isbn/9780441172719.json",
            redirect("/books/OL22597282M.json"),
        ),
        (
            "/books/OL22597282M.json",
            json(&fixture("edition_OL22597282M.json")),
        ),
        (
            "/authors/OL79034A.json",
            json(&fixture("author_OL79034A.json")),
        ),
    ])
}

#[tokio::test]
async fn isbn13_follows_the_redirect_to_the_edition_and_its_authors() {
    let server = serve(dune_routes());
    let found = client(&server, 0)
        .edition_by_isbn(&Isbn::parse("9780441172719").unwrap())
        .await
        .unwrap();
    let e = &found.edition;
    assert_eq!(e.edition_key, "/books/OL22597282M");
    assert_eq!(e.work_key.as_deref(), Some("/works/OL893414W"));
    assert_eq!(e.title, "Dune");
    assert_eq!(e.authors, ["Frank Herbert"]);
    assert!(!e.authors_from_work);
    assert_eq!(e.page_count, Some(535));
    assert_eq!(e.language.as_deref(), Some("eng"));
    assert!(e.isbn_13.is_empty());
    assert_eq!(e.isbn_10, ["0441172660", "0441172717"]);
    // The edition lists the ISBN in its 10-digit form.
    assert_eq!(found.matched_by, IsbnMatch::Edition);
}

#[tokio::test]
async fn isbn10_input_is_looked_up_as_isbn13() {
    let server = serve(dune_routes());
    let found = client(&server, 0)
        .edition_by_isbn(&Isbn::parse("0-441-17271-7").unwrap())
        .await
        .unwrap();
    assert_eq!(found.edition.title, "Dune");
    assert_eq!(server.log.lock().unwrap()[0].0, "/isbn/9780441172719.json");
}

#[tokio::test]
async fn an_edition_that_omits_the_isbn_is_matched_by_redirect_and_authors_come_from_the_work() {
    let mut edition: serde_json::Value =
        serde_json::from_str(&fixture("edition_OL22597282M.json")).unwrap();
    edition["isbn_10"] = serde_json::json!(["0441172660"]);
    edition.as_object_mut().unwrap().remove("authors");
    let work = serde_json::json!({"authors": [{"author": {"key": "/authors/OL79034A"}}]});
    let mut routes = dune_routes();
    routes.insert("/books/OL22597282M.json", json(&edition.to_string()));
    routes.insert("/works/OL893414W.json", json(&work.to_string()));
    let server = serve(routes);
    let found = client(&server, 0)
        .edition_by_isbn(&Isbn::parse("9780441172719").unwrap())
        .await
        .unwrap();
    assert_eq!(found.matched_by, IsbnMatch::Redirect);
    assert_eq!(found.edition.authors, ["Frank Herbert"]);
    assert!(found.edition.authors_from_work);
}

#[tokio::test]
async fn a_missing_author_is_skipped_not_a_not_found() {
    let mut routes = dune_routes();
    routes.remove("/authors/OL79034A.json");
    let server = serve(routes);
    let found = client(&server, 0)
        .edition_by_isbn(&Isbn::parse("9780441172719").unwrap())
        .await
        .unwrap();
    assert!(found.edition.authors.is_empty());
}

#[tokio::test]
async fn search_returns_the_preferred_language_edition_of_each_work() {
    let server = serve(HashMap::from([(
        "/search.json",
        json(&fixture("search_cabal_en.json")),
    )]));
    let hits = client(&server, 0)
        .search_editions("cabal barker", 2, Some("en"))
        .await
        .unwrap();
    let first = &hits[0];
    assert_eq!(first.edition_key.as_deref(), Some("/books/OL7255645M"));
    assert_eq!(first.work_key, "/works/OL257788W");
    assert_eq!(first.title, "Cabal");
    assert_eq!(first.language.as_deref(), Some("eng"));
    assert_eq!(first.isbns, ["9780002235730", "0002235730"]);
    assert_eq!(first.authors, ["Clive Barker"]);
    assert_eq!(first.cover_id, Some(10382923));
    assert!(
        client(&server, 0)
            .search_editions("  ", 2, None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn lookup_by_edition_key() {
    let server = serve(dune_routes());
    let ol = client(&server, 0);
    let edition = ol.edition_by_key("OL22597282M").await.unwrap();
    assert_eq!(edition.title, "Dune");
    assert!(matches!(
        ol.edition_by_key("/works/OL1W").await,
        Err(MetaError::InvalidInput(_))
    ));
}

#[tokio::test]
async fn failures_are_classified() {
    let server = serve(HashMap::from([
        ("/isbn/9780000000002.json", status(404)),
        (
            "/isbn/9780306406157.json",
            Reply {
                status: 429,
                headers: vec![("Retry-After", "120".into())],
                body: String::new(),
                delay: Duration::ZERO,
            },
        ),
        ("/isbn/9781861972712.json", status(503)),
        ("/isbn/9780131103627.json", json("{not json")),
    ]));
    // A fresh client per case: a 429 or 503 pauses the client that received it.
    let lookup = |isbn: &'static str| {
        let ol = client(&server, 0);
        async move { ol.edition_by_isbn(&Isbn::parse(isbn).unwrap()).await }
    };
    assert!(matches!(
        lookup("9780000000002").await,
        Err(MetaError::NotFound(_))
    ));
    assert!(matches!(
        lookup("9780306406157").await,
        Err(MetaError::Provider {
            status: 429,
            retry_after: Some(120)
        })
    ));
    assert!(matches!(
        lookup("9781861972712").await,
        Err(MetaError::Provider { status: 503, .. })
    ));
    assert!(matches!(
        lookup("9780131103627").await,
        Err(MetaError::Parse(_))
    ));

    // After a 429, the same client makes no request until the pause ends.
    let ol = client(&server, 0);
    let _ = ol
        .edition_by_isbn(&Isbn::parse("9780306406157").unwrap())
        .await;
    let before = server.log.lock().unwrap().len();
    let paused = ol
        .edition_by_isbn(&Isbn::parse("9780000000002").unwrap())
        .await;
    assert!(
        matches!(paused, Err(MetaError::Provider { status: 429, retry_after: Some(s) }) if s > 100)
    );
    assert_eq!(server.log.lock().unwrap().len(), before, "nothing was sent");
}

#[tokio::test]
async fn a_short_throttle_is_retried_once() {
    // First answer 429 with Retry-After: 1, then the real edition.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for (i, stream) in listener.incoming().enumerate() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                    break;
                }
            }
            let resp = if i == 0 {
                "HTTP/1.1 429 X\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string()
            } else {
                let body = fixture("edition_OL22597282M.json");
                format!(
                    "HTTP/1.1 200 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            };
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    let ol = OpenLibrary::with_base_url(&base, Arc::new(Pacer::new(Duration::ZERO))).unwrap();
    let edition = ol.edition_by_key("OL22597282M").await.unwrap();
    assert_eq!(edition.title, "Dune");
}

#[tokio::test]
async fn a_slow_answer_times_out_and_a_closed_port_is_offline() {
    let server = serve(HashMap::from([(
        "/books/OL1M.json",
        Reply {
            status: 200,
            headers: vec![],
            body: "{}".into(),
            delay: Duration::from_secs(3),
        },
    )]));
    let ol = client(&server, 0);
    let slow = tokio::time::timeout(Duration::from_millis(500), ol.edition_by_key("OL1M")).await;
    assert!(slow.is_err(), "the caller's deadline cancels the request");

    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let offline = OpenLibrary::with_base_url(&base, Arc::new(Pacer::new(Duration::ZERO))).unwrap();
    assert!(matches!(
        offline.edition_by_key("OL1M").await,
        Err(MetaError::Unavailable(_))
    ));
}

#[tokio::test]
async fn every_request_including_redirect_hops_is_paced() {
    let server = serve(dune_routes());
    client(&server, 200)
        .edition_by_isbn(&Isbn::parse("9780441172719").unwrap())
        .await
        .unwrap();
    let log = server.log.lock().unwrap();
    let paths: Vec<&str> = log.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/isbn/9780441172719.json",
            "/books/OL22597282M.json",
            "/authors/OL79034A.json"
        ]
    );
    // Arrival times: jitter can pull them closer than the pacer's send-side spacing, so half
    // the interval proves each hop was paced (unpaced ones arrive about 1 ms apart). The exact
    // spacing is tested with paused time in `pacer.rs`.
    for pair in log.windows(2) {
        assert!(
            pair[1].1 - pair[0].1 >= Duration::from_millis(100),
            "{:?}",
            pair[1].1 - pair[0].1
        );
    }
}

#[tokio::test]
async fn a_redirect_to_another_host_is_refused() {
    let server = serve(HashMap::from([(
        "/isbn/9780441172719.json",
        redirect("http://example.invalid/books/OL1M.json"),
    )]));
    let result = client(&server, 0)
        .edition_by_isbn(&Isbn::parse("9780441172719").unwrap())
        .await;
    assert!(matches!(result, Err(MetaError::Parse(_))));
}

#[tokio::test]
async fn a_redirect_to_another_port_is_refused() {
    let server = serve(HashMap::from([(
        "/isbn/9780441172719.json",
        redirect("http://127.0.0.1:1/books/OL22597282M.json"),
    )]));
    let result = client(&server, 0)
        .edition_by_isbn(&Isbn::parse("9780441172719").unwrap())
        .await;
    assert!(matches!(result, Err(MetaError::Parse(_))));
}

#[tokio::test]
async fn keys_from_responses_never_leave_open_library() {
    let mut edition: serde_json::Value =
        serde_json::from_str(&fixture("edition_OL22597282M.json")).unwrap();
    edition["authors"] = serde_json::json!([{"key": "@evil.invalid/authors/OL1A"}]);
    edition["works"] = serde_json::json!([{"key": "@evil.invalid/works/OL1W"}]);
    let mut routes = dune_routes();
    routes.insert("/books/OL22597282M.json", json(&edition.to_string()));
    let server = serve(routes);
    let found = client(&server, 0)
        .edition_by_isbn(&Isbn::parse("9780441172719").unwrap())
        .await
        .unwrap();
    assert!(found.edition.authors.is_empty());
    assert_eq!(found.edition.work_key, None);
    let paths: Vec<String> = server
        .log
        .lock()
        .unwrap()
        .iter()
        .map(|(p, _)| p.clone())
        .collect();
    assert_eq!(
        paths,
        ["/isbn/9780441172719.json", "/books/OL22597282M.json"]
    );
}

#[tokio::test]
async fn an_edition_that_does_not_match_the_request_is_rejected() {
    let mut other: serde_json::Value =
        serde_json::from_str(&fixture("edition_OL22597282M.json")).unwrap();
    other["isbn_10"] = serde_json::json!(["0441172660"]);
    let server = serve(HashMap::from([
        // No redirect, and the record doesn't list the ISBN.
        ("/isbn/9780441172719.json", json(&other.to_string())),
        // A redirect to one record that answers with another.
        ("/isbn/9780306406157.json", redirect("/books/OL5M.json")),
        ("/books/OL5M.json", json(&other.to_string())),
        // A keyed lookup answered with a different edition, without a redirect.
        ("/books/OL6M.json", json(&other.to_string())),
        // A merged edition redirecting to the surviving record is fine.
        ("/books/OL7M.json", redirect("/books/OL22597282M.json")),
        ("/books/OL22597282M.json", json(&other.to_string())),
        (
            "/authors/OL79034A.json",
            json(&fixture("author_OL79034A.json")),
        ),
    ]));
    let ol = client(&server, 0);
    for isbn in ["9780441172719", "9780306406157"] {
        let result = ol.edition_by_isbn(&Isbn::parse(isbn).unwrap()).await;
        assert!(matches!(result, Err(MetaError::Parse(_))), "{isbn}");
    }
    assert!(matches!(
        ol.edition_by_key("OL6M").await,
        Err(MetaError::Parse(_))
    ));
    assert_eq!(
        ol.edition_by_key("OL7M").await.unwrap().edition_key,
        "/books/OL22597282M"
    );
}

#[tokio::test]
async fn a_failing_author_or_work_keeps_the_edition() {
    let mut routes = dune_routes();
    routes.insert("/authors/OL79034A.json", status(500));
    let server = serve(routes);
    let found = client(&server, 0)
        .edition_by_isbn(&Isbn::parse("9780441172719").unwrap())
        .await
        .unwrap();
    assert_eq!(found.edition.title, "Dune");
    assert!(found.edition.authors.is_empty());

    let mut edition: serde_json::Value =
        serde_json::from_str(&fixture("edition_OL22597282M.json")).unwrap();
    edition.as_object_mut().unwrap().remove("authors");
    let mut routes = dune_routes();
    routes.insert("/books/OL22597282M.json", json(&edition.to_string()));
    routes.insert("/works/OL893414W.json", json("{not json"));
    let server = serve(routes);
    let found = client(&server, 0)
        .edition_by_key("OL22597282M")
        .await
        .unwrap();
    assert!(found.authors.is_empty());
    let mut routes = dune_routes();
    routes.insert("/authors/OL79034A.json", status(0));
    let server = serve(routes);
    let found = client(&server, 0)
        .edition_by_key("OL22597282M")
        .await
        .unwrap();
    assert_eq!(found.title, "Dune");
    assert!(found.authors.is_empty());
}

#[tokio::test]
async fn provider_isbns_with_unicode_are_dropped_not_a_crash() {
    let mut edition: serde_json::Value =
        serde_json::from_str(&fixture("edition_OL22597282M.json")).unwrap();
    edition["isbn_10"] = serde_json::json!(["044117271é", "0441172717"]);
    let mut routes = dune_routes();
    routes.insert("/books/OL22597282M.json", json(&edition.to_string()));
    let server = serve(routes);
    let found = client(&server, 0)
        .edition_by_key("OL22597282M")
        .await
        .unwrap();
    assert_eq!(found.isbn_10, ["0441172717"]);
}
