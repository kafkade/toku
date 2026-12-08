import Foundation
import os

/// The library screen's state: search, filters, sort, and the loaded pages (R-07).
///
/// Queries run in Rust (`toku_query_books`), one page at a time, off the main actor. Every
/// change of input starts a new query generation at once (search text is debounced), and a
/// response from an older generation is dropped, so the list never shows stale results.
@MainActor
public final class LibraryViewModel: ObservableObject {
    /// Books per page.
    public static let pageSize = 100

    @Published public var searchText = "" {
        didSet { if searchText != oldValue { inputsChanged(debounce: true) } }
    }
    @Published public var statusFilter: ReadingStatus? {
        didSet { if statusFilter != oldValue { inputsChanged() } }
    }
    @Published public var tagFilter: Tag? {
        didSet { if tagFilter != oldValue { inputsChanged() } }
    }
    @Published public var shelfFilter: Shelf? {
        didSet { if shelfFilter != oldValue { inputsChanged() } }
    }
    @Published public var sort: BookSort = .title {
        didSet { if sort != oldValue { inputsChanged() } }
    }
    @Published public var descending = false {
        didSet { if descending != oldValue { inputsChanged() } }
    }

    /// Loaded books (the first pages of the current query).
    @Published public private(set) var books: [Book] = [] {
        didSet { prefetchIDs = Set(books.suffix(Self.prefetchDistance).map(\.id)) }
    }
    /// The last rows: when one of them appears, the next page loads.
    private var prefetchIDs: Set<String> = []
    static let prefetchDistance = 20
    /// Books matching the current query across all pages.
    @Published public private(set) var total = 0
    /// Whether the search text had searchable words.
    @Published public private(set) var textApplied = false
    /// A first page is loading.
    @Published public private(set) var isLoading = false
    /// The next page is loading.
    @Published public private(set) var isLoadingMore = false
    /// Whether a query has completed at least once (empty states wait for it).
    @Published public private(set) var hasLoaded = false
    /// The current query failed.
    @Published public var errorMessage: String?
    /// An edit (status, rating, progress, delete) failed.
    @Published public var actionError: String?
    /// All tags and shelves, for the filter menus.
    @Published public private(set) var tags: [Tag] = []
    @Published public private(set) var shelves: [Shelf] = []

    private let ffi: TokuFFI
    private let queue = DispatchQueue(label: "dev.toku.library", qos: .userInitiated)
    private var generation = 0
    private var debounce: Task<Void, Never>?
    /// Offset of the page being fetched, so each next page is requested once.
    private var pendingOffset: Int?
    /// The query (and its generation) behind the rows shown; next pages continue exactly it.
    private var displayed: (generation: Int, query: BookQuery)?
    /// Whether filters narrowed the rows shown (from the accepted query, not the inputs).
    @Published private var displayedFiltered = false
    /// "Library Results": from a query starting to the first row of its result appearing (N-06).
    private var resultsInterval: (generation: Int, state: OSSignpostIntervalState)?
    /// The rows of the result that interval waits for (a row of an earlier result doesn't count).
    private var resultsIDs: Set<String> = []
    /// "Library Write": from an edit starting to the refreshed rows being published.
    private var writeInterval: OSSignpostIntervalState?
    /// How long search typing settles before querying: short, because a search costs a few
    /// milliseconds (N-06 counts the pause as part of the response); it only coalesces a burst.
    var searchDebounce: Duration = .milliseconds(25)

    public init(ffi: TokuFFI) {
        self.ffi = ffi
    }

    // MARK: - Derived state

    /// More books exist beyond the loaded pages.
    public var canLoadMore: Bool { books.count < total }

    /// A filter or search narrows the list.
    public var hasActiveQuery: Bool {
        statusFilter != nil || tagFilter != nil || shelfFilter != nil
            || !searchText.trimmingCharacters(in: .whitespaces).isEmpty
    }

