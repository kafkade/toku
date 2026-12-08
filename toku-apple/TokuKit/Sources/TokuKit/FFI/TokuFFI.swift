import Foundation
import CTokuFFI

/// Swift errors wrapping TokuStatus codes.
public enum TokuError: LocalizedError {
    case nullPointer
    case invalidUtf8
    case notFound
    case database(String)
    case panic(String)
    case sync(String)
    case closed
    case cancelled
    case timeout(String)
    /// The request was rejected and can be corrected; the message is user-facing (for example
    /// a status change the reading state machine doesn't allow).
    case invalid(String)
    /// Offline, or the metadata provider can't be reached.
    case network(String)
    /// The metadata provider answered with an error (for example throttling) or unreadable data.
    case provider(String)
    /// A backup couldn't be decrypted: wrong passphrase, or a changed or damaged file. The
    /// message is user-facing.
    case wrongKey(String)
    /// The data changed since it was read (for example another device's change arrived while a
    /// book was being edited); nothing was written. The message is user-facing.
    case conflict(String)
    case unknown(Int32)

    public var errorDescription: String? {
        switch self {
        case .nullPointer:
            return "Internal error: null pointer passed to FFI"
        case .invalidUtf8:
            return "Invalid text encoding"
        case .notFound:
            return "Not found"
        case .database(let msg):
            return "Database error: \(msg)"
        case .panic(let msg):
            return "Internal error: \(msg)"
        case .sync(let msg):
            return "Sync error: \(msg)"
        case .closed:
            return "The library is closed"
        case .cancelled:
            return "Cancelled"
        case .timeout(let msg):
            return "Timed out: \(msg)"
        case .invalid(let msg):
            return msg
        case .network:
            return "You're offline, or Open Library can't be reached."
        case .provider:
            return "Open Library couldn't answer right now. Try again later."
        case .wrongKey(let msg):
            return msg
        case .conflict(let msg):
            return msg
        case .unknown(let code):
            return "Unknown error (code \(code))"
        }
    }
}

/// Type-safe Swift wrapper around the toku-ffi C API.
///
/// Each instance owns one database handle. Every call that uses the handle runs
/// synchronously on the instance's private serial queue, so calls from different
/// threads or view-model queues are ordered and never overlap, and the thread-local
/// `toku_last_error` is read on the same thread as the failing call. That makes the
/// `@unchecked Sendable` conformance sound.
///
/// Do not call a `TokuFFI` method from inside another `TokuFFI` call (it would wait on
/// its own queue). The `sync*` methods use their own connection (via `dataDir`), not
/// the handle, and run on the caller's thread so a slow network sync never blocks
/// library reads.
public final class TokuFFI: @unchecked Sendable {
    let db: OpaquePointer

    /// Serial owner of `db`: every handle call runs here.
    private let queue = DispatchQueue(label: "dev.toku.ffi.owner", qos: .userInitiated)

    /// Directory containing `toku.db` and `config.toml`. Sync operations read and write
    /// configuration and credentials here, independent of the open database handle.
    public let dataDir: String

    /// The network calls behind metadata lookups; fixed for the handle's lifetime. Tests (and
    /// Debug UI-test builds) pass another one when opening.
    let metadataSource: MetadataSource

    /// Open (or create) a Toku database at the given path.
    public convenience init(path: String) throws {
        try self.init(path: path, open: toku_open, metadataSource: .live)
    }

    /// Open an existing Toku database; a missing file throws `TokuError.notFound` and is
    /// never created. Use it wherever a library is expected to exist.
    public convenience init(existingPath path: String) throws {
        try self.init(path: path, open: toku_open_existing, metadataSource: .live)
    }

    /// Open (or create) with another metadata source (tests).
    convenience init(path: String, metadataSource: MetadataSource) throws {
        try self.init(path: path, open: toku_open, metadataSource: metadataSource)
    }

    init(
        path: String,
        open: (UnsafePointer<CChar>?, UnsafeMutablePointer<OpaquePointer?>?) -> TokuStatus,
        metadataSource: MetadataSource
    ) throws {
        self.metadataSource = metadataSource
        var handle: OpaquePointer?
        let status = path.withCString { cPath in
            open(cPath, &handle)
        }
        try TokuFFI.check(status)
        guard let h = handle else {
            throw TokuError.nullPointer
        }
        self.db = h
        self.dataDir = (path as NSString).deletingLastPathComponent
    }

    // MARK: - Library files (no open handle)

