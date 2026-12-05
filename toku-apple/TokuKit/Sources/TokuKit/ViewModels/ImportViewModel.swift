import Foundation

/// Drives the Goodreads import flow: choose a file → preview → import → summary.
///
/// - The chosen file is copied into a private staging directory right away (with a
///   coordinated read, so iCloud Drive files are downloaded first, and with
///   security-scoped access held for the whole copy). Preview and import both read the
///   staged copy, so no sandbox access has to outlive the picker.
/// - Work runs off the main thread; progress is polled from a `TokuOperation` while it
///   runs, and `cancel()` stops it without writing anything.
/// - `onLibraryChanged` fires exactly once after an import that added books, even if
///   the import screen has been left. Owners (app state) set it; views don't.
@MainActor
public final class ImportViewModel: ObservableObject {
    public enum Phase {
        case idle
        /// Copying (and, for iCloud files, downloading) the chosen file.
        case preparing(fileName: String)
        case previewing(fileName: String)
        case preview(fileName: String, report: ImportReport)
        case importing(fileName: String)
        /// Cancel was requested; waiting for the running work to stop.
        case cancelling(fileName: String)
        case finished(fileName: String, report: ImportReport)
        case failed(message: String)
    }

    /// Rows processed of total rows for the running preview or import.
    public struct Progress: Equatable, Sendable {
        public let done: Int
        public let total: Int

        public var fraction: Double? {
            total > 0 ? min(1, Double(done) / Double(total)) : nil
        }
    }

    @Published public private(set) var phase: Phase = .idle
    @Published public private(set) var progress: Progress?

    /// Called on the main actor after an import that changed the library.
    public var onLibraryChanged: (() -> Void)?

    #if DEBUG
    /// UI tests (Debug builds only): choosing a file selects this one instead of showing the
    /// system picker. Everything after the picker (staging, preview, import) runs as usual.
    @_spi(Testing) public var pickedFileOverride: URL?
    #endif

    private let ffi: TokuFFI
    private let worker = DispatchQueue(label: "dev.toku.import", qos: .userInitiated)
    /// Copies run concurrently so an abandoned (e.g. slow iCloud) copy never delays the
    /// next file the user chooses.
    private let stagingQueue = DispatchQueue(
        label: "dev.toku.import.staging", qos: .userInitiated, attributes: .concurrent)

    /// Bumped whenever a new file is chosen or the flow is reset; results from older
    /// work are ignored.
    private var generation = 0
    private var staged: StagedImportFile?
    private var lastPreview: ImportReport?
    private var operation: TokuOperation?
    private var progressTask: Task<Void, Never>?
    private var stagingCoordinator: NSFileCoordinator?

    public init(ffi: TokuFFI, onLibraryChanged: (() -> Void)? = nil) {
        self.ffi = ffi
        self.onLibraryChanged = onLibraryChanged
    }

    /// True while a preview or import is running (including while cancelling).
    public var isBusy: Bool {
        switch phase {
        case .preparing, .previewing, .importing, .cancelling: return true
        default: return false
        }
    }

    // MARK: - Actions

    /// Stage `url` and preview it. Replaces any file chosen earlier. Ignored while an
    /// import is committing, so its result (and the library refresh) is never lost.
    public func selectFile(_ url: URL) {
        switch phase {
        case .importing, .cancelling: return
        default: break
        }
        stopCurrentWork()
        generation += 1
        let gen = generation
        let fileName = url.lastPathComponent
        staged = nil
        lastPreview = nil
        phase = .preparing(fileName: fileName)
        let coordinator = NSFileCoordinator()
        stagingCoordinator = coordinator

        stagingQueue.async {
            let result = Result { try StagedImportFile(copying: url, coordinator: coordinator) }
            Task { @MainActor [weak self] in
                guard let self, gen == self.generation else { return }
                self.stagingCoordinator = nil
                switch result {
                case .success(let file):
                    self.staged = file
                    self.run(dryRun: true)
                case .failure(let error):
                    self.phase = .failed(message: StagedImportFile.describe(error))
                }
            }
        }
    }

    /// Report a file-picker failure.
    public func pickerFailed(_ error: Error) {
        phase = .failed(message: error.localizedDescription)
    }

    /// Import the previewed file for real.
    public func commit() {
        guard case .preview(_, let report) = phase, report.hasChanges, staged != nil else {
            return
        }
        run(dryRun: false)
    }

    /// Re-run the preview of the current file (after a failure or a library change).
    public func retryPreview() {
        guard staged != nil, !isBusy else { return }
        run(dryRun: true)
    }

    /// Stop the running preview or import. Nothing is written by a cancelled import; an
    /// import that already committed still finishes.
    public func cancel() {
        if case .preparing = phase {
            reset()
            return
        }
        guard let operation, let fileName = currentFileName else { return }
        operation.cancel()
        phase = .cancelling(fileName: fileName)
    }

