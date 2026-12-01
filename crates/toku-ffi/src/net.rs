//! Shared async runtime and HTTP client for network work behind the FFI (#265).
//!
//! - One multi-threaded Tokio runtime and one `reqwest::Client` per process, created on
//!   first use. Creation failures are reported as errors, never panics.
//! - Network futures never hold a database handle. Callers do the network part first and
//!   acquire the handle afterwards, so a handle closed mid-request (app lock, restore)
//!   makes the follow-up write fail with `ErrorClosed` instead of touching a closed DB.
//! - Every blocking call has a time limit and can be cancelled with a
//!   [`TokuCancelToken`]. Cancelling or timing out drops the request future, which aborts
//!   the in-flight HTTP request.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::runtime::Runtime;
use tokio::sync::Notify;

use crate::{TokuStatus, set_last_error};

/// TCP + TLS connect limit for metadata and cover requests.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Whole-request limit applied by the HTTP client.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Identifies Toku to metadata providers (Open Library asks for a contact).
pub const USER_AGENT: &str = concat!(
    "toku/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/kafkade/toku)"
);

/// Why a blocking network call did not produce a value.
#[derive(Debug, PartialEq, Eq)]
pub enum NetError {
    Cancelled,
    TimedOut,
    /// The runtime or client could not be created, or the call was made from inside
    /// the runtime (which would deadlock).
    Runtime(String),
}

impl NetError {
    /// Record the message for `toku_last_error` and map to a status code.
    pub fn into_status(self) -> TokuStatus {
        match self {
            NetError::Cancelled => {
                set_last_error("operation cancelled");
                TokuStatus::ErrorCancelled
            }
            NetError::TimedOut => {
                set_last_error("operation timed out");
                TokuStatus::ErrorTimeout
            }
            NetError::Runtime(msg) => {
                set_last_error(&msg);
                TokuStatus::ErrorDb
            }
        }
    }
}

/// The process-wide runtime used for FFI network work.
pub fn runtime() -> Result<&'static Runtime, NetError> {
    static RUNTIME: OnceLock<Result<Runtime, String>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("toku-net")
                .enable_all()
                .build()
                .map_err(|e| format!("failed to start network runtime: {e}"))
        })
        .as_ref()
        .map_err(|e| NetError::Runtime(e.clone()))
}

/// The process-wide HTTP client (connection pooling, timeouts, User-Agent).
pub fn http_client() -> Result<&'static reqwest::Client, NetError> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent(USER_AGENT)
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(REQUEST_TIMEOUT)
                .build()
                .map_err(|e| format!("failed to create HTTP client: {e}"))
        })
        .as_ref()
        .map_err(|e| NetError::Runtime(e.clone()))
}

/// Run the future built by `make` on the shared runtime, blocking the calling (app)
/// thread until it finishes, `timeout` elapses, or `cancel` is triggered. The future is
/// built inside the runtime so it can use timers and I/O.
pub fn block_on<M, F>(
    make: M,
    timeout: Duration,
    cancel: Option<&CancelState>,
) -> Result<F::Output, NetError>
where
    M: FnOnce() -> F,
    F: Future,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err(NetError::Runtime(
            "blocking network call made from inside the async runtime".to_string(),
        ));
    }
    let rt = runtime()?;
    rt.block_on(async {
        let cancelled = async {
            match cancel {
                Some(state) => state.cancelled().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            () = cancelled => Err(NetError::Cancelled),
            out = tokio::time::timeout(timeout, make()) => out.map_err(|_| NetError::TimedOut),
        }
    })
}

/// Shared cancellation state behind a [`TokuCancelToken`].
#[derive(Default)]
pub struct CancelState {
    cancelled: AtomicBool,
    notify: Notify,
}

impl CancelState {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

/// Cancellation token for long-running FFI calls (network lookups). Create with
/// `toku_cancel_token_new`, pass to a call, cancel from any thread with
/// `toku_cancel_token_cancel`, and free with `toku_cancel_token_free` once the call has
/// returned.
pub struct TokuCancelToken {
    state: Arc<CancelState>,
}

impl TokuCancelToken {
    /// Borrow the shared state for a call.
    ///
    /// # Safety
    /// `token` must be null or a live token from `toku_cancel_token_new`.
    pub unsafe fn state<'a>(token: *const TokuCancelToken) -> Option<&'a CancelState> {
        unsafe { token.as_ref() }.map(|t| t.state.as_ref())
    }
}

/// Create a cancellation token. Free it with `toku_cancel_token_free`.
#[unsafe(no_mangle)]
pub extern "C" fn toku_cancel_token_new() -> *mut TokuCancelToken {
    Box::into_raw(Box::new(TokuCancelToken {
        state: Arc::new(CancelState::default()),
    }))
}

/// Cancel the operation using `token`. Safe to call from any thread, more than once,
/// and before or after the operation starts. Null is a no-op.
///
/// # Safety
/// `token` must be null or a live token from `toku_cancel_token_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_cancel_token_cancel(token: *const TokuCancelToken) {
    if let Some(state) = unsafe { TokuCancelToken::state(token) } {
        state.cancel();
    }
}

/// Free a cancellation token. Only call after every operation using it has returned.
/// Null is a no-op.
///
/// # Safety
/// `token` must be null or a live token from `toku_cancel_token_new`, freed only once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_cancel_token_free(token: *mut TokuCancelToken) {
    if !token.is_null() {
        drop(unsafe { Box::from_raw(token) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn completes_within_timeout() {
        let out = block_on(|| async { 42 }, Duration::from_secs(1), None);
        assert_eq!(out, Ok(42));
    }

    #[test]
    fn times_out() {
        let start = Instant::now();
        let out = block_on(
            || tokio::time::sleep(Duration::from_secs(10)),
            Duration::from_millis(50),
            None,
        );
        assert_eq!(out, Err(NetError::TimedOut));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn cancel_from_another_thread_aborts_the_call() {
        let token = toku_cancel_token_new();
        let token_addr = token as usize;
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            unsafe { toku_cancel_token_cancel(token_addr as *const TokuCancelToken) };
        });
        let state = unsafe { TokuCancelToken::state(token) };
        let start = Instant::now();
        let out = block_on(
            || tokio::time::sleep(Duration::from_secs(10)),
            Duration::from_secs(10),
            state,
        );
        canceller.join().unwrap();
        assert_eq!(out, Err(NetError::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(5));
        unsafe { toku_cancel_token_free(token) };
    }

    #[test]
    fn already_cancelled_token_returns_immediately() {
        let state = CancelState::default();
        state.cancel();
        let out = block_on(
            || tokio::time::sleep(Duration::from_secs(10)),
            Duration::from_secs(10),
            Some(&state),
        );
        assert_eq!(out, Err(NetError::Cancelled));
    }

    #[test]
    fn refuses_to_block_inside_the_runtime() {
        let rt = runtime().unwrap();
        let out = rt.block_on(async { block_on(|| async { 1 }, Duration::from_secs(1), None) });
        assert!(matches!(out, Err(NetError::Runtime(_))));
    }

    #[test]
    fn http_client_builds_offline() {
        assert!(http_client().is_ok());
    }

    #[test]
    fn null_token_calls_are_noops() {
        unsafe {
            toku_cancel_token_cancel(std::ptr::null());
            toku_cancel_token_free(std::ptr::null_mut());
        }
    }
}
