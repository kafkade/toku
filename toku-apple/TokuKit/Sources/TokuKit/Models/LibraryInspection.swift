import Foundation

/// What a library file contains, read without changing it (`TokuFFI.inspectLibrary`).
public struct LibraryInspection: Codable, Equatable, Sendable {
    /// The file has toku's migration history and a `books` table.
    public let isTokuLibrary: Bool
    /// Highest applied migration, if any.
    public let schemaVersion: Int?
    /// Highest migration this build knows.
    public let currentSchemaVersion: Int
    /// SQLite integrity problems; empty when the file is intact.
    public let integrityProblems: [String]
    public let foreignKeyViolations: Int
    /// Row counts per library table present in the file.
    public let counts: [String: Int]

    enum CodingKeys: String, CodingKey {
        case isTokuLibrary = "is_toku_library"
        case schemaVersion = "schema_version"
        case currentSchemaVersion = "current_schema_version"
        case integrityProblems = "integrity_problems"
        case foreignKeyViolations = "foreign_key_violations"
        case counts
    }

    public init(
        isTokuLibrary: Bool, schemaVersion: Int?, currentSchemaVersion: Int,
        integrityProblems: [String], foreignKeyViolations: Int, counts: [String: Int]
    ) {
        self.isTokuLibrary = isTokuLibrary
        self.schemaVersion = schemaVersion
        self.currentSchemaVersion = currentSchemaVersion
        self.integrityProblems = integrityProblems
        self.foreignKeyViolations = foreignKeyViolations
        self.counts = counts
    }

    /// Whether any library table has rows.
    public var hasUserData: Bool { counts.values.contains { $0 > 0 } }

    /// Number of books (0 when the table is missing).
    public var bookCount: Int { counts["books"] ?? 0 }
}
