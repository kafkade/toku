//! Cover downloads against a local fixture server: the cover-ID redirect chain, "no cover"
//! versus throttling, ISBN rate-limit pauses that leave other requests alone, Retry-After,
//! refused hosts, image validation, size caps, pacing, and offline.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use toku_meta::{
    CoverKey, CoverOutcome, CoverSize, Lane, MetaError, OpenLibrary, Pacer, PauseScope,
    ProviderBackoff,
};

#[derive(Clone)]
struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

fn ok(body: Vec<u8>) -> Reply {
    Reply {
        status: 200,
        headers: vec![],
        body,
    }
}

fn status(code: u16) -> Reply {
    Reply {
        status: code,
        headers: vec![],
        body: vec![],
    }
}

fn redirect(to: &str) -> Reply {
    Reply {
        status: 302,
        headers: vec![("Location", to.to_string())],
        body: vec![],
    }
}

struct Server {
    base: String,
    log: Arc<Mutex<Vec<(String, Instant)>>>,
}

fn serve(routes: HashMap<&'static str, Reply>) -> Server {
    serve_delayed(routes, HashMap::new())
}

/// A server answering each connection on its own thread; `delays` holds a path's answer back.
fn serve_delayed(
    routes: HashMap<&'static str, Reply>,
    delays: HashMap<&'static str, Duration>,
) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let log2 = log.clone();
    let routes = Arc::new(routes);
    let delays = Arc::new(delays);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let (routes, delays, log) = (routes.clone(), delays.clone(), log2.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                        break;
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/");
                let path = path.split('?').next().unwrap().to_string();
                log.lock().unwrap().push((path.clone(), Instant::now()));
                if let Some(delay) = delays.get(path.as_str()) {
                    std::thread::sleep(*delay);
                }
                let reply = routes
                    .get(path.as_str())
                    .cloned()
                    .unwrap_or_else(|| status(404));
                let mut head = format!(
                    "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                    reply.status,
                    reply.body.len()
                );
                for (k, v) in &reply.headers {
                    head.push_str(&format!("{k}: {v}\r\n"));
                }
                head.push_str("\r\n");
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&reply.body);
            });
        }
    });
    Server { base, log }
}

fn client(server: &Server, pacer: Pacer) -> OpenLibrary {
    OpenLibrary::with_base_url(&server.base, Arc::new(pacer)).unwrap()
}

fn fast() -> Pacer {
    Pacer::new(Duration::ZERO)
}

fn jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08];
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1, 0xFF, 0xD9]);
    bytes
}

fn key(s: &str) -> CoverKey {
    s.parse().unwrap()
}

fn paths(server: &Server) -> Vec<String> {
    server
        .log
        .lock()
        .unwrap()
        .iter()
        .map(|(p, _)| p.clone())
        .collect()
}

#[tokio::test]
async fn a_cover_id_follows_the_archive_redirects_and_is_saved_by_hash() {
    let image = jpeg(180, 270);
    let server = serve(HashMap::from([
        (
            "/b/id/8231856-M.jpg",
            redirect("/download/m_covers/8231856-M.jpg"),
        ),
        (
            "/download/m_covers/8231856-M.jpg",
            redirect("/view_archive.php"),
        ),
        ("/view_archive.php", ok(image.clone())),
    ]));
    let dir = tempfile::tempdir().unwrap();
    let ol = client(&server, Pacer::new(Duration::from_millis(100)));
    let outcome = ol
        .download_cover(&key("id:8231856"), CoverSize::Medium, dir.path())
        .await
        .unwrap();
    let CoverOutcome::Saved { hash, file_name } = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(file_name, format!("{hash}.jpg"));
    assert_eq!(std::fs::read(dir.path().join(&file_name)).unwrap(), image);

    // Every hop went through the pacer. These are arrival times, which scheduling jitter can
    // pull closer than the pacer's send-side spacing (a 94.96 ms gap failed a 95 ms bound on
    // Windows CI); unpaced requests arrive about 1 ms apart, so half the interval proves the
    // pacing. The exact spacing is tested with paused time in `pacer.rs`.
    let log = server.log.lock().unwrap();
    assert_eq!(log.len(), 3);
    for pair in log.windows(2) {
        assert!(
            pair[1].1 - pair[0].1 >= Duration::from_millis(50),
            "{:?}",
            pair[1].1 - pair[0].1
        );
    }
}

