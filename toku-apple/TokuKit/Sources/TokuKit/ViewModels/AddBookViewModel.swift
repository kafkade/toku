import Foundation

/// The manual entry form (R-05), also used to edit an Open Library preview before adding.
///
/// Lists (authors, ISBNs) have one row per value; blank rows are ignored. When editing a preview,
/// `makeNewBook(base:)` starts from the preview's `NewBook` and changes only what the form
/// changed, recording those fields as edited by the user (cleared fields included).
public struct ManualEntry: Equatable, Sendable {
    public var title = ""
    public var subtitle = ""
    public var authors: [String] = [""]
    public var format: BookFormat = .physical
    /// Page count (books) as typed.
    public var pages = ""
    /// Length (audiobooks) as typed.
    public var hours = ""
    public var minutes = ""
    public var isbns: [String] = [""]
    public var status: ReadingStatus = .wantToRead

    public init() {}

    /// A form showing `book` (a preview's `newBook`).
    public init(prefill book: NewBook) {
        title = book.title
        subtitle = book.subtitle ?? ""
        authors = book.authors.isEmpty ? [""] : book.authors
        format = book.format.flatMap(BookFormat.init(rawValue:)) ?? .physical
        pages = book.pageCount.map(String.init) ?? ""
        if let duration = book.durationMinutes {
            hours = duration >= 60 ? String(duration / 60) : ""
            minutes = String(duration % 60)
        }
        isbns = book.isbns.isEmpty ? [""] : book.isbns
        status = book.status.flatMap(ReadingStatus.init(rawValue:)) ?? .wantToRead
    }

    /// A title is the only required field.
    public var canSave: Bool { !title.trimmingCharacters(in: .whitespaces).isEmpty }

    /// The book to add. Throws `TokuError.invalid` with a message for numbers that aren't whole
    /// numbers; everything else (ISBNs, positive values) is checked by the core when adding.
    public func makeNewBook(base: NewBook? = nil) throws -> NewBook {
        let title = title.trimmingCharacters(in: .whitespaces)
        let subtitle = Self.optional(subtitle)
        let authors = Self.cleanList(authors)
        let isbns = Self.cleanList(isbns)
        var pageCount: Int?
        var duration: Int?
        if format == .audiobook {
            let h = try Self.number(hours, "Hours", max: Self.maxHours)
            let m = try Self.number(minutes, "Minutes", max: Self.maxHours * 60)
            duration = (h == nil && m == nil) ? nil : (h ?? 0) * 60 + (m ?? 0)
        } else {
            pageCount = try Self.number(pages, "Pages", max: Self.maxPages)
        }

        guard var book = base else {
            var book = NewBook(
                title: title, subtitle: subtitle, authors: authors, pageCount: pageCount,
                durationMinutes: duration, format: format.rawValue, isbns: isbns,
                status: status.rawValue)
            book.source = .user
            return book
        }
        var edited: [String] = []
        func update<T: Equatable>(_ field: String, _ keyPath: WritableKeyPath<NewBook, T>, _ value: T) {
            if book[keyPath: keyPath] != value {
                book[keyPath: keyPath] = value
                edited.append(field)
            }
        }
        update("title", \.title, title)
        update("subtitle", \.subtitle, subtitle)
        update("authors", \.authors, authors)
        update("page_count", \.pageCount, pageCount)
        update("duration_minutes", \.durationMinutes, duration)
        update("isbns", \.isbns, isbns)
        if format.rawValue != (book.format ?? BookFormat.physical.rawValue) {
            edited.append("format")
        }
        book.format = format.rawValue
        book.status = status.rawValue
        book.userEdited = Array(Set(book.userEdited + edited)).sorted()
        return book
    }

    private static func optional(_ text: String) -> String? {
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func cleanList(_ values: [String]) -> [String] {
        var out: [String] = []
        for value in values.map({ $0.trimmingCharacters(in: .whitespaces) })
        where !value.isEmpty && !out.contains(value) {
            out.append(value)
        }
        return out
    }

    /// Upper bounds that keep totals well inside the core's 32-bit fields.
    static let maxPages = 100_000
    static let maxHours = 10_000

    private static func number(_ text: String, _ label: String, max: Int) throws -> Int? {
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        if trimmed.isEmpty { return nil }
        guard let value = Int(trimmed), (0...max).contains(value) else {
            throw TokuError.invalid(
                "\(label) must be a whole number from 0 to \(max.formatted()).")
        }
        return value
    }
}

/// Drives adding a book (R-04, R-05): scan or type an ISBN, or search Open Library, then add
/// the previewed edition; or enter the book by hand, which works offline.
///
/// - Lookups run off the main thread and can be cancelled; a newer request, a mode change, or
///   `cancel()` discards older results.
/// - An ISBN already in the library opens that book without going online.
/// - Saving runs on a worker queue; while it runs, further saves are ignored. A committed add
///   always calls `onLibraryChanged`, even if the add screen has been closed.
@MainActor
public final class AddBookViewModel: ObservableObject {
    public enum Mode: String, CaseIterable, Identifiable, Sendable {
        case scan, isbn, search, manual

