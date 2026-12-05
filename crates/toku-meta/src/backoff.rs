//! Backing off when Open Library throttles.
//!
//! Two independent pauses: `Isbn` (the Covers API answered 403 to an ISBN-keyed request, its
//! documented rate limit) and `All` (any Open Library host answered 429 or 503). A pause lasts
//! for the response's `Retry-After`, or a default that doubles while throttling continues; a
//! success clears it. Pauses are saved to a small file (set with [`ProviderBackoff::configure`])
//! so relaunching the app doesn't bypass them.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What a pause applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseScope {
    /// ISBN-keyed cover requests.
    Isbn,
    /// Every Open Library request.
    All,
}

const ISBN_BASE: Duration = Duration::from_secs(5 * 60);
const ISBN_MAX: Duration = Duration::from_secs(60 * 60);
const ALL_BASE: Duration = Duration::from_secs(60);
const ALL_MAX: Duration = Duration::from_secs(30 * 60);
/// Longest `Retry-After` honored as given.
const RETRY_AFTER_MAX: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Pause {
    until: DateTime<Utc>,
    /// Consecutive pauses without a success (the default length doubles each time).
    level: u32,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct Pauses {
    isbn: Option<Pause>,
    all: Option<Pause>,
}

/// Process-wide throttling state.
pub struct ProviderBackoff {
    pauses: Mutex<Pauses>,
    path: Mutex<Option<PathBuf>>,
}

impl ProviderBackoff {
    /// A backoff that isn't saved (tests, and until [`configure`](Self::configure) is called).
    pub fn in_memory() -> Self {
        Self {
            pauses: Mutex::new(Pauses::default()),
            path: Mutex::new(None),
        }
    }

    /// The one the apps use.
    pub fn global() -> Arc<ProviderBackoff> {
        static GLOBAL: OnceLock<Arc<ProviderBackoff>> = OnceLock::new();
        GLOBAL.get_or_init(|| Arc::new(Self::in_memory())).clone()
    }

    /// Save pauses to `path` from now on, first loading the ones still in effect from it (an
    /// unreadable file is ignored).
    pub fn configure(&self, path: &Path) {
        let now = Utc::now();
        if let Ok(bytes) = std::fs::read(path)
            && let Ok(saved) = serde_json::from_slice::<Pauses>(&bytes)
        {
            let mut pauses = self.lock();
            let keep = |slot: &mut Option<Pause>, loaded: Option<Pause>| {
                if let Some(loaded) = loaded
                    && loaded.until > now
                    && slot.is_none_or(|p| p.until < loaded.until)
                {
                    *slot = Some(loaded);
                }
            };
            keep(&mut pauses.isbn, saved.isbn);
            keep(&mut pauses.all, saved.all);
        }
        *self
            .path
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(path.to_path_buf());
        self.save();
    }

    /// Until when a request is paused: ISBN-keyed cover requests by either pause, others only by
    /// the `All` pause.
    pub fn paused_until(&self, isbn_keyed: bool) -> Option<DateTime<Utc>> {
        let now = Utc::now();
        let pauses = self.lock();
        let all = pauses.all.map(|p| p.until).filter(|u| *u > now);
        let isbn = pauses
            .isbn
            .map(|p| p.until)
            .filter(|u| *u > now && isbn_keyed);
        all.max(isbn)
    }

    /// Start (or extend) a pause; returns when it ends.
    pub fn pause(&self, scope: PauseScope, retry_after: Option<Duration>) -> DateTime<Utc> {
        let now = Utc::now();
        let until = {
            let mut pauses = self.lock();
            let (slot, base, max) = match scope {
                PauseScope::Isbn => (&mut pauses.isbn, ISBN_BASE, ISBN_MAX),
                PauseScope::All => (&mut pauses.all, ALL_BASE, ALL_MAX),
            };
            let level = slot.map_or(0, |p| p.level.saturating_add(1));
            let length = match retry_after {
                Some(after) => after.clamp(Duration::from_secs(1), RETRY_AFTER_MAX),
                None => base.saturating_mul(1u32 << level.min(10)).min(max),
            };
            let until = now + chrono::Duration::from_std(length).unwrap_or(chrono::Duration::MAX);
            let until = slot.map_or(until, |p| p.until.max(until));
            *slot = Some(Pause { until, level });
            until
        };
        self.save();
        until
    }

    /// A request succeeded: clear the `All` pause, and the `Isbn` pause for an ISBN request.
    pub fn succeeded(&self, isbn_keyed: bool) {
        let changed = {
            let mut pauses = self.lock();
            let before = pauses.clone();
            pauses.all = None;
            if isbn_keyed {
                pauses.isbn = None;
            }
            *pauses != before
        };
        if changed {
            self.save();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Pauses> {
        self.pauses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Write the pauses atomically (best effort: a failed write only loses them on relaunch).
    fn save(&self) {
        let Some(path) = self
            .path
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        else {
            return;
        };
        let Ok(json) = serde_json::to_vec(&*self.lock()) else {
            return;
        };
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// Parse a `Retry-After` header: delay-seconds or an HTTP date.
pub fn parse_retry_after(value: &str, now: DateTime<Utc>) -> Option<Duration> {
    let value = value.trim();
    if let Ok(secs) = value.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let at = DateTime::parse_from_rfc2822(value)
        .ok()?
        .with_timezone(&Utc);
    Some((at - now).to_std().unwrap_or(Duration::ZERO))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isbn_and_all_pauses_are_independent() {
        let backoff = ProviderBackoff::in_memory();
        assert_eq!(backoff.paused_until(true), None);
        let until = backoff.pause(PauseScope::Isbn, None);
        assert_eq!(backoff.paused_until(true), Some(until));
        assert_eq!(backoff.paused_until(false), None, "other requests continue");
        backoff.succeeded(false);
        assert!(
            backoff.paused_until(true).is_some(),
            "an OLID success doesn't clear ISBN"
        );
        backoff.succeeded(true);
        assert_eq!(backoff.paused_until(true), None);
    }

    #[test]
    fn default_pauses_double_and_are_capped() {
        let backoff = ProviderBackoff::in_memory();
        let lengths: Vec<i64> = (0..8)
            .map(|_| (backoff.pause(PauseScope::All, None) - Utc::now()).num_seconds())
            .collect();
        assert!((59..=60).contains(&lengths[0]), "{lengths:?}");
        assert!((119..=120).contains(&lengths[1]), "{lengths:?}");
        assert!((1799..=1800).contains(&lengths[7]), "{lengths:?}");
        let given = backoff.pause(PauseScope::Isbn, Some(Duration::from_secs(7)));
        assert!((given - Utc::now()).num_seconds() <= 7);
    }

    #[test]
    fn pauses_survive_a_relaunch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("provider-pauses.json");
        let first = ProviderBackoff::in_memory();
        first.configure(&path);
        let until = first.pause(PauseScope::Isbn, Some(Duration::from_secs(600)));

        let relaunched = ProviderBackoff::in_memory();
        relaunched.configure(&path);
        assert_eq!(relaunched.paused_until(true), Some(until));
        assert_eq!(relaunched.paused_until(false), None);

        // Garbage is ignored.
        std::fs::write(&path, b"{not json").unwrap();
        let fresh = ProviderBackoff::in_memory();
        fresh.configure(&path);
        assert_eq!(fresh.paused_until(true), None);
    }

    #[test]
    fn retry_after_accepts_seconds_and_dates() {
        let now = DateTime::parse_from_rfc3339("2026-12-04T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            parse_retry_after(" 120 ", now),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            parse_retry_after("Fri, 04 Dec 2026 12:02:00 GMT", now),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            parse_retry_after("Fri, 04 Dec 2026 11:00:00 GMT", now),
            Some(Duration::ZERO)
        );
        assert_eq!(parse_retry_after("soon", now), None);
    }
}
