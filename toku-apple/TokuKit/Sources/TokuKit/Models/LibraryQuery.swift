import Foundation

/// Sort keys for a library query (`BookQuery.sort`).
public enum BookSort: String, Codable, CaseIterable, Identifiable, Sendable {
    case title, author, rating, status, pages
    case dateAdded = "date_added"

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .title: return "Title"
        case .author: return "Author"
        case .rating: return "Rating"
        case .status: return "Status"
        case .pages: return "Pages"
        case .dateAdded: return "Date Added"
        }
    }
}

/// One page of the library: search text, filters, sort, and paging (`toku_query_books`).
public struct BookQuery: Codable, Equatable, Sendable {
    public var text: String?
    public var status: ReadingStatus?
    public var tag: String?
    public var tagType: String?
    public var shelf: String?
    public var sort: BookSort = .title
    public var descending = false
    public var limit: Int?
    public var offset = 0

    public init(
        text: String? = nil, status: ReadingStatus? = nil, tag: String? = nil,
        tagType: String? = nil, shelf: String? = nil, sort: BookSort = .title,
        descending: Bool = false, limit: Int? = nil, offset: Int = 0
    ) {
        self.text = text
        self.status = status
        self.tag = tag
        self.tagType = tagType
        self.shelf = shelf
        self.sort = sort
        self.descending = descending
        self.limit = limit
        self.offset = offset
    }
}

/// A page of results.
public struct BookPage: Codable, Equatable, Sendable {
    /// Books matching the query across all pages.
    public let total: Int
    public let offset: Int
    public let books: [Book]
    /// Whether the search text had searchable words (punctuation alone is ignored).
    public let textApplied: Bool
}

/// Everything the book screen shows (`toku_get_book_detail`).
public struct BookDetail: Decodable, Equatable, Sendable {
    public let book: Book
    public let description: String?
    public let durationMinutes: Int?
    public let contributors: [Contributor]
    public let isbns: [String]
    public let goodreadsId: String?
    public let calibreId: Int?
    public let tags: [Tag]
    /// Regular shelves the book is on.
    public let shelves: [String]
    /// Readings, newest first.
    public let sessions: [ReadingSessionEntry]
    /// Most recent progress entries (at most 200), newest first.
    public let recentProgress: [ProgressEntry]

    enum CodingKeys: String, CodingKey {
        case description, durationMinutes, contributors, isbns, goodreadsId, calibreId, tags,
            shelves, sessions, recentProgress
    }

    public init(from decoder: Decoder) throws {
        book = try Book(from: decoder)  // The book's fields are at the top level.
        let c = try decoder.container(keyedBy: CodingKeys.self)
        description = try c.decodeIfPresent(String.self, forKey: .description)
        durationMinutes = try c.decodeIfPresent(Int.self, forKey: .durationMinutes)
        contributors = try c.decode([Contributor].self, forKey: .contributors)
        isbns = try c.decode([String].self, forKey: .isbns)
        goodreadsId = try c.decodeIfPresent(String.self, forKey: .goodreadsId)
        calibreId = try c.decodeIfPresent(Int.self, forKey: .calibreId)
        tags = try c.decode([Tag].self, forKey: .tags)
        shelves = try c.decode([String].self, forKey: .shelves)
        sessions = try c.decode([ReadingSessionEntry].self, forKey: .sessions)
        recentProgress = try c.decode([ProgressEntry].self, forKey: .recentProgress)
    }
}

public struct Contributor: Codable, Equatable, Hashable, Sendable {
    public let name: String
    /// `author`, `editor`, `translator`, `illustrator`, or `narrator`.
    public let role: String
}

public struct ReadingSessionEntry: Codable, Equatable, Identifiable, Sendable {
    public let id: String
    public let startedAt: String
    public let finishedAt: String?
    public let rating: Int?
    public let notes: String?
}

public struct ProgressEntry: Codable, Equatable, Identifiable, Sendable {
    public let id: String
    public let progressType: ProgressType
    public let value: Int
    public let note: String?
    public let loggedAt: String
}
