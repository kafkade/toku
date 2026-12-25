import SwiftUI
import TokuKit
import TokuKitUI
#if DEBUG
@_spi(Testing) import TokuKit
#endif

/// Entry point for the toku app on iPhone and Mac.
@main
struct TokuApp: App {
    @StateObject private var appState = AppState()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            ContentView()
                .environmentObject(appState)
                #if os(macOS)
                // Covers the sidebar at its widest (260), the screen at its narrowest (380), and
                // the book pane (340): the split view doesn't narrow the sidebar to make room, and
                // a narrower window ran the pane past the window's edge. Fits a 1024-point screen.
                .frame(minWidth: 984, minHeight: 500)
                #endif
        }
        #if os(macOS)
        .commands {
            TokuCommands()
        }
        .defaultSize(width: 1100, height: 700)
        #endif
        .onChange(of: scenePhase) { _, newPhase in
            if newPhase == .background || newPhase == .inactive {
                appState.performBackgroundSync()
            } else if newPhase == .active {
                appState.coverStore?.wake()
            }
        }

        #if os(macOS)
        Settings {
            SettingsView()
                .environmentObject(appState)
        }
        #endif
    }
}

/// Whether launch offers to bring over the earlier Mac beta's library (R-14).
enum LegacyMigrationPolicy: Equatable {
    case disabled
    /// Offer it, preselecting `legacyFolder` in the open panel (macOS only).
    case offer(legacyFolder: URL)
}

/// What the app shows at launch.
enum LaunchState: Equatable {
    /// A library is open (or failed to open; see `errorMessage`).
    case ready
    /// Mac: bring the earlier library or start empty. No library is open.
    case chooseLegacyMigration(reason: String?)
}

/// App-level state: the open library and the view models that use it.
@MainActor
final class AppState: ObservableObject {
    private(set) var ffi: TokuFFI?
    /// Covers for the open library (R-06).
    private(set) var coverStore: CoverStore?
    /// Directory holding `library.db` (and sync configuration).
    let dataDirectory: URL
    let legacyMigration: LegacyMigrationPolicy
    @Published private(set) var launchState: LaunchState = .ready
    @Published var libraryVM: LibraryViewModel?
    @Published var statsVM: StatsViewModel?
    /// The Reading screen (books being read, newest Want to Read, this year's finishes).
    @Published var readingVM: ReadingNowViewModel?
    /// The last change to the library, from any screen or sheet: open book screens reload
    /// their detail when it may concern them, so a quick log or an abandon elsewhere is never
    /// shown stale. The screen that made the change has already reloaded and skips it.
    @Published private(set) var lastChange = LibraryChange()

    struct LibraryChange: Equatable {
        var revision = 0
        /// The book changed, or nil for many (an import, a sync).
        var bookID: String?
        /// The book screen's model that made the change (it already shows it).
        var origin: ObjectIdentifier?
    }
    @Published var importVM: ImportViewModel?
    @Published var syncVM: SyncViewModel?
    @Published var errorMessage: String?
    /// The library file is missing although one was created before; the user may explicitly
    /// start a new empty library (it is never recreated silently).
    @Published private(set) var libraryFileMissing = false
    /// A migration is running (guards every window's buttons).
    @Published private(set) var isMigrating = false
    /// Add-book screens open in any window, by presentation.
    private var addPresentations = Set<UUID>()
    /// Adds being saved (each from just before it starts until it has committed or failed,
    /// even if its screen has gone).
    private var addSavesInProgress = 0
    /// A book is being added: the earlier-library command (which needs the library to stay
    /// empty) waits until this is false.
    var isAddingBook: Bool { !addPresentations.isEmpty || addSavesInProgress > 0 }

    /// Backup, restore, and export (R-12). Kept across library reopens, so a restore's progress
    /// stays on screen while the library is replaced.
    private(set) lazy var backupVM: BackupViewModel = makeBackupViewModel()
    /// A restored library was found installed at launch: commit it once it has opened.
    private var restoreToCommit = false
    /// Shown after a restore replaced the library (the iPhone's tabs start over then, so the
    /// backup screen's own confirmation isn't on screen).
    @Published var restoreNotice: String?