    /// Inspect the library file at `path` read-only, without migrations. A missing file
    /// throws `TokuError.notFound` and is not created. Use on files the app owns (a WAL-mode
    /// file can get empty `-wal`/`-shm` files next to it).
    public static func inspectLibrary(atPath path: String) throws -> LibraryInspection {
        var outJson: UnsafeMutablePointer<CChar>?
        let status = path.withCString { toku_inspect_library($0, &outJson) }
        try check(status)
        defer { toku_free_string(outJson) }
        guard let ptr = outJson else { throw TokuError.nullPointer }
        // A plain decoder: snake-case conversion would also rewrite the table names in `counts`.
        return try JSONDecoder().decode(
            LibraryInspection.self, from: Data(String(cString: ptr).utf8))
    }

    /// Write a consistent, self-contained copy of the library at `source` to `destination`,
    /// replaying a `-wal` next to `source` first. `source` must be a private copy;
    /// `destination` must not exist.
    public static func compactCopy(fromPath source: String, toPath destination: String) throws {
        let status = source.withCString { s in
            destination.withCString { d in toku_compact_copy(s, d) }
        }
        try check(status)
    }

    /// Fold the WAL of a closed library into its main file so the file can be moved alone.
    public static func normalizeLibrary(atPath path: String) throws {
        try check(path.withCString { toku_normalize_library($0) })
    }

    deinit {
        // No other reference can be calling in; Rust also waits for any in-flight call.
        toku_close(db)
    }

    /// Close the database now (for example to lock an encrypted library). Later calls
    /// throw `TokuError.closed`. Safe to call more than once.
    public func close() {
        perform { toku_close(db) }
    }

    /// Run `body` on the owner queue and return its result or rethrow its error.
    func perform<T>(_ body: () throws -> T) rethrows -> T {
        try queue.sync(execute: body)
    }

    // MARK: - Books

    /// Add a book with a title and optional author. Returns the new UUID.
    public func addBook(title: String, author: String? = nil) throws -> String {
        try perform {
            var outId: UnsafeMutablePointer<CChar>?
            let status: TokuStatus
            if let author = author {
                status = title.withCString { t in
                    author.withCString { a in
                        toku_add_book(db, t, a, &outId)
                    }
                }
            } else {
                status = title.withCString { t in
                    toku_add_book(db, t, nil, &outId)
                }
            }
            try TokuFFI.check(status)
            defer { toku_free_string(outId) }
            guard let ptr = outId else { throw TokuError.nullPointer }
            return String(cString: ptr)
        }
    }

    /// List all books as decoded model objects.
    public func listBooks() throws -> [Book] {
        try perform {
            let json = try callJson { toku_list_books(db, &$0) }
            return try JSONDecoder.toku.decode([Book].self, from: json)
        }
    }

    /// Get a single book by UUID.
    public func getBook(id: String) throws -> Book {
        try perform {
            let json = try callJsonWithId(id) { toku_get_book(db, $0, &$1) }
            return try JSONDecoder.toku.decode(Book.self, from: json)
        }
    }

    /// Delete a book by UUID.
    public func deleteBook(id: String) throws {
        try perform {
            let status = id.withCString { toku_delete_book(db, $0) }
            try TokuFFI.check(status)
        }
    }

    /// Update a book's reading status.
    public func updateBookStatus(id: String, status: ReadingStatus) throws {
        try perform {
            let result = id.withCString { idPtr in
                status.rawValue.withCString { sPtr in
                    toku_update_book_status(db, idPtr, sPtr)
                }
            }
            try TokuFFI.check(result)
        }
    }

    /// Update a book's rating (0–10). Pass nil to clear.
    public func updateBookRating(id: String, rating: Int?) throws {
        try perform {
            let r: Int32 = rating.map { Int32($0) } ?? -1
            let status = id.withCString { toku_update_book_rating(db, $0, r) }
            try TokuFFI.check(status)
        }
    }

    /// Log progress on a book being read (page number, percentage 0–100, chapter, or minutes).
    /// The entry joins the current reading. Throws `TokuError.invalid` when the book isn't being
    /// read or the value is out of range. When sync is configured, this records a `progress` op.
    public func logProgress(id: String, type: ProgressType, value: Int) throws {
        guard let value32 = Int32(exactly: value) else {
            throw TokuError.invalid("That number is too large.")
        }
        try perform {
            let result = id.withCString { idPtr in
                type.rawValue.withCString { tPtr in
                    toku_log_progress(db, idPtr, tPtr, value32)
                }
            }
            try TokuFFI.check(result)
        }
    }

    // MARK: - Reading tracking (R-08)

