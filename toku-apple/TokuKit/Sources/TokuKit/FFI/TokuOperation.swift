import CTokuFFI
import Foundation

/// A cancellable, progress-reporting handle for one long-running FFI call (for example
/// a Goodreads import).
///
/// Pass it to the call, then read `progress` or call `cancel()` from any thread while
/// the call runs. Rust never calls back into Swift; progress is polled. Keep the
/// instance alive until the call returns; it frees the underlying handle when released.
public final class TokuOperation: @unchecked Sendable {
    let pointer: OpaquePointer

    public init() {
        pointer = toku_operation_new()
    }

    deinit {
        toku_operation_free(pointer)
    }

    /// Ask the running call to stop. Work that already finished (a committed import)
    /// still reports success.
    public func cancel() {
        toku_operation_cancel(pointer)
    }

    /// Steps completed and total steps (`total` is 0 until known).
    public var progress: (done: Int, total: Int) {
        var done: UInt = 0
        var total: UInt = 0
        toku_operation_progress(pointer, &done, &total)
        return (Int(done), Int(total))
    }
}