    init(
        dataDirectory: URL = AppState.defaultDataDirectory(),
        legacyMigration: LegacyMigrationPolicy = AppState.defaultLegacyMigrationPolicy()
    ) {
        self.dataDirectory = dataDirectory
        self.legacyMigration = legacyMigration
        do {
            try AppState.prepare(dataDirectory)
        } catch {
            self.errorMessage = "Failed to open the library: \(error.localizedDescription)"
            return
        }
        launch()
    }

    /// Decide what to open at launch (or on "Try Again").
    func launch() {
        errorMessage = nil
        libraryFileMissing = false
        // Finish or undo a restore that was interrupted, before anything opens the library.
        do {
            let recovery = try TokuFFI.recoverRestore(libraryPath: libraryPath)
            restoreToCommit = recovery == .installed
        } catch {
            errorMessage = "An earlier restore couldn't be finished: \(error.localizedDescription)"
            return
        }
        #if os(macOS)
        if case .offer = legacyMigration {
            launchWithLegacyMigration()
            return
        }
        #endif
        #if DEBUG
        if let failure = seedDemoLibraryIfRequested() {
            errorMessage = failure
            return
        }
        #endif
        if FileManager.default.fileExists(atPath: AppState.databasePath(in: dataDirectory)) {
            openLibrary(create: false)
        } else if FileManager.default.fileExists(atPath: initializedMarkerURL.path) {
            libraryFileMissing = true
            errorMessage = "Your library file is missing from \(dataDirectory.path). "
                + "Nothing was created or deleted."
        } else {
            // Fresh install (R-01).
            openLibrary(create: true)
        }
    }

    /// Explicitly start a new, empty library after the old file went missing.
    func startNewLibrary() {
        openLibrary(create: true)
    }

    /// Written after the first successful open, so a later missing file is reported.
    var initializedMarkerURL: URL { dataDirectory.appendingPathComponent(".library-initialized") }

    /// Open the library and build the view models. `create` is only passed for an explicitly
    /// authorized fresh library; otherwise a missing file is reported, never replaced.
    /// `beforeShowing` runs after the file opened and before any view model exists (so nothing
    /// can edit it yet); if it throws, the library is closed and the error shown.
    @discardableResult
    func openLibrary(create: Bool, beforeShowing: ((TokuFFI) throws -> Void)? = nil) -> Bool {
        let path = AppState.databasePath(in: dataDirectory)
        do {
            if create { try AppState.setAsideOrphanSidecars(of: URL(fileURLWithPath: path)) }
            let ffi = try makeFFI(path: path, create: create)
            do {
                try beforeShowing?(ffi)
            } catch {
                ffi.close()
                throw error
            }
            if !FileManager.default.fileExists(atPath: initializedMarkerURL.path) {
                try? Data().write(to: initializedMarkerURL)
            }
            self.ffi = ffi
            coverStore?.close()
            coverStore = makeCoverStore(ffi)
            let libraryVM = LibraryViewModel(ffi: ffi)
            self.libraryVM = libraryVM
            self.statsVM = StatsViewModel(ffi: ffi)
            let readingVM = ReadingNowViewModel(ffi: ffi)
            self.readingVM = readingVM
            readingVM.load()
            // App state owns the post-import refresh so it happens even if the
            // import screen has been left.
            let statsVM = self.statsVM
            let importVM = ImportViewModel(ffi: ffi, onLibraryChanged: { [weak self] in
                self?.refreshAfterReadingChange()
            })
            #if DEBUG
            importVM.pickedFileOverride = uiTestImportFile()
            #endif
            self.importVM = importVM
            self.syncVM = SyncViewModel(ffi: ffi)
            self.errorMessage = nil
            self.libraryFileMissing = false
            self.launchState = .ready
            if restoreToCommit {
                restoreToCommit = false
                // If this fails, the next launch finishes it.
                try? TokuFFI.commitRestore(libraryPath: path)
            }
            return true
        } catch {
            self.ffi = nil
            coverStore?.close()
            coverStore = nil
            if restoreToCommit {
                // The restored library found at launch doesn't open: put the previous one back.
                restoreToCommit = false
                if (try? TokuFFI.rollbackRestore(libraryPath: path)) != nil {
                    return openLibrary(create: create, beforeShowing: beforeShowing)
                }
            }
            self.errorMessage = "Failed to open the library: \(error.localizedDescription)"
            self.launchState = .ready
            return false
        }
    }

