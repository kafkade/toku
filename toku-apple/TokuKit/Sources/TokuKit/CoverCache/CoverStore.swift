import CoreGraphics
import Foundation
import ImageIO
#if canImport(Network)
import Network
#endif

/// A view's interest in a cover. Cancel it (or release it) when the view goes away or shows
/// something else: images still on their way are then dropped.
public final class CoverSubscription: @unchecked Sendable {
    let token = UUID()
    /// Shared with the store, which never holds the subscription itself (so releasing it
    /// cancels it).
    let flag = ActivityFlag()
    private weak var store: CoverStore?

    init(store: CoverStore) {
        self.store = store
    }

    public func cancel() {
        flag.deactivate()
        store?.unsubscribe(token)
    }

    deinit { cancel() }
}

/// Whether a subscription still wants its images.
final class ActivityFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var active = true

    var isActive: Bool { lock.withLock { active } }

    func deactivate() { lock.withLock { active = false } }
}

/// Covers for one open library (R-06): fetched on view and on add, cached per device, never
/// crawled.
///
/// - Views subscribe to a book's cover (or a preview's) and get a downsampled image, or nil for
///   the placeholder. An image that arrives after the subscription was cancelled is dropped.
/// - State reads are batched (one library call per ~30 ms window, off the main thread); images
///   decode off the main thread, at most two at a time, into a memory cache keyed by content.
/// - Downloads run one at a time, newest request first, keyed by cover key and shared by
///   everyone waiting for it (a preview and the book added from it download once), and only
///   while someone still wants them. The core paces and backs off requests; this store also
///   pauses after going offline and wakes waiting covers when a retry time passes, the app comes
///   back, or the network returns. Nothing is recorded for being offline or cancelled.
/// - `close()` stops everything.
public final class CoverStore: @unchecked Sendable {
    /// Delays, adjustable for tests.
    public struct Timing: Sendable {
        public var batchDelay: TimeInterval = 0.03
        public var offlinePause: TimeInterval = 60
        public var failureRetry: TimeInterval = 6 * 60 * 60
        /// How long a "no cover" answer is reused within a session (the library rechecks such
        /// covers after 30 days; this must not stretch that).
        public var missReuse: TimeInterval = 10 * 60

        public init() {}
    }

    public let directory: URL
    private let ffi: TokuFFI
    private let timing: Timing
    /// Owns every mutable property below (except `hashes`).
    private let queue = DispatchQueue(label: "dev.toku.covers")
    /// Library calls (state reads, records), off the main thread and off `queue`.
    private let library = DispatchQueue(label: "dev.toku.covers.library", qos: .userInitiated)
    /// Downloads, one at a time.
    private let network = DispatchQueue(label: "dev.toku.covers.network", qos: .utility)
    private let decoder: OperationQueue = {
        let q = OperationQueue()
        q.maxConcurrentOperationCount = 2
        q.qualityOfService = .userInitiated
        return q
    }()
    /// Decoded images by `hash@pixels`.
    private let images: NSCache<NSString, CGImage> = {
        let cache = NSCache<NSString, CGImage>()
        cache.totalCostLimit = 64 * 1024 * 1024
        return cache
    }()
    /// Last known cover hash per book (read on the main thread for an instant cached image).
    private let hashesLock = NSLock()
    private var hashes: [String: String] = [:]
    private let operation = TokuOperation()

    private enum Target {
        case book(String)
        case preview([String])
    }

    private struct Subscriber {
        let target: Target
        let maxPixel: Int
        let flag: ActivityFlag
        let deliver: @MainActor (CGImage?) -> Void
    }

    private struct Waiters {
        var books: Set<String> = []
        var previews: Set<UUID> = []
    }

    private var subscribers: [UUID: Subscriber] = [:]
    private var bookSubscribers: [String: Set<UUID>] = [:]
    /// Books fetched without a view (just added).
    private var pinned: Set<String> = []
    private var pendingStates: Set<String> = []
    private var flushScheduled = false
    /// Keys waiting to download, newest last, and who waits for each (including the one in flight).
    private var queued: [String] = []
    private var waiters: [String: Waiters] = [:]
    private var inFlight: String?
    /// Definitive answers for preview keys (saved or no cover) this session.
    private var known: [String: CoverDownload] = [:]
    private var knownAt: [String: Date] = [:]
    private var offlineUntil: Date?
    private var closed = false
    #if canImport(Network)
    private var pathMonitor: NWPathMonitor?
    #endif

    public init(ffi: TokuFFI, directory: URL, timing: Timing = Timing(), watchNetwork: Bool = true) {
        self.ffi = ffi
        self.directory = directory
        self.timing = timing
        #if canImport(Network)
        if watchNetwork {
            let monitor = NWPathMonitor()
            monitor.pathUpdateHandler = { [weak self] path in
                if path.status == .satisfied { self?.wake() }
            }
            monitor.start(queue: queue)
            pathMonitor = monitor
        }
        #endif
    }

