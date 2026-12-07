import Foundation
import SQLite3
import XCTest
@testable import TokuKit

/// The edit screen's model (R-09): what a save sends, reordering, tags and shelves, conflicts
/// with another device's changes, delete, and edits surviving a Goodreads re-import.
@MainActor
final class BookEditorTests: XCTestCase {
    private var dir: URL!
    private var ffi: TokuFFI!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-editor-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let path = dir.appendingPathComponent("library.db").path
        try TokuFFI.createDemoLibrary(atPath: path)
        ffi = try TokuFFI(existingPath: path)
    }

    override func tearDown() async throws {
        ffi.close()
        try? FileManager.default.removeItem(at: dir)
    }

    private func bookID(_ title: String) throws -> String {
        try XCTUnwrap(
            try ffi.queryBooks(BookQuery(text: title)).books.first { $0.title == title }?.id)
    }

    private func editor(_ title: String) async throws -> BookEditor {
        let editor = BookEditor(detail: try ffi.getBookDetail(id: try bookID(title)), ffi: ffi)
        await editor.loadChoices()
        return editor
    }

    func testAnUntouchedEditorSendsNothingAndAnEditSendsOnlyItsFields() async throws {
        let editor = try await editor("Dune")
        XCTAssertFalse(editor.hasChanges)
        XCTAssertTrue(editor.request.isEmpty)

        let originalTitle = editor.draft.title
        editor.draft.title = "  Dune (Deluxe)  "
        editor.draft.pages = ""
        let request = editor.request
        XCTAssertEqual(request.edit.title, "Dune (Deluxe)")
        XCTAssertEqual(request.expected.title, originalTitle)
        XCTAssertEqual(request.edit.pageCount, .clear)
        XCTAssertNotNil(request.expected.pageCount)
        XCTAssertNil(request.edit.language, "untouched fields aren't sent")
        XCTAssertNil(request.edit.authors)
        XCTAssertTrue(editor.canSave)

        let didSave = await editor.save()
        XCTAssertTrue(didSave)
        let saved = try ffi.getBookDetail(id: editor.bookID)
        XCTAssertEqual(saved.book.title, "Dune (Deluxe)")
        XCTAssertNil(saved.book.pageCount)
    }

    func testValidationExplainsWhatToFix() async throws {
        let editor = try await editor("Dune")
        editor.draft.title = " "
        XCTAssertEqual(editor.problem, "A book needs a title.")
        editor.draft.title = "Dune"
        editor.draft.pages = "0"
        XCTAssertNotNil(editor.problem)
        editor.draft.pages = ""
        editor.draft.format = .audiobook
        editor.draft.hours = "1"
        editor.draft.minutes = "0"
        XCTAssertNil(editor.problem, "1 h 0 min is a length")
        XCTAssertEqual(editor.request.edit.durationMinutes, .set(60))
        editor.draft.minutes = "x"
        XCTAssertNotNil(editor.problem)
        XCTAssertFalse(editor.canSave)
    }

    func testContributorsMoveWithinTheirRoleGroup() async throws {
        let editor = try await editor("Dune")
        editor.draft.contributors = [
            .init(name: "A"), .init(name: "B"), .init(name: "Ed", role: "editor"),
        ]
        let (a, b, ed) = (editor.draft.contributors[0].id, editor.draft.contributors[1].id,
                          editor.draft.contributors[2].id)
        XCTAssertTrue(editor.canMove(b, up: true))
        XCTAssertFalse(editor.canMove(ed, up: true), "authors stay first")
        editor.moveContributors(from: [2], to: 0)
        XCTAssertEqual(editor.draft.contributors.map(\.id), [a, b, ed], "ignored across groups")
        editor.move(b, up: true)
        XCTAssertEqual(editor.draft.contributors.map(\.name), ["B", "A", "Ed"])
        editor.setRole("author", for: ed)
        editor.setRole("translator", for: b)
        XCTAssertEqual(editor.draft.contributors.map(\.name), ["A", "Ed", "B"])

        let didSave = await editor.save()
        XCTAssertTrue(didSave)
        let saved = try ffi.getBookDetail(id: editor.bookID).contributors
        XCTAssertEqual(saved.map(\.name), ["A", "Ed", "B"])
        XCTAssertEqual(saved.map(\.role), ["author", "author", "translator"])
    }

    func testTagsAndShelvesAreChosenAndCreated() async throws {
        let editor = try await editor("Dune")
        XCTAssertTrue(editor.addTag(" desert "))
        XCTAssertFalse(editor.addTag("DESERT"), "already there")
        XCTAssertTrue(editor.suggestions(for: "des").isEmpty, "the book has it")
        XCTAssertNotNil(editor.addShelf(named: "long reads"), "a smart shelf can't be chosen")
        XCTAssertNil(editor.addShelf(named: "To Re-read"))
        editor.toggleShelf("Favorites")
        let request = editor.request
        XCTAssertEqual(request.addTags, ["desert"])
        XCTAssertEqual(request.newShelves, ["To Re-read"])
        XCTAssertEqual(request.removeShelves, ["Favorites"])
        let didSave = await editor.save()
        XCTAssertTrue(didSave)

        let detail = try ffi.getBookDetail(id: editor.bookID)
        XCTAssertTrue(detail.tags.contains { $0.name == "desert" })
        XCTAssertEqual(detail.shelves.filter { $0 != "Long reads" }, ["To Re-read"])
    }

    func testAnotherDevicesChangeIsKeptAndOverlapsWaitForAChoice() async throws {
        let editor = try await editor("Dune")
        let id = editor.bookID
        editor.draft.title = "Mine"
        _ = editor.addTag("mine")
        // Meanwhile another device changed the title, the subtitle, and added a tag.
        try ffi.updateBook(id: id, BookEdit(title: "Theirs", subtitle: .set("Their subtitle")))
        try ffi.setBookTags(
            id: id,
            names: try ffi.getBookDetail(id: id).tags.filter { $0.tagType == "general" }
                .map(\.name) + ["theirs"])

        let didFail = await editor.save()
        XCTAssertFalse(didFail)
        XCTAssertEqual(editor.theirValue(.title), "Theirs")
        XCTAssertEqual(editor.draft.subtitle, "Their subtitle", "untouched field takes theirs")
        XCTAssertTrue(editor.draft.tags.contains("theirs") && editor.draft.tags.contains("mine"))
        XCTAssertFalse(editor.canSave)
        XCTAssertEqual(try ffi.getBookDetail(id: id).book.title, "Theirs", "nothing written")

        editor.keepMine(.title)
        XCTAssertTrue(editor.canSave)
        let didSave = await editor.save()
        XCTAssertTrue(didSave)
        let saved = try ffi.getBookDetail(id: id)
        XCTAssertEqual(saved.book.title, "Mine")
        XCTAssertEqual(saved.book.subtitle, "Their subtitle")
        XCTAssertTrue(saved.tags.contains { $0.name == "theirs" })
        XCTAssertTrue(saved.tags.contains { $0.name == "mine" })
    }

    func testAShelfDeletedMeanwhileIsNotRecreated() async throws {
        let shelf = try ffi.createShelf(name: "Soon Gone")
        let editor = try await editor("Dune")
        editor.toggleShelf(shelf.name)
        try deleteShelf("Soon Gone")
        let didFail = await editor.save()
        XCTAssertFalse(didFail)
        XCTAssertFalse(editor.draft.shelves.contains("Soon Gone"))
        XCTAssertTrue(editor.message?.contains("no longer exists") ?? false)
        XCTAssertFalse(try ffi.listShelves().contains { $0.name == "Soon Gone" })
    }

    func testDeletingRemovesTheBookAndAGoneBookCounts() async throws {
        let editor = try await editor("Dune")
        try await editor.delete()
        XCTAssertTrue(editor.isGone)
        XCTAssertThrowsError(try ffi.getBookDetail(id: editor.bookID))
        let again = BookEditor(detail: try ffi.getBookDetail(id: try bookID("Neuromancer")), ffi: ffi)
        try ffi.deleteBook(id: again.bookID)
        try await again.delete()
        XCTAssertTrue(again.isGone)
    }

    func testEditsSurviveAGoodreadsReimport() async throws {
        let csv = dir.appendingPathComponent("goodreads_library_export.csv")
        try """
        Book Id,Title,Author,Author l-f,Additional Authors,ISBN,ISBN13,My Rating,Average Rating,Publisher,Binding,Number of Pages,Year Published,Original Publication Year,Date Read,Date Added,Bookshelves,Bookshelves with positions,Exclusive Shelf,My Review,Spoiler,Private Notes,Read Count,Owned Copies
        77,The Left Hand of Darkness,Ursula K. Le Guin,"Le Guin, Ursula K.",,,,4,4.1,Ace,Paperback,304,1969,1969,,2023/02/01,"classics, sf",,to-read,,,,0,0
        """.write(to: csv, atomically: true, encoding: .utf8)
        XCTAssertEqual(try ffi.importGoodreads(csvPath: csv.path).imported, 1)
        let id = try bookID("The Left Hand of Darkness")
        let editor = BookEditor(detail: try ffi.getBookDetail(id: id), ffi: ffi)
        await editor.loadChoices()
        editor.draft.title = "Left Hand of Darkness (Ace)"
        editor.draft.pages = ""
        editor.removeTag("classics")
        _ = editor.addShelf(named: "Favorites")
        let didSave = await editor.save()
        XCTAssertTrue(didSave)

        let again = try ffi.importGoodreads(csvPath: csv.path)
        XCTAssertEqual(again.imported, 0)
        let books = try ffi.queryBooks(BookQuery(text: "Darkness")).books
        XCTAssertEqual(books.map(\.id), [id], "the same book, no duplicate")
        let detail = try ffi.getBookDetail(id: id)
        XCTAssertEqual(detail.book.title, "Left Hand of Darkness (Ace)")
        XCTAssertNil(detail.book.pageCount, "a cleared field stays cleared")
        XCTAssertFalse(detail.tags.contains { $0.name == "classics" })
        XCTAssertTrue(detail.shelves.contains("Favorites"))
    }

    /// Another device's shelf delete, as a sync pull would apply it: a second connection to the
    /// library file (the app itself has no shelf delete).
    func testAStoredRoleInAnotherCaseIsNotAChange() async throws {
        let id = try bookID("Dune")
        try execute("UPDATE book_authors SET role = 'Author' WHERE book_id = '\(id)'")
        let editor = try await editor("Dune")
        XCTAssertFalse(editor.hasChanges, "opening the editor changes nothing")
        editor.draft.title = "Dune!"
        XCTAssertNil(editor.request.edit.authors, "a title edit doesn't resend the authors")
        let didSave = await editor.save()
        XCTAssertTrue(didSave)
    }

    func testATypedShelfNameMatchingTwoShelvesIsRefused() async throws {
        _ = try ffi.createShelf(name: "Later")
        try execute(
            "INSERT INTO shelves (id, name, is_smart, smart_filter, created_at) "
                + "VALUES ('01890000-0000-7000-8000-0000000000aa', 'LATER', 0, NULL, '2026-01-01T00:00:00Z')")
        let editor = try await editor("Dune")
        XCTAssertNotNil(editor.addShelf(named: "later"), "ambiguous")
        XCTAssertNil(editor.addShelf(named: "LATER"), "exact")
        XCTAssertTrue(editor.request.joinShelves.contains("LATER"))
        XCTAssertNotNil(editor.addShelf(named: "LONG READS"), "a smart shelf, by letter case")
    }

    func testShelvesDifferingOnlyInUnicodeFormAreDistinct() async throws {
        let composed = "Caf\u{E9}"
        let decomposed = "Cafe\u{301}"
        _ = try ffi.createShelf(name: composed)
        try execute(
            "INSERT INTO shelves (id, name, is_smart, smart_filter, created_at) VALUES "
                + "('01890000-0000-7000-8000-0000000000bb', '\(decomposed)', 0, NULL, "
                + "'2026-01-01T00:00:00Z')")
        let editor = try await editor("Dune")
        XCTAssertEqual(editor.shelfChoices.filter { $0 == composed }.count, 2, "two rows")
        editor.toggleShelf(decomposed)
        XCTAssertTrue(editor.isOnShelf(decomposed))
        XCTAssertFalse(editor.isOnShelf(composed))
        XCTAssertEqual(editor.request.joinShelves.map(\.byteKey), [decomposed.byteKey])
        let didSave = await editor.save()
        XCTAssertTrue(didSave)
        let shelves = try ffi.getBookDetail(id: editor.bookID).shelves
        XCTAssertTrue(shelves.contains { $0.utf8.elementsEqual(decomposed.utf8) })
        XCTAssertFalse(shelves.contains { $0.utf8.elementsEqual(composed.utf8) })
    }

    func testContributorsDifferingOnlyInUnicodeFormBothSurvive() async throws {
        let editor = try await editor("Dune")
        editor.draft.contributors = [
            .init(name: "Jos\u{E9}"), .init(name: "Jose\u{301}"),
        ]
        var didSave = await editor.save()
        XCTAssertTrue(didSave)
        let reopened = try await self.editor("Dune")
        XCTAssertEqual(reopened.draft.contributors.count, 2)
        reopened.addContributor()
        reopened.draft.contributors[2].name = "Third"
        didSave = await reopened.save()
        XCTAssertTrue(didSave)
        XCTAssertEqual(try ffi.getBookDetail(id: reopened.bookID).contributors.count, 3)
    }

    private func deleteShelf(_ name: String) throws {
        try execute("DELETE FROM shelves WHERE name = '\(name)'")
    }

    /// A write as another device's sync would make it, through a second connection to the
    /// library file.
    private func execute(_ sql: String) throws {
        var db: OpaquePointer?
        let path = dir.appendingPathComponent("library.db").path
        XCTAssertEqual(sqlite3_open(path, &db), SQLITE_OK)
        defer { sqlite3_close(db) }
        XCTAssertEqual(sqlite3_busy_timeout(db, 5000), SQLITE_OK)
        XCTAssertEqual(sqlite3_exec(db, sql, nil, nil, nil), SQLITE_OK, sql)
    }

}
