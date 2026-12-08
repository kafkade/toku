import SwiftUI
import TokuKit
import UniformTypeIdentifiers
#if DEBUG
@_spi(Testing) import TokuKit
#endif

/// Back up, restore, and export the library (R-12), shared by the iPhone and Mac apps. All of
/// it works offline.
public struct BackupView: View {
    @ObservedObject private var viewModel: BackupViewModel

    public init(viewModel: BackupViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 32) {
                BackupSection(viewModel: viewModel)
                Divider()
                RestoreSection(viewModel: viewModel)
                Divider()
                ExportSection(viewModel: viewModel)
            }
            .padding(24)
            .frame(maxWidth: 640, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .navigationTitle("Backup & Export")
    }
}

// MARK: - Back up

private struct BackupSection: View {
    @ObservedObject var viewModel: BackupViewModel
    @State private var passphrase = ""
    @State private var confirmation = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Back Up").font(.title2.weight(.semibold))
            Text(
                "An encrypted copy of your whole library — books, reading history, notes, ratings, tags, and shelves — that you keep in Files, on a drive, or anywhere you like. Covers aren't included; they're fetched again."
            )
            .foregroundStyle(Color.readableSecondary)

            switch viewModel.backupPhase {
            case .ready(let url, let summary):
                Label(
                    "Backup ready: \(summary.counts.books) \(summary.counts.books == 1 ? "book" : "books")",
                    systemImage: "checkmark.circle.fill"
                )
                .foregroundStyle(.green)
                .accessibilityIdentifier("backup.ready")
                if summary.filesOmitted > 0 {
                    Text(
                        "The contents of \(summary.filesOmitted) ebook \(summary.filesOmitted == 1 ? "file aren't" : "files aren't") in the backup; keep copies of them."
                    )
                    .font(.footnote)
                    .foregroundStyle(Color.readableSecondary)
                }
                ArtifactActions(
                    viewModel: viewModel, url: url, contentType: .zip, identifier: "backup",
                    onDone: { viewModel.discardBackup() })
            case .working:
                ProgressView("Encrypting your library…")
            case .idle, .failed:
                SecureField("Passphrase", text: $passphrase)
                    #if os(iOS)
                    .textContentType(.newPassword)
                    #endif
                    .accessibilityIdentifier("backup.passphrase")
                SecureField("Repeat passphrase", text: $confirmation)
                    #if os(iOS)
                    .textContentType(.newPassword)
                    #endif
                    .accessibilityIdentifier("backup.confirmPassphrase")
                Text(
                    "You'll need this passphrase to restore the backup. If you forget it, the backup can't be opened — not even by toku."
                )
                .font(.footnote)
                .foregroundStyle(Color.readableSecondary)
                if case .failed(let message) = viewModel.backupPhase {
                    ErrorText(message: message, identifier: "backup.error")
                }
                Button("Back Up Library") {
                    viewModel.backUp(passphrase: passphrase)
                    passphrase = ""
                    confirmation = ""
                }
                .buttonStyle(.borderedProminent)
                .disabled(
                    passphrase.count < BackupViewModel.minimumPassphraseLength
                        || passphrase != confirmation)
                .accessibilityIdentifier("backup.create")
                if !passphrase.isEmpty, !confirmation.isEmpty, passphrase != confirmation {
                    Text("The passphrases don't match.")
                        .font(.footnote)
                        .foregroundStyle(Color.readableError)
                } else if !passphrase.isEmpty,
                    passphrase.count < BackupViewModel.minimumPassphraseLength
                {
                    Text("Use at least \(BackupViewModel.minimumPassphraseLength) characters.")
                        .font(.footnote)
                        .foregroundStyle(Color.readableSecondary)
                }
            }
        }
        .textFieldStyle(.roundedBorder)
    }
}

// MARK: - Restore

private struct RestoreSection: View {
    @ObservedObject var viewModel: BackupViewModel
    @State private var showPicker = false
    @State private var passphrase = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Restore").font(.title2.weight(.semibold))
            Text(
                "Replace your library with a backup. Your library is only replaced after the backup has been decrypted and checked. Sync is turned off afterwards; turn it on again in Settings."
            )
            .foregroundStyle(Color.readableSecondary)
            content
        }
        .textFieldStyle(.roundedBorder)
        .fileImporter(
            isPresented: $showPicker, allowedContentTypes: [.zip], allowsMultipleSelection: false
        ) { result in
            if case .success(let urls) = result, let url = urls.first {
                viewModel.selectBackup(url)
            }
        }
    }

    @ViewBuilder
    private var content: some View {
        switch viewModel.restorePhase {
        case .idle:
            chooseButton
        case .reading(let name), .staging(let name):
            ProgressView("Checking \(name)…")
        case .needsPassphrase(let name, let info, let error):
            Text("\(name) — backed up \(BackupDate.format(info.createdAt))")
                .font(.headline)
            SecureField("Backup passphrase", text: $passphrase)
                .accessibilityIdentifier("restore.passphrase")
                .onSubmit(unlock)
            if let error {
                ErrorText(message: error, identifier: "restore.error")
            }
            HStack {
                Button("Unlock", action: unlock)
                    .buttonStyle(.borderedProminent)
                    .disabled(passphrase.isEmpty)
                    .accessibilityIdentifier("restore.unlock")
                Button("Cancel") { viewModel.resetRestore() }
                    .accessibilityIdentifier("restore.cancel")
            }
        case .confirm(let name, let staged):
            VStack(alignment: .leading, spacing: 8) {
                Text("\(name) — backed up \(BackupDate.format(staged.createdAt))")
                    .font(.headline)
                Text(summary(staged.counts))
                    .accessibilityIdentifier("restore.summary")
                Text(
                    "The backup was checked. Replacing your library can't be undone, and sync will be off."
                )
                .font(.footnote)
                .foregroundStyle(Color.readableSecondary)
                HStack {
                    Button("Replace Library", role: .destructive) {
                        Task { await viewModel.confirmRestore() }
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(.red)
                    .accessibilityIdentifier("restore.confirm")
                    Button("Cancel") { viewModel.resetRestore() }
                        .accessibilityIdentifier("restore.cancel")
                }
            }
        case .installing:
            ProgressView("Replacing your library…")
        case .finished(let staged):
            Label("Library restored: \(summary(staged.counts))", systemImage: "checkmark.circle.fill")
                .foregroundStyle(.green)
                .accessibilityIdentifier("restore.done")
            Button("Done") { viewModel.resetRestore() }
        case .failed(let message):
            ErrorText(message: message, identifier: "restore.error")
            chooseButton
        }
    }

    private var chooseButton: some View {
        Button("Choose Backup…") {
            passphrase = ""
            #if DEBUG
            if let url = viewModel.backupInTestFolder() {
                viewModel.selectBackup(url)
                return
            }
            #endif
            showPicker = true
        }
        .accessibilityIdentifier("restore.choose")
    }

    private func unlock() {
        guard !passphrase.isEmpty else { return }
        viewModel.unlock(passphrase: passphrase)
        passphrase = ""
    }

    private func summary(_ counts: BackupCounts) -> String {
        let books = counts.books == 1 ? "1 book" : "\(counts.books) books"
        let sessions =
            counts.readingSessions == 1 ? "1 reading" : "\(counts.readingSessions) readings"
        return "\(books), \(sessions)"
    }
}

