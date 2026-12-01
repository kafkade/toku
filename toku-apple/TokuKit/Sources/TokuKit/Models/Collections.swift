import Foundation

/// A tag with its type and count.
public struct Tag: Codable, Identifiable, Hashable {
    public let name: String
    public let tagType: String
    public let count: Int

    public var id: String { name }
}

/// A shelf (collection) of books.
public struct Shelf: Codable, Identifiable, Hashable {
    public let name: String
    public let isSmart: Bool
    public let bookCount: Int

    public var id: String { name }
}

/// A book listed in an import report.
public struct ImportRowSummary: Codable, Hashable, Sendable {
    public let title: String
    public let author: String
    public let status: String
}

/// Result of a Goodreads CSV import or preview.
///
/// Fields beyond the counts were added later; they decode with empty defaults so older
/// reports still load.
public struct ImportReport: Codable, Sendable {
    /// True for a preview: nothing was written.
    public let dryRun: Bool
    public let totalRows: Int
    /// New books (that will be / were) added.
    public let imported: Int
    /// Rows for books already in the library; left untouched.
    public let skipped: Int
    public let updated: Int
    /// Rows that can't be imported (see `errorDetails`).
    public let errors: Int
    public let errorDetails: [String]
    /// Data in the file that won't be imported, summarized per field.
    public let warnings: [String]
    public let importedSamples: [ImportRowSummary]
    public let skippedSamples: [ImportRowSummary]
    public let statusCounts: [String: Int]
    public let importId: String?

    /// Whether committing this preview would change the library.
    public var hasChanges: Bool { imported > 0 || updated > 0 }

    /// Human-readable summary.
    public var summary: String {
        "\(imported) imported, \(skipped) skipped, \(updated) updated, \(errors) errors (of \(totalRows) total)"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        dryRun = try c.decodeIfPresent(Bool.self, forKey: .dryRun) ?? false
        totalRows = try c.decode(Int.self, forKey: .totalRows)
        imported = try c.decode(Int.self, forKey: .imported)
        skipped = try c.decode(Int.self, forKey: .skipped)
        updated = try c.decode(Int.self, forKey: .updated)
        errors = try c.decode(Int.self, forKey: .errors)
        errorDetails = try c.decodeIfPresent([String].self, forKey: .errorDetails) ?? []
        warnings = try c.decodeIfPresent([String].self, forKey: .warnings) ?? []
        importedSamples =
            try c.decodeIfPresent([ImportRowSummary].self, forKey: .importedSamples) ?? []
        skippedSamples =
            try c.decodeIfPresent([ImportRowSummary].self, forKey: .skippedSamples) ?? []
        statusCounts = try c.decodeIfPresent([String: Int].self, forKey: .statusCounts) ?? [:]
        importId = try c.decodeIfPresent(String.self, forKey: .importId)
    }
}
