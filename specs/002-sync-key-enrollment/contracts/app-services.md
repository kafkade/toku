# Contract: what the app provides to enrollment

Swift protocols in TokuKit (`Sources/TokuKit/Sync/`). This feature ships each protocol, an
in-memory fake, and the `EnrollmentDriver` that runs the core's actions through them. Real
implementations: `KeychainSyncKeyStore` here (used only in signed builds); the CloudKit account
observer and remote directory in #275.

```swift
protocol SyncKeyStore {
    /// Reads the key for (environment, library). nil when absent.
    func key(environment: CloudEnvironment, libraryID: UUID) throws -> SyncKeyHandle?
    func store(_ key: SyncKeyHandle, environment: CloudEnvironment, libraryID: UUID) throws
    func delete(environment: CloudEnvironment, libraryID: UUID) throws
}

protocol ICloudAccountObserver {
    /// Current status; `.available` carries the opaque CloudKit user record name.
    func status() async -> AccountStatus          // available(id) | noAccount | restricted | temporarilyUnavailable
    var changes: AsyncStream<Void> { get }        // CKAccountChanged → refresh
}

protocol RemoteLibraryDirectory {
    /// A completed look: `.none` only when the private database answered that no toku library
    /// exists. Network, quota, or partial failures are `.failed`, never `.none` (FR-003).
    func look() async -> RemoteLook               // none | library(id, checkValue) | failed
    /// Atomic create-if-absent of the library marker (library id + check value).
    func create(libraryID: UUID, checkValue: String) async -> CreateResult  // created | exists(id, checkValue) | failed
}
```

## Requirements on the #275 implementations

- `look()` and `create` are scoped to the bound container environment; the marker is one record
  with a fixed name in a custom zone, saved with "if not exists" semantics so two devices can't
  both create it.
- The marker holds only the library id and the check value (non-secret), plus format versions.
- `status()` uses `CKContainer.accountStatus()` and `userRecordID()`; `changes` emits on
  `CKAccountChanged`.
- None of these calls run in unsigned or ad-hoc test builds; tests use the fakes.
