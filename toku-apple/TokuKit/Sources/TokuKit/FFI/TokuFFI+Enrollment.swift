import CTokuFFI
import Foundation

// Sync enrollment over the FFI (#273; specs/002-sync-key-enrollment/contracts/enrollment-ffi.md).

/// Where a library is in sync enrollment.
public enum EnrollmentState: String, Decodable, Sendable {
    case off, checking, creating
    case awaitingKitConfirmation = "awaiting_kit_confirmation"
    case enrolled
    case awaitingKey = "awaiting_key"
    case joinRefused = "join_refused"
    case paused
}

/// Why the library is where it is (stable identifiers the app puts into words).
public enum EnrollmentReason: String, Decodable, Sendable {
    case notEnrolled = "not_enrolled"
    case checking
    case icloudUnreachable = "icloud_unreachable"
    case creating
    case confirmKit = "confirm_kit"
    case syncing
    case waitingForKey = "waiting_for_key"
    case keyBelongsToOtherLibrary = "key_belongs_to_other_library"
    case kitTypo = "kit_typo"
    case kitNewerVersion = "kit_newer_version"
    case kitWrongLibrary = "kit_wrong_library"
    case libraryHasBooks = "library_has_books"
    case accountUnavailable = "account_unavailable"
    case accountChanged = "account_changed"
    case libraryMissing = "library_missing"
    case keychainFailed = "keychain_failed"
}

/// What the reader can do now.
public enum EnrollmentUserAction: String, Decodable, Sendable {
    case turnOn = "turn_on"
    case turnOff = "turn_off"
    case enterKit = "enter_kit"
    case confirmKit = "confirm_kit"
    case startNewLibrary = "start_new_library"
    case retry
}

/// What the app must do next; each result goes back as an `EnrollmentEvent`.
public enum EnrollmentAction: Decodable, Equatable, Sendable {
    case checkAccount
    case lookRemote
    case lookupKey(libraryID: UUID)
    case storeKey(libraryID: UUID)
    case createRemote(libraryID: UUID, checkValue: String)
    case deleteKey(libraryID: UUID)
    case showKit
    case startSync
    case stopSync

    private enum Keys: String, CodingKey {
        case type, libraryId, checkValue
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        switch try c.decode(String.self, forKey: .type) {
        case "check_account": self = .checkAccount
        case "look_remote": self = .lookRemote
        case "lookup_key": self = .lookupKey(libraryID: try c.decode(UUID.self, forKey: .libraryId))
        case "store_key": self = .storeKey(libraryID: try c.decode(UUID.self, forKey: .libraryId))
        case "create_remote":
            self = .createRemote(
                libraryID: try c.decode(UUID.self, forKey: .libraryId),
                checkValue: try c.decode(String.self, forKey: .checkValue))
        case "delete_key": self = .deleteKey(libraryID: try c.decode(UUID.self, forKey: .libraryId))
        case "show_kit": self = .showKit
        case "start_sync": self = .startSync
        case "stop_sync": self = .stopSync
        case let other:
            throw DecodingError.dataCorruptedError(
                forKey: .type, in: c, debugDescription: "unknown enrollment action \(other)")
        }
    }
}

/// The state after `enrollmentState` or `applyEnrollment`.
public struct EnrollmentStatus: Decodable, Sendable {
    public let state: EnrollmentState
    public let libraryId: UUID?
    public let reason: EnrollmentReason
    public let userActions: [EnrollmentUserAction]
    /// Only from `applyEnrollment`: the actions to perform, in order.
    public let actions: [EnrollmentAction]?
}

/// What the app observed or what the reader did.
public enum EnrollmentEvent: Encodable, Equatable, Sendable {
    public enum Account: Equatable, Sendable {
        case available(accountID: String, environment: CloudEnvironment)
        case noAccount, restricted, temporarilyUnavailable
    }

    case turnOn
    case account(Account)
    case remote(RemoteLook)
    /// A Keychain read; `.found` comes with the key passed beside the event.
    case keychain(KeychainLookup)
    case keyStored(succeeded: Bool)
    case created(CreateResult)
    /// A decoded recovery kit; its key is passed beside the event.
    case kitEntered
    case kitConfirmed
    case startNewLibrary
    case turnOff
    case refresh

    public enum KeychainLookup: String, Sendable {
        case found, notFound = "not_found", failed
    }

    private enum Keys: String, CodingKey {
        case type, status, accountId = "account_id", environment, result
        case libraryId = "library_id", checkValue = "check_value"
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .turnOn: try c.encode("turn_on", forKey: .type)
        case .account(let account):
            try c.encode("account", forKey: .type)
            switch account {
            case .available(let id, let environment):
                try c.encode("available", forKey: .status)
                try c.encode(id, forKey: .accountId)
                try c.encode(environment.rawValue, forKey: .environment)
            case .noAccount: try c.encode("no_account", forKey: .status)
            case .restricted: try c.encode("restricted", forKey: .status)
            case .temporarilyUnavailable: try c.encode("temporarily_unavailable", forKey: .status)
            }
        case .remote(let look):
            try c.encode("remote", forKey: .type)
            switch look {
            case .none: try c.encode("none", forKey: .result)
            case .failed: try c.encode("failed", forKey: .result)
            case .library(let id, let checkValue):
                try c.encode("library", forKey: .result)
                try c.encode(id.uuidString.lowercased(), forKey: .libraryId)
                try c.encode(checkValue, forKey: .checkValue)
            }
        case .keychain(let lookup):
            try c.encode("keychain", forKey: .type)
            try c.encode(lookup.rawValue, forKey: .result)
        case .keyStored(let succeeded):
            try c.encode("key_stored", forKey: .type)
            try c.encode(succeeded ? "ok" : "failed", forKey: .result)
        case .created(let result):
            try c.encode("created", forKey: .type)
            switch result {
            case .created: try c.encode("created", forKey: .result)
            case .failed: try c.encode("failed", forKey: .result)
            case .exists(let id, let checkValue):
                try c.encode("exists", forKey: .result)
                try c.encode(id.uuidString.lowercased(), forKey: .libraryId)
                try c.encode(checkValue, forKey: .checkValue)
            }
        case .kitEntered: try c.encode("kit_entered", forKey: .type)
        case .kitConfirmed: try c.encode("kit_confirmed", forKey: .type)
        case .startNewLibrary: try c.encode("start_new_library", forKey: .type)
        case .turnOff: try c.encode("turn_off", forKey: .type)
        case .refresh: try c.encode("refresh", forKey: .type)
        }
    }
}