    /// Start reading: a new reading from Want to Read or Read, or resume from On Hold /
    /// Abandoned. `at` is the start day (send 12:00 UTC of a UTC day); nil means now.
    public func startReading(id: String, at: Date? = nil) throws {
        try perform {
            let status = try id.withCString { idPtr in
                try withOptionalCString(at.map(Self.rfc3339)) { atPtr in
                    toku_start_reading(db, idPtr, atPtr)
                }
            }
            try TokuFFI.check(status)
        }
    }

    /// Finish reading with an optional finish day, rating (0–10, half stars), and note.
    public func finishReading(
        id: String, at: Date? = nil, rating: Int? = nil, notes: String? = nil
    ) throws {
        let ratingValue: Int32 = rating.flatMap { Int32(exactly: $0) } ?? -1
        if let rating, !(0...10).contains(rating) {
            throw TokuError.invalid("A rating must be between 0 and 10 (half stars).")
        }
        try perform {
            let status = try id.withCString { idPtr in
                try withOptionalCString(at.map(Self.rfc3339)) { atPtr in
                    try withOptionalCString(notes) { notesPtr in
                        toku_finish_reading(db, idPtr, atPtr, ratingValue, notesPtr)
                    }
                }
            }
            try TokuFFI.check(status)
        }
    }

    /// Abandon the book being read (or on hold), optionally saying why. The reading stays open,
    /// so it can resume.
    public func abandonReading(id: String, note: String? = nil) throws {
        try perform {
            let status = id.withCString { idPtr in
                withOptionalCString(note) { notePtr in toku_abandon_reading(db, idPtr, notePtr) }
            }
            try TokuFFI.check(status)
        }
    }

    /// Delete a mistaken progress entry.
    public func deleteProgress(id: String) throws {
        try perform {
            try TokuFFI.check(id.withCString { toku_delete_progress(db, $0) })
        }
    }

    /// RFC 3339 in UTC, as the core expects.
    static func rfc3339(_ date: Date) -> String {
        date.formatted(.iso8601)
    }

    // MARK: - Search

    /// Full-text search for books.
    public func searchBooks(query: String) throws -> [Book] {
        try perform {
            var outJson: UnsafeMutablePointer<CChar>?
            let status = query.withCString { toku_search_books(db, $0, &outJson) }
            try TokuFFI.check(status)
            defer { toku_free_string(outJson) }
            guard let ptr = outJson else { throw TokuError.nullPointer }
            let data = Data(String(cString: ptr).utf8)
            return try JSONDecoder.toku.decode([Book].self, from: data)
        }
    }

    // MARK: - Library queries

    /// One page of the library: search text, filters, sort, and paging (R-07).
    public func queryBooks(_ query: BookQuery) throws -> BookPage {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        let queryJson = String(decoding: try encoder.encode(query), as: UTF8.self)
        return try perform {
            let json = try queryJson.withCString { q in
                try callJson { toku_query_books(db, q, &$0) }
            }
            return try JSONDecoder.toku.decode(BookPage.self, from: json)
        }
    }

    /// The Reading screen: books being read with their latest progress, the `want` newest Want
    /// to Read books, and readings finished in the UTC `year`.
    public func nowReading(year: Int, want: Int = 5) throws -> NowReading {
        try perform {
            let json = try callJson {
                toku_now_reading(db, Int32(clamping: year), UInt32(clamping: want), &$0)
            }
            return try JSONDecoder.toku.decode(NowReading.self, from: json)
        }
    }

    /// A book's full detail: identifiers, tags, shelves, and reading history.
    public func getBookDetail(id: String) throws -> BookDetail {
        try perform {
            let json = try callJsonWithId(id) { toku_get_book_detail(db, $0, &$1) }
            return try JSONDecoder.toku.decode(BookDetail.self, from: json)
        }
    }

    /// Create a NEW demo library at `path` (the shared test fixture); fails if the file
    /// exists. For tests and UI tests only.
    public static func createDemoLibrary(atPath path: String) throws {
        try check(path.withCString { toku_create_demo_library($0) })
    }

    // MARK: - Statistics

    /// Get reading statistics. Pass nil for all-time, or a year for scoped stats.
    public func getStats(year: Int? = nil) throws -> ReadingStats {
        try perform {
            var outJson: UnsafeMutablePointer<CChar>?
            let y: Int32 = year.map { Int32($0) } ?? 0
            let status = toku_get_stats(db, y, &outJson)
            try TokuFFI.check(status)
            defer { toku_free_string(outJson) }
            guard let ptr = outJson else { throw TokuError.nullPointer }
            let data = Data(String(cString: ptr).utf8)
            return try JSONDecoder.toku.decode(ReadingStats.self, from: data)
        }
    }

