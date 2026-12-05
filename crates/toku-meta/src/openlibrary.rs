//! Open Library: edition lookup by ISBN or edition key, edition-level search, and covers.
//!
//! Every request goes through a [`Pacer`] (one request at a time, at most one start per
//! second by default — Open Library's rate for clients without a contact address), so lookups
//! and cover downloads share one budget, and through a [`ProviderBackoff`]: a throttled request
//! (429) with a short `Retry-After` is retried once; otherwise 429 or 503 pauses requests.
//!
//! Search asks Open Library for the best matching **edition** of each work (`lang` is a
//! preference), so what is shown is a specific edition with its own ISBNs and language — the
//! edition that gets added (#242).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use toku_core::Isbn;

use crate::backoff::{PauseScope, ProviderBackoff, parse_retry_after};
use crate::covers::{CoverKey, CoverOutcome, CoverSize};
use crate::{Lane, MetaError, Pacer};

/// Production API root.
pub const OPEN_LIBRARY: &str = "https://openlibrary.org";
/// Production covers root.
pub const COVERS: &str = "https://covers.openlibrary.org";
/// Identifies Toku to Open Library (a project URL; no contact email is configured, so the
/// default request rate applies).
pub const USER_AGENT: &str = concat!(
    "toku/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/kafkade/toku)"
);
/// Most author records fetched for one edition.
pub const MAX_AUTHOR_LOOKUPS: usize = 3;
/// Longest `Retry-After` honored with one retry; longer throttling is reported.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(5);
/// Most redirects followed for one request (each is paced).
const MAX_REDIRECTS: usize = 3;

// ── Types ────────────────────────────────────────────────────────────────

/// One edition, as Open Library describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Edition {
    /// `/books/OL…M`.
    pub edition_key: String,
    /// `/works/OL…W`, if known.
    pub work_key: Option<String>,
    pub title: String,
    pub subtitle: Option<String>,
    pub description: Option<String>,
    pub authors: Vec<String>,
    /// The edition named no authors, so these come from its work.
    pub authors_from_work: bool,
    pub page_count: Option<i32>,
    pub publishers: Vec<String>,
    pub publish_date: Option<String>,
    /// Open Library language code (for example `eng`, `fre`).
    pub language: Option<String>,
    pub isbn_13: Vec<String>,
    pub isbn_10: Vec<String>,
    pub cover_id: Option<i64>,
}

/// How an ISBN lookup established its edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsbnMatch {
    /// The edition lists the ISBN.
    Edition,
    /// Open Library's ISBN index pointed to this edition, but its record doesn't list it.
    Redirect,
}

/// The edition found for an ISBN.
#[derive(Debug, Clone, PartialEq)]
pub struct IsbnLookup {
    pub edition: Edition,
    pub matched_by: IsbnMatch,
}

/// One search result: a work's best matching edition.
#[derive(Debug, Clone, PartialEq)]
pub struct EditionHit {
    /// `/books/OL…M`, or `None` when Open Library returned no edition for the work.
    pub edition_key: Option<String>,
    pub work_key: String,
    pub title: String,
    pub subtitle: Option<String>,
    /// The work's authors.
    pub authors: Vec<String>,
    pub language: Option<String>,
    pub isbns: Vec<String>,
    pub publishers: Vec<String>,
    pub publish_date: Option<String>,
    pub cover_id: Option<i64>,
    pub first_publish_year: Option<i32>,
    pub edition_count: i32,
    /// The work's median page count (not the edition's).
    pub work_median_pages: Option<i32>,
    /// Every language the work's editions are in.
    pub work_languages: Vec<String>,
}

/// The URL of a cover image (`size` is `S`, `M`, or `L`). Nothing is downloaded.
pub fn cover_url(cover_id: i64, size: char) -> String {
    format!("{COVERS}/b/id/{cover_id}-{size}.jpg")
}

/// Normalize an edition key (`OL123M` or `/books/OL123M`) or reject it.
pub fn edition_key(input: &str) -> Result<String, MetaError> {
    typed_key(input.trim(), "/books/", 'M').ok_or_else(|| {
        MetaError::InvalidInput(format!("\"{input}\" isn't an Open Library edition key"))
    })
}

/// `{prefix}OL<digits>{suffix}` (the prefix is optional in `key`), or `None`.
fn typed_key(key: &str, prefix: &str, suffix: char) -> Option<String> {
    let id = key.strip_prefix(prefix).unwrap_or(key);
    let digits = id.strip_prefix("OL")?.strip_suffix(suffix)?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("{prefix}{id}"))
}

