import Foundation

/// Runs sync enrollment (#273): applies events to the core's state machine, performs the
/// actions it returns through the platform services, and reports each result back as the next
/// event. It makes no decision of its own (FR-017): whether to create, join, wait, or pause is
/// always the core's answer.
@MainActor
public final class EnrollmentDriver: ObservableObject {
    /// The latest state, reason, and the reader's choices.
    @Published public private(set) var status: EnrollmentStatus
    /// The last call into the core that failed (the state is unchanged when this is set).
    @Published public private(set) var lastError: String?
    /// Why the last typed kit couldn't be read (a typo, a newer format, or not a kit); nil after
    /// a kit that decodes. The core never saw it, so nothing changed (FR-007).
    @Published public private(set) var kitProblem: RecoveryKitError?

    /// Called for `show_kit`: present the recovery kit (shown once, until confirmed).
    public var onShowKit: (() -> Void)?
    /// Called for `start_sync` / `stop_sync` (#274/#275 wire them to the transport).
    public var onStartSync: (() -> Void)?
    public var onStopSync: (() -> Void)?

    private let ffi: TokuFFI
    private let keyStore: SyncKeyStore
    private let account: ICloudAccountObserver
    private let remote: RemoteLibraryDirectory
    private let environment: CloudEnvironment
    private var accountChanges: Task<Void, Never>?

    public init(
        ffi: TokuFFI,
        keyStore: SyncKeyStore,
        account: ICloudAccountObserver,
        remote: RemoteLibraryDirectory,
        environment: CloudEnvironment = .current
    ) throws {
        self.ffi = ffi
        self.keyStore = keyStore
        self.account = account
        self.remote = remote
        self.environment = environment
        self.status = try ffi.enrollmentState()
    }

    deinit {
        accountChanges?.cancel()
    }

    // MARK: - The reader's actions and lifecycle

    public func turnOn() async { await send(.turnOn) }
    public func turnOff() async { await send(.turnOff) }
    public func confirmKit() async { await send(.kitConfirmed) }
    public func startNewLibrary() async { await send(.startNewLibrary) }

    /// On launch, on returning to the foreground, and when the account changes: look again
    /// (a key may have arrived, the account may have changed). Does nothing while sync is off.
    public func refresh() async { await send(.refresh) }

    /// The reader typed a recovery kit: decode it here, so a typo is reported without touching
    /// iCloud or the Keychain; otherwise hand the key to the core, which verifies it against the
    /// library before storing it (FR-006).
    public func submitKit(_ code: String) async {
        let key: SyncKeyHandle
        do {
            key = try TokuFFI.decodeRecoveryKit(code)
        } catch let problem as RecoveryKitError {
            kitProblem = problem
            return
        } catch {
            lastError = String(describing: error)
            return
        }
        kitProblem = nil
        await send(.kitEntered, key: key)
    }

    /// On launch: look again, then refresh on every account change.
    public func start() async {
        observeAccountChanges()
        await refresh()
    }

    /// Send `refresh` whenever the iCloud account changes, until the driver goes away.
    public func observeAccountChanges() {
        accountChanges?.cancel()
        let changes = account.changes
        accountChanges = Task { [weak self] in
            for await _ in changes {
                await self?.refresh()
            }
        }
    }

    // MARK: - The loop

    /// Apply `event`, run the returned actions in order, and feed their results back.
    func send(_ event: EnrollmentEvent, key: SyncKeyHandle? = nil) async {
        var pending: [(EnrollmentEvent, SyncKeyHandle?)] = [(event, key)]
        while !pending.isEmpty {
            let (next, nextKey) = pending.removeFirst()
            let applied: EnrollmentStatus
            do {
                applied = try ffi.applyEnrollment(next, key: nextKey)
            } catch {
                lastError = String(describing: error)
                return
            }
            lastError = nil
            status = applied
            var results: [(EnrollmentEvent, SyncKeyHandle?)] = []
            for action in applied.actions ?? [] {
                if let result = await run(action) {
                    results.append(result)
                }
            }
            pending.insert(contentsOf: results, at: 0)
        }
    }

    /// Perform one action; its result, if it has one, as the next event.
    private func run(_ action: EnrollmentAction) async -> (EnrollmentEvent, SyncKeyHandle?)? {
        switch action {
        case .checkAccount:
            let event: EnrollmentEvent.Account
            switch await account.status() {
            case .available(let id): event = .available(accountID: id, environment: environment)
            case .noAccount: event = .noAccount
            case .restricted: event = .restricted
            case .temporarilyUnavailable: event = .temporarilyUnavailable
            }
            return (.account(event), nil)
        case .lookRemote:
            return (.remote(await remote.look()), nil)
        case .lookupKey(let libraryID):
            do {
                if let key = try keyStore.key(environment: environment, libraryID: libraryID) {
                    return (.keychain(.found), key)
                }
                return (.keychain(.notFound), nil)
            } catch {
                return (.keychain(.failed), nil)
            }
        case .storeKey(let libraryID):
            do {
                guard let key = try ffi.enrollmentKey() else { return (.keyStored(succeeded: false), nil) }
                try keyStore.store(key, environment: environment, libraryID: libraryID)
                return (.keyStored(succeeded: true), nil)
            } catch {
                return (.keyStored(succeeded: false), nil)
            }
        case .createRemote(let libraryID, let checkValue):
            return (.created(await remote.create(libraryID: libraryID, checkValue: checkValue)), nil)
        case .deleteKey(let libraryID):
            try? keyStore.delete(environment: environment, libraryID: libraryID)
            return nil
        case .showKit:
            onShowKit?()
            return nil
        case .startSync:
            onStartSync?()
            return nil
        case .stopSync:
            onStopSync?()
            return nil
        }
    }
}