    // MARK: - Tags

    /// List all tags with counts.
    public func listTags() throws -> [Tag] {
        try perform {
            let json = try callJson { toku_list_tags(db, &$0) }
            return try JSONDecoder.toku.decode([Tag].self, from: json)
        }
    }

    /// Get tags for a specific book.
    public func getBookTags(id: String) throws -> [Tag] {
        try perform {
            let json = try callJsonWithId(id) { toku_get_book_tags(db, $0, &$1) }
            return try JSONDecoder.toku.decode([Tag].self, from: json)
        }
    }

    // MARK: - Shelves

    /// List all shelves with book counts.
    public func listShelves() throws -> [Shelf] {
        try perform {
            let json = try callJson { toku_list_shelves(db, &$0) }
            return try JSONDecoder.toku.decode([Shelf].self, from: json)
        }
    }

    // MARK: - Import

    /// Import (or, with `dryRun`, preview) a Goodreads CSV export.
    ///
    /// A preview runs the full import and rolls it back, so its report matches a real
    /// import of the same file. Books already in the library are skipped untouched.
    /// Pass an `operation` to poll progress and cancel from another thread; a cancelled
    /// call throws `TokuError.cancelled` and writes nothing.
    public func importGoodreads(
        csvPath: String,
        dryRun: Bool = false,
        operation: TokuOperation? = nil
    ) throws -> ImportReport {
        try perform {
            var outJson: UnsafeMutablePointer<CChar>?
            let status = csvPath.withCString { path in
                withExtendedLifetime(operation) {
                    toku_import_goodreads_op(db, path, dryRun, operation?.pointer, &outJson)
                }
            }
            try TokuFFI.check(status)
            defer { toku_free_string(outJson) }
            guard let ptr = outJson else { throw TokuError.nullPointer }
            let data = Data(String(cString: ptr).utf8)
            return try JSONDecoder.toku.decode(ImportReport.self, from: data)
        }
    }

    // MARK: - Sync

    /// Initialize sync: register this device with the server and persist sync config.
    ///
    /// - Parameters:
    ///   - server: sync server base URL.
    ///   - deviceName: human-readable device name, or nil to derive from the host name.
    ///   - passphrase: encryption passphrase, or nil to disable client-side encryption.
    @discardableResult
    public func syncInit(
        server: String,
        deviceName: String? = nil,
        passphrase: String? = nil
    ) throws -> SyncInitOutcome {
        let json = try dataDir.withCString { dir -> Data in
            try server.withCString { srv in
                try withOptionalCString(deviceName) { dev in
                    try withOptionalCString(passphrase) { pass in
                        try callJson { toku_sync_init(dir, srv, dev, pass, &$0) }
                    }
                }
            }
        }
        return try JSONDecoder.toku.decode(SyncInitOutcome.self, from: json)
    }

    /// Push all locally pending ops to the configured sync server.
    @discardableResult
    public func syncPush() throws -> SyncPushOutcome {
        let json = try dataDir.withCString { dir in
            try callJson { toku_sync_push(dir, &$0) }
        }
        return try JSONDecoder.toku.decode(SyncPushOutcome.self, from: json)
    }

    /// Pull remote ops from the configured sync server and apply them locally.
    @discardableResult
    public func syncPull() throws -> SyncPullOutcome {
        let json = try dataDir.withCString { dir in
            try callJson { toku_sync_pull(dir, &$0) }
        }
        return try JSONDecoder.toku.decode(SyncPullOutcome.self, from: json)
    }

    /// Report the current sync status. Throws if sync is not configured.
    public func syncStatus() throws -> SyncStatus {
        let json = try dataDir.withCString { dir in
            try callJson { toku_sync_status(dir, &$0) }
        }
        return try JSONDecoder.toku.decode(SyncStatus.self, from: json)
    }

    /// List the devices registered to this library on the sync server.
    public func syncDevices() throws -> [SyncDevice] {
        let json = try dataDir.withCString { dir in
            try callJson { toku_sync_devices(dir, &$0) }
        }
        return try JSONDecoder.toku.decode([SyncDevice].self, from: json)
    }

    /// List unresolved sync conflicts awaiting user review.
    public func syncConflicts() throws -> [SyncConflict] {
        let json = try dataDir.withCString { dir in
            try callJson { toku_sync_conflicts(dir, &$0) }
        }
        return try JSONDecoder.toku.decode([SyncConflict].self, from: json)
    }