    /// Discard the chosen file and return to the start.
    public func reset() {
        stopCurrentWork()
        generation += 1
        staged = nil
        lastPreview = nil
        phase = .idle
    }

    // MARK: - Running work

    private var currentFileName: String? {
        switch phase {
        case .preparing(let name), .previewing(let name), .importing(let name),
            .cancelling(let name), .preview(let name, _), .finished(let name, _):
            return name
        case .idle, .failed:
            return staged?.fileName
        }
    }

    private func run(dryRun: Bool) {
        guard let staged else { return }
        let gen = generation
        let op = TokuOperation()
        operation = op
        progress = nil
        phase = dryRun ? .previewing(fileName: staged.fileName) : .importing(fileName: staged.fileName)
        startPolling(op)

        let ffi = self.ffi
        worker.async {
            // `staged` and `op` are captured, so the file and handle outlive the call
            // even if the user picks another file meanwhile.
            let result = Result {
                try ffi.importGoodreads(csvPath: staged.path, dryRun: dryRun, operation: op)
            }
            Task { @MainActor [weak self] in
                guard let self else { return }
                guard gen == self.generation else {
                    // The screen moved on, but a committed import still changed the
                    // library: refresh it anyway.
                    if !dryRun, case .success(let report) = result, report.hasChanges {
                        self.onLibraryChanged?()
                    }
                    return
                }
                self.finish(result, dryRun: dryRun, fileName: staged.fileName)
            }
        }
    }

    private func finish(_ result: Result<ImportReport, Error>, dryRun: Bool, fileName: String) {
        stopPolling()
        operation = nil
        switch result {
        case .success(let report) where dryRun:
            lastPreview = report
            phase = .preview(fileName: fileName, report: report)
        case .success(let report):
            staged = nil
            lastPreview = nil
            phase = .finished(fileName: fileName, report: report)
            if report.hasChanges {
                onLibraryChanged?()
            }
        case .failure(TokuError.cancelled):
            if !dryRun, let lastPreview {
                // Keep the staged copy so the user can import again.
                phase = .preview(fileName: fileName, report: lastPreview)
            } else {
                staged = nil
                phase = .idle
            }
        case .failure(let error):
            phase = .failed(message: error.localizedDescription)
        }
    }

    private func stopCurrentWork() {
        stagingCoordinator?.cancel()
        stagingCoordinator = nil
        operation?.cancel()
        operation = nil
        stopPolling()
    }

    private func startPolling(_ op: TokuOperation) {
        progressTask?.cancel()
        progressTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                let (done, total) = op.progress
                if total > 0 {
                    self?.progress = Progress(done: done, total: total)
                }
                try? await Task.sleep(nanoseconds: 100_000_000)
            }
        }
    }

    private func stopPolling() {
        progressTask?.cancel()
        progressTask = nil
        progress = nil
    }
}

/// A private copy of the chosen CSV. The staging directory is deleted when the last
/// reference (the view model or a running import) goes away.
final class StagedImportFile: @unchecked Sendable {
    let directory: URL
    let fileName: String
    var path: String { directory.appendingPathComponent(fileName).path }

    /// Copy `source` into a fresh staging directory. Holds security-scoped access for
    /// the whole copy and uses a coordinated read so cloud files are downloaded first.
    init(copying source: URL, coordinator: NSFileCoordinator = NSFileCoordinator()) throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory
            .appendingPathComponent("toku-import-\(UUID().uuidString)", isDirectory: true)
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        let name = source.lastPathComponent.isEmpty ? "goodreads.csv" : source.lastPathComponent
        let destination = dir.appendingPathComponent(name)

        let scoped = source.startAccessingSecurityScopedResource()
        defer {
            if scoped { source.stopAccessingSecurityScopedResource() }
        }

        var coordinationError: NSError?
        var copyError: Error?
        coordinator.coordinate(
            readingItemAt: source, options: [.withoutChanges], error: &coordinationError
        ) { readURL in
            do {
                try fm.copyItem(at: readURL, to: destination)
            } catch {
                copyError = error
            }
        }
        if let error = coordinationError ?? copyError {
            try? fm.removeItem(at: dir)
            throw error
        }
        directory = dir
        fileName = name
    }

    deinit {
        try? FileManager.default.removeItem(at: directory)
    }

    /// A user-facing message for a staging failure.
    static func describe(_ error: Error) -> String {
        let ns = error as NSError
        if ns.domain == NSCocoaErrorDomain,
            [NSFileReadNoPermissionError, NSFileReadNoSuchFileError, NSFileNoSuchFileError]
                .contains(ns.code)
        {
            return "Couldn't open the file. Choose it again from Files or Finder."
        }
        if ns.domain == NSURLErrorDomain || ns.domain == NSCocoaErrorDomain && ns.code == NSUbiquitousFileUnavailableError {
            return "Couldn't download the file. Make sure it's available offline or that you're online, then try again."
        }
        return "Couldn't read the file: \(error.localizedDescription)"
    }
}