// MARK: - Export

private struct ExportSection: View {
    @ObservedObject var viewModel: BackupViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Export").font(.title2.weight(.semibold))
            Text(
                "Your library in open formats, for spreadsheets and other apps: one entry per book with its authors, ISBNs, status, rating, shelves, and tags. Not encrypted."
            )
            .foregroundStyle(Color.readableSecondary)
            switch viewModel.exportPhase {
            case .ready(let url, let format):
                Label("\(format.title) export ready", systemImage: "checkmark.circle.fill")
                    .foregroundStyle(.green)
                    .accessibilityIdentifier("export.ready")
                ArtifactActions(
                    viewModel: viewModel, url: url,
                    contentType: format == .json ? .json : .commaSeparatedText,
                    identifier: "export", onDone: { viewModel.discardExport() })
            case .working(let format):
                ProgressView("Exporting \(format.title)…")
            case .idle, .failed:
                if case .failed(let message) = viewModel.exportPhase {
                    ErrorText(message: message, identifier: "export.error")
                }
                HStack {
                    ForEach(ExportFormat.allCases) { format in
                        Button("Export \(format.title)") { viewModel.export(as: format) }
                            .accessibilityIdentifier("export.\(format.rawValue)")
                    }
                }
            }
        }
    }
}

// MARK: - Shared pieces

/// Save (Files or Finder) or share a file the view model prepared, then discard it.
private struct ArtifactActions: View {
    @ObservedObject var viewModel: BackupViewModel
    let url: URL
    let contentType: UTType
    let identifier: String
    let onDone: () -> Void
    @State private var showExporter = false
    @State private var saved = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            buttons
            if saved {
                Text("Saved.").font(.footnote).foregroundStyle(Color.readableSecondary)
                    .accessibilityIdentifier("\(identifier).saved")
            }
        }
        .fileExporter(
            isPresented: $showExporter, document: ExportedFile(url: url),
            contentType: contentType, defaultFilename: url.lastPathComponent
        ) { result in
            if case .success = result { saved = true }
        }
    }

    private var buttons: some View {
        HStack {
            Button {
                #if DEBUG
                if viewModel.saveToTestFolder(url) {
                    saved = true
                    return
                }
                #endif
                showExporter = true
            } label: {
                Label(saveTitle, systemImage: "square.and.arrow.down")
            }
            .buttonStyle(.borderedProminent)
            .accessibilityIdentifier("\(identifier).save")
            ShareLink(item: url) {
                Label("Share…", systemImage: "square.and.arrow.up")
            }
            .accessibilityIdentifier("\(identifier).share")
            Button("Done", action: onDone)
                .accessibilityIdentifier("\(identifier).done")
        }
    }

    private var saveTitle: String {
        #if os(macOS)
        "Save…"
        #else
        "Save to Files…"
        #endif
    }
}

/// A prepared file handed to the system's save panel.
private struct ExportedFile: FileDocument {
    static var readableContentTypes: [UTType] { [.data] }
    let url: URL

    init(url: URL) {
        self.url = url
    }

    init(configuration: ReadConfiguration) throws {
        throw CocoaError(.featureUnsupported)
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        try FileWrapper(url: url)
    }
}

private struct ErrorText: View {
    let message: String
    let identifier: String

    var body: some View {
        Label(message, systemImage: "exclamationmark.triangle")
            .foregroundStyle(Color.readableError)
            .accessibilityIdentifier(identifier)
    }
}

/// When a backup was made, for display.
enum BackupDate {
    static func format(_ raw: String) -> String {
        let parser = ISO8601DateFormatter()
        parser.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let date = parser.date(from: raw) ?? {
            parser.formatOptions = [.withInternetDateTime]
            return parser.date(from: raw)
        }()
        guard let date else { return raw }
        return date.formatted(date: .abbreviated, time: .shortened)
    }
}
