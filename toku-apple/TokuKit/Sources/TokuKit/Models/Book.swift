import Foundation

/// A book in the user's library.
public struct Book: Codable, Identifiable, Hashable, Sendable {
    public let id: String
    public let title: String
    public let subtitle: String?
    public let status: ReadingStatus
    public let rating: Int?
    public let pageCount: Int?
    public let format: BookFormat
    public let pubDate: String?
    public let language: String?
    public let authors: [String]
    /// When the book was added (RFC 3339); present in library query results.
    public let createdAt: String?
    /// Place in the library in the order books were added (library queries and detail).
    public let catalogNumber: Int?

    public init(
        id: String, title: String, subtitle: String? = nil, status: ReadingStatus,
        rating: Int? = nil, pageCount: Int? = nil, format: BookFormat = .physical,
        pubDate: String? = nil, language: String? = nil, authors: [String] = [],
        createdAt: String? = nil, catalogNumber: Int? = nil
    ) {
        self.id = id
        self.title = title
        self.subtitle = subtitle
        self.status = status
        self.rating = rating
        self.pageCount = pageCount
        self.format = format
        self.pubDate = pubDate
        self.language = language
        self.authors = authors
        self.createdAt = createdAt
        self.catalogNumber = catalogNumber
    }

    /// "№ 0412" (at least four digits), when the number is known.
    public var catalogLabel: String? {
        guard let n = catalogNumber, n > 0 else { return nil }
        return "№ " + String(format: "%04d", n)
    }

    /// Display-friendly author string (comma-separated).
    public var authorDisplay: String {
        authors.isEmpty ? "Unknown Author" : authors.joined(separator: ", ")
    }

    /// Star rating for display (0–5 with half-star precision).
    public var starRating: Double? {
        rating.map { Double($0) / 2.0 }
    }
}

/// Reading status matching the Rust `ReadingStatus` enum's serialized form.
public enum ReadingStatus: String, Codable, CaseIterable, Identifiable, Sendable {
    case wantToRead = "want-to-read"
    case reading = "reading"
    case read = "read"
    case onHold = "on-hold"
    case abandoned = "abandoned"

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .wantToRead: return "Want to Read"
        case .reading: return "Reading"
        case .read: return "Read"
        case .onHold: return "On Hold"
        case .abandoned: return "Abandoned"
        }
    }

    public var systemImage: String {
        switch self {
        case .wantToRead: return "bookmark"
        case .reading: return "book.fill"
        case .read: return "checkmark.circle.fill"
        case .onHold: return "pause.circle"
        case .abandoned: return "xmark.circle"
        }
    }
}

/// Book format matching the Rust `BookFormat` enum.
public enum BookFormat: String, Codable, CaseIterable, Sendable {
    case physical = "physical"
    case ebook = "ebook"
    case audiobook = "audiobook"

    public var displayName: String {
        switch self {
        case .physical: return "Physical"
        case .ebook: return "E-Book"
        case .audiobook: return "Audiobook"
        }
    }
}

/// Type of a reading-progress entry, matching the Rust `ProgressType` enum's
/// serialized form. `value` in a progress entry is interpreted accordingly.
public enum ProgressType: String, Codable, CaseIterable, Sendable {
    /// Page number.
    case page = "page"
    /// Percentage complete (0–100).
    case percent = "percent"
    /// Chapter number.
    case chapter = "chapter"
    /// Elapsed minutes (audiobooks).
    case duration = "duration"
}