        public var id: String { rawValue }

        public var title: String {
            switch self {
            case .scan: return "Scan"
            case .isbn: return "ISBN"
            case .search: return "Search"
            case .manual: return "Manual"
            }
        }

        /// The modes this device offers (scanning needs the iPhone camera).
        public static var available: [Mode] {
            #if os(iOS)
            return allCases
            #else
            return [.isbn, .search, .manual]
            #endif
        }
    }

    /// Where the flow ended: a new book, or the library's existing copy.
    public enum Outcome: Equatable, Sendable {
        case added(bookID: String)
        case opened(bookID: String)

        public var bookID: String {
            switch self {
            case .added(let id), .opened(let id): return id
            }
        }
    }

    /// A lookup that didn't produce a preview, with a message for the user. Never an alert.
    public struct Failure: Equatable, Sendable {
        public enum Kind: Equatable, Sendable {
            case offline, notFound, provider, timeout, invalid, closed, other
        }

        public let kind: Kind
        public let message: String
        /// What to prefill when entering the book by hand.
        public let prefill: ManualEntry

        /// Whether "Enter Manually" makes sense (not for a closed library).
        public var offersManualEntry: Bool { kind != .closed }
    }

    public enum Phase: Equatable, Sendable {
        case idle
        /// A lookup or search is running; the text says which.
        case working(String)
        case results([MetadataSearchHit])
        case preview(MetadataPreview, existingBookID: String?)
        case failed(Failure)
        case saving
        case done(Outcome)
    }

    @Published public var mode: Mode {
        didSet {
            guard mode != oldValue else { return }
            cancel()
            saveError = nil
        }
    }
    @Published public private(set) var phase: Phase = .idle
    /// Editing the ISBN or the search text drops a lookup (or its result) made for the old text.
    @Published public var isbnText = "" {
        didSet { if isbnText != oldValue, mode != .search { discardLookup() } }
    }
    @Published public var query = "" {
        didSet { if query != oldValue, mode == .search { discardLookup() } }
    }
    /// The status and format a previewed edition is added with.
    @Published public var status: ReadingStatus = .wantToRead
    @Published public var format: BookFormat = .physical
    /// The manual entry form.
    @Published public var draft = ManualEntry()
    /// Why the last save failed (shown next to the Add or Save button).
    @Published public private(set) var saveError: String?

    /// Called on the main actor after an add that changed the library. Owners (app state) set it.
    public var onLibraryChanged: (@MainActor () -> Void)?
    /// Called on the main actor just before a save starts; the returned closure runs (on the
    /// main actor) once the save has finished, even if this view model is gone. Owners use it
    /// to hold off work that needs the library unchanged.
    public var onSaveStarted: (@MainActor () -> (@MainActor () -> Void))?
    /// Called on the main actor after a book was created (for example to fetch its cover), even
    /// if the add screen has been closed.
    public var onBookAdded: (@MainActor (_ bookID: String, _ book: NewBook) -> Void)?

    /// Statuses a new book can start with.
    public static let initialStatuses: [ReadingStatus] = [.wantToRead, .reading, .read]

    private let ffi: TokuFFI
    private let worker = DispatchQueue(label: "dev.toku.addbook", qos: .userInitiated)
    private var task: Task<Void, Never>?
    private var generation = 0
    /// The preview's book the manual form edits, if any.
    private var draftBase: NewBook?

    public init(ffi: TokuFFI, mode: Mode? = nil, onLibraryChanged: (@MainActor () -> Void)? = nil) {
        self.ffi = ffi
        self.mode = mode ?? Mode.available[0]
        self.onLibraryChanged = onLibraryChanged
    }

    /// A lookup or a save is running.
    public var isBusy: Bool {
        switch phase {
        case .working, .saving: return true
        default: return false
        }
    }