/// A JSON response and where it came from.
struct Fetched {
    value: Value,
    /// The final URL, after redirects.
    url: reqwest::Url,
    redirected: bool,
}

impl Fetched {
    /// Whether a redirect led to the record `key` (`/books/OL…M`).
    fn redirected_to(&self, key: &str) -> bool {
        self.redirected && self.url.path() == format!("{key}.json")
    }
}

// ── Client ───────────────────────────────────────────────────────────────

/// An Open Library client sharing a pacer. It follows redirects itself, so every hop is paced.
#[derive(Clone)]
pub struct OpenLibrary {
    pub(crate) client: reqwest::Client,
    base: String,
    /// Every metadata request, including each redirect hop, must stay on this origin.
    origin: reqwest::Url,
    pub(crate) covers_base: reqwest::Url,
    /// Covers may also come from the covers origin itself (a test fixture server).
    pub(crate) fixture_origin: bool,
    pub(crate) pacer: Arc<Pacer>,
    pub(crate) backoff: Arc<ProviderBackoff>,
}

impl OpenLibrary {
    /// The production API and Covers API with the process-wide pacer and backoff.
    pub fn new() -> Result<Self, MetaError> {
        let mut ol = Self::build(OPEN_LIBRARY, Pacer::global())?;
        ol.covers_base = reqwest::Url::parse(COVERS).expect("valid covers URL");
        ol.fixture_origin = false;
        ol.backoff = ProviderBackoff::global();
        Ok(ol)
    }

    /// A local fixture server for tests, serving both the API and covers, with its own pacer and
    /// an unsaved backoff. Not used by the apps.
    pub fn with_base_url(base: &str, pacer: Arc<Pacer>) -> Result<Self, MetaError> {
        Self::build(base, pacer)
    }

    /// Use `backoff` instead (tests).
    pub fn with_backoff(mut self, backoff: Arc<ProviderBackoff>) -> Self {
        self.backoff = backoff;
        self
    }

