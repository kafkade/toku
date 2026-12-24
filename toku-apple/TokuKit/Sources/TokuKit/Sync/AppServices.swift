// Platform services the sync enrollment state machine drives (#273).
// See specs/002-sync-key-enrollment/contracts/app-services.md. The core decides; these only
// observe and act. Real implementations: `KeychainSyncKeyStore` here (signed builds only), the
// CloudKit account observer and remote directory in #275. Tests use fakes.

import Foundation

/// The CloudKit environment this build uses (Info.plist `TokuCloudKitEnvironment`, set per
/// build configuration; CloudKit can't report it at run time).
public enum CloudEnvironment: String, Sendable, Equatable {
    case development, production

    /// This build's environment; development when the key is missing (tests, previews).
    public static var current: CloudEnvironment {
        let value = Bundle.main.object(forInfoDictionaryKey: "TokuCloudKitEnvironment") as? String
        return value.flatMap(CloudEnvironment.init(rawValue:)) ?? .development
    }
}

/// The iCloud account status, as `EnrollmentEvent.account` reports it.
public enum ICloudAccountStatus: Equatable, Sendable {
    /// Signed in; the opaque CloudKit user record name.
    case available(accountID: String)
    case noAccount, restricted, temporarilyUnavailable
}

/// The result of looking at the account's private database.
public enum RemoteLook: Equatable, Sendable {
    /// A completed look found no toku library.
    case none
    case library(id: UUID, checkValue: String)
    /// The look didn't complete (network, quota, partial): never treated as `.none`.
    case failed
}

/// The result of the atomic create-if-absent of the library marker.
public enum CreateResult: Equatable, Sendable {
    case created
    /// Another device created a library first.
    case exists(id: UUID, checkValue: String)
    case failed
}

/// Reads, stores, and deletes the sync key's iCloud Keychain item for (environment, library).
public protocol SyncKeyStore: Sendable {
    func key(environment: CloudEnvironment, libraryID: UUID) throws -> SyncKeyHandle?
    func store(_ key: SyncKeyHandle, environment: CloudEnvironment, libraryID: UUID) throws
    func delete(environment: CloudEnvironment, libraryID: UUID) throws
}

/// The iCloud account the app's CloudKit container sees.
public protocol ICloudAccountObserver: Sendable {
    func status() async -> ICloudAccountStatus
    /// Emits when the account changes (`CKAccountChanged`); the driver sends `refresh`.
    var changes: AsyncStream<Void> { get }
}

/// The toku library marker in the account's private database (#275 implements it).
public protocol RemoteLibraryDirectory: Sendable {
    func look() async -> RemoteLook
    func create(libraryID: UUID, checkValue: String) async -> CreateResult
}
