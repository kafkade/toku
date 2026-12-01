//! Shared async runtime and HTTP client for network work behind the FFI (#265).
//!
//! - One multi-threaded Tokio runtime and one `reqwest::Client` per process, created on
//!   first use. Creation failures are reported as errors, never panics.
//! - Network futures never hold a database handle. Callers do the network part first and
//!   acquire the handle afterwards, so a handle closed mid-request (app lock, restore)
//!   makes the follow-up write fail with `ErrorClosed` instead of touching a closed DB.
//! - Every blocking call has a time limit and can be cancelled with a
//!   [`TokuOperation`](crate::operation::TokuOperation). Cancelling or timing out drops the
//!   request future, which aborts
//!   the in-flight HTTP request.

use std::future::Future;
use std::sync::OnceLock;
use std::time::Duration;

use tokio::runtime::Runtime;

use crate::operation::OperationState;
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
    cancel: Option<&OperationState>,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{
        TokuOperation, toku_operation_cancel, toku_operation_free, toku_operation_new,
    };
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
        let op = toku_operation_new();
        let op_addr = op as usize;
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            unsafe { toku_operation_cancel(op_addr as *const TokuOperation) };
        });
        let state = unsafe { TokuOperation::state(op) };
        let start = Instant::now();
        let out = block_on(
            || tokio::time::sleep(Duration::from_secs(10)),
            Duration::from_secs(10),
            state,
        );
        canceller.join().unwrap();
        assert_eq!(out, Err(NetError::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(5));
        unsafe { toku_operation_free(op) };
    }

    #[test]
    fn already_cancelled_token_returns_immediately() {
        let state = OperationState::default();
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
}