    deinit {
        operation.cancel()
        #if canImport(Network)
        pathMonitor?.cancel()
        #endif
    }

    // MARK: - Subscribing

    /// Subscribe to `bookID`'s cover at up to `maxPixel` pixels. `deliver` runs on the main
    /// actor with the image, or nil when there is none (keep showing the placeholder). A cached
    /// image is delivered before this returns (and then checked in the background).
    @MainActor
    public func subscribe(
        bookID: String, maxPixel: Int, deliver: @escaping @MainActor (CGImage?) -> Void
    ) -> CoverSubscription {
        let subscription = CoverSubscription(store: self)
        if let hash = hashesLock.withLock({ hashes[bookID] }),
            let cached = images.object(forKey: Self.cacheKey(hash, maxPixel))
        {
            deliver(cached)
        }
        let subscriber = Subscriber(
            target: .book(bookID), maxPixel: maxPixel, flag: subscription.flag,
            deliver: deliver)
        queue.async {
            guard !self.closed else { return subscription.flag.deactivate() }
            self.subscribers[subscription.token] = subscriber
            self.bookSubscribers[bookID, default: []].insert(subscription.token)
            self.requestState(bookID)
        }
        return subscription
    }

    /// Subscribe to the cover of an edition being previewed, by the first of `keys` Open Library
    /// has a cover for. Its download is shared with the add that may follow.
    @MainActor
    public func subscribePreview(
        keys: [String], maxPixel: Int, deliver: @escaping @MainActor (CGImage?) -> Void
    ) -> CoverSubscription {
        let subscription = CoverSubscription(store: self)
        let subscriber = Subscriber(
            target: .preview(keys), maxPixel: maxPixel, flag: subscription.flag,
            deliver: deliver)
        queue.async {
            guard !self.closed else { return subscription.flag.deactivate() }
            self.subscribers[subscription.token] = subscriber
            self.resolvePreview(subscription.token)
        }
        return subscription
    }

    func unsubscribe(_ token: UUID) {
        queue.async {
            guard let subscriber = self.subscribers.removeValue(forKey: token) else { return }
            if case .book(let id) = subscriber.target {
                self.bookSubscribers[id]?.remove(token)
                if self.bookSubscribers[id]?.isEmpty == true { self.bookSubscribers[id] = nil }
            }
        }
    }

    /// Look again at every cover waiting on screen (the app came back, or the network returned).
    public func wake() {
        queue.async {
            guard !self.closed else { return }
            self.offlineUntil = nil
            for id in self.bookSubscribers.keys { self.requestState(id) }
            for (token, subscriber) in self.subscribers {
                if case .preview = subscriber.target { self.resolvePreview(token) }
            }
            self.pump()
        }
    }

    /// Stop: cancel the download in flight and drop all work and results.
    public func close() {
        operation.cancel()
        queue.async {
            self.closed = true
            for subscriber in self.subscribers.values { subscriber.flag.deactivate() }
            self.subscribers = [:]
            self.bookSubscribers = [:]
            self.pinned = []
            self.queued = []
            self.waiters = [:]
            #if canImport(Network)
            self.pathMonitor?.cancel()
            self.pathMonitor = nil
            #endif
        }
    }

    // MARK: - Adding books

    /// The keys a new book's cover can be fetched by, best first (the core uses the same order).
    public static func keys(for book: NewBook) -> [String] {
        var keys: [String] = []
        if let id = book.coverID, id > 0 { keys.append("id:\(id)") }
        if let edition = book.openlibraryEditionKey {
            keys.append("olid:" + edition.replacingOccurrences(of: "/books/", with: ""))
        }
        let isbns = book.isbns.map { $0.uppercased().filter { $0.isNumber || $0 == "X" } }
        if let isbn = isbns.first(where: { $0.count == 13 }) ?? isbns.first {
            keys.append("isbn:\(isbn)")
        }
        return keys
    }

    /// A book was just added: fetch its cover now (no view needed), reusing a preview's download
    /// of the same edition (finished, or still running).
    public func added(bookID: String, book: NewBook) {
        let keys = Self.keys(for: book)
        queue.async {
            guard !self.closed else { return }
            self.pinned.insert(bookID)
            for key in keys {
                if case .some(.saved) = self.answer(key) {
                    self.record(bookID, key, self.answer(key)!)
                    return
                }
                if case .some(.none) = self.answer(key) { continue }
                if self.waiters[key] != nil {
                    self.waiters[key]?.books.insert(bookID)
                    return
                }
                break
            }
            self.requestState(bookID)
        }
    }

    // MARK: - Books (on `queue`)

    private func wanted(_ id: String) -> Bool {
        !closed && (bookSubscribers[id] != nil || pinned.contains(id))
    }