    /// The library itself is empty (first run): the shown query had no filters and no
    /// searchable words (punctuation alone doesn't count) and found nothing.
    public var isLibraryEmpty: Bool {
        hasLoaded && total == 0 && !displayedFiltered && !textApplied && errorMessage == nil
    }

    /// The shown query matched nothing because of its filters or search words.
    public var hasNoResults: Bool {
        hasLoaded && total == 0 && (displayedFiltered || textApplied) && errorMessage == nil
    }

    public func clearFilters() {
        statusFilter = nil
        tagFilter = nil
        shelfFilter = nil
        searchText = ""
    }

    /// The query for the current inputs at `offset`.
    public func currentQuery(offset: Int = 0) -> BookQuery {
        let text = searchText.trimmingCharacters(in: .whitespaces)
        return BookQuery(
            text: text.isEmpty ? nil : text, status: statusFilter, tag: tagFilter?.name,
            tagType: tagFilter?.tagType, shelf: shelfFilter?.name, sort: sort,
            descending: descending, limit: Self.pageSize, offset: offset)
    }

    // MARK: - Loading

    /// Reload the first page and the filter menus (after an import, sync, or edit).
    public func loadBooks() {
        reload()
        loadFilters()
    }

    /// Set the sort key and direction together (one query).
    public func setSort(_ sort: BookSort, descending: Bool) {
        guard sort != self.sort || descending != self.descending else { return }
        batching = true
        self.sort = sort
        self.descending = descending
        batching = false
        inputsChanged()
    }

    private var batching = false