    var libraryPath: String { AppState.databasePath(in: dataDirectory) }

    // MARK: - Backup and restore

    private func makeBackupViewModel() -> BackupViewModel {
        let viewModel = BackupViewModel(libraryPath: libraryPath) { [weak self] in self?.ffi }
        viewModel.install = { [weak self] staged in
            guard let self else { return }
            try await self.installRestore(staged)
        }
        #if DEBUG
        if isUITestLibrary() {
            viewModel.testFolder = dataDirectory.appendingPathComponent("test-files")
        }
        #endif
        return viewModel
    }

    /// Replace the library with a verified staged restore: close it, swap the files, reopen.
    /// If anything fails, the previous library is put back and reopened.
    func installRestore(_ staged: StagedRestore) async throws {
        guard launchState == .ready, ffi != nil, !isMigrating else {
            throw TokuError.invalid("The library isn't open.")
        }
        guard !isAddingBook else { throw TokuError.invalid("Finish adding the book first.") }
        guard importVM?.isBusy != true else {
            throw TokuError.invalid("Wait for the import to finish.")
        }
        guard !backupVM.isBackingUp, !backupVM.isExporting else {
            throw TokuError.invalid("Wait for the backup or export to finish.")
        }
        let path = libraryPath
        closeLibrary()
        do {
            try await Task.detached(priority: .userInitiated) {
                try TokuFFI.installRestore(libraryPath: path)
            }.value
        } catch {
            openLibrary(create: false)
            throw error
        }
        guard openLibrary(create: false) else {
            let reason = errorMessage ?? "it didn't open"
            closeLibrary()
            try? TokuFFI.rollbackRestore(libraryPath: path)
            openLibrary(create: false)
            throw TokuError.invalid("The restored library didn't open (\(reason)).")
        }
        // If this fails, the next launch finishes it.
        try? TokuFFI.commitRestore(libraryPath: path)
        let books = staged.counts.books == 1 ? "1 book" : "\(staged.counts.books) books"
        restoreNotice =
            "Your library now has the backup's \(books). Sync is off; turn it on again in Settings to use it."
    }

    private func makeFFI(path: String, create: Bool) throws -> TokuFFI {
        #if DEBUG
        if isUITestLibrary(),
            let stub = UITestMetadataStub.make(
                ProcessInfo.processInfo.environment[UITestMetadataStub.environmentKey])
        {
            return try TokuFFI(path: path, existingOnly: !create, metadataStub: stub)
        }
        #endif
        return create ? try TokuFFI(path: path) : try TokuFFI(existingPath: path)
    }

    /// Before creating `library.db`, move leftover `-wal`/`-shm` files (from a library that is
    /// gone) aside so SQLite can't replay them into the new library. Nothing is deleted.
    nonisolated static func setAsideOrphanSidecars(of library: URL) throws {
        let fm = FileManager.default
        guard !fm.fileExists(atPath: library.path) else { return }
        let orphans = ["-wal", "-shm"].map { URL(fileURLWithPath: library.path + $0) }
            .filter { fm.fileExists(atPath: $0.path) }
        guard !orphans.isEmpty else { return }
        let folder = library.deletingLastPathComponent()
            .appendingPathComponent("orphaned-\(UUID().uuidString)", isDirectory: true)
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        for url in orphans {
            try fm.moveItem(at: url, to: folder.appendingPathComponent(url.lastPathComponent))
        }
    }

    /// Close the library and drop the view models (not the backup view model).
    private func closeLibrary() {
        libraryVM = nil
        statsVM = nil
        readingVM = nil
        importVM = nil
        syncVM = nil
        coverStore?.close()
        coverStore = nil
        ffi?.close()
        ffi = nil
    }

