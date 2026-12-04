import Foundation
import XCTest
@testable import TokuKit

final class MetadataTests: XCTestCase {
    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-meta-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    private func openLibrary(source: MetadataSource = .failing) throws -> TokuFFI {
        let ffi = try TokuFFI(path: dir.appendingPathComponent("toku.db").path)
        ffi.metadataSource = source
        return ffi
    }

    /// A preview as `toku_meta_lookup_*` writes it.
    private static let previewJSON = """
        {"source":"open_library","edition_key":"/books/OL22597282M","work_key":"/works/OL893414W",
         "title":"Dune","subtitle":null,"authors":["Frank Herbert"],"authors_from_work":false,
         "page_count":535,"publishers":["Ace Books"],"publish_date":"1990","language":"eng",
         "isbns":["9780441172719","0441172660","0441172717"],"isbn_matched_by":"edition",
         "cover_id":8231856,"cover_url":"https://covers.openlibrary.org/b/id/8231856-M.jpg",
         "description":null,
         "new_book":{"title":"Dune","subtitle":null,"authors":["Frank Herbert"],
           "authors_from_work":false,"page_count":535,"duration_minutes":null,"format":null,
           "pub_date":"1990","language":"eng","description":null,
           "isbns":["9780441172719","0441172660","0441172717"],"status":null,
           "source":"open_library","user_edited":[],
           "openlibrary_edition_key":"/books/OL22597282M",
           "openlibrary_work_key":"/works/OL893414W"}}
        """

    private static func preview(isbns: [String]? = nil) throws -> MetadataPreview {
        var object = try JSONSerialization.jsonObject(with: Data(previewJSON.utf8)) as! [String: Any]
        if let isbns {
            object["isbns"] = isbns
            var newBook = object["new_book"] as! [String: Any]
            newBook["isbns"] = isbns
            object["new_book"] = newBook
        }
        return try JSONDecoder().decode(
            MetadataPreview.self, from: JSONSerialization.data(withJSONObject: object))
    }

    func testManualAddWorksOfflineAndDuplicatesReturnTheExistingBook() throws {
        let ffi = try openLibrary()
        let book = NewBook(
            title: "Dune", authors: ["Frank Herbert"], pageCount: 535,
            isbns: ["0-441-17271-7"], status: "reading")
        let added = try ffi.addBook(book)
        XCTAssertTrue(added.created)

        let detail = try ffi.getBookDetail(id: added.bookID)
        XCTAssertEqual(detail.isbns, ["0441172717", "9780441172719"])
        XCTAssertEqual(detail.book.authors, ["Frank Herbert"])
        XCTAssertEqual(detail.book.status, .reading)

        let again = try ffi.addBook(NewBook(title: "Dune again", isbns: ["9780441172719"]))
        XCTAssertEqual(again, AddBookResult(bookID: added.bookID, created: false))
    }

    func testInvalidInputIsExplained() throws {
        let ffi = try openLibrary()
        for book in [NewBook(title: " "), NewBook(title: "X", isbns: ["123"])] {
            XCTAssertThrowsError(try ffi.addBook(book)) { error in
                guard case TokuError.invalid(let message) = error else {
                    return XCTFail("expected .invalid, got \(error)")
                }
                XCTAssertFalse(message.isEmpty)
            }
        }
    }

    func testAnOwnedISBNIsFoundWithoutTheNetwork() async throws {
        let ffi = try openLibrary()
        let id = try ffi.addBook(NewBook(title: "Dune", isbns: ["9780441172719"])).bookID
        let result = try await ffi.lookupISBN("0441172717")
        XCTAssertEqual(result, .owned(bookID: id))
    }

    func testPreviewAddsTheEditionAndNotesTheLibrarysCopy() async throws {
        let preview = try Self.preview()
        var source = MetadataSource.failing
        source.lookupISBN = { _, _ in preview }
        source.lookupEdition = { _, _ in preview }
        let ffi = try openLibrary(source: source)

        guard case .preview(let shown, nil) = try await ffi.lookupISBN("9780441172719") else {
            return XCTFail("expected a preview of a book not in the library")
        }
        XCTAssertEqual(shown.coverURL?.lastPathComponent, "8231856-M.jpg")
        XCTAssertEqual(shown.newBook.source, .openLibrary)

        var edited = shown.newBook
        edited.pageCount = 600
        edited.userEdited = ["page_count"]
        let added = try ffi.addBook(edited)
        XCTAssertTrue(added.created)
        let detail = try ffi.getBookDetail(id: added.bookID)
        XCTAssertEqual(detail.book.pageCount, 600)
        XCTAssertEqual(detail.book.language, "eng")

        // Another edition record listing an owned ISBN points at the library's copy.
        let byKey = try await ffi.lookupEdition(key: "OL22597282M")
        XCTAssertEqual(byKey, .preview(preview, existingBookID: added.bookID))
    }

