//! Cover images from the Open Library Covers API, downloaded on demand into a content-addressed
//! cache (`<sha256>.jpg|png`).
//!
//! Requests go through the shared [`Pacer`](crate::Pacer) (each redirect hop too) and
//! [`ProviderBackoff`](crate::ProviderBackoff): ISBN-keyed requests use their own lane (Open
//! Library allows 100 per IP per 5 minutes) and are paused after a 403; 429 or 503 pauses every
//! request. "No cover" (a 404 with `?default=false`) is reported separately from throttling and
//! errors. Only JPEG and PNG images with sane dimensions are kept.

use std::path::Path;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use reqwest::{StatusCode, Url};
use sha2::{Digest, Sha256};
use toku_core::Isbn;

use crate::backoff::{PauseScope, parse_retry_after};
use crate::pacer::Lane;
use crate::{MetaError, OpenLibrary};

/// Largest cover accepted.
pub const MAX_COVER_BYTES: usize = 5 * 1024 * 1024;
/// Largest width or height accepted.
pub const MAX_COVER_PIXELS: u32 = 4096;
/// Most redirects followed (covers by ID go through archive.org twice).
const MAX_COVER_REDIRECTS: usize = 4;

/// What a cover is looked up by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CoverKey {
    /// Open Library's cover ID (not rate-limited).
    Id(u64),
    /// An edition key, `OL…M` (not rate-limited).
    Olid(String),
    /// An ISBN-10 or ISBN-13 (rate-limited).
    Isbn(String),
}

impl CoverKey {
    pub fn is_isbn(&self) -> bool {
        matches!(self, CoverKey::Isbn(_))
    }

    fn path(&self, size: CoverSize) -> String {
        let size = size.letter();
        match self {
            CoverKey::Id(id) => format!("/b/id/{id}-{size}.jpg"),
            CoverKey::Olid(olid) => format!("/b/olid/{olid}-{size}.jpg"),
            CoverKey::Isbn(isbn) => format!("/b/isbn/{isbn}-{size}.jpg"),
        }
    }
}

impl std::fmt::Display for CoverKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoverKey::Id(id) => write!(f, "id:{id}"),
            CoverKey::Olid(olid) => write!(f, "olid:{olid}"),
            CoverKey::Isbn(isbn) => write!(f, "isbn:{isbn}"),
        }
    }
}

impl FromStr for CoverKey {
    type Err = MetaError;

    /// `id:123`, `olid:OL123M` (or `olid:/books/OL123M`), or `isbn:<ISBN>`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = || MetaError::InvalidInput(format!("\"{s}\" isn't a cover key"));
        let (kind, value) = s.split_once(':').ok_or_else(invalid)?;
        match kind {
            "id" => value
                .parse::<u64>()
                .ok()
                .filter(|id| *id > 0)
                .map(CoverKey::Id)
                .ok_or_else(invalid),
            "olid" => crate::openlibrary::edition_key(value)
                .map(|k| CoverKey::Olid(k.trim_start_matches("/books/").to_string()))
                .map_err(|_| invalid()),
            "isbn" => Isbn::parse_strict(value)
                .map(|i| CoverKey::Isbn(i.as_str().to_string()))
                .map_err(|_| invalid()),
            _ => Err(invalid()),
        }
    }
}

/// Cover image size (Open Library: about 45, 180, or 500 pixels wide).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverSize {
    Small,
    Medium,
    Large,
}

impl CoverSize {
    fn letter(self) -> char {
        match self {
            CoverSize::Small => 'S',
            CoverSize::Medium => 'M',
            CoverSize::Large => 'L',
        }
    }
}

/// How a download ended (errors aside).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverOutcome {
    /// Saved (or already cached) as `file_name` in the directory; `hash` is its SHA-256.
    Saved { hash: String, file_name: String },
    /// Open Library has no cover for this key.
    NoCover,
    /// Throttled: nothing was (or will be) requested before `until`.
    Throttled {
        scope: PauseScope,
        until: DateTime<Utc>,
    },
}