    #if os(macOS)
    var migrator: LegacyLibraryMigrator { LegacyLibraryMigrator(dataDirectory: dataDirectory) }

    /// Resolve an interrupted migration, then open the library or show the choice. Holds the
    /// data-directory lock throughout.
    private func launchWithLegacyMigration() {
        let lock: LegacyLibraryMigrator.MigrationLock
        do {
            lock = try migrator.acquireLock()
        } catch {
            errorMessage = error.localizedDescription
            return
        }
        defer { withExtendedLifetime(lock) {} }
        do {
            switch try migrator.resolvePendingMigration(holding: lock) {
            case .installed(let report):
                // Commit before showing it; on failure the journal stays and Try Again retries.
                openLibrary(create: false) { _ in try self.migrator.commit(report) }
                return
            case .none, .rolledBack:
                break
            }
        } catch {
            errorMessage = error.localizedDescription
            return
        }
        switch migrator.launchDecision() {
        case .openExisting:
            openLibrary(create: false)
        case .choose(let reason):
            let missing =
                reason == nil && FileManager.default.fileExists(atPath: initializedMarkerURL.path)
                ? "Your library file is missing from \(dataDirectory.path). "
                    + "Nothing was created or deleted."
                : nil
            launchState = .chooseLegacyMigration(reason: reason ?? missing)
        }
    }

    /// "Start with an empty library": open the existing empty library, or create one.
    func startWithEmptyLibrary() {
        guard !isMigrating else { return }
        let lock: LegacyLibraryMigrator.MigrationLock
        do {
            lock = try migrator.acquireLock()
        } catch {
            legacyMigrationNotice = error.localizedDescription
            return
        }
        defer { withExtendedLifetime(lock) {} }
        // Another window or instance may have migrated (or crashed mid-way) since this choice
        // screen appeared: settle that first, and only start empty if that is still the choice.
        do {
            switch try migrator.resolvePendingMigration(holding: lock) {
            case .installed(let report):
                openLibrary(create: false) { _ in try self.migrator.commit(report) }
                return
            case .none, .rolledBack:
                break
            }
        } catch {
            errorMessage = error.localizedDescription
            launchState = .ready
            return
        }
        guard case .choose = migrator.launchDecision() else {
            openLibrary(create: false)
            return
        }
        let exists = FileManager.default.fileExists(atPath: AppState.databasePath(in: dataDirectory))
        openLibrary(create: !exists) { _ in
            try self.migrator.writeMarker(.init(outcome: .declined, date: Date()))
        }
    }

    /// Move the earlier library in `folder` into this app, then open it. Runs the file work off
    /// the main thread and holds the data-directory lock until the library is committed and
    /// shown; the library must not be open (it isn't on the choice screen).
    func migrateLegacyLibrary(
        from folder: URL, using migrator: LegacyLibraryMigrator? = nil
    ) async throws -> LegacyLibraryMigrator.Report {
        let migrator = migrator ?? self.migrator
        guard ffi == nil else { throw LegacyLibraryMigrator.MigrationError.destinationNotEmpty }
        guard !isMigrating else { throw LegacyLibraryMigrator.MigrationError.alreadyInProgress }
        isMigrating = true
        defer { isMigrating = false }
        let lock = try migrator.acquireLock()
        defer { withExtendedLifetime(lock) {} }
        let report = try await Task.detached(priority: .userInitiated) {
            let scoped = folder.startAccessingSecurityScopedResource()
            defer { if scoped { folder.stopAccessingSecurityScopedResource() } }
            return try migrator.migrate(from: folder, holding: lock)
        }.value
        // Installed and verified. Commit before showing it; if opening or committing fails,
        // the error screen offers Try Again, which finishes the pending migration.
        guard openLibrary(create: false, beforeShowing: { _ in try migrator.commit(report) })
        else {
            throw LegacyLibraryMigrator.MigrationError.interruptedMigrationNeedsAttention(
                errorMessage ?? "the moved library didn't open")
        }
        return report
    }

    /// Shown when the menu command can't offer the migration.
    @Published var legacyMigrationNotice: String?

