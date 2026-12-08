import CTokuFFI
import CryptoKit
import Foundation

/// What to do for a book's cover (`toku_cover_states`).
public enum CoverState: Equatable, Sendable, Decodable {
    /// In the cover cache as `fileName` (fetch `source` again if the file is gone).
    case cached(source: String, hash: String, fileName: String)
    /// Open Library has no cover for the book.
    case none
    /// Throttled or failed; try again after `retryAt`.
    case wait(retryAt: Date)
    /// Fetch by `key`.
    case fetch(key: String)
    /// Nothing to fetch by, or the book is gone.
    case unavailable

    enum CodingKeys: String, CodingKey {
        case state, source, hash, key
        case fileName = "file_name"
        case retryAt = "retry_at"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .state) {
        case "cached":
            self = .cached(
                source: try c.decode(String.self, forKey: .source),
                hash: try c.decode(String.self, forKey: .hash),
                fileName: try c.decode(String.self, forKey: .fileName))
        case "none": self = .none
        case "wait": self = .wait(retryAt: try c.decode(Date.self, forKey: .retryAt))
        case "fetch": self = .fetch(key: try c.decode(String.self, forKey: .key))
        default: self = .unavailable
        }
    }
}

/// The outcome of a cover download (`toku_cover_download`), and what is recorded for a book.
public enum CoverDownload: Equatable, Sendable, Codable {
    case saved(hash: String, fileName: String)
    /// Open Library has no cover for the key.
    case none
    /// Throttled; nothing is requested before `until`.
    case throttled(until: Date)
    /// A server error or an image that couldn't be decoded; retry after `retryAt`.
    case failed(retryAt: Date)

    enum CodingKeys: String, CodingKey {
        case outcome, hash, until
        case fileName = "file_name"
        case retryAt = "retry_at"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .outcome) {
        case "saved":
            self = .saved(
                hash: try c.decode(String.self, forKey: .hash),
                fileName: try c.decode(String.self, forKey: .fileName))
        case "throttled": self = .throttled(until: try c.decode(Date.self, forKey: .until))
        case "failed": self = .failed(retryAt: try c.decode(Date.self, forKey: .retryAt))
        default: self = .none
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .saved(let hash, let fileName):
            try c.encode("saved", forKey: .outcome)
            try c.encode(hash, forKey: .hash)
            try c.encode(fileName, forKey: .fileName)
        case .none:
            try c.encode("none", forKey: .outcome)
        case .throttled(let until):
            try c.encode("throttled", forKey: .outcome)
            try c.encode(until, forKey: .until)
        case .failed(let retryAt):
            try c.encode("failed", forKey: .outcome)
            try c.encode(retryAt, forKey: .retryAt)
        }
    }

    /// Save image bytes as `<sha256>.png|jpg` in `directory`, like the core's cache (stubs and
    /// tests).
    static func save(_ data: Data, in directory: URL) throws -> CoverDownload {
        let hash = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        let ext = data.starts(with: [0x89, 0x50, 0x4E, 0x47]) ? "png" : "jpg"
        let name = "\(hash).\(ext)"
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let url = directory.appendingPathComponent(name)
        if !FileManager.default.fileExists(atPath: url.path) {
            try data.write(to: url, options: .atomic)
        }
        return .saved(hash: hash, fileName: name)
    }
}

extension JSONDecoder {
    /// Dates as the core writes them (RFC 3339, with or without fractional seconds).
    static let covers: JSONDecoder = {
        let d = JSONDecoder()
        d.dateDecodingStrategy = .custom { decoder in
            let text = try decoder.singleValueContainer().decode(String.self)
            let plain = ISO8601DateFormatter()
            let fractional = ISO8601DateFormatter()
            fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            if let date = fractional.date(from: text) ?? plain.date(from: text) { return date }
            throw DecodingError.dataCorrupted(
                .init(codingPath: decoder.codingPath, debugDescription: "bad date \(text)"))
        }
        return d
    }()
}

extension JSONEncoder {
    static let covers: JSONEncoder = {
        let e = JSONEncoder()
        e.dateEncodingStrategy = .iso8601
        return e
    }()
}

extension TokuFFI {
    /// Where Open Library throttling pauses are saved (outside the cover cache and the library),
    /// so relaunching doesn't bypass them. Call once at launch.
    public static func configureCovers(statePath: String) {
        _ = statePath.withCString { toku_cover_configure($0) }
    }

    /// Cover states for up to 200 books. Never uses the network.
    public func coverStates(_ bookIDs: [String]) throws -> [String: CoverState] {
        struct Entry: Decodable {
            let bookID: String
            let state: CoverState

            enum CodingKeys: String, CodingKey { case bookID = "book_id" }

            init(from decoder: Decoder) throws {
                bookID = try decoder.container(keyedBy: CodingKeys.self)
                    .decode(String.self, forKey: .bookID)
                state = try CoverState(from: decoder)
            }
        }
        let json = String(decoding: try JSONEncoder().encode(bookIDs), as: UTF8.self)
        return try perform {
            var out: UnsafeMutablePointer<CChar>?
            try TokuFFI.check(json.withCString { toku_cover_states(db, $0, &out) })
            defer { toku_free_string(out) }
            guard let ptr = out else { throw TokuError.nullPointer }
            let entries = try JSONDecoder.covers.decode(
                [Entry].self, from: Data(String(cString: ptr).utf8))
            return Dictionary(entries.map { ($0.bookID, $0.state) }, uniquingKeysWith: { a, _ in a })
        }
    }

    /// Download a cover (blocking; call off the main thread and off the owner queue).
    func downloadCover(key: String, into directory: URL, operation: TokuOperation) throws
        -> CoverDownload
    {
        try metadataSource.downloadCover(key, directory, operation)
    }

    /// Record a download for a book. False when the book was deleted or its identifiers changed
    /// meanwhile.
    @discardableResult
    public func recordCover(bookID: String, key: String, result: CoverDownload) throws -> Bool {
        let json = String(decoding: try JSONEncoder.covers.encode(result), as: UTF8.self)
        return try perform {
            var recorded = false
            let status = bookID.withCString { b in
                key.withCString { k in json.withCString { toku_cover_record(db, b, k, $0, &recorded) } }
            }
            try TokuFFI.check(status)
            return recorded
        }
    }

    /// Delete cache files no book uses (older than a day). Returns how many were removed.
    @discardableResult
    public func pruneCovers(in directory: URL) throws -> Int {
        try perform {
            var removed: UInt32 = 0
            try TokuFFI.check(directory.path.withCString { toku_cover_prune(db, $0, &removed) })
            return Int(removed)
        }
    }

    /// Create a new library with `count` generated books (each with an ISBN), for checking a
    /// large grid. Fails if `path` exists.
    public static func createLargeLibrary(atPath path: String, count: Int) throws {
        try check(path.withCString { toku_create_large_library($0, UInt32(clamping: count)) })
    }

    /// Create a new library shaped like a long-time reader's (N-06): `books` books and exactly
    /// `progress` progress entries over fifteen years of readings. Fails if `path` exists.
    public static func createPerfLibrary(atPath path: String, books: Int, progress: Int) throws {
        try check(
            path.withCString {
                toku_create_perf_library(
                    $0, UInt32(clamping: books), UInt32(clamping: progress))
            })
    }
}
