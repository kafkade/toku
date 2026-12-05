//! Request pacing shared by every Open Library request (metadata and covers).
//!
//! One request is in flight at a time, starts are at least `interval` apart, and a request in
//! a *lane* (for example ISBN-keyed cover requests, which Open Library limits separately) is
//! also spaced from the previous request in that lane. A request waiting for its lane never
//! holds anything, so requests in other lanes proceed meanwhile.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::time::Instant;

/// A class of requests with its own spacing on top of the shared one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lane {
    /// Metadata, cover requests by cover ID or edition, and redirect hops.
    Default,
    /// Covers API requests keyed by ISBN (Open Library allows 100 per IP per 5 minutes).
    IsbnCovers,
}

/// Spacing of ISBN-keyed cover requests: under 100 per 5 minutes.
pub const ISBN_COVER_INTERVAL: Duration = Duration::from_millis(3_100);

/// Serializes requests and spaces their starts.
pub struct Pacer {
    interval: Duration,
    lanes: HashMap<Lane, Duration>,
    state: Mutex<State>,
    permit: tokio::sync::Semaphore,
}

#[derive(Default)]
struct State {
    next: Option<Instant>,
    lane_next: HashMap<Lane, Instant>,
}

impl Pacer {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            lanes: HashMap::new(),
            state: Mutex::new(State::default()),
            permit: tokio::sync::Semaphore::new(1),
        }
    }

    /// Space requests in `lane` at least `interval` apart (in addition to the shared spacing).
    pub fn with_lane(mut self, lane: Lane, interval: Duration) -> Self {
        self.lanes.insert(lane, interval);
        self
    }

    /// The process-wide pacer for Open Library: one request per second, ISBN-keyed covers one
    /// per 3.1 seconds.
    pub fn global() -> Arc<Pacer> {
        static GLOBAL: OnceLock<Arc<Pacer>> = OnceLock::new();
        GLOBAL
            .get_or_init(|| {
                Arc::new(
                    Pacer::new(Duration::from_secs(1))
                        .with_lane(Lane::IsbnCovers, ISBN_COVER_INTERVAL),
                )
            })
            .clone()
    }

    /// Run `request` in the default lane when it's this caller's turn.
    pub async fn run<F, T>(&self, request: impl FnOnce() -> F) -> T
    where
        F: std::future::Future<Output = T>,
    {
        self.run_in(Lane::Default, request).await
    }

    /// Run `request` in `lane` when both the shared spacing and the lane's allow it. One request
    /// runs at a time; dropping the returned future (cancellation) frees the slot.
    pub async fn run_in<F, T>(&self, lane: Lane, request: impl FnOnce() -> F) -> T
    where
        F: std::future::Future<Output = T>,
    {
        match self.run_checked(lane, || None::<T>, request).await {
            Ok(output) | Err(output) => output,
        }
    }

    /// Like [`run_in`](Self::run_in), but first runs `check` while holding the slot: if it
    /// returns a value (for example "throttled"), that is returned as `Err` without sending
    /// and without using up the spacing. Whatever `request` does before it returns (such as
    /// recording a throttled response) happens before the next request is admitted.
    pub async fn run_checked<F, T, R>(
        &self,
        lane: Lane,
        check: impl Fn() -> Option<R>,
        request: impl FnOnce() -> F,
    ) -> Result<T, R>
    where
        F: std::future::Future<Output = T>,
    {
        loop {
            // Wait for the later of the two deadlines without holding anything.
            if let Some(at) = self.ready_at(lane)
                && at > Instant::now()
            {
                tokio::time::sleep_until(at).await;
            }
            let permit = self
                .permit
                .acquire()
                .await
                .expect("the pacer's semaphore is never closed");
            if let Some(refused) = check() {
                drop(permit);
                return Err(refused);
            }
            {
                let mut state = self.lock();
                let now = Instant::now();
                if Self::deadline(&state, lane).is_some_and(|at| at > now) {
                    // Another request started meanwhile: wait again.
                    drop(state);
                    drop(permit);
                    continue;
                }
                state.next = Some(now + self.interval);
                if let Some(interval) = self.lanes.get(&lane) {
                    state.lane_next.insert(lane, now + *interval);
                }
            }
            let output = request().await;
            drop(permit);
            return Ok(output);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn ready_at(&self, lane: Lane) -> Option<Instant> {
        Self::deadline(&self.lock(), lane)
    }

    fn deadline(state: &State, lane: Lane) -> Option<Instant> {
        match (state.next, state.lane_next.get(&lane).copied()) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn starts_are_spaced_and_a_cooling_lane_does_not_block_others() {
        let pacer = Arc::new(
            Pacer::new(Duration::from_millis(100))
                .with_lane(Lane::IsbnCovers, Duration::from_secs(3)),
        );
        let t0 = Instant::now();
        let first = pacer
            .run_in(Lane::IsbnCovers, || async { Instant::now() })
            .await;
        assert_eq!(first, t0);

        // The ISBN lane cools down for 3 s; the shared spacing is only 100 ms.
        let isbn = {
            let pacer = pacer.clone();
            tokio::spawn(async move {
                pacer
                    .run_in(Lane::IsbnCovers, || async { Instant::now() })
                    .await
            })
        };
        tokio::task::yield_now().await;
        let other = pacer.run(|| async { Instant::now() }).await;
        assert_eq!(
            other - t0,
            Duration::from_millis(100),
            "metadata isn't held by the ISBN lane"
        );
        let other2 = pacer.run(|| async { Instant::now() }).await;
        assert_eq!(other2 - t0, Duration::from_millis(200));
        let isbn = isbn.await.unwrap();
        assert_eq!(
            isbn - t0,
            Duration::from_secs(3),
            "the ISBN request waited for its lane"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_expired_shared_deadline_still_waits_for_the_lane() {
        let pacer = Pacer::new(Duration::from_millis(10))
            .with_lane(Lane::IsbnCovers, Duration::from_secs(1));
        let t0 = Instant::now();
        pacer.run_in(Lane::IsbnCovers, || async {}).await;
        tokio::time::sleep(Duration::from_millis(50)).await; // Shared deadline expired.
        let second = pacer
            .run_in(Lane::IsbnCovers, || async { Instant::now() })
            .await;
        assert_eq!(second - t0, Duration::from_secs(1));
    }
}