    /// Menu command: if the open library is empty, close it and show the migration choice.
    func returnToLegacyMigrationChoice() {
        guard case .offer = legacyMigration, launchState == .ready else { return }
        guard !isAddingBook else {
            legacyMigrationNotice = "Finish adding the book first."
            return
        }
        let inspection = try? TokuFFI.inspectLibrary(
            atPath: AppState.databasePath(in: dataDirectory))
        guard let inspection, !inspection.hasUserData else {
            legacyMigrationNotice = LegacyLibraryMigrator.MigrationError.destinationNotEmpty
                .localizedDescription
            return
        }
        guard let lock = try? migrator.acquireLock() else {
            legacyMigrationNotice = LegacyLibraryMigrator.MigrationError.alreadyInProgress
                .localizedDescription
            return
        }
        defer { withExtendedLifetime(lock) {} }
        closeLibrary()
        errorMessage = nil
        try? migrator.removeMarker()
        launchState = .chooseLegacyMigration(reason: nil)
    }
    #endif

    /// After a reading change (status, progress, finish): refresh the library and statistics.
    func refreshAfterReadingChange(bookID: String? = nil, origin: AnyObject? = nil) {
        libraryVM?.loadBooks()
        libraryChangedElsewhere(bookID: bookID, origin: origin)
    }

    /// The library changed and the library list already refreshed itself (or will): refresh
    /// Reading, mark statistics stale, and tell open book screens.
    func libraryChangedElsewhere(bookID: String? = nil, origin: AnyObject? = nil) {
        readingVM?.load()
        statsVM?.libraryChanged()
        lastChange = LibraryChange(
            revision: lastChange.revision &+ 1, bookID: bookID,
            origin: origin.map(ObjectIdentifier.init))
    }

    // MARK: - Adding books

    /// A view model for an add-book screen, or nil when no library is open. Adds refresh the
    /// library and statistics, even if the screen has closed.
    func makeAddBookViewModel(mode: AddBookViewModel.Mode? = nil) -> AddBookViewModel? {
        guard let ffi else { return nil }
        let viewModel = AddBookViewModel(ffi: ffi, mode: mode) { [weak self] in
            self?.refreshAfterReadingChange()
        }
        viewModel.onSaveStarted = { [weak self] in
            self?.beginAddSave() ?? {}
        }
        viewModel.onBookAdded = { [weak self] bookID, book in
            self?.coverStore?.added(bookID: bookID, book: book)
        }
        return viewModel
    }

    // MARK: - Covers

    /// The cover cache: the caches directory (the system may purge it; covers are fetched
    /// again on view). UI-test libraries keep theirs next to the library.
    var coversDirectory: URL {
        #if DEBUG
        if isUITestLibrary() { return dataDirectory.appendingPathComponent("covers", isDirectory: true) }
        #endif
        let caches =
            FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return caches.appendingPathComponent("com.kafkade.toku/covers", isDirectory: true)
    }

    private static var coversConfigured = false

    private func makeCoverStore(_ ffi: TokuFFI) -> CoverStore {
        // Open Library throttling pauses, kept outside the cache and the library.
        if !Self.coversConfigured {
            Self.coversConfigured = true
            TokuFFI.configureCovers(
                statePath: dataDirectory.appendingPathComponent("provider-pauses.json").path)
        }
        let directory = coversDirectory
        DispatchQueue.global(qos: .utility).async {
            _ = try? ffi.pruneCovers(in: directory)
        }
        return CoverStore(ffi: ffi, directory: directory)
    }

    /// An add screen appeared (`id` identifies its presentation, so repeats are harmless).
    func beginAddFlow(_ id: UUID) { addPresentations.insert(id) }

    func endAddFlow(_ id: UUID) { addPresentations.remove(id) }

    /// A save is starting; call the returned closure (once) when it has finished.
    func beginAddSave() -> @MainActor () -> Void {
        addSavesInProgress += 1
        var ended = false
        return { [weak self] in
            guard !ended, let self else { return }
            ended = true
            self.addSavesInProgress = max(0, self.addSavesInProgress - 1)
        }
    }

