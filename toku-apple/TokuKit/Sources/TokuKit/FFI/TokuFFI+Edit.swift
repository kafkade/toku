import CTokuFFI
import Foundation

// MARK: - Models

/// Changes to a book's metadata (R-09). A `nil` property is left as it is; `.clear` empties an
/// optional field. The changed fields are recorded as the user's, so imports and lookups never
/// overwrite them.
public struct BookEdit: Encodable, Equatable, Sendable {
    /// A new value for an optional field, or clearing it.
    public enum Change<Value: Encodable & Equatable & Sendable>: Equatable, Sendable {
        case set(Value)
        case clear
    }

    public var title: String?
    public var subtitle: Change<String>?
    /// The full author list in order, replacing the current one.
    public var authors: [Contributor]?
    public var pageCount: Change<Int>?
    public var durationMinutes: Change<Int>?
    /// `physical`, `ebook`, or `audiobook`.
    public var format: String?
    public var pubDate: Change<String>?
    public var language: Change<String>?
    public var description: Change<String>?

    public init(
        title: String? = nil,
        subtitle: Change<String>? = nil,
        authors: [Contributor]? = nil,
        pageCount: Change<Int>? = nil,
        durationMinutes: Change<Int>? = nil,
        format: String? = nil,
        pubDate: Change<String>? = nil,
        language: Change<String>? = nil,
        description: Change<String>? = nil
    ) {
        self.title = title
        self.subtitle = subtitle
        self.authors = authors
        self.pageCount = pageCount
        self.durationMinutes = durationMinutes
        self.format = format
        self.pubDate = pubDate
        self.language = language
        self.description = description
    }

    enum CodingKeys: String, CodingKey {
        case title, subtitle, authors, format, language, description
        case pageCount = "page_count"
        case durationMinutes = "duration_minutes"
        case pubDate = "pub_date"
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encodeIfPresent(title, forKey: .title)
        try c.encodeIfPresent(authors, forKey: .authors)
        try c.encodeIfPresent(format, forKey: .format)
        try Self.encode(subtitle, .subtitle, &c)
        try Self.encode(pageCount, .pageCount, &c)
        try Self.encode(durationMinutes, .durationMinutes, &c)
        try Self.encode(pubDate, .pubDate, &c)
        try Self.encode(language, .language, &c)
        try Self.encode(description, .description, &c)
    }

    private static func encode<V>(
        _ change: Change<V>?, _ key: CodingKeys, _ c: inout KeyedEncodingContainer<CodingKeys>
    ) throws {
        switch change {
        case nil: return
        case .set(let value)?: try c.encode(value, forKey: key)
        case .clear?: try c.encodeNil(forKey: key)
        }
    }
}

/// A save from the edit screen (see `TokuFFI.editBook`): the changed fields, the stored values
/// the user saw for exactly those fields, and tag and shelf changes.
public struct BookEditRequest: Encodable, Equatable, Sendable {
    public var edit: BookEdit
    public var expected: BookEdit
    /// General tags to add (typed names) and remove (stored names).
    public var addTags: [String]
    public var removeTags: [String]
    /// Existing shelves chosen in the list (exact names): one deleted meanwhile fails the save
    /// with `.conflict` instead of being recreated.
    public var joinShelves: [String]
    /// Shelf names the user typed: an existing shelf by that name, or a new one.
    public var newShelves: [String]
    /// Shelves to take the book off (exact names).
    public var removeShelves: [String]

    public init(
        edit: BookEdit = BookEdit(), expected: BookEdit = BookEdit(),
        addTags: [String] = [], removeTags: [String] = [],
        joinShelves: [String] = [], newShelves: [String] = [], removeShelves: [String] = []
    ) {
        self.edit = edit
        self.expected = expected
        self.addTags = addTags
        self.removeTags = removeTags
        self.joinShelves = joinShelves
        self.newShelves = newShelves
        self.removeShelves = removeShelves
    }