impl OpenLibrary {
    /// Download the cover for `key` into `dir` (created if needed). Errors: `Unavailable`
    /// (offline), `TimedOut`, `Provider` (other HTTP errors), `Parse` (not an acceptable image,
    /// or a redirect to a host that isn't Open Library's or archive.org).
    pub async fn download_cover(
        &self,
        key: &CoverKey,
        size: CoverSize,
        dir: &Path,
    ) -> Result<CoverOutcome, MetaError> {
        let isbn = key.is_isbn();
        let mut url = self
            .covers_base
            .join(&key.path(size))
            .map_err(|e| MetaError::InvalidInput(e.to_string()))?;
        url.set_query(Some("default=false"));
        let mut hops = 0;
        loop {
            if !self.cover_host_allowed(&url) {
                return Err(MetaError::Parse(format!("refusing to request {url}")));
            }
            // The Covers API request itself is the first hop; later hops are archive.org storage.
            let first = hops == 0;
            let lane = if first && isbn {
                Lane::IsbnCovers
            } else {
                Lane::Default
            };
            // Refused at admission while paused (no request, no pacing slot used); a response's
            // throttling or success is recorded before the next request is admitted.
            let sent = self
                .pacer
                .run_checked(
                    lane,
                    || {
                        self.backoff.paused_until(first && isbn).map(|until| {
                            let scope = if self.backoff.paused_until(false).is_some() {
                                PauseScope::All
                            } else {
                                PauseScope::Isbn
                            };
                            (scope, until)
                        })
                    },
                    || async {
                        let resp = self.client.get(url.clone()).send().await?;
                        let status = resp.status();
                        let retry_after = resp
                            .headers()
                            .get(reqwest::header::RETRY_AFTER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| parse_retry_after(v, Utc::now()));
                        let throttled = match status {
                            StatusCode::FORBIDDEN if first && isbn => Some((
                                PauseScope::Isbn,
                                self.backoff.pause(PauseScope::Isbn, retry_after),
                            )),
                            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
                                Some((
                                    PauseScope::All,
                                    self.backoff.pause(PauseScope::All, retry_after),
                                ))
                            }
                            // An answer clears the All pause; only the Covers API's own answer
                            // to an ISBN request clears the ISBN pause (not an archive.org hop).
                            s if s.is_success()
                                || s.is_redirection()
                                || (first && s == StatusCode::NOT_FOUND) =>
                            {
                                self.backoff.succeeded(first && isbn);
                                None
                            }
                            _ => None,
                        };
                        Ok::<_, reqwest::Error>((resp, throttled, retry_after))
                    },
                )
                .await;
            let (resp, retry_after) = match sent {
                Err((scope, until)) => return Ok(CoverOutcome::Throttled { scope, until }),
                Ok(Err(e)) => return Err(MetaError::from_transport(e)),
                Ok(Ok((_, Some((scope, until)), _))) => {
                    return Ok(CoverOutcome::Throttled { scope, until });
                }
                Ok(Ok((resp, None, retry_after))) => (resp, retry_after),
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
                hops += 1;
                if hops > MAX_COVER_REDIRECTS {
                    return Err(MetaError::Parse("too many redirects".into()));
                }
                url = next;
                continue;
            }
            match status {
                StatusCode::NOT_FOUND if first => return Ok(CoverOutcome::NoCover),
                s if s.is_success() => {
                    let bytes = read_capped(resp).await?;
                    let ext = validate_image(&bytes)?;
                    return save(&bytes, ext, dir);
                }
                s => {
                    return Err(MetaError::Provider {
                        status: s.as_u16(),
                        retry_after: retry_after.map(|d| d.as_secs()),
                    });
                }
            }
        }
    }

    /// Covers come from `https://covers.openlibrary.org` and archive.org storage (default
    /// port), or from the fixture server a test client was built with.
    fn cover_host_allowed(&self, url: &Url) -> bool {
        if self.fixture_origin && url.origin() == self.covers_base.origin() {
            return true;
        }
        url.scheme() == "https"
            && url.port().is_none()
            && url.host_str().is_some_and(|host| {
                host == "covers.openlibrary.org"
                    || host == "archive.org"
                    || host.strip_suffix(".archive.org").is_some_and(|sub| {
                        !sub.is_empty() && sub.split('.').all(|label| !label.is_empty())
                    })
            })
    }
}