    fn build(base: &str, pacer: Arc<Pacer>) -> Result<Self, MetaError> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(MetaError::from_transport)?;
        let origin =
            reqwest::Url::parse(base).map_err(|e| MetaError::InvalidInput(e.to_string()))?;
        Ok(Self {
            client,
            base: base.trim_end_matches('/').to_string(),
            covers_base: origin.clone(),
            origin,
            fixture_origin: true,
            pacer,
            backoff: Arc::new(ProviderBackoff::in_memory()),
        })
    }

    /// The edition behind an ISBN (10 or 13).
    pub async fn edition_by_isbn(&self, isbn: &Isbn) -> Result<IsbnLookup, MetaError> {
        let isbn13 = isbn.to_isbn13();
        let mut fetched = self
            .get(&format!("/isbn/{isbn13}.json"))
            .await?
            .ok_or_else(|| MetaError::NotFound(isbn13.clone()))?;
        let edition = self.edition_from(fetched.value.take()).await?;
        let forms = [Some(isbn13.clone()), isbn.to_isbn10()];
        let listed = forms
            .iter()
            .flatten()
            .any(|f| edition.isbn_13.contains(f) || edition.isbn_10.contains(f));
        let matched_by = if listed {
            IsbnMatch::Edition
        } else if fetched.redirected_to(&edition.edition_key) {
            // Open Library's ISBN index sent us to this edition, whose record omits the ISBN.
            IsbnMatch::Redirect
        } else {
            return Err(MetaError::Parse(format!(
                "Open Library returned an edition that doesn't match ISBN {isbn13}"
            )));
        };
        Ok(IsbnLookup {
            edition,
            matched_by,
        })
    }

    /// An edition by its key (`/books/OL…M`).
    pub async fn edition_by_key(&self, key: &str) -> Result<Edition, MetaError> {
        let key = edition_key(key)?;
        let mut fetched = self
            .get(&format!("{key}.json"))
            .await?
            .ok_or_else(|| MetaError::NotFound(key.clone()))?;
        let edition = self.edition_from(fetched.value.take()).await?;
        // A merged edition redirects to the surviving record; anything else must be the
        // edition asked for.
        if edition.edition_key != key && !fetched.redirected_to(&edition.edition_key) {
            return Err(MetaError::Parse(format!(
                "Open Library returned {} for {key}",
                edition.edition_key
            )));
        }
        Ok(edition)
    }

    /// Search by title and/or author. Each hit is the work's best edition for `lang`
    /// (an ISO 639-1 code such as `en`; a preference, not a filter).
    pub async fn search_editions(
        &self,
        query: &str,
        limit: usize,
        lang: Option<&str>,
    ) -> Result<Vec<EditionHit>, MetaError> {
        let query = query.trim();
        if query.is_empty() {
            return Err(MetaError::InvalidInput("Enter a title or author.".into()));
        }
        let limit = limit.clamp(1, 50).to_string();
        let mut params = vec![
            ("q", query),
            ("limit", limit.as_str()),
            (
                "fields",
                "key,title,subtitle,author_name,first_publish_year,edition_count,\
                 number_of_pages_median,language,editions,editions.key,editions.title,\
                 editions.subtitle,editions.language,editions.isbn,editions.publisher,\
                 editions.publish_date,editions.cover_i",
            ),
        ];
        if let Some(lang) = lang.filter(|l| !l.is_empty()) {
            params.push(("lang", lang));
        }
        let url = reqwest::Url::parse_with_params(&format!("{}/search.json", self.base), &params)
            .map_err(|e| MetaError::InvalidInput(e.to_string()))?;
        let raw: RawSearch = self
            .get_url(url)
            .await?
            .map(|f| serde_json::from_value(f.value))
            .transpose()
            .map_err(|e| MetaError::Parse(e.to_string()))?
            .ok_or(MetaError::Provider {
                status: 404,
                retry_after: None,
            })?;
        Ok(raw.docs.into_iter().map(EditionHit::from).collect())
    }

    // ── Internals ────────────────────────────────────────────────────────

    async fn edition_from(&self, raw: Value) -> Result<Edition, MetaError> {
        let raw: RawEdition =
            serde_json::from_value(raw).map_err(|e| MetaError::Parse(e.to_string()))?;
        let edition_key = raw
            .key
            .as_deref()
            .and_then(|k| typed_key(k, "/books/", 'M'))
            .ok_or_else(|| MetaError::Parse("edition without a valid key".into()))?;
        // Keys from responses become request paths, so only well-formed ones are used.
        let work_key = raw
            .works
            .as_ref()
            .and_then(|w| w.first())
            .and_then(|w| w.key.as_deref())
            .and_then(|k| typed_key(k, "/works/", 'W'));

        let mut authors = self
            .author_names(raw.authors.iter().flatten().filter_map(|a| a.key.clone()))
            .await?;
        let mut authors_from_work = false;
        if authors.is_empty()
            && let Some(work) = &work_key
            && let Some(work_raw) = self.secondary(&format!("{work}.json")).await?
        {
            let work: RawWork = serde_json::from_value(work_raw.value).unwrap_or_default();
            authors = self
                .author_names(
                    work.authors
                        .into_iter()
                        .flatten()
                        .filter_map(|a| a.author.and_then(|r| r.key)),
                )
                .await?;
            authors_from_work = !authors.is_empty();
        }

        Ok(Edition {
            edition_key,
            work_key,
            title: raw.title,
            subtitle: raw.subtitle.filter(|s| !s.trim().is_empty()),
            description: raw.description.map(|d| match d {
                Description::Simple(s) => s,
                Description::Object { value } => value,
            }),
            authors,
            authors_from_work,
            page_count: raw.number_of_pages.filter(|p| *p > 0),
            publishers: raw.publishers.unwrap_or_default(),
            publish_date: raw.publish_date,
            language: raw
                .languages
                .and_then(|l| l.into_iter().next())
                .and_then(|l| l.key)
                .map(|k| k.trim_start_matches("/languages/").to_string()),
            isbn_13: clean_isbns(raw.isbn_13),
            isbn_10: clean_isbns(raw.isbn_10),
            cover_id: raw.covers.and_then(|c| c.into_iter().find(|id| *id > 0)),
        })
    }

    /// Names for up to [`MAX_AUTHOR_LOOKUPS`] author keys; a missing author is skipped.
    async fn author_names(
        &self,
        keys: impl Iterator<Item = String>,
    ) -> Result<Vec<String>, MetaError> {
        let mut names = Vec::new();
        let keys = keys.filter_map(|k| typed_key(&k, "/authors/", 'A'));
        for key in keys.take(MAX_AUTHOR_LOOKUPS) {
            if let Some(raw) = self.secondary(&format!("{key}.json")).await?
                && let Ok(author) = serde_json::from_value::<RawAuthor>(raw.value)
                && !names.contains(&author.name)
            {
                names.push(author.name);
            }
        }
        Ok(names)
    }

    /// A record that enriches an already loaded edition (its work or authors). Enrichment is
    /// best-effort: a missing, failing, unreadable, or unreachable record is skipped.
    async fn secondary(&self, path: &str) -> Result<Option<Fetched>, MetaError> {
        Ok(self.get(path).await.ok().flatten())
    }

    async fn get(&self, path: &str) -> Result<Option<Fetched>, MetaError> {
        let url = reqwest::Url::parse(&format!("{}{path}", self.base))
            .map_err(|e| MetaError::InvalidInput(e.to_string()))?;
        self.get_url(url).await
    }

    /// GET JSON through the pacer. `None` for 404. Every request stays on the client's origin
    /// (scheme, host, and port). Redirects (at most [`MAX_REDIRECTS`]) are followed hop by
    /// hop, each paced; a 429 with a short `Retry-After` is retried once.
    async fn get_url(&self, url: reqwest::Url) -> Result<Option<Fetched>, MetaError> {
        let mut url = url;
        let mut redirects = 0;
        let mut retried = false;
        loop {
            if url.origin() != self.origin.origin() {
                return Err(MetaError::Parse(format!("refusing to request {url}")));
            }
            // Refused at admission while paused; throttling and success are recorded before the
            // next request is admitted.
            let sent = self
                .pacer
                .run_checked(
                    Lane::Default,
                    || self.backoff.paused_until(false),
                    || async {
                        let resp = self.client.get(url.clone()).send().await?;
                        let status = resp.status();
                        let retry_after = resp
                            .headers()
                            .get(reqwest::header::RETRY_AFTER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| parse_retry_after(v, chrono::Utc::now()));
                        if status == reqwest::StatusCode::TOO_MANY_REQUESTS
                            || status == reqwest::StatusCode::SERVICE_UNAVAILABLE
                        {
                            self.backoff.pause(PauseScope::All, retry_after);
                        } else if status.is_success() {
                            self.backoff.succeeded(false);
                        }
                        Ok::<_, reqwest::Error>((resp, retry_after))
                    },
                )
                .await;
            let (resp, retry_after) = match sent {
                Err(until) => {
                    let wait = (until - chrono::Utc::now()).to_std().unwrap_or_default();
                    // A short pause (for example a 429 with a brief Retry-After) is waited out
                    // once; a longer one is reported.
                    if !retried && wait <= MAX_RETRY_AFTER {
                        retried = true;
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    return Err(MetaError::Provider {
                        status: 429,
                        retry_after: Some(wait.as_secs().max(1)),
                    });
                }
                Ok(result) => result.map_err(MetaError::from_transport)?,
            };
            let status = resp.status();
            if status.is_redirection() {
                let location = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| MetaError::Parse("redirect without a location".into()))?;
                let next = url
                    .join(location)
                    .map_err(|e| MetaError::Parse(e.to_string()))?;
                if next.origin() != self.origin.origin() || redirects >= MAX_REDIRECTS {
                    return Err(MetaError::Parse(format!("unexpected redirect to {next}")));
                }
                redirects += 1;
                url = next;
                continue;
            }
            if status == reqwest::StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if status.is_success() {
                let redirected = redirects > 0;
                return resp
                    .json::<Value>()
                    .await
                    .map(|value| {
                        Some(Fetched {
                            value,
                            url,
                            redirected,
                        })
                    })
                    .map_err(|e| {
                        if e.is_decode() {
                            MetaError::Parse(e.to_string())
                        } else {
                            MetaError::from_transport(e)
                        }
                    });
            }
            // A 429 with a short Retry-After: wait out the pause it set, once, and retry.
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS
                && !retried
                && retry_after.is_some_and(|after| after <= MAX_RETRY_AFTER)
            {
                continue;
            }
            return Err(MetaError::Provider {
                status: status.as_u16(),
                retry_after: retry_after.map(|d| d.as_secs()),
            });
        }
    }
}

