import CTokuFFI
import Foundation
import Testing

// SQLCipher (CommonCrypto) linkage through the XCFramework: an encrypted library opens,
// rejects the wrong key and a plain open, and holds no plaintext on disk. If the app ever
// links the system SQLite ahead of the bundled SQLCipher, the keyed open fails here.

private let key = [UInt8](repeating: 0x42, count: 32)
private let wrongKey = [UInt8](repeating: 0x24, count: 32)
private let marker = "TokuSmokePlaintextMarker"

private func tempDBPath() -> String {
    FileManager.default.temporaryDirectory
        .appendingPathComponent("toku-smoke-\(UUID().uuidString).db").path
}

private func openEncrypted(_ path: String, _ key: [UInt8]) -> (TokuStatus, OpaquePointer?) {
    var db: OpaquePointer?
    let status = key.withUnsafeBufferPointer {
        toku_open_encrypted(path, $0.baseAddress, UInt($0.count), &db)
    }
    return (status, db)
}

private func lastError() -> String {
    guard let ptr = toku_last_error() else { return "" }
    return String(cString: ptr)
}

@Test func encryptedLibraryRoundTrip() throws {
    let path = tempDBPath()
    defer {
        for suffix in ["", "-wal", "-shm"] {
            try? FileManager.default.removeItem(atPath: path + suffix)
        }
    }

    let (status, db) = openEncrypted(path, key)
    #expect(status == TOKU_STATUS_OK, "open_encrypted failed: \(lastError())")
    var id: UnsafeMutablePointer<CChar>?
    #expect(toku_add_book(db, marker, "Smoke Author", &id) == TOKU_STATUS_OK, "\(lastError())")
    toku_free_string(id)
    toku_close(db)

    // The file on disk holds no plaintext.
    let bytes = try Data(contentsOf: URL(fileURLWithPath: path))
    #expect(!bytes.isEmpty)
    #expect(bytes.range(of: Data(marker.utf8)) == nil)
    #expect(bytes.range(of: Data("SQLite format 3".utf8)) == nil)

    // The wrong key and a plain open are both rejected.
    let (wrongStatus, wrongDB) = openEncrypted(path, wrongKey)
    #expect(wrongStatus != TOKU_STATUS_OK)
    if let wrongDB { toku_close(wrongDB) }
    var plainDB: OpaquePointer?
    #expect(toku_open(path, &plainDB) != TOKU_STATUS_OK)
    if let plainDB { toku_close(plainDB) }

    // The right key reads the book back.
    let (reopenStatus, reopened) = openEncrypted(path, key)
    #expect(reopenStatus == TOKU_STATUS_OK, "\(lastError())")
    var json: UnsafeMutablePointer<CChar>?
    #expect(toku_list_books(reopened, &json) == TOKU_STATUS_OK, "\(lastError())")
    let listed = json.map { String(cString: $0) } ?? ""
    toku_free_string(json)
    toku_close(reopened)
    #expect(listed.contains(marker))
}