    /// Nothing to save.
    public var isEmpty: Bool {
        edit == BookEdit() && addTags.isEmpty && removeTags.isEmpty && joinShelves.isEmpty
            && newShelves.isEmpty && removeShelves.isEmpty
    }

    enum CodingKeys: String, CodingKey {
        case edit, expected
        case addTags = "add_tags"
        case removeTags = "remove_tags"
        case joinShelves = "join_shelves"
        case newShelves = "new_shelves"
        case removeShelves = "remove_shelves"
    }
}

/// What a save changed.
public struct BookEditOutcome: Decodable, Equatable, Sendable {
    /// Metadata fields that changed (`authors` for the author list).
    public let changed: [String]
    public let tagsChanged: Bool
    public let shelvesChanged: Bool
}

private struct EditOutcome: Decodable {
    let changed: [String]
}

private struct SetOutcome: Decodable {
    let changed: Bool
}

// MARK: - Editing

extension TokuFFI {
    /// Edit a book's metadata. Returns the fields that changed (`authors` for the author list),
    /// empty when the edit matched the book. Throws `.invalid` with a user-facing message for
    /// bad input, `.notFound` for a book that isn't in the library.
    @discardableResult
    public func updateBook(id: String, _ edit: BookEdit) throws -> [String] {
        let json = String(decoding: try JSONEncoder().encode(edit), as: UTF8.self)
        let out: EditOutcome = try call(id: id, json: json) { toku_update_book(db, $0, $1, $2) }
        return out.changed
    }

    /// Save an edit, its tags, and its shelves in one transaction. Throws `.conflict` (nothing
    /// written) when the book changed since the user saw it, `.invalid` for bad input, and
    /// `.notFound` for a book that isn't in the library.
    public func editBook(id: String, _ request: BookEditRequest) throws -> BookEditOutcome {
        let json = String(decoding: try JSONEncoder().encode(request), as: UTF8.self)
        return try call(id: id, json: json) { toku_edit_book(db, $0, $1, $2) }
    }

    /// Set a book's general tags (letter case doesn't make a tag different). Mood, pace, and
    /// content-warning tags are left alone. Returns whether anything changed.
    @discardableResult
    public func setBookTags(id: String, names: [String]) throws -> Bool {
        let json = String(decoding: try JSONEncoder().encode(names), as: UTF8.self)
        let out: SetOutcome = try call(id: id, json: json) { toku_set_book_tags(db, $0, $1, $2) }
        return out.changed
    }

    /// Set a book's shelves. A name matching a shelf except for letter case is that shelf; a new
    /// name makes a shelf; a smart shelf throws `.invalid`. Returns whether anything changed.
    @discardableResult
    public func setBookShelves(id: String, names: [String]) throws -> Bool {
        let json = String(decoding: try JSONEncoder().encode(names), as: UTF8.self)
        let out: SetOutcome = try call(id: id, json: json) {
            toku_set_book_shelves(db, $0, $1, $2)
        }
        return out.changed
    }

    /// Make an empty shelf. Throws `.invalid` for a blank name or one a shelf already has.
    public func createShelf(name: String) throws -> Shelf {
        try perform {
            var out: UnsafeMutablePointer<CChar>?
            try TokuFFI.check(name.withCString { toku_create_shelf(db, $0, &out) })
            defer { toku_free_string(out) }
            guard let ptr = out else { throw TokuError.nullPointer }
            return try JSONDecoder.toku.decode(Shelf.self, from: Data(String(cString: ptr).utf8))
        }
    }

    private func call<T: Decodable>(
        id: String, json: String,
        _ body: (
            UnsafePointer<CChar>, UnsafePointer<CChar>,
            UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>
        ) -> TokuStatus
    ) throws -> T {
        try perform {
            var out: UnsafeMutablePointer<CChar>?
            try TokuFFI.check(
                id.withCString { idPtr in json.withCString { body(idPtr, $0, &out) } })
            defer { toku_free_string(out) }
            guard let ptr = out else { throw TokuError.nullPointer }
            return try JSONDecoder.toku.decode(T.self, from: Data(String(cString: ptr).utf8))
        }
    }
}