fn clean_isbns(values: Option<Vec<String>>) -> Vec<String> {
    let mut out = Vec::new();
    // Only well-formed ISBNs, so a preview never carries one the add would reject.
    for v in values.unwrap_or_default() {
        if let Ok(isbn) = Isbn::parse_strict(&v) {
            let isbn = isbn.as_str().to_string();
            if !out.contains(&isbn) {
                out.push(isbn);
            }
        }
    }
    out
}

impl From<RawSearchDoc> for EditionHit {
    fn from(doc: RawSearchDoc) -> Self {
        let edition = doc.editions.and_then(|e| e.docs.into_iter().next());
        let (edition_key, title, subtitle, language, isbns, publishers, publish_date, cover_id) =
            match edition {
                Some(e) => (
                    Some(e.key),
                    e.title.unwrap_or_else(|| doc.title.clone()),
                    e.subtitle,
                    e.language.and_then(|l| l.into_iter().next()),
                    clean_isbns(e.isbn),
                    e.publisher.unwrap_or_default(),
                    e.publish_date.and_then(|d| d.into_iter().next()),
                    e.cover_i,
                ),
                None => (
                    None,
                    doc.title.clone(),
                    doc.subtitle.clone(),
                    None,
                    Vec::new(),
                    Vec::new(),
                    None,
                    None,
                ),
            };
        let mut isbns = isbns;
        // ISBN-13 first.
        isbns.sort_by_key(|i| i.len() != 13);
        EditionHit {
            edition_key,
            work_key: doc.key,
            title,
            subtitle,
            authors: doc.author_name.unwrap_or_default(),
            language,
            isbns,
            publishers,
            publish_date,
            cover_id,
            first_publish_year: doc.first_publish_year,
            edition_count: doc.edition_count.unwrap_or(0),
            work_median_pages: doc.number_of_pages_median,
            work_languages: doc.language.unwrap_or_default(),
        }
    }
}