    private func inputsChanged(debounce useDebounce: Bool = false) {
        if batching { return }
        generation += 1  // Invalidate in-flight responses right away.
        debounce?.cancel()
        guard useDebounce else {
            reload()
            return
        }
        let delay = searchDebounce
        debounce = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            self?.reload()
        }
    }

    /// Load the first page of the current query.
    public func reload() {
        debounce?.cancel()
        generation += 1
        let gen = generation
        let query = currentQuery()
        pendingOffset = nil
        isLoadingMore = false
        isLoading = true
        endResults(.superseded)
        let signposter = Performance.signposter
        let queryInterval = signposter.beginInterval("Library Query", id: signposter.makeSignpostID())
        resultsInterval = (gen, signposter.beginInterval("Library Results", id: signposter.makeSignpostID()))
        let ffi = self.ffi
        queue.async { [weak self] in
            let result = Result { try ffi.queryBooks(query) }
            Task { @MainActor in
                signposter.endInterval("Library Query", queryInterval)
                guard let self, gen == self.generation else { return }
                self.isLoading = false
                self.hasLoaded = true
                if let write = self.writeInterval {
                    signposter.endInterval("Library Write", write)
                    self.writeInterval = nil
                }
                switch result {
                case .success(let page):
                    let shownBefore = self.books.first?.id
                    self.resultsIDs = Set(page.books.map(\.id))
                    if page.books.isEmpty {
                        self.endResults(.empty)
                    } else if page.books.first?.id == shownBefore {
                        // The leading row stays on screen (it won't appear again): the new rows
                        // are drawn with this publish.
                        self.endResults(.visible)
                    }
                    self.books = page.books
                    self.total = page.total
                    self.textApplied = page.textApplied
                    self.displayedFiltered =
                        query.status != nil || query.tag != nil || query.shelf != nil
                    self.displayed = (gen, query)
                    self.errorMessage = nil
                case .failure(let error):
                    self.endResults(.failed)
                    self.books = []
                    self.total = 0
                    self.displayed = nil
                    self.errorMessage = error.localizedDescription
                }
            }
        }
    }

    /// A row appeared: ends the query's "Library Results" interval, and loads the next page
    /// when `book` is one of the last rows shown.
    public func loadMoreIfNeeded(current book: Book) {
        if let results = resultsInterval, results.generation == displayed?.generation,
            resultsIDs.contains(book.id)
        {
            endResults(.visible)
        }
        guard prefetchIDs.contains(book.id) else { return }
        loadMore()
    }

    private enum ResultsEnd { case visible, empty, failed, superseded }

    private func endResults(_ how: ResultsEnd) {
        guard let (_, state) = resultsInterval else { return }
        resultsInterval = nil
        let signposter = Performance.signposter
        switch how {
        case .visible: signposter.endInterval("Library Results", state, "visible")
        case .empty: signposter.endInterval("Library Results", state, "empty")
        case .failed: signposter.endInterval("Library Results", state, "failed")
        case .superseded: signposter.endInterval("Library Results", state, "superseded")
        }
    }

    /// Load the next page of the query that produced the rows shown (once per offset). While
    /// new input waits for its first page, there is nothing to continue.
    public func loadMore() {
        guard !isLoading, canLoadMore, pendingOffset == nil,
            let displayed, displayed.generation == generation
        else { return }
        let offset = books.count
        let gen = generation
        var query = displayed.query
        query.offset = offset
        pendingOffset = offset
        isLoadingMore = true
        let ffi = self.ffi
        queue.async { [weak self] in
            let result = Result { try ffi.queryBooks(query) }
            Task { @MainActor in
                guard let self, gen == self.generation, self.pendingOffset == offset else {
                    return
                }
                self.pendingOffset = nil
                self.isLoadingMore = false
                switch result {
                case .success(let page):
                    let known = Set(self.books.map(\.id))
                    self.books += page.books.filter { !known.contains($0.id) }
                    self.total = page.total
                    self.errorMessage = nil
                case .failure(let error):
                    self.errorMessage = error.localizedDescription
                }
            }
        }
    }

    /// Load tags and shelves for the filter menus.
    public func loadFilters() {
        let ffi = self.ffi
        queue.async { [weak self] in
            let tags = (try? ffi.listTags()) ?? []
            let shelves = (try? ffi.listShelves()) ?? []
            Task { @MainActor in
                self?.tags = tags
                self?.shelves = shelves
            }
        }
    }

    // MARK: - Edits

    /// Delete a book by ID; `completion` runs once it's done (and the reload has started).
    public func deleteBook(id: String, completion: (@MainActor () -> Void)? = nil) {
        write({ try $0.deleteBook(id: id) }, completion: completion)
    }

    /// Update a book's reading status.
    public func updateStatus(id: String, status: ReadingStatus) {
        write { try $0.updateBookStatus(id: id, status: status) }
    }

    /// Update a book's rating.
    public func updateRating(id: String, rating: Int?) {
        write { try $0.updateBookRating(id: id, rating: rating) }
    }

    /// Log a reading-progress entry for a book. `completion` runs on the main actor
    /// after the write (and, on success, once the reload has started). Callers that also want to advance the book's status
    /// (e.g. to `.reading`) should call `updateStatus` alongside this.
    public func logProgress(
        id: String,
        type: ProgressType,
        value: Int,
        completion: (@MainActor () -> Void)? = nil
    ) {
        write({ try $0.logProgress(id: id, type: type, value: value) }, completion: completion)
    }

    /// Run a write off the main actor, then reload from the first page.
    private func write(
        _ body: @escaping @Sendable (TokuFFI) throws -> Void,
        completion: (@MainActor () -> Void)? = nil
    ) {
        let ffi = self.ffi
        if writeInterval == nil {
            writeInterval = Performance.signposter.beginInterval(
                "Library Write", id: Performance.signposter.makeSignpostID())
        }
        queue.async { [weak self] in
            let result = Result { try body(ffi) }
            Task { @MainActor in
                guard let self else { return }
                switch result {
                case .success:
                    self.loadBooks()
                case .failure(let error):
                    if let write = self.writeInterval {
                        Performance.signposter.endInterval("Library Write", write, "failed")
                        self.writeInterval = nil
                    }
                    self.actionError = error.localizedDescription
                }
                completion?()
            }
        }
    }
}