    /// Run a best-effort sync at launch and refresh the library and stats if
    /// remote changes were applied. Safe to call when sync is not configured.
    func performLaunchSync() {
        syncVM?.syncOnLaunch { [weak self] pulledChanges in
            guard pulledChanges else { return }
            self?.refreshAfterReadingChange()
        }
    }

    /// Push pending local changes when the app moves to the background. Safe to
    /// call when sync is not configured (it becomes a no-op).
    func performBackgroundSync() {
        syncVM?.syncOnBackground()
    }

    // MARK: - Library location

    /// Environment variable that points the app at another data directory: an
    /// absolute path, or a bare name resolved inside the app's own temporary
    /// directory. Debug builds only; UI tests use it to launch against an empty,
    /// throwaway library.
    nonisolated static let dataDirectoryEnvironmentKey = "TOKU_DATA_DIR"

    #if DEBUG
    /// Environment variable (Debug builds) that seeds the shared demo fixture into a new
    /// library: `TOKU_FIXTURE=demo` (or `demo-small`: the same without most of its filler books, 20
    /// in all; or `large`: 1,000 generated books; or `perf`: 5,000 books and 50,000 progress
    /// entries, N-06). Only together with a bare-name `TOKU_DATA_DIR` (a folder in
    /// the app's own temporary directory), only when that library doesn't exist yet; never the
    /// real library, never on relaunch. UI tests use it.
    nonisolated static let fixtureEnvironmentKey = "TOKU_FIXTURE"

    /// Whether this is a throwaway UI-test library: a single "toku-uitest-…" folder directly in
    /// the app's temporary directory, named by `TOKU_DATA_DIR`. Test hooks (the demo fixture,
    /// the metadata stub) only apply to such a library.
    private func isUITestLibrary() -> Bool {
        let env = ProcessInfo.processInfo.environment
        let temp = FileManager.default.temporaryDirectory.standardizedFileURL
        guard let override = env[Self.dataDirectoryEnvironmentKey],
            override.hasPrefix("toku-uitest-"), !override.contains("/"),
            !override.contains("..")
        else { return false }
        return dataDirectory.standardizedFileURL
            == temp.appendingPathComponent(override, isDirectory: true).standardizedFileURL
    }

    /// Environment variable (Debug builds) with a Goodreads CSV, base64-encoded, that the import
    /// screen's "Choose…" picks instead of showing the system picker. Only for a UI-test library;
    /// the file is written inside it. UI tests use it: the iPhone app can't read the test
    /// runner's files, and the sandboxed Mac app can't read the repository.
    nonisolated static let importFileEnvironmentKey = "TOKU_IMPORT_CSV"

    /// The CSV from `TOKU_IMPORT_CSV`, written into the UI-test library (fixture-sized: at most
    /// 256 KB, well within what a launch environment can carry).
    private func uiTestImportFile() -> URL? {
        guard isUITestLibrary(),
            let encoded = ProcessInfo.processInfo.environment[Self.importFileEnvironmentKey],
            let data = Data(base64Encoded: encoded), data.count <= 256_000
        else { return nil }
        let url = dataDirectory.appendingPathComponent("goodreads_library_export.csv")
        do {
            try data.write(to: url, options: .atomic)
            return url
        } catch {
            return nil
        }
    }

    /// Seed the demo library if requested; returns an error message on failure.
    private func seedDemoLibraryIfRequested() -> String? {
        let fixture = ProcessInfo.processInfo.environment[Self.fixtureEnvironmentKey]
        guard let fixture, ["demo", "demo-small", "large", "perf"].contains(fixture),
            isUITestLibrary()
        else { return nil }
        let path = Self.databasePath(in: dataDirectory)
        // Never reseed: not over a library, nor one that existed before and went missing.
        guard !FileManager.default.fileExists(atPath: path),
            !FileManager.default.fileExists(atPath: initializedMarkerURL.path)
        else { return nil }
        do {
            if fixture == "large" {
                try TokuFFI.createLargeLibrary(atPath: path, count: 1000)
            } else if fixture == "perf" {
                // The N-06 library: 5,000 books and 50,000 progress entries (#279).
                try TokuFFI.createPerfLibrary(atPath: path, books: 5_000, progress: 50_000)
            } else {
                try TokuFFI.createDemoLibrary(atPath: path)
                if fixture == "demo-small" { try Self.keepFewFillerBooks(inLibraryAt: path) }
            }
            return nil
        } catch {
            return "Failed to create the demo library: \(error.localizedDescription)"
        }
    }