#[tokio::test]
async fn olid_and_isbn_keys_use_their_paths_and_no_cover_is_not_an_error() {
    let server = serve(HashMap::from([
        ("/b/olid/OL22597282M-M.jpg", ok(jpeg(10, 10))),
        ("/b/isbn/9780441172719-L.jpg", ok(jpeg(10, 10))),
    ]));
    let dir = tempfile::tempdir().unwrap();
    let ol = client(&server, fast());
    for (k, size) in [
        ("olid:OL22597282M", CoverSize::Medium),
        ("isbn:9780441172719", CoverSize::Large),
    ] {
        let outcome = ol.download_cover(&key(k), size, dir.path()).await.unwrap();
        assert!(
            matches!(outcome, CoverOutcome::Saved { .. }),
            "{k}: {outcome:?}"
        );
    }
    let none = ol
        .download_cover(&key("olid:OL1M"), CoverSize::Medium, dir.path())
        .await
        .unwrap();
    assert_eq!(none, CoverOutcome::NoCover);
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        1,
        "same image, one file"
    );
}

#[tokio::test]
async fn an_isbn_403_pauses_isbn_covers_only() {
    let server = serve(HashMap::from([
        (
            "/b/isbn/9780441172719-M.jpg",
            Reply {
                status: 403,
                headers: vec![("Retry-After", "600".into())],
                body: vec![],
            },
        ),
        ("/b/olid/OL22597282M-M.jpg", ok(jpeg(10, 10))),
    ]));
    let dir = tempfile::tempdir().unwrap();
    let ol = client(&server, fast());
    let throttled = ol
        .download_cover(&key("isbn:9780441172719"), CoverSize::Medium, dir.path())
        .await
        .unwrap();
    let CoverOutcome::Throttled { scope, until } = throttled else {
        panic!("{throttled:?}")
    };
    assert_eq!(scope, PauseScope::Isbn);
    assert!((until - chrono::Utc::now()).num_seconds() > 590);

    let sent = server.log.lock().unwrap().len();
    let again = ol
        .download_cover(&key("isbn:9780002235730"), CoverSize::Medium, dir.path())
        .await
        .unwrap();
    assert!(matches!(
        again,
        CoverOutcome::Throttled {
            scope: PauseScope::Isbn,
            ..
        }
    ));
    assert_eq!(
        server.log.lock().unwrap().len(),
        sent,
        "no ISBN request while paused"
    );

    let other = ol
        .download_cover(&key("olid:OL22597282M"), CoverSize::Medium, dir.path())
        .await
        .unwrap();
    assert!(
        matches!(other, CoverOutcome::Saved { .. }),
        "cover-ID and edition covers continue"
    );
}

#[tokio::test]
async fn a_429_pauses_everything_for_its_retry_after() {
    let server = serve(HashMap::from([(
        "/b/olid/OL1M-M.jpg",
        Reply {
            status: 429,
            headers: vec![("Retry-After", "30".into())],
            body: vec![],
        },
    )]));
    let dir = tempfile::tempdir().unwrap();
    let ol = client(&server, fast());
    let throttled = ol
        .download_cover(&key("olid:OL1M"), CoverSize::Medium, dir.path())
        .await
        .unwrap();
    let CoverOutcome::Throttled {
        scope: PauseScope::All,
        until,
    } = throttled
    else {
        panic!("{throttled:?}")
    };
    let secs = (until - chrono::Utc::now()).num_seconds();
    assert!((25..=30).contains(&secs), "{secs}");
    let next = ol
        .download_cover(&key("id:5"), CoverSize::Medium, dir.path())
        .await
        .unwrap();
    assert!(matches!(
        next,
        CoverOutcome::Throttled {
            scope: PauseScope::All,
            ..
        }
    ));
    assert_eq!(paths(&server).len(), 1);
}

