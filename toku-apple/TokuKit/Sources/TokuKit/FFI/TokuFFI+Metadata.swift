import CTokuFFI
import Foundation

// MARK: - Models

/// A book to add: an Open Library preview's `newBook` (possibly edited) or manual entry.
public struct NewBook: Codable, Equatable, Sendable {
    public enum Source: String, Codable, Sendable {
        case user
        case openLibrary = "open_library"
    }

    public var title: String
    public var subtitle: String?
    public var authors: [String]
    /// The authors came from the work because the edition lists none.
    public var authorsFromWork: Bool
    public var pageCount: Int?
    public var durationMinutes: Int?
    /// `physical` (default), `ebook`, or `audiobook`.
    public var format: String?
    public var pubDate: String?
    public var language: String?
    public var description: String?
    public var isbns: [String]
    /// `want-to-read` (default), `reading` (also opens a reading), or `read`.
    public var status: String?
    public var source: Source
    /// Fields the user changed from the Open Library values (for example `page_count`).
    public var userEdited: [String]
    public var openlibraryEditionKey: String?
    public var openlibraryWorkKey: String?
    /// Open Library's cover ID for the edition (its cover is fetched by it).
    public var coverID: Int?

    public init(
        title: String,
        subtitle: String? = nil,
        authors: [String] = [],
        pageCount: Int? = nil,
        durationMinutes: Int? = nil,
        format: String? = nil,
        pubDate: String? = nil,
        language: String? = nil,
        description: String? = nil,
        isbns: [String] = [],
        status: String? = nil
    ) {
        self.title = title
        self.subtitle = subtitle
        self.authors = authors
        self.authorsFromWork = false
        self.pageCount = pageCount
        self.durationMinutes = durationMinutes
        self.format = format
        self.pubDate = pubDate
        self.language = language
        self.description = description
        self.isbns = isbns
        self.status = status
        self.source = .user
        self.userEdited = []
    }

    enum CodingKeys: String, CodingKey {
        case title, subtitle, authors, format, language, description, isbns, status, source
        case authorsFromWork = "authors_from_work"
        case pageCount = "page_count"
        case durationMinutes = "duration_minutes"
        case pubDate = "pub_date"
        case userEdited = "user_edited"
        case openlibraryEditionKey = "openlibrary_edition_key"
        case openlibraryWorkKey = "openlibrary_work_key"
        case coverID = "cover_id"
    }
}

/// An Open Library edition to show before adding.
public struct MetadataPreview: Decodable, Equatable, Sendable {
    public let editionKey: String
    public let workKey: String?
    public let title: String
    public let subtitle: String?
    public let authors: [String]
    public let authorsFromWork: Bool
    public let pageCount: Int?
    /// Shown only; the library doesn't store publishers yet.
    public let publishers: [String]
    public let publishDate: String?
    /// Open Library language code, for example `eng`.
    public let language: String?
    /// The looked-up ISBN first, then the edition's own.
    public let isbns: [String]
    /// `edition` or `redirect` for an ISBN lookup (`redirect`: Open Library's ISBN index points
    /// to this edition, but its record doesn't list the ISBN); nil for a lookup by key.
    public let isbnMatchedBy: String?
    public let coverID: Int?
    public let coverURL: URL?
    public let description: String?
    /// What `addBook(_:)` saves; edit it (and `userEdited`) to change what is added.
    public let newBook: NewBook

    enum CodingKeys: String, CodingKey {
        case title, subtitle, authors, publishers, language, isbns, description
        case editionKey = "edition_key"
        case workKey = "work_key"
        case authorsFromWork = "authors_from_work"
        case pageCount = "page_count"
        case publishDate = "publish_date"
        case isbnMatchedBy = "isbn_matched_by"
        case coverID = "cover_id"
        case coverURL = "cover_url"
        case newBook = "new_book"
    }
}

/// A search result: a work's best edition for the preferred language. Look it up with
/// `lookupEdition(key:)` for the full preview (page count, description).
public struct MetadataSearchHit: Decodable, Equatable, Sendable, Identifiable {
    public var id: String { editionKey ?? workKey }
    public let editionKey: String?
    public let workKey: String
    public let title: String
    public let subtitle: String?
    public let authors: [String]
    public let language: String?
    public let isbns: [String]
    public let publishers: [String]
    public let publishDate: String?
    public let firstPublishYear: Int?
    public let editionCount: Int
    public let coverID: Int?
    public let coverURL: URL?
    /// The library's book with one of this edition's ISBNs, if any.
    public internal(set) var existingBookID: String?

    enum CodingKeys: String, CodingKey {
        case title, subtitle, authors, language, isbns, publishers
        case editionKey = "edition_key"
        case workKey = "work_key"
        case publishDate = "publish_date"
        case firstPublishYear = "first_publish_year"
        case editionCount = "edition_count"
        case coverID = "cover_id"
        case coverURL = "cover_url"
    }
}

