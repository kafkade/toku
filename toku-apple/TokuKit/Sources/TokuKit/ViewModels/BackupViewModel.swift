import Foundation

/// Drives backup, restore, and export (R-12), all offline.
///
/// - **Back up**: a passphrase-encrypted copy of the whole library is written to a private
///   temporary file, which the user then saves to Files (or Finder) or shares.
/// - **Restore**: the chosen file is copied privately (security-scoped, coordinated read),
///   inspected, decrypted with its passphrase, and restored into a staged library that is
///   verified while the current library stays open and untouched. Only after the user confirms
///   does `install` (set by the app) replace the library. Restoring turns sync off.
/// - **Export**: JSON or CSV of the library, to save or share.
///
/// Key derivation and file work run on a worker queue; only writing the backup and the export
/// use the open library.
@MainActor
public final class BackupViewModel: ObservableObject {
    public enum BackupPhase: Equatable {
        case idle
        case working
        /// The backup is in a temporary file, ready to save or share.
        case ready(URL, BackupSummary)
        case failed(String)
    }

    public enum ExportPhase: Equatable {
        case idle
        case working(ExportFormat)
        case ready(URL, ExportFormat)
        case failed(String)
    }

    public enum RestorePhase: Equatable {
        case idle
        /// Copying and reading the chosen file.
        case reading(fileName: String)
        case needsPassphrase(fileName: String, info: BackupInfo, error: String?)
        /// Decrypting into the staged library and verifying it.
        case staging(fileName: String)
        /// Verified; waiting for the user to replace the library.
        case confirm(fileName: String, staged: StagedRestore)
        case installing
        case finished(StagedRestore)
        case failed(String)
    }

    /// Shortest passphrase accepted for a new backup.
    public static let minimumPassphraseLength = 8

    @Published public private(set) var backupPhase: BackupPhase = .idle
    @Published public private(set) var exportPhase: ExportPhase = .idle
    @Published public private(set) var restorePhase: RestorePhase = .idle

    /// Replaces the library with a staged restore (closing and reopening it). Set by the owner.
    public var install: ((StagedRestore) async throws -> Void)?

    #if DEBUG
    /// UI tests (Debug builds only): saving copies into this folder instead of showing the
    /// system's save panel, and choosing a backup takes the newest `.zip` in it instead of
    /// showing the file picker.
    @_spi(Testing) public var testFolder: URL?
    #endif

    private let libraryPath: String
    private let library: () -> TokuFFI?
    private let worker = DispatchQueue(label: "dev.toku.backup", qos: .userInitiated)
    /// The private copy of the backup being restored.
    private var pickedFile: StagedImportFile?
    /// Bumped when a new file is chosen or the restore is cancelled; older results are dropped.
    private var generation = 0

    /// - Parameters:
    ///   - libraryPath: the library file a restore replaces.
    ///   - library: the open library (nil while none is open).
    public init(libraryPath: String, library: @escaping () -> TokuFFI?) {
        self.libraryPath = libraryPath
        self.library = library
    }

    // MARK: - Back up

    public var isBackingUp: Bool { backupPhase == .working }

    /// Write an encrypted backup with `passphrase`.
    public func backUp(passphrase: String) {
        guard !isBackingUp else { return }
        guard passphrase.count >= Self.minimumPassphraseLength else {
            backupPhase = .failed(
                "Use a passphrase of at least \(Self.minimumPassphraseLength) characters.")
            return
        }
        guard let ffi = library() else {
            backupPhase = .failed("The library isn't open.")
            return
        }
        discardBackup()
        backupPhase = .working
        let file: URL
        do {
            file = try Self.temporaryFile(named: "toku-backup-\(Self.today()).zip")
        } catch {
            backupPhase = .failed(error.localizedDescription)
            return
        }
        worker.async { [weak self] in
            let result = Result {
                let key = try TokuFFI.newBackupKey(passphrase: passphrase)
                return try ffi.writeBackup(to: file, key: key)
            }
            Task { @MainActor in
                switch result {
                case .success(let summary):
                    self?.backupPhase = .ready(file, summary)
                case .failure(let error):
                    try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
                    self?.backupPhase = .failed(error.localizedDescription)
                }
            }
        }
    }

    /// The backup was saved or shared (or the user is done with it): delete the temporary file.
    public func discardBackup() {
        if let url = backupArtifact {
            try? FileManager.default.removeItem(at: url.deletingLastPathComponent())
        }
        if !isBackingUp { backupPhase = .idle }
    }

    private var backupArtifact: URL? {
        if case .ready(let url, _) = backupPhase { return url }
        return nil
    }

    // MARK: - Export

    public var isExporting: Bool {
        if case .working = exportPhase { return true }
        return false
    }

    /// Export the library as `format` to a temporary file.
    public func export(as format: ExportFormat) {
        guard !isExporting else { return }
        guard let ffi = library() else {
            exportPhase = .failed("The library isn't open.")
            return
        }
        discardExport()
        exportPhase = .working(format)
        let file: URL
        do {
            file = try Self.temporaryFile(
                named: "toku-library-\(Self.today()).\(format.fileExtension)")
        } catch {
            exportPhase = .failed(error.localizedDescription)
            return
        }
        worker.async { [weak self] in
            let result = Result { try ffi.exportLibrary(as: format, to: file) }
            Task { @MainActor in
                switch result {
                case .success:
                    self?.exportPhase = .ready(file, format)
                case .failure(let error):
                    try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
                    self?.exportPhase = .failed(error.localizedDescription)
                }
            }
        }
    }

