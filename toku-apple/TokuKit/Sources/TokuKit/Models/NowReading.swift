import Foundation

/// A book being read, as the Reading screen shows it.
public struct NowReadingItem: Decodable, Identifiable, Equatable, Sendable {
    public let book: Book
    public let durationMinutes: Int?
    /// The latest entry of each progress type in the open reading, newest first.
    public let currentProgress: [ProgressEntry]
    /// When the open reading started (RFC 3339).
    public let startedAt: String?

    public var id: String { book.id }

    enum CodingKeys: String, CodingKey {
        case durationMinutes, currentProgress, startedAt
    }

    public init(from decoder: Decoder) throws {
        book = try Book(from: decoder)  // The book's fields are at the top level.
        let c = try decoder.container(keyedBy: CodingKeys.self)
        durationMinutes = try c.decodeIfPresent(Int.self, forKey: .durationMinutes)
        currentProgress = try c.decodeIfPresent([ProgressEntry].self, forKey: .currentProgress) ?? []
        startedAt = try c.decodeIfPresent(String.self, forKey: .startedAt)
    }

    public init(
        book: Book, durationMinutes: Int? = nil, currentProgress: [ProgressEntry] = [],
        startedAt: String? = nil
    ) {
        self.book = book
        self.durationMinutes = durationMinutes
        self.currentProgress = currentProgress
        self.startedAt = startedAt
    }

    /// How far along the reading is, from its latest entry, when the book's length is known.
    public var progress: ReadingProgressSummary? {
        guard let latest = currentProgress.first else { return nil }
        return ReadingProgressSummary(
            entry: latest, pageCount: book.pageCount, durationMinutes: durationMinutes)
    }
}

/// The latest progress entry read against the book's length: "p. 148 of 245", 60%.
public struct ReadingProgressSummary: Equatable, Sendable {
    public let type: ProgressType
    public let value: Int
    /// The book's length in the entry's unit, when known.
    public let total: Int?

    public init(entry: ProgressEntry, pageCount: Int?, durationMinutes: Int?) {
        type = entry.progressType
        value = entry.value
        switch entry.progressType {
        case .page: total = pageCount.flatMap { $0 > 0 ? $0 : nil }
        case .percent: total = 100
        case .duration: total = durationMinutes.flatMap { $0 > 0 ? $0 : nil }
        case .chapter: total = nil
        }
    }

    /// 0…1, when the length is known.
    public var fraction: Double? {
        guard let total, total > 0 else { return nil }
        return min(max(Double(value) / Double(total), 0), 1)
    }

    /// "p. 148 of 245", "37%", "6h 12m of 18h 40m", "chapter 12".
    public var text: String {
        switch type {
        case .page: return total.map { "p. \(value) of \($0)" } ?? "p. \(value)"
        case .percent: return "\(value)%"
        case .duration:
            let done = Self.duration(value)
            return total.map { "\(done) of \(Self.duration($0))" } ?? done
        case .chapter: return "chapter \(value)"
        }
    }

    /// "6h 12m", "45m".
    public static func duration(_ minutes: Int) -> String {
        minutes >= 60 ? "\(minutes / 60)h \(minutes % 60)m" : "\(minutes)m"
    }
}

/// What the Reading screen shows (`toku_now_reading`).
public struct NowReading: Decodable, Equatable, Sendable {
    /// The most recently active books being read (at most 50).
    public let reading: [NowReadingItem]
    /// How many books are being read in all.
    public let readingTotal: Int
    public let wantToRead: [Book]
    public let wantToReadTotal: Int
    public let finishedInYear: Int
    /// Live books per status.
    public let statusCounts: [String: Int]

    /// How many books have `status`.
    public func count(_ status: ReadingStatus) -> Int { statusCounts[status.rawValue] ?? 0 }

    enum CodingKeys: String, CodingKey {
        case reading, readingTotal, wantToRead, wantToReadTotal, finishedInYear, statusCounts
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        reading = try c.decode([NowReadingItem].self, forKey: .reading)
        readingTotal = try c.decodeIfPresent(Int.self, forKey: .readingTotal) ?? reading.count
        wantToRead = try c.decode([Book].self, forKey: .wantToRead)
        wantToReadTotal = try c.decode(Int.self, forKey: .wantToReadTotal)
        finishedInYear = try c.decode(Int.self, forKey: .finishedInYear)
        // Keys are statuses (`want-to-read`), not Swift names: decoded as they are.
        statusCounts = try c.decodeIfPresent([String: Int].self, forKey: .statusCounts) ?? [:]
    }

    public init(
        reading: [NowReadingItem] = [], readingTotal: Int? = nil, wantToRead: [Book] = [],
        wantToReadTotal: Int = 0, finishedInYear: Int = 0, statusCounts: [String: Int] = [:]
    ) {
        self.statusCounts = statusCounts
        self.reading = reading
        self.readingTotal = readingTotal ?? reading.count
        self.wantToRead = wantToRead
        self.wantToReadTotal = wantToReadTotal
        self.finishedInYear = finishedInYear
    }
}
