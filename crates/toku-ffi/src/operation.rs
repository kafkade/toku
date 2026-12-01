//! Long-running operations: cancellation and progress shared with the caller.
//!
//! A [`TokuOperation`] is created by the app, passed to a long-running call (Goodreads
//! import, network lookups), and read or cancelled from any thread while that call runs.
//! Progress is a pair of atomics the app polls (for example from a UI timer); Rust never
//! calls back into the app, so there is no callback lifetime, reentrancy, or unwinding
//! to manage.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use tokio::sync::Notify;

/// Cancellation flag and progress counters for one operation.
#[derive(Default)]
pub struct OperationState {
    cancelled: AtomicBool,
    notify: Notify,
    done: AtomicUsize,
    total: AtomicUsize,
}

impl OperationState {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Record that `done` of `total` steps are complete.
    pub fn set_progress(&self, done: usize, total: usize) {
        self.total.store(total, Ordering::Relaxed);
        self.done.store(done, Ordering::Relaxed);
    }

    /// The latest `(done, total)`; `total` is 0 until the operation knows it.
    pub fn progress(&self) -> (usize, usize) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }

    /// Resolves once [`cancel`](Self::cancel) has been called.
    pub(crate) async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

/// Handle for one long-running call. Create with `toku_operation_new`, pass it to a
/// call, cancel it or read its progress from any thread with `toku_operation_cancel` /
/// `toku_operation_progress`, and free it with `toku_operation_free` once the call has
/// returned. Rust does not keep the pointer after the call returns.
pub struct TokuOperation {
    state: Arc<OperationState>,
}

impl TokuOperation {
    /// Borrow the shared state for a call.
    ///
    /// # Safety
    /// `op` must be null or a live operation from `toku_operation_new`.
    pub unsafe fn state<'a>(op: *const TokuOperation) -> Option<&'a OperationState> {
        unsafe { op.as_ref() }.map(|o| o.state.as_ref())
    }
}

/// Create an operation handle. Free it with `toku_operation_free`.
#[unsafe(no_mangle)]
pub extern "C" fn toku_operation_new() -> *mut TokuOperation {
    Box::into_raw(Box::new(TokuOperation {
        state: Arc::new(OperationState::default()),
    }))
}

/// Ask the call using `op` to stop. Safe from any thread, more than once, and before
/// or after the call starts. A call that has already finished its work (for example a
/// committed import) still reports success. Null is a no-op.
///
/// # Safety
/// `op` must be null or a live operation from `toku_operation_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_operation_cancel(op: *const TokuOperation) {
    if let Some(state) = unsafe { TokuOperation::state(op) } {
        state.cancel();
    }
}

/// Read the progress of the call using `op`: `*out_done` of `*out_total` steps
/// (`*out_total` is 0 until known). Safe from any thread while the call runs. Null
/// pointers are ignored.
///
/// # Safety
/// `op` must be null or a live operation from `toku_operation_new`; the out pointers
/// must be null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_operation_progress(
    op: *const TokuOperation,
    out_done: *mut usize,
    out_total: *mut usize,
) {
    let (done, total) = unsafe { TokuOperation::state(op) }
        .map(OperationState::progress)
        .unwrap_or((0, 0));
    if let Some(out) = unsafe { out_done.as_mut() } {
        *out = done;
    }
    if let Some(out) = unsafe { out_total.as_mut() } {
        *out = total;
    }
}

/// Free an operation handle. Only call after every call using it has returned.
/// Null is a no-op.
///
/// # Safety
/// `op` must be null or a live operation from `toku_operation_new`, freed only once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_operation_free(op: *mut TokuOperation) {
    if !op.is_null() {
        drop(unsafe { Box::from_raw(op) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_and_cancel_round_trip() {
        let op = toku_operation_new();
        let state = unsafe { TokuOperation::state(op) }.unwrap();
        state.set_progress(3, 10);
        let (mut done, mut total) = (0usize, 0usize);
        unsafe { toku_operation_progress(op, &mut done, &mut total) };
        assert_eq!((done, total), (3, 10));
        assert!(!state.is_cancelled());
        unsafe { toku_operation_cancel(op) };
        assert!(state.is_cancelled());
        unsafe { toku_operation_free(op) };
    }

    #[test]
    fn null_operation_calls_are_noops() {
        let (mut done, mut total) = (7usize, 7usize);
        unsafe {
            toku_operation_cancel(std::ptr::null());
            toku_operation_progress(std::ptr::null(), &mut done, &mut total);
            toku_operation_progress(std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut());
            toku_operation_free(std::ptr::null_mut());
        }
        assert_eq!((done, total), (0, 0));
    }
}
