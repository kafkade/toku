import Foundation
@testable import TokuKit

// In-memory stand-ins for the iCloud Keychain, the iCloud account, and the remote library
// directory (#273; contracts/app-services.md). Each records its calls.

final class FakeKeyStore: SyncKeyStore, @unchecked Sendable {
    private let lock = NSLock()
    private var items: [String: Data] = [:]
    private(set) var calls: [String] = []
    /// When false, reads don't see items yet (iCloud Keychain hasn't delivered them).
    var delivered = true
    var failing = false

    private func name(_ environment: CloudEnvironment, _ id: UUID) -> String {
        "\(environment.rawValue):\(id.uuidString.lowercased())"
    }

    func key(environment: CloudEnvironment, libraryID: UUID) throws -> SyncKeyHandle? {
        let data: Data? = lock.withLock {
            calls.append("key")
            return delivered ? items[name(environment, libraryID)] : nil
        }
        if failing { throw TokuError.unknown(-1) }
        return try data.map { try SyncKeyHandle(bytes: $0) }
    }

    func store(_ key: SyncKeyHandle, environment: CloudEnvironment, libraryID: UUID) throws {
        if failing { throw TokuError.unknown(-1) }
        let bytes = try key.withExportedBytes { $0 }
        lock.withLock {
            calls.append("store")
            items[name(environment, libraryID)] = bytes
        }
    }

    func delete(environment: CloudEnvironment, libraryID: UUID) throws {
        lock.withLock {
            calls.append("delete")
            items[name(environment, libraryID)] = nil
        }
    }

    var storedLibraries: [String] { lock.withLock { Array(items.keys) } }
}

final class FakeAccount: ICloudAccountObserver, @unchecked Sendable {
    private let lock = NSLock()
    private var current: ICloudAccountStatus
    private(set) var statusCalls = 0
    let changes: AsyncStream<Void>
    private let continuation: AsyncStream<Void>.Continuation

    init(_ status: ICloudAccountStatus = .available(accountID: "_alice")) {
        current = status
        (changes, continuation) = AsyncStream<Void>.makeStream()
    }

    func status() async -> ICloudAccountStatus {
        lock.withLock {
            statusCalls += 1
            return current
        }
    }

    func change(to status: ICloudAccountStatus) {
        lock.withLock { current = status }
        continuation.yield()
    }
}

final class FakeRemote: RemoteLibraryDirectory, @unchecked Sendable {
    private let lock = NSLock()
    var marker: (id: UUID, checkValue: String)?
    var offline = false
    private(set) var lookCalls = 0
    private(set) var createCalls = 0

    func look() async -> RemoteLook {
        lock.withLock {
            lookCalls += 1
            if offline { return .failed }
            guard let marker else { return .none }
            return .library(id: marker.id, checkValue: marker.checkValue)
        }
    }

    func create(libraryID: UUID, checkValue: String) async -> CreateResult {
        lock.withLock {
            createCalls += 1
            if offline { return .failed }
            if let marker, marker.id != libraryID {
                return .exists(id: marker.id, checkValue: marker.checkValue)
            }
            marker = (libraryID, checkValue)
            return .created
        }
    }
}