/// The outcome of a metadata lookup.
public enum MetadataLookupResult: Equatable, Sendable {
    /// The library already has a book with this ISBN; no network request was made.
    case owned(bookID: String)
    /// The edition, and the library's book with one of its ISBNs, if any.
    case preview(MetadataPreview, existingBookID: String?)
}

/// The outcome of `addBook(_:)`.
public struct AddBookResult: Decodable, Equatable, Sendable {
    public let bookID: String
    /// False when the library already had a book with one of the ISBNs (nothing was written).
    public let created: Bool

    enum CodingKeys: String, CodingKey {
        case bookID = "book_id"
        case created
    }
}

// MARK: - Network source

/// The blocking network calls behind the metadata API. Tests inject their own.
struct MetadataSource: Sendable {
    var lookupISBN: @Sendable (_ isbn: String, _ operation: TokuOperation) throws -> MetadataPreview
    var lookupEdition: @Sendable (_ key: String, _ operation: TokuOperation) throws -> MetadataPreview
    var search:
        @Sendable (_ query: String, _ limit: Int, _ language: String?, _ operation: TokuOperation)
            throws -> [MetadataSearchHit]
    /// Download a cover by key into a directory (tests that don't set it never reach the network).
    var downloadCover:
        @Sendable (_ key: String, _ directory: URL, _ operation: TokuOperation) throws -> CoverDownload =
            { _, _, _ in throw TokuError.network("no cover source") }

    static let live = MetadataSource(
        lookupISBN: { isbn, op in
            try decode(MetadataPreview.self) { out in
                isbn.withCString { toku_meta_lookup_isbn($0, op.pointer, &out) }
            }
        },
        lookupEdition: { key, op in
            try decode(MetadataPreview.self) { out in
                key.withCString { toku_meta_lookup_edition($0, op.pointer, &out) }
            }
        },
        search: { query, limit, language, op in
            try decode([MetadataSearchHit].self) { out in
                query.withCString { q in
                    if let language {
                        return language.withCString {
                            toku_meta_search(q, UInt32(clamping: limit), $0, op.pointer, &out)
                        }
                    }
                    return toku_meta_search(q, UInt32(clamping: limit), nil, op.pointer, &out)
                }
            }
        },
        downloadCover: { key, directory, op in
            try decode(CoverDownload.self) { out in
                key.withCString { k in
                    directory.path.withCString { toku_cover_download(k, $0, op.pointer, &out) }
                }
            }
        }
    )

    /// Run a call that writes JSON, then decode it. Runs entirely on the calling thread, so the
    /// error message is read where the call failed.
    private static func decode<T: Decodable>(
        _ type: T.Type,
        _ call: (inout UnsafeMutablePointer<CChar>?) -> TokuStatus
    ) throws -> T {
        var out: UnsafeMutablePointer<CChar>?
        try TokuFFI.check(call(&out))
        defer { toku_free_string(out) }
        guard let ptr = out else { throw TokuError.nullPointer }
        return try JSONDecoder().decode(T.self, from: Data(String(cString: ptr).utf8))
    }
}

#if DEBUG
/// Canned metadata answers for UI tests of Debug app builds. Compiled out of Release.
@_spi(Testing) public struct MetadataStub: Sendable {
    let source: MetadataSource

    /// `cover` returns image bytes for a cover key (`id:…`, `olid:…`, `isbn:…`), or nil for
    /// "no cover"; they are saved content-addressed like real downloads.
    public init(
        lookupISBN: @escaping @Sendable (_ isbn: String) throws -> MetadataPreview,
        lookupEdition: @escaping @Sendable (_ key: String) throws -> MetadataPreview,
        search: @escaping @Sendable (_ query: String) throws -> [MetadataSearchHit],
        cover: @escaping @Sendable (_ key: String) throws -> Data? = { _ in nil }
    ) {
        source = MetadataSource(
            lookupISBN: { isbn, _ in try lookupISBN(isbn) },
            lookupEdition: { key, _ in try lookupEdition(key) },
            search: { query, _, _, _ in try search(query) },
            downloadCover: { key, directory, _ in
                guard let data = try cover(key) else { return .none }
                return try CoverDownload.save(data, in: directory)
            })
    }
}

extension TokuFFI {
    /// Open (or create, unless `existingOnly`) a library that answers metadata requests from
    /// `stub` instead of Open Library. Debug builds only.
    @_spi(Testing) public convenience init(
        path: String, existingOnly: Bool, metadataStub stub: MetadataStub
    ) throws {
        try self.init(
            path: path, open: existingOnly ? toku_open_existing : toku_open,
            metadataSource: stub.source)
    }
}
#endif

// MARK: - Metadata API

extension TokuFFI {
    /// Serial queue for blocking metadata requests: never the owner queue (library reads and
    /// writes continue during a lookup) and never the main thread.
    static let metadataQueue = DispatchQueue(label: "dev.toku.metadata", qos: .userInitiated)

    /// The ISO 639-1 code of the user's language, the default search preference.
    public static var preferredMetadataLanguage: String? {
        Locale.current.language.languageCode?.identifier
    }

