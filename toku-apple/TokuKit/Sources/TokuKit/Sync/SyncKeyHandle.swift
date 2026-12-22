import CTokuFFI
import Foundation

/// A sync key held in the Rust core (#273). The key's bytes leave Rust only through
/// `withExportedBytes`, to write the iCloud Keychain item; Swift never keeps them.
public final class SyncKeyHandle: @unchecked Sendable {
    let pointer: OpaquePointer

    init(_ pointer: OpaquePointer) {
        self.pointer = pointer
    }

    deinit {
        toku_sync_key_free(pointer)
    }

    /// A key from the 32 bytes read from the Keychain item.
    public convenience init(bytes: Data) throws {
        var out: OpaquePointer?
        let status = bytes.withUnsafeBytes { raw in
            toku_sync_key_from_bytes(
                raw.bindMemory(to: UInt8.self).baseAddress, UInt(raw.count), &out)
        }
        try TokuFFI.check(status)
        guard let out else { throw TokuError.nullPointer }
        self.init(out)
    }

    /// Run `body` with the key's 32 bytes in a temporary buffer that is overwritten afterwards.
    /// For writing the Keychain item only: don't copy the bytes elsewhere.
    public func withExportedBytes<R>(_ body: (Data) throws -> R) throws -> R {
        var buffer = [UInt8](repeating: 0, count: 32)
        defer {
            for index in buffer.indices { buffer[index] = 0 }
        }
        try TokuFFI.check(buffer.withUnsafeMutableBufferPointer { out in
            toku_sync_key_export(pointer, out.baseAddress, UInt(out.count))
        })
        // `Data(bytes:count:)` copies; Swift can't guarantee that copy is zeroed (research R5).
        return try body(Data(bytes: buffer, count: buffer.count))
    }
}
