import Foundation
import Security

/// The sync key's iCloud Keychain item (#273; data-model.md "Keychain item", research R6): one
/// synchronizable generic-password item per (environment, library) in the app's access group.
///
/// Only for signed builds: unsigned simulator and ad-hoc Mac builds have no Keychain access
/// group, so tests use a fake. Errors never contain key material.
public struct KeychainSyncKeyStore: SyncKeyStore {
    public enum Failure: Error, Equatable {
        /// The Security framework refused the call (`OSStatus`).
        case keychain(OSStatus)
    }

    static let service = "com.kafkade.toku.sync-key"
    /// `$(AppIdentifierPrefix)com.kafkade.toku`; nil uses the app's default access group.
    private let accessGroup: String?

    public init(accessGroup: String? = nil) {
        self.accessGroup = accessGroup
    }

    private func query(_ environment: CloudEnvironment, _ libraryID: UUID) -> [String: Any] {
        var query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: "\(environment.rawValue):\(libraryID.uuidString.lowercased())",
            // Required on every query, or synchronizable items aren't found (research R6).
            kSecAttrSynchronizable as String: kCFBooleanTrue as Any,
            kSecUseDataProtectionKeychain as String: true,
        ]
        if let accessGroup {
            query[kSecAttrAccessGroup as String] = accessGroup
        }
        return query
    }

    public func key(environment: CloudEnvironment, libraryID: UUID) throws -> SyncKeyHandle? {
        var lookup = query(environment, libraryID)
        lookup[kSecReturnData as String] = true
        lookup[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(lookup as CFDictionary, &result)
        switch status {
        case errSecSuccess:
            guard let data = result as? Data else { throw Failure.keychain(errSecDecode) }
            return try SyncKeyHandle(bytes: data)
        case errSecItemNotFound:
            return nil
        default:
            throw Failure.keychain(status)
        }
    }

    public func store(_ key: SyncKeyHandle, environment: CloudEnvironment, libraryID: UUID) throws {
        try key.withExportedBytes { bytes in
            var add = query(environment, libraryID)
            add[kSecValueData as String] = bytes
            add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlock
            add[kSecAttrLabel as String] = "toku sync key"
            var status = SecItemAdd(add as CFDictionary, nil)
            if status == errSecDuplicateItem {
                status = SecItemUpdate(
                    query(environment, libraryID) as CFDictionary,
                    [kSecValueData as String: bytes] as CFDictionary)
            }
            guard status == errSecSuccess else { throw Failure.keychain(status) }
        }
    }

    public func delete(environment: CloudEnvironment, libraryID: UUID) throws {
        let status = SecItemDelete(query(environment, libraryID) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw Failure.keychain(status)
        }
    }
}