    private func requestState(_ id: String) {
        pendingStates.insert(id)
        guard !flushScheduled else { return }
        flushScheduled = true
        queue.asyncAfter(deadline: .now() + timing.batchDelay) { self.flushStates() }
    }

    private func flushStates() {
        flushScheduled = false
        let ids = Array(pendingStates.filter(wanted))
        pendingStates = []
        let ffi = self.ffi
        for start in stride(from: 0, to: ids.count, by: 200) {
            let chunk = Array(ids[start..<min(start + 200, ids.count)])
            library.async {
                guard let states = try? ffi.coverStates(chunk) else { return }
                self.queue.async {
                    for (id, state) in states { self.handle(id, state) }
                }
            }
        }
    }

    private func handle(_ id: String, _ state: CoverState) {
        guard wanted(id) else { return }
        switch state {
        case .cached(let source, let hash, let fileName):
            guard Self.isCacheFileName(fileName) else { return request(source, book: id) }
            pinned.remove(id)
            hashesLock.withLock { hashes[id] = hash }
            let tokens = bookSubscribers[id] ?? []
            decode(hash: hash, fileName: fileName, for: tokens) { [weak self] damaged in
                self?.queue.async {
                    guard let self, self.wanted(id) else { return }
                    if damaged {
                        // Try again later, not right away (the same bad image would come back).
                        let retry = Date().addingTimeInterval(self.timing.failureRetry)
                        self.record(id, source, .failed(retryAt: retry))
                    } else {
                        // Purged from the cache: fetch it again.
                        self.known[source] = nil
                        self.request(source, book: id)
                    }
                }
            }
        case .fetch(let key):
            request(key, book: id)
        case .wait(let retryAt):
            scheduleWake(at: retryAt) { self.requestState(id) }
        case .none, .unavailable:
            pinned.remove(id)
            hashesLock.withLock { hashes[id] = nil }
            for token in bookSubscribers[id] ?? [] { deliver(token, nil) }
        }
    }

    /// Record a result for a book, then look at its state again (cached, next key, or wait).
    private func record(_ id: String, _ key: String, _ result: CoverDownload) {
        let ffi = self.ffi
        library.async {
            _ = try? ffi.recordCover(bookID: id, key: key, result: result)
            self.queue.async {
                guard self.wanted(id) else { return }
                if case .throttled(let until) = result {
                    self.scheduleWake(at: until) { self.requestState(id) }
                } else {
                    self.requestState(id)
                }
            }
        }
    }

    // MARK: - Previews (on `queue`)

    /// Show the first of the preview's keys with a cover; move on only when Open Library has none.
    private func resolvePreview(_ token: UUID) {
        guard let subscriber = subscribers[token], case .preview(let keys) = subscriber.target
        else { return }
        for key in keys {
            switch answer(key) {
            case .some(.saved(let hash, let fileName)):
                decode(hash: hash, fileName: fileName, for: [token]) { [weak self] damaged in
                    self?.queue.async {
                        self?.known[key] = nil
                        if damaged {
                            self?.deliver(token, nil)
                        } else {
                            self?.request(key, preview: token)
                        }
                    }
                }
                return
            case .some(.none):
                continue
            default:
                request(key, preview: token)
                return
            }
        }
        deliver(token, nil)
    }

    // MARK: - Downloads (on `queue`)

    /// A definitive answer for `key` this session: a saved cover, or a recent "no cover".
    private func answer(_ key: String) -> CoverDownload? {
        guard let answer = known[key] else { return nil }
        if case .none = answer,
            Date().timeIntervalSince(knownAt[key] ?? .distantPast) > timing.missReuse
        {
            known[key] = nil
            return nil
        }
        return answer
    }

    private func request(_ key: String, book id: String) {
        // Already answered this session (for example the preview this book was added from):
        // record that instead of downloading again.
        if let answer = answer(key) {
            return record(id, key, answer)
        }
        waiters[key, default: Waiters()].books.insert(id)
        enqueue(key)
    }

    private func request(_ key: String, preview token: UUID) {
        waiters[key, default: Waiters()].previews.insert(token)
        enqueue(key)
    }

    private func enqueue(_ key: String) {
        guard key != inFlight else { return }
        queued.removeAll { $0 == key }
        queued.append(key)
        pump()
    }

    private func stillWanted(_ w: Waiters) -> Waiters {
        Waiters(
            books: w.books.filter(wanted),
            previews: w.previews.filter { subscribers[$0]?.flag.isActive == true })
    }