extension TokuFFI {
    /// Where this library is in sync enrollment.
    public func enrollmentState() throws -> EnrollmentStatus {
        try perform {
            var out: UnsafeMutablePointer<CChar>?
            try TokuFFI.check(toku_enrollment_state(db, &out))
            return try Self.decodeEnrollment(out)
        }
    }

    /// Apply one event (with the key it came with, if any) and return the new state and the
    /// actions to perform next.
    public func applyEnrollment(
        _ event: EnrollmentEvent, key: SyncKeyHandle? = nil
    ) throws -> EnrollmentStatus {
        let json = String(decoding: try JSONEncoder().encode(event), as: UTF8.self)
        return try perform {
            var out: UnsafeMutablePointer<CChar>?
            try TokuFFI.check(json.withCString { toku_enrollment_apply(db, $0, key?.pointer, &out) })
            return try Self.decodeEnrollment(out)
        }
    }

    /// The key the core holds for this library (a new library's key, or the adopted one), or
    /// nil when none is held.
    public func enrollmentKey() throws -> SyncKeyHandle? {
        try perform {
            var out: OpaquePointer?
            let status = toku_enrollment_key(db, &out)
            if status == TOKU_STATUS_ERROR_NOT_FOUND { return nil }
            try TokuFFI.check(status)
            return out.map(SyncKeyHandle.init)
        }
    }

    private static func decodeEnrollment(_ out: UnsafeMutablePointer<CChar>?) throws -> EnrollmentStatus {
        defer { toku_free_string(out) }
        guard let out else { throw TokuError.nullPointer }
        return try JSONDecoder.toku.decode(
            EnrollmentStatus.self, from: Data(String(cString: out).utf8))
    }
}

// MARK: - Recovery kit

/// The recovery kit as rendered for the reader (shown once, until confirmed).
public struct RecoveryKit: Decodable, Equatable, Sendable {
    /// The code the reader types on a new device (`TKS1-…`).
    public let code: String
    /// The library's short id, to tell kits apart.
    public let libraryShortId: String
    /// The creation date (`YYYY-MM-DD`).
    public let createdAt: String
    /// The whole kit as plain text or HTML.
    public let document: String
}

/// Why a typed recovery kit was refused.
public struct RecoveryKitError: Error, Decodable, Equatable, Sendable {
    public enum Kind: String, Decodable, Sendable {
        case typo = "kit_typo"
        case newerVersion = "kit_newer_version"
        case notAKit = "not_a_kit"
    }

    public let error: Kind
    /// The 1-based group of five with the typo, when it can be pinned down.
    public let group: Int?
    /// A message for the reader.
    public let message: String
}

extension RecoveryKitError {
    /// The reason to show: something that isn't a kit reads as a typo.
    public var reason: EnrollmentReason {
        error == .newerVersion ? .kitNewerVersion : .kitTypo
    }
}

extension TokuFFI {
    public enum KitFormat: String, Sendable { case text, html }

    /// Render the kit for `key`. Only while the library waits for the reader to confirm they
    /// kept it; afterwards it throws (the kit is shown once).
    public func renderRecoveryKit(key: SyncKeyHandle, format: KitFormat = .text) throws -> RecoveryKit {
        try perform {
            var out: UnsafeMutablePointer<CChar>?
            try TokuFFI.check(format.rawValue.withCString {
                toku_recovery_kit_render(key.pointer, db, $0, &out)
            })
            defer { toku_free_string(out) }
            guard let out else { throw TokuError.nullPointer }
            return try JSONDecoder.toku.decode(RecoveryKit.self, from: Data(String(cString: out).utf8))
        }
    }

    /// Decode a typed kit into a key. Throws `RecoveryKitError` for a typo, a newer format, or
    /// something that isn't a kit.
    public static func decodeRecoveryKit(_ code: String) throws -> SyncKeyHandle {
        var key: OpaquePointer?
        var out: UnsafeMutablePointer<CChar>?
        let status = code.withCString { toku_recovery_kit_decode($0, &key, &out) }
        if status == TOKU_STATUS_ERROR_INVALID_ARGUMENT, let out {
            defer { toku_free_string(out) }
            throw try JSONDecoder().decode(RecoveryKitError.self, from: Data(String(cString: out).utf8))
        }
        try check(status)
        guard let key else { throw TokuError.nullPointer }
        return SyncKeyHandle(key)
    }
}
