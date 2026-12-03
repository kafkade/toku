import Foundation

/// Reading statistics from the core stats engine (`toku_get_stats`); the same numbers
/// `toku stats` prints for the same library and scope (R-10).
public struct ReadingStats: Codable, Equatable, Sendable {
    public let totalBooks: Int
    /// Books currently marked Read (status), whatever the scope.
    public let booksRead: Int
    public let booksReading: Int
    public let booksWantToRead: Int
    public let booksAbandoned: Int
    /// Page counts of the books currently marked Read.
    public let totalPagesRead: Int
    public let averageRatingStars: Double?
    /// Dated finishes in scope (UTC); a reread counts each time.
    public let periodFinishes: Int
    /// Pages of those finishes.
    public let periodFinishedPages: Int
    /// Finishes per UTC month, first to last month with a finish.
    public let monthlyFinished: [MonthlyFinished]
    public let formatBreakdown: FormatBreakdown

    /// Finishes per month for `year`, all 12 months (January first).
    public func months(of year: Int) -> [MonthlyFinished] {
        (1...12).map { month in
            monthlyFinished.first { $0.year == year && $0.month == month }
                ?? MonthlyFinished(year: year, month: month, count: 0)
        }
    }
}

public struct MonthlyFinished: Codable, Equatable, Hashable, Sendable {
    public let year: Int
    public let month: Int
    public let count: Int

    public init(year: Int, month: Int, count: Int) {
        self.year = year
        self.month = month
        self.count = count
    }
}

public struct FormatBreakdown: Codable, Equatable, Sendable {
    public let physical: Int
    public let ebook: Int
    public let audiobook: Int
}