    func testSearchHitsNoteOwnedEditions() async throws {
        let json = """
            [{"edition_key":"/books/OL7255645M","work_key":"/works/OL257788W","title":"Cabal",
              "subtitle":null,"authors":["Clive Barker"],"language":"eng",
              "isbns":["9780002235730","0002235730"],"publishers":[],"publish_date":"1988",
              "first_publish_year":1988,"edition_count":20,"cover_id":null,"cover_url":null},
             {"edition_key":null,"work_key":"/works/OL1W","title":"Other","subtitle":null,
              "authors":[],"language":null,"isbns":[],"publishers":[],"publish_date":null,
              "first_publish_year":null,"edition_count":1,"cover_id":null,"cover_url":null}]
            """
        let hits = try JSONDecoder().decode([MetadataSearchHit].self, from: Data(json.utf8))
        var source = MetadataSource.failing
        source.search = { query, limit, language, _ in
            XCTAssertEqual(query, "cabal")
            XCTAssertEqual(limit, 10)
            XCTAssertEqual(language, "en")
            return hits
        }
        let ffi = try openLibrary(source: source)
        let id = try ffi.addBook(NewBook(title: "Cabal", isbns: ["0002235730"])).bookID

        let found = try await ffi.searchMetadata("cabal", language: "en")
        XCTAssertEqual(found.map(\.existingBookID), [id, nil])
        XCTAssertEqual(found[1].id, "/works/OL1W")
    }

    /// A stalled request holds neither the library nor the main actor, and a result arriving
    /// after the library is closed is discarded.
    func testAStalledLookupDoesNotHoldTheLibraryAndCloseDiscardsIt() async throws {
        let release = DispatchSemaphore(value: 0)
        let started = expectation(description: "lookup started")
        // No ISBNs: the result is still checked against the (closed) library.
        let preview = try Self.preview(isbns: [])
        var source = MetadataSource.failing
        source.lookupEdition = { _, _ in
            started.fulfill()
            _ = release.wait(timeout: .now() + 10)
            return preview
        }
        let ffi = try openLibrary(source: source)
        let lookup = Task { try await ffi.lookupEdition(key: "OL22597282M") }
        await fulfillment(of: [started], timeout: 5)

        _ = try ffi.addBook(NewBook(title: "Added while waiting"))
        XCTAssertEqual(try ffi.listBooks().count, 1)
        ffi.close()
        release.signal()

        do {
            _ = try await lookup.value
            XCTFail("expected .closed")
        } catch TokuError.closed {
        }
    }

    /// A task cancelled while its request is stalled gets `.cancelled`, even if the response
    /// then arrives successfully.
    func testCancellingTheTaskDiscardsALateResponse() async throws {
        let release = DispatchSemaphore(value: 0)
        let started = expectation(description: "lookup started")
        let preview = try Self.preview()
        var source = MetadataSource.failing
        source.lookupEdition = { _, _ in
            started.fulfill()
            _ = release.wait(timeout: .now() + 10)
            return preview
        }
        let ffi = try openLibrary(source: source)
        let lookup = Task { try await ffi.lookupEdition(key: "OL22597282M") }
        await fulfillment(of: [started], timeout: 5)
        lookup.cancel()
        release.signal()
        do {
            _ = try await lookup.value
            XCTFail("expected .cancelled")
        } catch TokuError.cancelled {
        }
    }

    func testISBNsOwnedByDifferentBooksAreNotTreatedAsOneCopy() async throws {
        let preview = try Self.preview(isbns: ["9780441172719", "9780002235730"])
        var source = MetadataSource.failing
        source.lookupEdition = { _, _ in preview }
        let ffi = try openLibrary(source: source)
        _ = try ffi.addBook(NewBook(title: "A", isbns: ["9780441172719"]))
        _ = try ffi.addBook(NewBook(title: "B", isbns: ["9780002235730"]))
        let result = try await ffi.lookupEdition(key: "OL22597282M")
        XCTAssertEqual(result, .preview(preview, existingBookID: nil))
        XCTAssertThrowsError(try ffi.addBook(preview.newBook)) { error in
            guard case TokuError.invalid = error else {
                return XCTFail("expected .invalid, got \(error)")
            }
        }
    }

    /// The live calls validate input and honor cancellation before any request is made.
    func testLiveCallsRejectBadInputAndHonorCancellation() async throws {
        let ffi = try openLibrary(source: .live)
        do {
            _ = try await ffi.lookupISBN("12345")
            XCTFail("expected .invalid")
        } catch TokuError.invalid {
        }

        let op = TokuOperation()
        op.cancel()
        do {
            _ = try await ffi.lookupEdition(key: "OL22597282M", operation: op)
            XCTFail("expected .cancelled")
        } catch TokuError.cancelled {
        }
    }
}

extension MetadataSource {
    /// Fails any network call a test didn't expect.
    static let failing = MetadataSource(
        lookupISBN: { _, _ in
            XCTFail("unexpected ISBN lookup")
            throw TokuError.network("unexpected")
        },
        lookupEdition: { _, _ in
            XCTFail("unexpected edition lookup")
            throw TokuError.network("unexpected")
        },
        search: { _, _, _, _ in
            XCTFail("unexpected search")
            throw TokuError.network("unexpected")
        }
    )
}