// ── Compatibility API (CLI) ──────────────────────────────────────────────

/// Parsed edition for callers of [`fetch_by_isbn`].
#[derive(Debug, Clone)]
pub struct OpenLibraryBook {
    pub title: String,
    pub subtitle: Option<String>,
    pub description: Option<String>,
    pub page_count: Option<i32>,
    pub pub_date: Option<String>,
    pub language: Option<String>,
    pub publishers: Vec<String>,
    pub authors: Vec<String>,
    pub isbn_13: Option<String>,
    pub isbn_10: Option<String>,
    pub openlibrary_id: Option<String>,
    pub cover_id: Option<i64>,
}

/// A search result for callers of [`search_books`].
#[derive(Debug, Clone)]
pub struct SearchResult {
    pub title: String,
    pub authors: Vec<String>,
    pub first_publish_year: Option<i32>,
    pub edition_count: i32,
    /// An ISBN of the edition shown (`edition_key`), not just any edition of the work.
    pub isbn: Option<String>,
    /// The work's median page count.
    pub page_count: Option<i32>,
    pub openlibrary_key: String,
    /// Languages of all the work's editions.
    pub languages: Vec<String>,
    pub edition_key: Option<String>,
    pub edition_language: Option<String>,
}

fn default_client() -> Result<OpenLibrary, MetaError> {
    OpenLibrary::new()
}

/// Search Open Library by free-text query. Returns up to `limit` results; each result's ISBN
/// belongs to the edition it reports (`edition_key`).
pub async fn search_books(query: &str, limit: usize) -> Result<Vec<SearchResult>, MetaError> {
    let hits = default_client()?
        .search_editions(query, limit, None)
        .await?;
    Ok(hits
        .into_iter()
        .map(|h| SearchResult {
            title: h.title,
            authors: h.authors,
            first_publish_year: h.first_publish_year,
            edition_count: h.edition_count,
            isbn: h.isbns.into_iter().next(),
            page_count: h.work_median_pages,
            openlibrary_key: h.work_key,
            languages: h.work_languages,
            edition_key: h.edition_key,
            edition_language: h.language,
        })
        .collect())
}

/// Fetch book metadata from Open Library by ISBN.
pub async fn fetch_by_isbn(isbn: &str) -> Result<OpenLibraryBook, MetaError> {
    let parsed = Isbn::parse(isbn).map_err(|e| MetaError::InvalidInput(e.to_string()))?;
    let found = default_client()?.edition_by_isbn(&parsed).await?;
    let e = found.edition;
    Ok(OpenLibraryBook {
        title: e.title,
        subtitle: e.subtitle,
        description: e.description,
        page_count: e.page_count,
        pub_date: e.publish_date,
        language: e.language,
        publishers: e.publishers,
        authors: e.authors,
        isbn_13: e.isbn_13.into_iter().next(),
        isbn_10: e.isbn_10.into_iter().next(),
        openlibrary_id: Some(e.edition_key),
        cover_id: e.cover_id,
    })
}