    /// Leaves 13 of the demo library's filler books ("Library Book 001" …), enough for the Mac's
    /// table to scroll.
    nonisolated private static func keepFewFillerBooks(inLibraryAt path: String) throws {
        let library = try TokuFFI(existingPath: path)
        for book in try library.listBooks()
        where book.title.hasPrefix("Library Book ") && book.title > "Library Book 013" {
            try library.deleteBook(id: book.id)
        }
    }
    #endif

    /// `Application Support/com.kafkade.toku/`, which is inside the app container on
    /// iOS and in the sandboxed Mac app.
    nonisolated static func defaultDataDirectory() -> URL {
        #if DEBUG
        if let override = ProcessInfo.processInfo.environment[dataDirectoryEnvironmentKey],
            !override.isEmpty
        {
            return override.hasPrefix("/")
                ? URL(fileURLWithPath: override, isDirectory: true)
                : FileManager.default.temporaryDirectory
                    .appendingPathComponent(override, isDirectory: true)
        }
        #endif
        let base =
            FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return base.appendingPathComponent("com.kafkade.toku", isDirectory: true)
    }

    /// Environment variable (Debug builds) that turns the earlier-library offer on even with
    /// `TOKU_DATA_DIR` set; UI tests use it.
    nonisolated static let offerLegacyMigrationEnvironmentKey = "TOKU_OFFER_LEGACY_MIGRATION"

    /// On the Mac, offer to bring over the earlier beta's library; never on iOS (no beta
    /// existed, OD-2). Debug builds pointed elsewhere with `TOKU_DATA_DIR` skip the offer
    /// unless `TOKU_OFFER_LEGACY_MIGRATION=1`.
    nonisolated static func defaultLegacyMigrationPolicy() -> LegacyMigrationPolicy {
        #if os(macOS)
        #if DEBUG
        let env = ProcessInfo.processInfo.environment
        if env[offerLegacyMigrationEnvironmentKey] != "1",
            let override = env[dataDirectoryEnvironmentKey], !override.isEmpty
        {
            return .disabled
        }
        #endif
        return .offer(legacyFolder: LegacyLibraryMigrator.defaultLegacyFolder())
        #else
        return .disabled
        #endif
    }

    nonisolated static func databasePath(in directory: URL) -> String {
        directory.appendingPathComponent("library.db").path
    }

    /// Create the data directory. On iOS, new files in it (the database and its WAL
    /// and SHM files) inherit `completeUntilFirstUserAuthentication` protection.
    nonisolated static func prepare(_ directory: URL) throws {
        try FileManager.default.createDirectory(
            at: directory, withIntermediateDirectories: true)
        #if os(iOS)
        try FileManager.default.setAttributes(
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
            ofItemAtPath: directory.path)
        #endif
    }
}

#if os(macOS)
/// The Mac Settings window (⌘,).
struct SettingsView: View {
    @EnvironmentObject var appState: AppState

    var body: some View {
        VStack(spacing: 0) {
            settings
            Divider()
            PrivacyStatementView()
                .padding(.horizontal, 16)
                .padding(.top, 10)
                .frame(maxWidth: .infinity, alignment: .leading)
            Text("Book details and covers from Open Library")
                .font(.footnote)
                .foregroundStyle(Color.readableSecondary)
                .padding(8)
        }
        .frame(width: 460, height: 540)
    }

    @ViewBuilder
    private var settings: some View {
        Group {
            if let syncVM = appState.syncVM {
                SyncSettingsView(viewModel: syncVM)
            } else {
                Form {
                    Text("Sync is unavailable because the library failed to open.")
                        .foregroundStyle(Color.readableSecondary)
                        .padding()
                }
            }
        }
    }
}
#endif