    /// Resolve a single conflict, keeping the local or remote value.
    ///
    /// Returns `false` when the conflict was missing or already resolved.
    @discardableResult
    public func syncResolveConflict(id: String, keep: ConflictKeep) throws -> Bool {
        let json = try dataDir.withCString { dir in
            try id.withCString { idPtr in
                try keep.rawValue.withCString { keepPtr in
                    try callJson { toku_sync_resolve_conflict(dir, idPtr, keepPtr, &$0) }
                }
            }
        }
        return try JSONDecoder.toku.decode(ConflictResolveOutcome.self, from: json).resolved > 0
    }

    /// Resolve the listed conflicts (the ones shown) with the same choice. Listed conflicts that
    /// changed since are skipped, others are left alone. Returns the count resolved.
    @discardableResult
    public func syncResolveConflicts(ids: [String], keep: ConflictKeep) throws -> Int {
        let idsJson = String(decoding: try JSONEncoder().encode(ids), as: UTF8.self)
        let json = try dataDir.withCString { dir in
            try idsJson.withCString { idsPtr in
                try keep.rawValue.withCString { keepPtr in
                    try callJson { toku_sync_resolve_conflicts(dir, idsPtr, keepPtr, &$0) }
                }
            }
        }
        return try JSONDecoder.toku.decode(ConflictResolveOutcome.self, from: json).resolved
    }

    // MARK: - Internal helpers

    /// Call an FFI function that writes JSON to an out-pointer.
    private func callJson(
        _ fn: (inout UnsafeMutablePointer<CChar>?) -> TokuStatus
    ) throws -> Data {
        var outJson: UnsafeMutablePointer<CChar>?
        let status = fn(&outJson)
        try TokuFFI.check(status)
        defer { toku_free_string(outJson) }
        guard let ptr = outJson else { throw TokuError.nullPointer }
        return Data(String(cString: ptr).utf8)
    }

    /// Invoke `body` with a C string for `s`, or with nil when `s` is nil.
    private func withOptionalCString<R>(
        _ s: String?,
        _ body: (UnsafePointer<CChar>?) throws -> R
    ) rethrows -> R {
        if let s {
            return try s.withCString { try body($0) }
        } else {
            return try body(nil)
        }
    }

    /// Call an FFI function that takes an ID and writes JSON.
    private func callJsonWithId(
        _ id: String,
        _ fn: (UnsafePointer<CChar>, inout UnsafeMutablePointer<CChar>?) -> TokuStatus
    ) throws -> Data {
        var outJson: UnsafeMutablePointer<CChar>?
        let status = id.withCString { fn($0, &outJson) }
        try TokuFFI.check(status)
        defer { toku_free_string(outJson) }
        guard let ptr = outJson else { throw TokuError.nullPointer }
        return Data(String(cString: ptr).utf8)
    }

    /// Map a TokuStatus to a Swift error (no-op for OK).
    static func check(_ status: TokuStatus) throws {
        switch status {
        case TOKU_STATUS_OK:
            return
        case TOKU_STATUS_ERROR_NULL_POINTER:
            throw TokuError.nullPointer
        case TOKU_STATUS_ERROR_INVALID_UTF8:
            throw TokuError.invalidUtf8
        case TOKU_STATUS_ERROR_NOT_FOUND:
            throw TokuError.notFound
        case TOKU_STATUS_ERROR_DB:
            throw TokuError.database(lastError())
        case TOKU_STATUS_ERROR_PANIC:
            throw TokuError.panic(lastError())
        case TOKU_STATUS_ERROR_SYNC:
            throw TokuError.sync(lastError())
        case TOKU_STATUS_ERROR_CLOSED:
            throw TokuError.closed
        case TOKU_STATUS_ERROR_CANCELLED:
            throw TokuError.cancelled
        case TOKU_STATUS_ERROR_TIMEOUT:
            throw TokuError.timeout(lastError())
        case TOKU_STATUS_ERROR_INVALID_ARGUMENT:
            throw TokuError.invalid(lastError())
        case TOKU_STATUS_ERROR_NETWORK:
            throw TokuError.network(lastError())
        case TOKU_STATUS_ERROR_PROVIDER:
            throw TokuError.provider(lastError())
        case TOKU_STATUS_ERROR_WRONG_KEY:
            throw TokuError.wrongKey(lastError())
        case TOKU_STATUS_ERROR_CONFLICT:
            throw TokuError.conflict(lastError())
        default:
            throw TokuError.unknown(Int32(status.rawValue))
        }
    }

    private static func lastError() -> String {
        guard let ptr = toku_last_error() else { return "unknown" }
        return String(cString: ptr)
    }
}

extension JSONDecoder {
    static let toku: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()
}