#[tokio::test]
async fn a_403_from_archive_storage_is_an_error_not_a_rate_limit() {
    let server = serve(HashMap::from([
        ("/b/isbn/9780441172719-M.jpg", redirect("/storage/x.jpg")),
        ("/storage/x.jpg", status(403)),
    ]));
    let dir = tempfile::tempdir().unwrap();
    let backoff = Arc::new(ProviderBackoff::in_memory());
    let ol = client(&server, fast()).with_backoff(backoff.clone());
    let result = ol
        .download_cover(&key("isbn:9780441172719"), CoverSize::Medium, dir.path())
        .await;
    assert!(
        matches!(result, Err(MetaError::Provider { status: 403, .. })),
        "{result:?}"
    );
    assert_eq!(backoff.paused_until(true), None);
}

#[tokio::test]
async fn unacceptable_responses_are_refused() {
    let big = {
        let mut body = jpeg(10, 10);
        body.resize(toku_meta::MAX_COVER_BYTES + 1, 0);
        body
    };
    let server = serve(HashMap::from([
        ("/b/id/1-M.jpg", ok(b"<html>not an image</html>".to_vec())),
        ("/b/id/2-M.jpg", ok(jpeg(10_000, 10_000))),
        ("/b/id/3-M.jpg", ok(big)),
        ("/b/id/4-M.jpg", redirect("http://example.invalid/x.jpg")),
        ("/b/id/5-M.jpg", status(500)),
    ]));
    let dir = tempfile::tempdir().unwrap();
    let ol = client(&server, fast());
    for id in 1..=4 {
        let result = ol
            .download_cover(&CoverKey::Id(id), CoverSize::Medium, dir.path())
            .await;
        assert!(
            matches!(result, Err(MetaError::Parse(_))),
            "{id}: {result:?}"
        );
    }
    let result = ol
        .download_cover(&CoverKey::Id(5), CoverSize::Medium, dir.path())
        .await;
    assert!(matches!(
        result,
        Err(MetaError::Provider { status: 500, .. })
    ));
    assert_eq!(
        std::fs::read_dir(dir.path())
            .map(|d| d.count())
            .unwrap_or(0),
        0,
        "nothing saved"
    );
}

#[tokio::test]
async fn isbn_covers_are_spaced_by_their_lane_while_others_continue() {
    let server = serve(HashMap::from([
        ("/b/isbn/9780441172719-M.jpg", ok(jpeg(10, 10))),
        ("/b/isbn/9780002235730-M.jpg", ok(jpeg(11, 11))),
        ("/b/olid/OL1M-M.jpg", ok(jpeg(12, 12))),
    ]));
    let dir = tempfile::tempdir().unwrap();
    let ol = Arc::new(client(
        &server,
        Pacer::new(Duration::from_millis(50))
            .with_lane(Lane::IsbnCovers, Duration::from_millis(600)),
    ));
    let start = Instant::now();
    ol.download_cover(&key("isbn:9780441172719"), CoverSize::Medium, dir.path())
        .await
        .unwrap();
    let second = {
        let ol = ol.clone();
        let dir = dir.path().to_path_buf();
        tokio::spawn(async move {
            ol.download_cover(&key("isbn:9780002235730"), CoverSize::Medium, &dir)
                .await
                .unwrap();
            Instant::now()
        })
    };
    tokio::time::sleep(Duration::from_millis(10)).await;
    ol.download_cover(&key("olid:OL1M"), CoverSize::Medium, dir.path())
        .await
        .unwrap();
    let olid_done = Instant::now();
    let isbn_done = second.await.unwrap();
    assert!(
        olid_done - start < Duration::from_millis(400),
        "{:?}",
        olid_done - start
    );
    assert!(
        isbn_done - start >= Duration::from_millis(600),
        "{:?}",
        isbn_done - start
    );
}

