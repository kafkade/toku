import Foundation
import XCTest
@testable import TokuKit

/// Editing a book's metadata, tags, and shelves (R-09) through the FFI wrappers, on the shared
/// demo fixture.
final class EditBookTests: XCTestCase {
    private var dir: URL!
    private var ffi: TokuFFI!
    private var dune: String!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-edit-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let path = dir.appendingPathComponent("library.db").path
        try TokuFFI.createDemoLibrary(atPath: path)
        ffi = try TokuFFI(existingPath: path)
        dune = try XCTUnwrap(
            try ffi.queryBooks(BookQuery(text: "Dune")).books.first { $0.title == "Dune" }?.id)
    }

    override func tearDownWithError() throws {
        ffi.close()
        try? FileManager.default.removeItem(at: dir)
    }

    func testAnEditChangesOnlyWhatItNames() throws {
        let edit = BookEdit(
            title: "Dune (Deluxe)",
            subtitle: .set("Book One"),
            authors: [
                Contributor(name: "Frank Herbert"),
                Contributor(name: "John Schoenherr", role: "illustrator"),
            ],
            pageCount: .set(900),
            language: .set("en"))
        let changed = try ffi.updateBook(id: dune, edit)
        XCTAssertEqual(
            Set(changed), ["title", "subtitle", "page_count", "language", "authors"])

        let detail = try ffi.getBookDetail(id: dune)
        XCTAssertEqual(detail.book.title, "Dune (Deluxe)")
        XCTAssertEqual(detail.book.subtitle, "Book One")
        XCTAssertEqual(
            detail.contributors,
            [
                Contributor(name: "Frank Herbert"),
                Contributor(name: "John Schoenherr", role: "illustrator"),
            ])
        XCTAssertEqual(try ffi.updateBook(id: dune, edit), [], "the same edit changes nothing")
    }

    func testTagsAndShelvesAreSet() throws {
        XCTAssertTrue(try ffi.setBookTags(id: dune, names: ["classic", "desert"]))
        XCTAssertEqual(
            Set(try ffi.getBookDetail(id: dune).tags.filter { $0.tagType == "general" }.map(\.name)),
            ["classic", "desert"])

        let shelf = try ffi.createShelf(name: " To Re-read ")
        XCTAssertEqual(shelf.name, "To Re-read")
        XCTAssertFalse(shelf.isSmart)
        XCTAssertTrue(try ffi.setBookShelves(id: dune, names: ["to re-read"]))
        XCTAssertEqual(try ffi.getBookDetail(id: dune).shelves, ["To Re-read"])
        XCTAssertFalse(try ffi.setBookShelves(id: dune, names: ["To Re-read"]))
    }

    func testBadInputIsExplained() throws {
        XCTAssertThrowsError(try ffi.updateBook(id: dune, BookEdit(title: " "))) { error in
            guard case TokuError.invalid(let message) = error else {
                return XCTFail("\(error)")
            }
            XCTAssertEqual(message, "A book needs a title.")
        }
        XCTAssertThrowsError(try ffi.setBookShelves(id: dune, names: ["Long reads"])) {
            guard case TokuError.invalid = $0 else { return XCTFail("\($0)") }
        }
        XCTAssertThrowsError(try ffi.createShelf(name: "favorites")) {
            guard case TokuError.invalid = $0 else { return XCTFail("\($0)") }
        }
        XCTAssertThrowsError(
            try ffi.updateBook(id: UUID().uuidString.lowercased(), BookEdit(title: "X"))
        ) {
            guard case TokuError.notFound = $0 else { return XCTFail("\($0)") }
        }
    }

    func testAnEditEncodesOnlyItsFieldsAndNullToClear() throws {
        let json = try JSONSerialization.jsonObject(
            with: JSONEncoder().encode(
                BookEdit(pageCount: .set(10), pubDate: .clear, description: nil)))
        let object = try XCTUnwrap(json as? [String: Any])
        XCTAssertEqual(Set(object.keys), ["page_count", "pub_date"])
        XCTAssertEqual(object["page_count"] as? Int, 10)
        XCTAssertTrue(object["pub_date"] is NSNull)
    }
}
