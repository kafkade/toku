import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers
import XCTest
@testable import TokuKit

/// Counts downloads and answers them from a script.
private final class FakeCovers: @unchecked Sendable {
    private let lock = NSLock()
    private var _count = 0
    var answer: @Sendable (_ key: String, _ call: Int, _ dir: URL) throws -> CoverDownload

    init(_ answer: @escaping @Sendable (_ key: String, _ call: Int, _ dir: URL) throws -> CoverDownload) {
        self.answer = answer
    }

    var count: Int { lock.withLock { _count } }

    func download(_ key: String, _ dir: URL) throws -> CoverDownload {
        let call = lock.withLock { () -> Int in
            _count += 1
            return _count
        }
        return try answer(key, call, dir)
    }
}

/// A small PNG.
func pngData(_ size: Int = 40) -> Data {
    let context = CGContext(
        data: nil, width: size, height: size * 3 / 2, bitsPerComponent: 8, bytesPerRow: 0,
        space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.setFillColor(CGColor(red: 0.2, green: 0.4, blue: 0.8, alpha: 1))
    context.fill(CGRect(x: 0, y: 0, width: size, height: size * 3 / 2))
    let data = NSMutableData()
    let dest = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(dest, context.makeImage()!, nil)
    CGImageDestinationFinalize(dest)
    return data as Data
}

@MainActor
final class CoverStoreTests: XCTestCase {
    private var dir: URL!
    private var covers: URL { dir.appendingPathComponent("covers") }

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-covers-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: dir)
    }

    private func open(_ fake: FakeCovers) throws -> TokuFFI {
        var source = MetadataSource.failing
        source.downloadCover = { key, directory, _ in try fake.download(key, directory) }
        return try TokuFFI(path: dir.appendingPathComponent("toku.db").path, metadataSource: source)
    }

    private func store(_ ffi: TokuFFI, offlinePause: TimeInterval = 60) -> CoverStore {
        var timing = CoverStore.Timing()
        timing.batchDelay = 0.01
        timing.offlinePause = offlinePause
        return CoverStore(ffi: ffi, directory: covers, timing: timing, watchNetwork: false)
    }

    private func addDune(_ ffi: TokuFFI, coverID: Int? = nil) throws -> String {
        var book = NewBook(title: "Dune", isbns: ["9780441172719"])
        book.coverID = coverID
        return try ffi.addBook(book).bookID
    }

    /// Subscribe and wait until `until` holds for the images delivered so far.
    private func images(
        _ store: CoverStore, _ bookID: String, timeout: TimeInterval = 5,
        until: @escaping ([CGImage?]) -> Bool
    ) async throws -> (CoverSubscription, [CGImage?]) {
        var received: [CGImage?] = []
        let subscription = store.subscribe(bookID: bookID, maxPixel: 120) { received.append($0) }
        let deadline = Date().addingTimeInterval(timeout)
        while !until(received) && Date() < deadline {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        return (subscription, received)
    }

    private static let saveImage: @Sendable (String, Int, URL) throws -> CoverDownload = { _, _, dir in
        try CoverDownload.save(pngData(), in: dir)
    }

    func testAViewedCoverIsFetchedOnceThenServedFromTheCache() async throws {
        let fake = FakeCovers(Self.saveImage)
        let ffi = try open(fake)
        let id = try addDune(ffi)
        let (sub, got) = try await images(store(ffi), id) { $0.contains { $0 != nil } }
        XCTAssertNotNil(got.compactMap { $0 }.first)
        let image = try XCTUnwrap(got.compactMap { $0 }.first)
        XCTAssertLessThanOrEqual(max(image.width, image.height), 120, "downsampled")
        XCTAssertEqual(fake.count, 1)
        sub.cancel()

        // A new session (empty memory cache) reads the file; no new download.
        let (_, again) = try await images(store(ffi), id) { $0.contains { $0 != nil } }
        XCTAssertNotNil(again.compactMap { $0 }.first)
        XCTAssertEqual(fake.count, 1)
        guard case .cached = try ffi.coverStates([id])[id] else { return XCTFail("not cached") }
    }

    func testNoCoverKeepsThePlaceholderAndStopsAsking() async throws {
        let fake = FakeCovers { _, _, _ in .none }
        let ffi = try open(fake)
        let id = try addDune(ffi)
        let (_, got) = try await images(store(ffi), id) { !$0.isEmpty }
        XCTAssertEqual(got.count, 1)
        XCTAssertNil(got[0] ?? nil)
        XCTAssertEqual(try ffi.coverStates([id])[id], CoverState.none)
        _ = try await images(store(ffi), id) { !$0.isEmpty }
        XCTAssertEqual(fake.count, 1, "no cover is remembered")
    }

    func testAViewThatLeavesBeforeTheDownloadStartsCostsNothing() async throws {
        let fake = FakeCovers(Self.saveImage)
        let ffi = try open(fake)
        let id = try addDune(ffi)
        let covers = store(ffi)
        covers.subscribe(bookID: id, maxPixel: 120) { _ in }.cancel()
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertEqual(fake.count, 0)
    }

    func testOfflineRecoversWithoutResubscribing() async throws {
        let fake = FakeCovers { key, call, dir in
            if call == 1 { throw TokuError.network("offline") }
            return try Self.saveImage(key, call, dir)
        }
        let ffi = try open(fake)
        let id = try addDune(ffi)
        let (_, got) = try await images(store(ffi, offlinePause: 0.2), id) { $0.contains { $0 != nil } }
        XCTAssertNotNil(got.compactMap { $0 }.first)
        XCTAssertEqual(fake.count, 2)
    }

    func testThrottlingWaitsThenRetriesTheSameKey() async throws {
        let keys = KeyLog()
        let fake = FakeCovers { key, call, dir in
            keys.append(key)
            if call == 1 { return .throttled(until: Date().addingTimeInterval(0.3)) }
            return try Self.saveImage(key, call, dir)
        }
        let ffi = try open(fake)
        let id = try addDune(ffi)
        let (_, got) = try await images(store(ffi), id) { $0.contains { $0 != nil } }
        XCTAssertNotNil(got.compactMap { $0 }.first)
        XCTAssertEqual(keys.all, ["isbn:9780441172719", "isbn:9780441172719"])
    }

    /// Subscribe to a preview and wait until `until` holds.
    private func previewImages(
        _ store: CoverStore, _ keys: [String], timeout: TimeInterval = 5,
        until: @escaping ([CGImage?]) -> Bool
    ) async throws -> (CoverSubscription, [CGImage?]) {
        var received: [CGImage?] = []
        let subscription = store.subscribePreview(keys: keys, maxPixel: 200) { received.append($0) }
        let deadline = Date().addingTimeInterval(timeout)
        while !until(received) && Date() < deadline {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        return (subscription, received)
    }

    func testAPreviewAndTheAddAfterItDownloadOnce() async throws {
        let fake = FakeCovers(Self.saveImage)
        let ffi = try open(fake)
        let covers = store(ffi)
        let (_, preview) = try await previewImages(covers, ["id:42"]) { $0.contains { $0 != nil } }
        XCTAssertNotNil(preview.compactMap { $0 }.first)

        var book = NewBook(title: "Dune", isbns: ["9780441172719"])
        book.coverID = 42
        let id = try ffi.addBook(book).bookID
        covers.added(bookID: id, book: book)
        let (_, got) = try await images(covers, id) { $0.contains { $0 != nil } }
        XCTAssertNotNil(got.compactMap { $0 }.first)
        XCTAssertEqual(fake.count, 1)
    }

    /// The add happens while the preview's download is still running, and the book's screen
    /// subscribes before it finishes: still one download.
    func testAnAddDuringThePreviewDownloadSharesIt() async throws {
        let release = DispatchSemaphore(value: 0)
        let started = expectation(description: "started")
        let fake = FakeCovers { key, call, dir in
            if call == 1 { started.fulfill() }
            _ = release.wait(timeout: .now() + 10)
            return try Self.saveImage(key, call, dir)
        }
        let ffi = try open(fake)
        let covers = store(ffi)
        let preview = covers.subscribePreview(keys: ["id:42"], maxPixel: 200) { _ in }
        await fulfillment(of: [started], timeout: 5)

        var book = NewBook(title: "Dune", isbns: ["9780441172719"])
        book.coverID = 42
        let id = try ffi.addBook(book).bookID
        covers.added(bookID: id, book: book)
        var received: [CGImage?] = []
        let detail = covers.subscribe(bookID: id, maxPixel: 120) { received.append($0) }
        try await Task.sleep(nanoseconds: 200_000_000)
        release.signal()
        let deadline = Date().addingTimeInterval(5)
        while !received.contains(where: { $0 != nil }) && Date() < deadline {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTAssertNotNil(received.compactMap { $0 }.first)
        XCTAssertEqual(fake.count, 1)
        preview.cancel()
        detail.cancel()
    }

    func testAPreviewMovesOnOnlyWhenThereIsNoCover() async throws {
        let keys = KeyLog()
        let fake = FakeCovers { key, call, dir in
            keys.append(key)
            switch key {
            case "id:1": return .none
            case "olid:OL1M" where call == 2: return .throttled(until: Date().addingTimeInterval(0.3))
            default: return try Self.saveImage(key, call, dir)
            }
        }
        let ffi = try open(fake)
        let (_, got) = try await previewImages(store(ffi), ["id:1", "olid:OL1M", "isbn:9780441172719"]) {
            $0.contains { $0 != nil }
        }
        XCTAssertNotNil(got.compactMap { $0 }.first)
        // No cover by ID → the edition; throttled → the edition again, without reopening.
        XCTAssertEqual(keys.all, ["id:1", "olid:OL1M", "olid:OL1M"])
    }

    func testAnImageForACancelledViewIsDropped() async throws {
        let release = DispatchSemaphore(value: 0)
        let started = expectation(description: "started")
        let fake = FakeCovers { key, call, dir in
            started.fulfill()
            _ = release.wait(timeout: .now() + 10)
            return try Self.saveImage(key, call, dir)
        }
        let ffi = try open(fake)
        let id = try addDune(ffi)
        let covers = store(ffi)
        var received = 0
        let subscription = covers.subscribe(bookID: id, maxPixel: 120) { _ in received += 1 }
        await fulfillment(of: [started], timeout: 5)
        subscription.cancel()
        release.signal()
        try await Task.sleep(nanoseconds: 500_000_000)
        XCTAssertEqual(received, 0)
    }

    func testReleasingASubscriptionWithoutCancellingStopsIt() async throws {
        let release = DispatchSemaphore(value: 0)
        let started = expectation(description: "started")
        let fake = FakeCovers { key, call, dir in
            started.fulfill()
            _ = release.wait(timeout: .now() + 10)
            return try Self.saveImage(key, call, dir)
        }
        let ffi = try open(fake)
        let id = try addDune(ffi)
        let covers = store(ffi)
        var received = 0
        var subscription: CoverSubscription? = covers.subscribe(bookID: id, maxPixel: 120) { _ in
            received += 1
        }
        await fulfillment(of: [started], timeout: 5)
        XCTAssertNotNil(subscription)
        subscription = nil  // Released, never cancelled.
        release.signal()
        try await Task.sleep(nanoseconds: 500_000_000)
        XCTAssertEqual(received, 0)
    }

    /// A book whose state was read before a matching download was recorded reuses that download.
    func testAFinishedDownloadIsReusedByABookAskingForTheSameKey() async throws {
        let fake = FakeCovers(Self.saveImage)
        let ffi = try open(fake)
        let covers = store(ffi)
        _ = try await previewImages(covers, ["id:42"]) { $0.contains { $0 != nil } }
        // Added without telling the store (as if the screen's state read raced the add).
        var book = NewBook(title: "Dune", isbns: ["9780441172719"])
        book.coverID = 42
        let id = try ffi.addBook(book).bookID
        let (_, got) = try await images(covers, id) { $0.contains { $0 != nil } }
        XCTAssertNotNil(got.compactMap { $0 }.first)
        XCTAssertEqual(fake.count, 1)
    }

    /// A remembered "no cover" is only reused briefly; later the key is asked again.
    func testANoCoverAnswerIsNotReusedForLong() async throws {
        let fake = FakeCovers { _, _, _ in .none }
        let ffi = try open(fake)
        var timing = CoverStore.Timing()
        timing.batchDelay = 0.01
        timing.missReuse = 0.1
        let covers = CoverStore(ffi: ffi, directory: self.covers, timing: timing, watchNetwork: false)
        _ = try await previewImages(covers, ["id:7"]) { !$0.isEmpty }
        XCTAssertEqual(fake.count, 1)
        try await Task.sleep(nanoseconds: 300_000_000)
        var book = NewBook(title: "Dune")
        book.coverID = 7
        let id = try ffi.addBook(book).bookID
        _ = try await images(covers, id) { !$0.isEmpty }
        XCTAssertEqual(fake.count, 2, "asked Open Library again")
    }

    func testADamagedFileIsNotRefetchedRightAway() async throws {
        let fake = FakeCovers(Self.saveImage)
        let ffi = try open(fake)
        let id = try addDune(ffi)
        _ = try await images(store(ffi), id) { $0.contains { $0 != nil } }
        guard case .cached(_, _, let fileName) = try ffi.coverStates([id])[id] else {
            return XCTFail("not cached")
        }
        try Data("not an image".utf8).write(to: covers.appendingPathComponent(fileName))
        let (_, got) = try await images(store(ffi), id, timeout: 1) { _ in false }
        XCTAssertTrue(got.allSatisfy { $0 == nil })
        XCTAssertEqual(fake.count, 1, "no immediate refetch")
        guard case .wait = try ffi.coverStates([id])[id] else { return XCTFail("not waiting") }
    }

    func testClosingDropsTheDownloadInFlight() async throws {
        let release = DispatchSemaphore(value: 0)
        let started = expectation(description: "started")
        let fake = FakeCovers { key, call, dir in
            started.fulfill()
            _ = release.wait(timeout: .now() + 10)
            return try Self.saveImage(key, call, dir)
        }
        let ffi = try open(fake)
        let id = try addDune(ffi)
        let covers = store(ffi)
        let sub = covers.subscribe(bookID: id, maxPixel: 120) { _ in }
        await fulfillment(of: [started], timeout: 5)
        covers.close()
        release.signal()
        try await Task.sleep(nanoseconds: 300_000_000)
        guard case .fetch = try ffi.coverStates([id])[id] else { return XCTFail("recorded after close") }
        sub.cancel()
    }

    func testAPurgedFileIsFetchedAgain() async throws {
        let fake = FakeCovers(Self.saveImage)
        let ffi = try open(fake)
        let id = try addDune(ffi)
        _ = try await images(store(ffi), id) { $0.contains { $0 != nil } }
        try FileManager.default.removeItem(at: covers)
        let (_, got) = try await images(store(ffi), id) { $0.contains { $0 != nil } }
        XCTAssertNotNil(got.compactMap { $0 }.first)
        XCTAssertEqual(fake.count, 2)
    }

    func testKeysForANewBookFollowTheCoreOrder() {
        var book = NewBook(title: "X", isbns: ["0-441-17271-7", "9780441172719"])
        book.coverID = 9
        book.openlibraryEditionKey = "/books/OL1M"
        XCTAssertEqual(CoverStore.keys(for: book), ["id:9", "olid:OL1M", "isbn:9780441172719"])
        XCTAssertEqual(CoverStore.keys(for: NewBook(title: "Y")), [])
    }
}

private final class KeyLog: @unchecked Sendable {
    private let lock = NSLock()
    private var keys: [String] = []
    func append(_ key: String) { lock.withLock { keys.append(key) } }
    var all: [String] { lock.withLock { keys } }
}