async fn read_capped(mut resp: reqwest::Response) -> Result<Vec<u8>, MetaError> {
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_COVER_BYTES as u64)
    {
        return Err(MetaError::Parse("the cover is too large".into()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(MetaError::from_transport)? {
        if body.len() + chunk.len() > MAX_COVER_BYTES {
            return Err(MetaError::Parse("the cover is too large".into()));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// The file extension for an acceptable image: JPEG or PNG whose header declares dimensions
/// within [`MAX_COVER_PIXELS`].
pub fn validate_image(bytes: &[u8]) -> Result<&'static str, MetaError> {
    let (ext, dims) = if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        ("png", png_dimensions(bytes))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ("jpg", jpeg_dimensions(bytes))
    } else {
        return Err(MetaError::Parse(
            "the cover isn't a JPEG or PNG image".into(),
        ));
    };
    match dims {
        Some((w, h)) if w > 0 && h > 0 && w <= MAX_COVER_PIXELS && h <= MAX_COVER_PIXELS => Ok(ext),
        Some((w, h)) => Err(MetaError::Parse(format!(
            "the cover's size ({w}×{h}) isn't acceptable"
        ))),
        None => Err(MetaError::Parse("the cover image is damaged".into())),
    }
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // Signature, then the IHDR chunk: length (4), "IHDR", width (4), height (4).
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((w, h))
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 4 <= bytes.len() {
        if bytes[i] != 0xFF {
            return None;
        }
        let marker = bytes[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        // Markers without a length.
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        if len < 2 {
            return None;
        }
        // SOF0..SOF15, except DHT (C4), JPG (C8), and DAC (CC).
        if (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker) {
            if i + 9 > bytes.len() {
                return None;
            }
            let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
            return Some((w, h));
        }
        if marker == 0xDA {
            return None; // Start of scan before a frame header.
        }
        i += 2 + len;
    }
    None
}

/// Write `bytes` as `<sha256>.<ext>` in `dir`, atomically. An existing file is kept only if its
/// contents still match its name (a damaged one is replaced).
fn save(bytes: &[u8], ext: &str, dir: &Path) -> Result<CoverOutcome, MetaError> {
    let hash = hex(&Sha256::digest(bytes));
    let file_name = format!("{hash}.{ext}");
    std::fs::create_dir_all(dir)?;
    let path = dir.join(&file_name);
    let intact = std::fs::read(&path).is_ok_and(|existing| hex(&Sha256::digest(&existing)) == hash);
    if !intact {
        // `.<sha256>.<pid>.<nanos>.tmp`, created exclusively in the same directory.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = dir.join(format!(".{hash}.{}.{nanos}.tmp", std::process::id()));
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .and_then(|mut file| {
                use std::io::Write;
                file.write_all(bytes)?;
                file.sync_all()
            })
            .and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
    }
    Ok(CoverOutcome::Saved { hash, file_name })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(64), |mut acc, b| {
        use std::fmt::Write;
        let _ = write!(acc, "{b:02x}");
        acc
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_parse_and_print() {
        for (input, shown) in [
            ("id:8231856", "id:8231856"),
            ("olid:OL22597282M", "olid:OL22597282M"),
            ("olid:/books/OL22597282M", "olid:OL22597282M"),
            ("isbn:978-0-441-17271-9", "isbn:9780441172719"),
            ("isbn:080442957x", "isbn:080442957X"),
        ] {
            assert_eq!(input.parse::<CoverKey>().unwrap().to_string(), shown);
        }
        for bad in [
            "id:0",
            "id:-1",
            "olid:OL1W",
            "isbn:123",
            "olid:../../x",
            "url:x",
            "id",
        ] {
            assert!(bad.parse::<CoverKey>().is_err(), "{bad}");
        }
    }

    pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes
    }

    pub(crate) fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8];
        // APP0 (JFIF), 16 bytes.
        bytes.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        bytes.extend_from_slice(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        // SOF0: length 17, precision 8, height, width, 3 components.
        bytes.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]);
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        bytes.extend_from_slice(&[0xFF, 0xD9]);
        bytes
    }

    #[test]
    fn only_jpeg_and_png_with_sane_dimensions_are_kept() {
        assert_eq!(validate_image(&png(180, 270)).unwrap(), "png");
        assert_eq!(validate_image(&jpeg(180, 270)).unwrap(), "jpg");
        assert!(
            validate_image(&jpeg(10_000, 10_000)).is_err(),
            "a decompression bomb"
        );
        assert!(validate_image(&png(0, 10)).is_err());
        assert!(validate_image(b"GIF89a\x01\0\x01\0").is_err());
        assert!(validate_image(b"<html>").is_err());
        assert!(validate_image(&[0xFF, 0xD8, 0xFF, 0xDA, 0, 2]).is_err());
    }

    #[test]
    fn saving_is_content_addressed() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = jpeg(10, 10);
        let first = save(&bytes, "jpg", dir.path()).unwrap();
        let again = save(&bytes, "jpg", dir.path()).unwrap();
        assert_eq!(first, again);
        let CoverOutcome::Saved { hash, file_name } = first else {
            panic!()
        };
        assert_eq!(hash.len(), 64);
        assert_eq!(file_name, format!("{hash}.jpg"));
        assert_eq!(std::fs::read(dir.path().join(&file_name)).unwrap(), bytes);
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no temp files left"
        );

        // A damaged file under the same name is replaced.
        std::fs::write(dir.path().join(&file_name), b"garbage").unwrap();
        save(&bytes, "jpg", dir.path()).unwrap();
        assert_eq!(std::fs::read(dir.path().join(&file_name)).unwrap(), bytes);
    }

    #[test]
    fn only_open_library_and_archive_hosts_are_allowed() {
        let ol = OpenLibrary::new().unwrap();
        for ok in [
            "https://covers.openlibrary.org/b/id/1-M.jpg",
            "https://archive.org/download/x/y.zip/1-M.jpg",
            "https://ia800703.us.archive.org/view_archive.php?x",
        ] {
            assert!(ol.cover_host_allowed(&Url::parse(ok).unwrap()), "{ok}");
        }
        for bad in [
            "http://covers.openlibrary.org/b/id/1-M.jpg",
            "https://covers.openlibrary.org:8443/b/id/1-M.jpg",
            "https://evilarchive.org/x",
            "https://archive.org.evil.com/x",
            "https://.archive.org/x",
            "https://example.com/x",
        ] {
            assert!(!ol.cover_host_allowed(&Url::parse(bad).unwrap()), "{bad}");
        }
    }
}