    /// Done with the export: delete the temporary file.
    public func discardExport() {
        if let url = exportArtifact {
            try? FileManager.default.removeItem(at: url.deletingLastPathComponent())
        }
        if !isExporting { exportPhase = .idle }
    }

    private var exportArtifact: URL? {
        if case .ready(let url, _) = exportPhase { return url }
        return nil
    }

    // MARK: - Restore

    /// A restore is being read, decrypted, or installed.
    public var isRestoring: Bool {
        switch restorePhase {
        case .reading, .staging, .installing: return true
        default: return false
        }
    }

    /// Read the backup at `url` (from the file picker). Replaces a backup chosen earlier.
    public func selectBackup(_ url: URL) {
        guard restorePhase != .installing else { return }
        resetRestore()
        let gen = generation
        let fileName = url.lastPathComponent
        restorePhase = .reading(fileName: fileName)
        worker.async { [weak self] in
            let result = Result { () -> (StagedImportFile, BackupInfo) in
                let file = try StagedImportFile(copying: url)
                return (file, try TokuFFI.inspectBackup(at: URL(fileURLWithPath: file.path)))
            }
            Task { @MainActor in
                guard let self, gen == self.generation else { return }
                switch result {
                case .success(let (file, info)):
                    self.pickedFile = file
                    switch info.encryption {
                    case .passphrase:
                        self.restorePhase = .needsPassphrase(
                            fileName: fileName, info: info, error: nil)
                    case .none:
                        self.stage(fileName: fileName, passphrase: nil, info: info)
                    case .syncKey:
                        self.pickedFile = nil
                        self.restorePhase = .failed(
                            "This backup was encrypted with a sync key by the toku command-line tool, so it can only be restored there.")
                    }
                case .failure(let error as TokuError):
                    self.restorePhase = .failed(error.localizedDescription)
                case .failure(let error):
                    self.restorePhase = .failed(StagedImportFile.describe(error))
                }
            }
        }
    }

    /// Decrypt the chosen backup with `passphrase` and stage it.
    public func unlock(passphrase: String) {
        guard case .needsPassphrase(let fileName, let info, _) = restorePhase else { return }
        stage(fileName: fileName, passphrase: passphrase, info: info)
    }

    private func stage(fileName: String, passphrase: String?, info: BackupInfo) {
        guard let file = pickedFile else { return }
        let gen = generation
        let libraryPath = self.libraryPath
        restorePhase = .staging(fileName: fileName)
        worker.async { [weak self] in
            let url = URL(fileURLWithPath: file.path)
            let result = Result {
                let key = try passphrase.map { try TokuFFI.backupKey(for: url, passphrase: $0) }
                return try TokuFFI.stageRestore(from: url, key: key, libraryPath: libraryPath)
            }
            Task { @MainActor in
                guard let self, gen == self.generation else {
                    try? TokuFFI.discardRestore(libraryPath: libraryPath)
                    return
                }
                switch result {
                case .success(let staged):
                    self.restorePhase = .confirm(fileName: fileName, staged: staged)
                case .failure(TokuError.wrongKey(let message)) where passphrase != nil:
                    self.restorePhase = .needsPassphrase(
                        fileName: fileName, info: info, error: message)
                case .failure(let error):
                    self.restorePhase = .failed(error.localizedDescription)
                }
            }
        }
    }

    /// Replace the library with the staged restore.
    public func confirmRestore() async {
        guard case .confirm(_, let staged) = restorePhase, let install else { return }
        restorePhase = .installing
        do {
            try await install(staged)
            pickedFile = nil
            restorePhase = .finished(staged)
        } catch {
            try? TokuFFI.discardRestore(libraryPath: libraryPath)
            pickedFile = nil
            restorePhase = .failed(
                "Your library wasn't replaced: \(error.localizedDescription)")
        }
    }

    /// Back to the start: drop the chosen file and any staged restore.
    public func resetRestore() {
        guard restorePhase != .installing else { return }
        generation += 1
        pickedFile = nil
        if case .confirm = restorePhase {
            try? TokuFFI.discardRestore(libraryPath: libraryPath)
        }
        restorePhase = .idle
    }

    // MARK: - Files

    #if DEBUG
    /// UI tests: copy `url` into the test folder. Returns false without one.
    public func saveToTestFolder(_ url: URL) -> Bool {
        guard let folder = testFolder else { return false }
        let fm = FileManager.default
        try? fm.createDirectory(at: folder, withIntermediateDirectories: true)
        let destination = folder.appendingPathComponent(url.lastPathComponent)
        try? fm.removeItem(at: destination)
        return (try? fm.copyItem(at: url, to: destination)) != nil
    }

    /// UI tests: the newest backup in the test folder.
    public func backupInTestFolder() -> URL? {
        guard let folder = testFolder else { return nil }
        let files = (try? FileManager.default.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: [.contentModificationDateKey])) ?? []
        return files.filter { $0.pathExtension == "zip" }.max { a, b in
            let date = { (url: URL) in
                (try? url.resourceValues(forKeys: [.contentModificationDateKey]))?
                    .contentModificationDate ?? .distantPast
            }
            return date(a) < date(b)
        }
    }
    #endif

    /// A new file in its own private temporary folder.
    private static func temporaryFile(named name: String) throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("toku-export-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appendingPathComponent(name)
    }

    private static func today() -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd"
        return formatter.string(from: Date())
    }
}