/// Download a cover by ISBN (large) for `toku add --isbn`, saved as `<hash16>.jpg` in
/// `covers_dir` (the CLI's and canonical backup's naming). `None` only when Open Library has no
/// cover; throttling and errors are errors.
///
/// For user-initiated, single-book use only — never bulk prefetching (Open Library's Covers API
/// prohibits crawling). See `docs/validations/cover-image-licensing.md`.
pub async fn fetch_cover(isbn: &str, covers_dir: &Path) -> Result<Option<String>, MetaError> {
    let key = CoverKey::Isbn(
        Isbn::parse(isbn)
            .map_err(|e| MetaError::InvalidInput(e.to_string()))?
            .as_str()
            .to_string(),
    );
    match default_client()?
        .download_cover(&key, CoverSize::Large, covers_dir)
        .await?
    {
        CoverOutcome::Saved { hash, file_name } => {
            let short = hash[..16].to_string();
            let target = covers_dir.join(format!("{short}.jpg"));
            let saved = covers_dir.join(&file_name);
            if target.exists() {
                std::fs::remove_file(&saved)?;
            } else {
                std::fs::rename(&saved, &target)?;
            }
            Ok(Some(short))
        }
        CoverOutcome::NoCover => Ok(None),
        CoverOutcome::Throttled { until, .. } => Err(MetaError::Provider {
            status: 429,
            retry_after: Some((until - chrono::Utc::now()).num_seconds().max(1) as u64),
        }),
    }
}

// ── Raw API response structs ─────────────────────────────────────────────

#[derive(Deserialize)]
struct RawSearch {
    docs: Vec<RawSearchDoc>,
}

#[derive(Deserialize)]
struct RawSearchDoc {
    key: String,
    title: String,
    subtitle: Option<String>,
    author_name: Option<Vec<String>>,
    first_publish_year: Option<i32>,
    edition_count: Option<i32>,
    number_of_pages_median: Option<i32>,
    language: Option<Vec<String>>,
    editions: Option<RawSearchEditions>,
}

#[derive(Deserialize)]
struct RawSearchEditions {
    docs: Vec<RawSearchEdition>,
}

#[derive(Deserialize)]
struct RawSearchEdition {
    key: String,
    title: Option<String>,
    subtitle: Option<String>,
    language: Option<Vec<String>>,
    isbn: Option<Vec<String>>,
    publisher: Option<Vec<String>>,
    publish_date: Option<Vec<String>>,
    cover_i: Option<i64>,
}

#[derive(Deserialize)]
struct RawEdition {
    key: Option<String>,
    title: String,
    subtitle: Option<String>,
    description: Option<Description>,
    number_of_pages: Option<i32>,
    publish_date: Option<String>,
    publishers: Option<Vec<String>>,
    authors: Option<Vec<KeyRef>>,
    works: Option<Vec<KeyRef>>,
    languages: Option<Vec<KeyRef>>,
    isbn_13: Option<Vec<String>>,
    isbn_10: Option<Vec<String>>,
    covers: Option<Vec<i64>>,
}

#[derive(Deserialize, Default)]
struct RawWork {
    authors: Option<Vec<RawWorkAuthor>>,
}

#[derive(Deserialize)]
struct RawWorkAuthor {
    author: Option<KeyRef>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Description {
    Simple(String),
    Object { value: String },
}

#[derive(Deserialize)]
struct KeyRef {
    key: Option<String>,
}

#[derive(Deserialize)]
struct RawAuthor {
    name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edition_keys_are_normalized_or_rejected() {
        assert_eq!(edition_key("OL7255645M").unwrap(), "/books/OL7255645M");
        assert_eq!(
            edition_key("/books/OL7255645M").unwrap(),
            "/books/OL7255645M"
        );
        for bad in ["", "OLM", "/works/OL257788W", "OL12a3M", "../etc/passwd"] {
            assert!(edition_key(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn isbns_are_cleaned_and_validated() {
        let cleaned = clean_isbns(Some(vec![
            "978-0-441-17271-9".into(),
            "0441172717".into(),
            "0441172717".into(),
            "1234567890".into(),
        ]));
        assert_eq!(cleaned, ["9780441172719", "0441172717"]);
    }
}