    /// Look up an ISBN (10 or 13). If the library already has it (in either form), returns
    /// `.owned` without using the network. Otherwise asks Open Library; cancel through
    /// `operation` or by cancelling the task. Throws `.invalid` (not an ISBN), `.notFound`,
    /// `.network` (offline), `.provider`, `.timeout`, `.cancelled`, or `.closed` (the library
    /// was closed during the request; the result is discarded).
    public func lookupISBN(_ isbn: String, operation: TokuOperation? = nil) async throws
        -> MetadataLookupResult
    {
        try TokuFFI.checkCancellation()
        if let owner = try findOwnedISBNs([isbn])[isbn] {
            return .owned(bookID: owner)
        }
        let preview = try await runMetadata(operation) { op in
            try self.metadataSource.lookupISBN(isbn, op)
        }
        return .preview(preview, existingBookID: try ownerOfAny(preview.isbns))
    }

    /// Look up an Open Library edition by key (for example a search result's `editionKey`).
    public func lookupEdition(key: String, operation: TokuOperation? = nil) async throws
        -> MetadataLookupResult
    {
        let preview = try await runMetadata(operation) { op in
            try self.metadataSource.lookupEdition(key, op)
        }
        return .preview(preview, existingBookID: try ownerOfAny(preview.isbns))
    }

    /// Search Open Library by title and/or author. Each result is a work's best edition for
    /// `language` (default: the user's language) and notes the library's copy, if any.
    public func searchMetadata(
        _ query: String,
        limit: Int = 10,
        language: String? = TokuFFI.preferredMetadataLanguage,
        operation: TokuOperation? = nil
    ) async throws -> [MetadataSearchHit] {
        var hits = try await runMetadata(operation) { op in
            try self.metadataSource.search(query, limit, language, op)
        }
        let owned = try findOwnedISBNs(hits.flatMap(\.isbns))
        for i in hits.indices {
            hits[i].existingBookID = TokuFFI.soleOwner(of: hits[i].isbns, in: owned)
        }
        return hits
    }

    /// Which of `isbns` the library owns, in either ISBN form: ISBN (as given) → book ID.
    /// Never uses the network.
    public func findOwnedISBNs(_ isbns: [String]) throws -> [String: String] {
        let json = String(decoding: try JSONEncoder().encode(isbns), as: UTF8.self)
        return try perform {
            var out: UnsafeMutablePointer<CChar>?
            try TokuFFI.check(json.withCString { toku_find_owned_isbns(db, $0, &out) })
            defer { toku_free_string(out) }
            guard let ptr = out else { throw TokuError.nullPointer }
            return try JSONDecoder().decode(
                [String: String].self, from: Data(String(cString: ptr).utf8))
        }
    }

    /// Add a book with its metadata, atomically. If the library already has a book with one of
    /// its ISBNs, nothing is written and that book is returned with `created == false`.
    /// Works offline. Throws `.invalid` with a user-facing message for bad input.
    public func addBook(_ newBook: NewBook) throws -> AddBookResult {
        let json = String(decoding: try JSONEncoder().encode(newBook), as: UTF8.self)
        return try perform {
            var out: UnsafeMutablePointer<CChar>?
            try TokuFFI.check(json.withCString { toku_add_book_full(db, $0, &out) })
            defer { toku_free_string(out) }
            guard let ptr = out else { throw TokuError.nullPointer }
            return try JSONDecoder().decode(
                AddBookResult.self, from: Data(String(cString: ptr).utf8))
        }
    }

    /// The library's book with these ISBNs. Always runs on the handle, even for no ISBNs, so a
    /// result arriving after `close()` throws `.closed`.
    private func ownerOfAny(_ isbns: [String]) throws -> String? {
        TokuFFI.soleOwner(of: isbns, in: try findOwnedISBNs(isbns))
    }

    /// The one book owning any of `isbns`; nil when none does, or when they belong to different
    /// books (adding the edition then explains the conflict).
    private static func soleOwner(of isbns: [String], in owned: [String: String]) -> String? {
        let owners = Set(isbns.compactMap { owned[$0] })
        return owners.count == 1 ? owners.first : nil
    }

    /// Throw `.cancelled` if the calling task was cancelled.
    private static func checkCancellation() throws {
        if Task.isCancelled { throw TokuError.cancelled }
    }

    /// Run a blocking metadata call on the metadata queue; task cancellation cancels it.
    private func runMetadata<T: Sendable>(
        _ operation: TokuOperation?,
        _ body: @escaping @Sendable (TokuOperation) throws -> T
    ) async throws -> T {
        try TokuFFI.checkCancellation()
        let op = operation ?? TokuOperation()
        let value = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                TokuFFI.metadataQueue.async {
                    continuation.resume(with: Result { try withExtendedLifetime(op) { try body(op) } })
                }
            }
        } onCancel: {
            op.cancel()
        }
        // A response that won the race with cancellation is discarded.
        try TokuFFI.checkCancellation()
        return value
    }
}
