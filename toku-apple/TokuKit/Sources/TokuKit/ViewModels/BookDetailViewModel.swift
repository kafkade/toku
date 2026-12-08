import Foundation
import os

/// The book screen's state: the book with identifiers, tags, shelves, and history, plus the
/// reading actions (R-08). Every action runs off the main actor; on success the detail reloads
/// and `onChanged` lets the app refresh the library and statistics.
@MainActor
public final class BookDetailViewModel: ObservableObject {
    @Published public private(set) var detail: BookDetail?
    @Published public private(set) var isLoading = false
    @Published public var errorMessage: String?
    /// The book last asked for (the one on screen, or loading).
    @Published public private(set) var requestedID: String?
    /// A reading action is running.
    @Published public private(set) var isSaving = false

    /// The detail, only while it belongs to the requested book.
    public var current: BookDetail? { detail?.book.id == requestedID ? detail : nil }
    public var book: Book? { current?.book }
    public var tags: [Tag] { detail?.tags ?? [] }

    /// Called after a successful change (status, progress, finish, delete).
    public var onChanged: (@MainActor () -> Void)?

    private let ffi: TokuFFI
    private let queue = DispatchQueue(label: "dev.toku.bookdetail", qos: .userInitiated)
    private var generation = 0
    /// "Book Action": from a reading action starting to that book's refreshed detail (N-06).
    private var actionInterval: (bookID: String, state: OSSignpostIntervalState)?

    public init(ffi: TokuFFI) {
        self.ffi = ffi
    }

    /// Load a book's detail by ID; a newer request (another book) wins. `then` runs once the
    /// detail is shown (or the load failed or was superseded).
    public func loadBook(id: String, then: (@MainActor () -> Void)? = nil) {
        generation += 1
        let gen = generation
        requestedID = id
        isLoading = detail?.book.id != id
        errorMessage = nil
        let ffi = self.ffi
        let signposter = Performance.signposter
        let interval = signposter.beginInterval("Book Detail", id: signposter.makeSignpostID())
        queue.async { [weak self] in
            let result = Result { try ffi.getBookDetail(id: id) }
            Task { @MainActor in
                defer { then?() }
                guard let self, gen == self.generation else {
                    signposter.endInterval("Book Detail", interval, "superseded")
                    return
                }
                self.isLoading = false
                switch result {
                case .success(let detail):
                    self.detail = detail
                    // Both end once the refreshed detail is published.
                    signposter.endInterval("Book Detail", interval)
                    if let action = self.actionInterval, action.bookID == id {
                        signposter.endInterval("Book Action", action.state)
                        self.actionInterval = nil
                    }
                case .failure(let error):
                    self.detail = nil
                    self.errorMessage = error.localizedDescription
                    signposter.endInterval("Book Detail", interval, "failed")
                }
            }
        }
    }

    // MARK: - Reading actions

    /// Move to `status`: Reading starts (or resumes) a reading; On Hold and Abandoned keep it
    /// open. Finishing goes through `finish(...)` so it can carry a date, rating, and note.
    public func changeStatus(bookID: String, to status: ReadingStatus) async throws {
        try await perform(bookID: bookID) { ffi, id in
            if status == .reading {
                try ffi.startReading(id: id)
            } else {
                try ffi.updateBookStatus(id: id, status: status)
            }
        }
    }

    /// Finish the current reading on `day` (a UTC day; nil for today) with an optional rating
    /// (0–10, half stars) and note.
    public func finish(bookID: String, day: Date?, rating: Int?, notes: String?) async throws {
        let at = day.flatMap(ReadingDates.instant)
        try await perform(bookID: bookID) { ffi, id in
            try ffi.finishReading(id: id, at: at, rating: rating, notes: notes)
        }
    }

    /// Abandon the current reading with an optional note (why); it can resume later.
    public func abandon(bookID: String, note: String?) async throws {
        try await perform(bookID: bookID) { ffi, id in
            try ffi.abandonReading(id: id, note: note)
        }
    }

    /// Log progress on the current reading.
    public func logProgress(bookID: String, type: ProgressType, value: Int) async throws {
        try await perform(bookID: bookID) { ffi, id in
            try ffi.logProgress(id: id, type: type, value: value)
        }
    }