    /// The flow has finished; the screen should close and open `outcome.bookID`.
    public var outcome: Outcome? {
        if case .done(let outcome) = phase { return outcome }
        return nil
    }

    // MARK: - Lookups

    /// Look up the typed ISBN.
    public func lookUpISBN() {
        let isbn = isbnText.trimmingCharacters(in: .whitespaces)
        guard !isbn.isEmpty, canStart else { return }
        var prefill = ManualEntry()
        prefill.isbns = [isbn]
        run("Looking up \(isbn)…", prefill: prefill) { ffi in
            switch try await ffi.lookupISBN(isbn) {
            case .owned(let id):
                return .done(.opened(bookID: id))
            case .preview(let preview, let existing):
                return .preview(preview, existingBookID: existing)
            }
        }
    }

    /// Look up a scanned barcode. Only book barcodes (ISBN EAN-13) are looked up.
    @discardableResult
    public func lookUpScanned(_ code: String) -> Bool {
        guard Self.isBookBarcode(code), canStart else { return false }
        isbnText = code
        lookUpISBN()
        return true
    }

    /// Search Open Library by title and/or author.
    public func search() {
        let query = query.trimmingCharacters(in: .whitespaces)
        guard !query.isEmpty, canStart else { return }
        var prefill = ManualEntry()
        prefill.title = query
        run("Searching…", prefill: prefill) { ffi in
            let hits = try await ffi.searchMetadata(query)
            if hits.isEmpty {
                return .failed(Failure(
                    kind: .notFound,
                    message: "No books match \u{201C}\(query)\u{201D} in Open Library. You can add it by hand.",
                    prefill: prefill))
            }
            return .results(hits)
        }
    }

    /// Pick a search result: open the library's copy, preview the edition, or (without an
    /// edition) enter it by hand, prefilled.
    public func choose(_ hit: MetadataSearchHit) {
        guard canStart else { return }
        if let existing = hit.existingBookID {
            phase = .done(.opened(bookID: existing))
            return
        }
        guard let key = hit.editionKey else {
            var entry = ManualEntry()
            entry.title = hit.title
            entry.subtitle = hit.subtitle ?? ""
            entry.authors = hit.authors.isEmpty ? [""] : hit.authors
            entry.isbns = hit.isbns.isEmpty ? [""] : hit.isbns
            enterManually(entry)
            return
        }
        var prefill = ManualEntry()
        prefill.title = hit.title
        prefill.authors = hit.authors.isEmpty ? [""] : hit.authors
        run("Loading \(hit.title)…", prefill: prefill) { ffi in
            switch try await ffi.lookupEdition(key: key) {
            case .owned(let id):
                return .done(.opened(bookID: id))
            case .preview(let preview, let existing):
                return .preview(preview, existingBookID: existing)
            }
        }
    }

    /// Stop a running lookup (the screen closed, or the user changed their mind). A running
    /// save is never abandoned.
    public func cancel() {
        generation += 1
        task?.cancel()
        task = nil
        switch phase {
        case .saving, .done: break
        default: phase = .idle
        }
    }

    /// Drop a running lookup and any result it produced (not a save or a finished flow).
    private func discardLookup() {
        switch phase {
        case .working, .results, .preview, .failed: cancel()
        default: break
        }
    }

    /// Back to the start of the current mode (for example "Scan Again").
    public func reset() {
        cancel()
        saveError = nil
    }

    // MARK: - Adding

    /// Add the previewed edition with the chosen status and format.
    public func add(_ preview: MetadataPreview) {
        var book = preview.newBook
        book.status = status.rawValue
        book.format = format.rawValue
        if format != .physical, !book.userEdited.contains("format") {
            book.userEdited.append("format")
        }
        save(book)
    }

    /// Open the library's copy (a preview of an edition already in the library).
    public func openExisting(_ bookID: String) {
        guard canStart else { return }
        cancel()
        phase = .done(.opened(bookID: bookID))
    }

    /// Edit a preview by hand before adding it.
    public func edit(_ preview: MetadataPreview) {
        var entry = ManualEntry(prefill: preview.newBook)
        entry.format = format
        entry.status = status
        draftBase = preview.newBook
        draft = entry
        mode = .manual
    }

    /// Enter a book by hand, prefilled (for example with the ISBN that couldn't be looked up).
    public func enterManually(_ prefill: ManualEntry) {
        draftBase = nil
        draft = prefill
        mode = .manual
    }