    private func pump() {
        guard inFlight == nil, !closed else { return }
        if let until = offlineUntil, until > Date() {
            queue.asyncAfter(deadline: .now() + until.timeIntervalSinceNow + 0.01) {
                guard !self.closed else { return }
                if let until = self.offlineUntil, until <= Date() { self.offlineUntil = nil }
                self.pump()
            }
            return
        }
        // Newest first; drop keys nobody wants any more.
        while let key = queued.popLast() {
            let w = stillWanted(waiters[key] ?? Waiters())
            guard !w.books.isEmpty || !w.previews.isEmpty else {
                waiters[key] = nil
                continue
            }
            waiters[key] = w
            inFlight = key
            let (ffi, directory, operation) = (self.ffi, self.directory, self.operation)
            network.async {
                let result = Result {
                    try ffi.downloadCover(key: key, into: directory, operation: operation)
                }
                self.queue.async { self.finish(key, result) }
            }
            return
        }
    }

    private func finish(_ key: String, _ result: Result<CoverDownload, Error>) {
        inFlight = nil
        let w = waiters.removeValue(forKey: key) ?? Waiters()
        defer { pump() }
        guard !closed else { return }
        switch result {
        case .success(let download):
            switch download {
            case .saved, .none:
                // Kept so a book that asks for this key afterwards (its state read before this
                // was recorded) reuses it instead of downloading again.
                known[key] = download
                knownAt[key] = Date()
                for token in w.previews { resolvePreview(token) }
            case .throttled(let until):
                for token in w.previews {
                    scheduleWake(at: until) { self.resolvePreview(token) }
                }
            case .failed:
                for token in w.previews { deliver(token, nil) }
            }
            for id in w.books { record(id, key, download) }
        case .failure(TokuError.network), .failure(TokuError.timeout):
            // Offline: nothing learned. Keep everyone waiting, pause, and retry later.
            offlineUntil = Date().addingTimeInterval(timing.offlinePause)
            waiters[key, default: Waiters()].books.formUnion(w.books)
            waiters[key, default: Waiters()].previews.formUnion(w.previews)
            queued.insert(key, at: 0)
        case .failure(TokuError.cancelled), .failure(TokuError.closed):
            break
        case .failure:
            let retry = CoverDownload.failed(retryAt: Date().addingTimeInterval(timing.failureRetry))
            for id in w.books { record(id, key, retry) }
            for token in w.previews { deliver(token, nil) }
        }
    }

    private func scheduleWake(at date: Date, _ work: @escaping () -> Void) {
        queue.asyncAfter(deadline: .now() + max(0, date.timeIntervalSinceNow) + 0.05) {
            if !self.closed { work() }
        }
    }

    // MARK: - Images

    private func deliver(_ token: UUID, _ image: CGImage?) {
        guard let subscriber = subscribers[token] else { return }
        let (flag, deliver) = (subscriber.flag, subscriber.deliver)
        DispatchQueue.main.async {
            if flag.isActive { deliver(image) }
        }
    }

    /// Decode `fileName` for each subscriber's size (cached by content), then deliver.
    /// `onUnusable(damaged)` runs when the file is missing (false) or isn't an image (true; it
    /// is deleted).
    private func decode(
        hash: String, fileName: String, for tokens: Set<UUID>,
        onUnusable: @escaping (_ damaged: Bool) -> Void
    ) {
        var bySize: [Int: [UUID]] = [:]
        for token in tokens {
            guard let subscriber = subscribers[token] else { continue }
            bySize[subscriber.maxPixel, default: []].append(token)
        }
        guard !bySize.isEmpty else { return }
        let url = directory.appendingPathComponent(fileName)
        decoder.addOperation {
            for (size, tokens) in bySize {
                let key = Self.cacheKey(hash, size)
                var image = self.images.object(forKey: key)
                if image == nil {
                    guard FileManager.default.fileExists(atPath: url.path) else {
                        return onUnusable(false)
                    }
                    image = Self.thumbnail(url, maxPixel: size)
                    if let image {
                        self.images.setObject(image, forKey: key, cost: image.bytesPerRow * image.height)
                    }
                }
                guard let image else {
                    try? FileManager.default.removeItem(at: url)
                    return onUnusable(true)
                }
                self.queue.async { for token in tokens { self.deliver(token, image) } }
            }
        }
    }

    private static func cacheKey(_ hash: String, _ maxPixel: Int) -> NSString {
        "\(hash)@\(maxPixel)" as NSString
    }

    /// `<64 lowercase hex>.jpg|png`, as the core writes them.
    static func isCacheFileName(_ name: String) -> Bool {
        let parts = name.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 2, ["jpg", "png"].contains(parts[1]) else { return false }
        return parts[0].count == 64 && parts[0].allSatisfy { $0.isHexDigit && !$0.isUppercase }
    }

    /// A downsampled image (never the full-size bitmap), or nil if the file isn't an image.
    static func thumbnail(_ url: URL, maxPixel: Int) -> CGImage? {
        guard
            let source = CGImageSourceCreateWithURL(
                url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary)
        else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixel,
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
    }
}