#[tokio::test]
async fn offline_is_unavailable() {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let ol = OpenLibrary::with_base_url(&base, Arc::new(fast())).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let result = ol
        .download_cover(&key("id:1"), CoverSize::Medium, dir.path())
        .await;
    assert!(
        matches!(result, Err(MetaError::Unavailable(_))),
        "{result:?}"
    );
}

/// A metadata lookup already waiting for its turn is refused, not sent, once a cover request
/// ahead of it is throttled.
#[tokio::test]
async fn a_throttled_cover_stops_metadata_already_waiting() {
    let server = serve(HashMap::from([(
        "/b/olid/OL1M-M.jpg",
        Reply {
            status: 503,
            headers: vec![("Retry-After", "30".into())],
            body: vec![],
        },
    )]));
    let dir = tempfile::tempdir().unwrap();
    let ol = Arc::new(client(&server, Pacer::new(Duration::from_millis(200))));
    let cover = {
        let ol = ol.clone();
        let dir = dir.path().to_path_buf();
        tokio::spawn(async move {
            ol.download_cover(&key("olid:OL1M"), CoverSize::Medium, &dir)
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    let lookup = ol.edition_by_key("OL22597282M").await;
    assert!(
        matches!(lookup, Err(MetaError::Provider { status: 429, retry_after: Some(s) }) if s > 20),
        "{lookup:?}"
    );
    assert!(matches!(
        cover.await.unwrap(),
        Ok(CoverOutcome::Throttled {
            scope: PauseScope::All,
            ..
        })
    ));
    assert_eq!(
        paths(&server),
        ["/b/olid/OL1M-M.jpg"],
        "the lookup sent nothing"
    );
}

/// An archive.org hop that succeeds after another request's ISBN 403 doesn't clear the ISBN
/// pause: only the Covers API's own answer to an ISBN request does.
#[tokio::test]
async fn an_archive_hop_does_not_clear_an_isbn_pause() {
    let server = serve_delayed(
        HashMap::from([
            ("/b/isbn/9780441172719-M.jpg", redirect("/storage/a.jpg")),
            ("/storage/a.jpg", ok(jpeg(10, 10))),
            ("/b/isbn/9780002235730-M.jpg", status(403)),
        ]),
        // A's first hop is slow, so B is already waiting when A asks for its second hop.
        HashMap::from([("/b/isbn/9780441172719-M.jpg", Duration::from_millis(200))]),
    );
    let dir = tempfile::tempdir().unwrap();
    let backoff = Arc::new(ProviderBackoff::in_memory());
    let ol = Arc::new(client(&server, fast()).with_backoff(backoff.clone()));
    let a = {
        let (ol, dir) = (ol.clone(), dir.path().to_path_buf());
        tokio::spawn(async move {
            ol.download_cover(&key("isbn:9780441172719"), CoverSize::Medium, &dir)
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    let b = ol
        .download_cover(&key("isbn:9780002235730"), CoverSize::Medium, dir.path())
        .await
        .unwrap();
    assert!(matches!(
        b,
        CoverOutcome::Throttled {
            scope: PauseScope::Isbn,
            ..
        }
    ));
    assert!(matches!(a.await.unwrap(), Ok(CoverOutcome::Saved { .. })));
    assert_eq!(
        paths(&server),
        [
            "/b/isbn/9780441172719-M.jpg",
            "/b/isbn/9780002235730-M.jpg",
            "/storage/a.jpg"
        ],
        "B's 403 came before A's archive hop"
    );
    assert!(
        backoff.paused_until(true).is_some(),
        "the ISBN pause survives"
    );
}