    /// Start over with an empty manual form.
    public func clearDraft() {
        draftBase = nil
        draft = ManualEntry()
        saveError = nil
    }

    /// Whether the manual form edits a previewed edition.
    public var isEditingPreview: Bool { draftBase != nil }

    /// Save the manual form.
    public func saveDraft() {
        guard draft.canSave else { return }
        do {
            save(try draft.makeNewBook(base: draftBase))
        } catch {
            saveError = Self.message(for: error)
        }
    }

    private func save(_ book: NewBook) {
        guard canStart else { return }
        let previous = phase
        let inputs = (isbnText, query)
        generation += 1
        task?.cancel()
        task = nil
        phase = .saving
        saveError = nil
        let ffi = self.ffi
        let changed = onLibraryChanged
        let addedHook = onBookAdded
        let finished = onSaveStarted?()
        worker.async { [weak self] in
            let result = Result { try ffi.addBook(book) }
            Task { @MainActor in
                finished?()
                if case .success(let added) = result, added.created {
                    addedHook?(added.bookID, book)
                    changed?()
                }
                guard let self else { return }
                switch result {
                case .success(let added):
                    self.phase = .done(
                        added.created ? .added(bookID: added.bookID) : .opened(bookID: added.bookID))
                case .failure(let error):
                    // Back to what was shown, unless the input changed meanwhile.
                    self.phase = (self.isbnText, self.query) == inputs ? previous : .idle
                    self.saveError = Self.message(for: error)
                }
            }
        }
    }

    // MARK: - Internals

    /// New work can start (nothing is being saved, and the flow hasn't finished).
    private var canStart: Bool {
        switch phase {
        case .saving, .done: return false
        default: return true
        }
    }

    private func run(
        _ working: String, prefill: ManualEntry,
        _ body: @escaping @Sendable (TokuFFI) async throws -> Phase
    ) {
        cancel()
        let gen = generation
        phase = .working(working)
        saveError = nil
        let ffi = self.ffi
        task = Task { [weak self] in
            let result: Result<Phase, Error>
            do {
                result = .success(try await body(ffi))
            } catch {
                result = .failure(error)
            }
            guard let self, self.generation == gen else { return }
            self.task = nil
            switch result {
            case .success(let phase):
                self.phase = phase
            case .failure(TokuError.cancelled):
                self.phase = .idle
            case .failure(let error):
                self.phase = .failed(Self.failure(for: error, prefill: prefill))
            }
        }
    }

    private static func failure(for error: Error, prefill: ManualEntry) -> Failure {
        let manual = " You can still add the book by hand."
        switch error {
        case TokuError.network:
            return Failure(
                kind: .offline, message: "You're offline, or Open Library can't be reached." + manual,
                prefill: prefill)
        case TokuError.timeout:
            return Failure(
                kind: .timeout, message: "Open Library is taking too long. Try again later." + manual,
                prefill: prefill)
        case TokuError.provider:
            return Failure(
                kind: .provider, message: "Open Library couldn't answer right now. Try again later."
                    + manual, prefill: prefill)
        case TokuError.notFound:
            return Failure(
                kind: .notFound, message: "Open Library doesn't have this book." + manual,
                prefill: prefill)
        case TokuError.invalid(let message):
            return Failure(kind: .invalid, message: message, prefill: prefill)
        case TokuError.closed:
            return Failure(kind: .closed, message: "The library was closed.", prefill: prefill)
        default:
            return Failure(kind: .other, message: error.localizedDescription, prefill: prefill)
        }
    }

    private static func message(for error: Error) -> String {
        switch error {
        case TokuError.invalid(let message): return message
        case TokuError.closed: return "The library was closed."
        default: return "Couldn't add the book: \(error.localizedDescription)"
        }
    }

    /// A book barcode: EAN-13 starting with 978 or 979 (but not 9790, sheet music), with a
    /// valid check digit.
    public nonisolated static func isBookBarcode(_ code: String) -> Bool {
        let digits = code.compactMap(\.wholeNumberValue)
        guard digits.count == 13, code.allSatisfy(\.isNumber) else { return false }
        guard code.hasPrefix("978") || (code.hasPrefix("979") && !code.hasPrefix("9790")) else {
            return false
        }
        let sum = digits.enumerated().reduce(0) { $0 + $1.element * ($1.offset.isMultiple(of: 2) ? 1 : 3) }
        return sum.isMultiple(of: 10)
    }
}