    /// Delete a mistaken progress entry.
    public func deleteProgress(bookID: String, entryID: String) async throws {
        try await perform(bookID: bookID) { ffi, _ in
            try ffi.deleteProgress(id: entryID)
        }
    }

    // MARK: - Editing and deleting

    /// A book was saved from the editor: reload it if it's still shown and refresh the rest.
    public func bookWasEdited(id: String) {
        if requestedID == id { loadBook(id: id) }
        onChanged?()
    }

    /// Delete the book (from the book screen's menu). A book already gone counts as deleted.
    public func deleteBook(id: String) async throws {
        isSaving = true
        defer { isSaving = false }
        let ffi = self.ffi
        do {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                queue.async { continuation.resume(with: Result { try ffi.deleteBook(id: id) }) }
            }
        } catch TokuError.notFound {}
        bookWasDeleted(id: id)
    }

    /// A book was deleted (here or from its editor): stop loading it if it's the one shown, and
    /// refresh the library and statistics.
    public func bookWasDeleted(id: String) {
        if requestedID == id {
            generation += 1
            isLoading = false
            detail = nil
            requestedID = nil
        }
        onChanged?()
    }

    /// Run a change for `bookID` (the book the user acted on, even if another book is on screen
    /// by now) off the main actor; reload (if it's still shown) and notify on success, rethrow on
    /// failure (the caller shows it and keeps its draft).
    private func perform(
        bookID id: String,
        _ body: @escaping @Sendable (TokuFFI, String) throws -> Void
    ) async throws {
        isSaving = true
        defer { isSaving = false }
        let ffi = self.ffi
        let signposter = Performance.signposter
        let interval = signposter.beginInterval("Book Action", id: signposter.makeSignpostID())
        do {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                queue.async {
                    continuation.resume(with: Result { try body(ffi, id) })
                }
            }
        } catch {
            signposter.endInterval("Book Action", interval, "failed")
            throw error
        }
        if requestedID == id {
            if let previous = actionInterval {
                signposter.endInterval("Book Action", previous.state, "superseded")
            }
            actionInterval = (id, interval)
        } else {
            signposter.endInterval("Book Action", interval, "not shown")
        }
        // The user may have moved on to another book meanwhile. The book's own screen refreshes
        // first; the library and statistics follow, so they don't queue ahead of it (N-06).
        // `changed` is held here, not through self: a sheet's view model can be gone (the sheet
        // closed) by the time the reload lands, and the app must still refresh.
        let changed = onChanged
        if requestedID == id {
            loadBook(id: id) { changed?() }
        } else {
            changed?()
        }
    }
}

/// Reading dates are UTC calendar days, like the statistics.
public enum ReadingDates {
    /// The UTC calendar.
    public static let calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        return calendar
    }()

    /// The start of `date`'s UTC day.
    public static func startOfDay(_ date: Date) -> Date {
        calendar.startOfDay(for: date)
    }

    /// The instant to send for a chosen UTC day: nil (now) for today, else 12:00 UTC.
    public static func instant(_ day: Date) -> Date? {
        calendar.isDate(day, inSameDayAs: Date()) ? nil : noonUTC(day)
    }

    /// 12:00 UTC on `day`'s UTC date.
    public static func noonUTC(_ day: Date) -> Date {
        let parts = calendar.dateComponents([.year, .month, .day], from: day)
        var noon = parts
        noon.hour = 12
        return calendar.date(from: noon) ?? day
    }

    /// Format an RFC 3339 timestamp as a UTC day ("Jan 20, 2026").
    public static func dayText(_ rfc3339: String) -> String? {
        guard let date = parse(rfc3339) else { return nil }
        var style = Date.FormatStyle(date: .abbreviated, time: .omitted)
        style.timeZone = calendar.timeZone
        return date.formatted(style)
    }

    public static func parse(_ rfc3339: String) -> Date? {
        (try? Date.ISO8601FormatStyle(includingFractionalSeconds: true).parse(rfc3339))
            ?? (try? Date.ISO8601FormatStyle().parse(rfc3339))
    }
}
