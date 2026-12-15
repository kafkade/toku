import SwiftUI
import TokuKit
import UniformTypeIdentifiers
#if DEBUG
@_spi(Testing) import TokuKit
#endif

/// Goodreads import screen shared by the iPhone and Mac apps: choose a CSV, review a
/// preview of exactly what will change, then import.
public struct GoodreadsImportView: View {
    @ObservedObject private var viewModel: ImportViewModel
    @State private var showPicker = false
    @State private var isDropTargeted = false
    @ScaledMetric(relativeTo: .largeTitle) private var iconSize: CGFloat = 44

    public init(viewModel: ImportViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        ScrollView {
            VStack(spacing: 24) {
                content
            }
            .padding(24)
            .frame(maxWidth: 640)
            .frame(maxWidth: .infinity)
        }
        .navigationTitle("Import")
        .fileImporter(
            isPresented: $showPicker,
            allowedContentTypes: [.commaSeparatedText],
            allowsMultipleSelection: false
        ) { result in
            switch result {
            case .success(let urls):
                if let url = urls.first { viewModel.selectFile(url) }
            case .failure(let error):
                viewModel.pickerFailed(error)
            }
        }
        #if os(macOS)
        .onDrop(of: [.fileURL], isTargeted: $isDropTargeted, perform: handleDrop)
        #endif
    }

    @ViewBuilder
    private var content: some View {
        switch viewModel.phase {
        case .idle:
            chooseFile
        case .preparing(let fileName):
            working(title: "Reading \(fileName)…", cancellable: true)
        case .previewing(let fileName):
            working(title: "Checking \(fileName)…", cancellable: true)
        case .importing:
            working(title: "Importing…", cancellable: true)
        case .cancelling:
            working(title: "Cancelling…", cancellable: false)
        case .preview(let fileName, let report):
            ImportPreviewCard(fileName: fileName, report: report)
            previewActions(report)
        case .finished(_, let report):
            finished(report)
        case .failed(let message):
            failed(message)
        }
    }

    // MARK: - States

    private var chooseFile: some View {
        VStack(spacing: 16) {
            Image(systemName: "arrow.down.doc")
                .font(.system(size: iconSize))
                .foregroundStyle(isDropTargeted ? Color.accentColor : Color.secondary)
                .accessibilityHidden(true)
            Text("Import from Goodreads")
                .font(.title2.weight(.semibold))
            Text(
                "In Goodreads, go to My Books → Import and export → Export Library, then choose the CSV file here. You'll see a preview before anything is added."
            )
            .multilineTextAlignment(.center)
            .foregroundStyle(Color.readableSecondary)
            chooseButton(title: "Choose CSV File…", prominent: true)
            #if os(macOS)
            Text("or drop the file here")
                .font(.footnote)
                .foregroundStyle(Color.readableSecondary)
            #endif
        }
        .padding(32)
        .frame(maxWidth: .infinity)
        .background(
            RoundedRectangle(cornerRadius: 16)
                .strokeBorder(
                    isDropTargeted ? Color.accentColor : Color.secondary.opacity(0.3),
                    style: StrokeStyle(lineWidth: 2, dash: [8])
                )
        )
    }

    private func working(title: String, cancellable: Bool) -> some View {
        VStack(spacing: 16) {
            if let progress = viewModel.progress, let fraction = progress.fraction {
                ProgressView(value: fraction) {
                    Text(title)
                } currentValueLabel: {
                    Text("\(progress.done) of \(progress.total) rows")
                }
            } else {
                ProgressView(title)
            }
            if cancellable {
                Button("Cancel", role: .cancel) { viewModel.cancel() }
                    .accessibilityIdentifier("import.cancel")
            }
        }
        .padding(.vertical, 32)
    }

    @ViewBuilder
    private func previewActions(_ report: ImportReport) -> some View {
        VStack(spacing: 12) {
            if report.hasChanges {
                Button {
                    viewModel.commit()
                } label: {
                    Text(commitTitle(report))
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .accessibilityIdentifier("import.commit")
            } else {
                Label(nothingToImportMessage(report), systemImage: "info.circle")
                    .multilineTextAlignment(.center)
                    .accessibilityIdentifier("import.nothingNew")
            }
            chooseButton(title: "Choose Another File", prominent: false)
        }
    }

    /// With nothing new but books recognized by ISBN, the import only records their Goodreads
    /// ids, so later imports recognize them.
    private func commitTitle(_ report: ImportReport) -> String {
        if report.imported == 0 { return "Finish Import" }
        return "Import \(report.imported) \(report.imported == 1 ? "Book" : "Books")"
    }

    private func nothingToImportMessage(_ report: ImportReport) -> String {
        if report.totalRows == 0 {
            return "This file has no books in it."
        }
        if report.skipped == 0 {
            return "None of the rows in this file can be imported. See the details above."
        }
        if report.errors > 0 {
            return "Nothing new to import: the other books are already in your library, and the remaining rows can't be imported."
        }
        return "Nothing new to import — every book in this file is already in your library."
    }

    private func finished(_ report: ImportReport) -> some View {
        VStack(spacing: 16) {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: iconSize))
                .foregroundStyle(.green)
                .accessibilityHidden(true)
            Text(finishedTitle(report))
                .font(.title2.weight(.semibold))
                .accessibilityIdentifier("import.finished")
            if report.updated > 0 {
                Text("\(report.updated) already in your library got missing details.")
                    .foregroundStyle(Color.readableSecondary)
            }
            if report.skipped > 0 {
                Text("\(report.skipped) already in your library were left unchanged.")
                    .foregroundStyle(Color.readableSecondary)
            }
            if report.errors > 0 {
                Text("\(report.errors) \(report.errors == 1 ? "row" : "rows") couldn't be imported.")
                    .foregroundStyle(Color.readableSecondary)
            }
            Button("Done") { viewModel.reset() }
                .buttonStyle(.borderedProminent)
                .accessibilityIdentifier("import.done")
        }
        .multilineTextAlignment(.center)
        .padding(.vertical, 24)
    }

    private func finishedTitle(_ report: ImportReport) -> String {
        switch report.imported {
        case 0: return "Import finished"
        case 1: return "Imported 1 book"
        default: return "Imported \(report.imported) books"
        }
    }

    private func failed(_ message: String) -> some View {
        VStack(spacing: 16) {
            Label(message, systemImage: "exclamationmark.triangle")
                .multilineTextAlignment(.center)
            HStack {
                Button("Try Again") { viewModel.retryPreview() }
                chooseButton(title: "Choose Another File", prominent: false)
            }
        }
        .padding(.vertical, 24)
    }

    @ViewBuilder
    private func chooseButton(title: String, prominent: Bool) -> some View {
        let button = Button(title) { choose() }
            #if os(macOS)
            .keyboardShortcut("o", modifiers: .command)
            #endif
        if prominent {
            button.buttonStyle(.borderedProminent).controlSize(.large)
                .accessibilityIdentifier("import.choose")
        } else {
            button.buttonStyle(.bordered)
                .accessibilityIdentifier("import.chooseAnother")
        }
    }

    private func choose() {
        #if DEBUG
        if let url = viewModel.pickedFileOverride {
            viewModel.selectFile(url)
            return
        }
        #endif
        showPicker = true
    }

    #if os(macOS)
    private func handleDrop(_ providers: [NSItemProvider]) -> Bool {
        guard let provider = providers.first else { return false }
        _ = provider.loadObject(ofClass: URL.self) { url, _ in
            guard let url else { return }
            Task { @MainActor in viewModel.selectFile(url) }
        }
        return true
    }
    #endif
}

/// What a Goodreads import will do, shown before anything is written.
struct ImportPreviewCard: View {
    let fileName: String
    let report: ImportReport

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(fileName)
                .font(.headline)
            Text("\(report.totalRows) \(report.totalRows == 1 ? "row" : "rows") in this file")
                .foregroundStyle(Color.readableSecondary)

            VStack(alignment: .leading, spacing: 8) {
                countRow("New books", report.imported, systemImage: "plus.circle")
                    .accessibilityIdentifier("import.preview.new")
                if report.updated > 0 {
                    // Fill-only: read dates and other details these books don't have yet;
                    // nothing they have is changed.
                    countRow("Already in your library, getting missing details", report.updated,
                             systemImage: "arrow.down.circle")
                        .accessibilityIdentifier("import.preview.updated")
                }
                countRow("Already in your library (left unchanged)", report.skipped,
                         systemImage: "checkmark.circle")
                    .accessibilityIdentifier("import.preview.skipped")
                if report.linked > 0 {
                    Text(
                        report.linked == 1
                            ? "1 of them, added here without Goodreads, is recognized by its ISBN. Importing remembers its Goodreads entry, so it's recognized next time too."
                            : "\(report.linked) of them, added here without Goodreads, are recognized by their ISBNs. Importing remembers their Goodreads entries, so they're recognized next time too."
                    )
                    .font(.footnote)
                    .foregroundStyle(Color.readableSecondary)
                    .accessibilityIdentifier("import.preview.linked")
                }
                if report.errors > 0 {
                    countRow("Can't be imported", report.errors,
                             systemImage: "exclamationmark.triangle")
                }
            }

            if !report.statusCounts.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("New books by status").font(.subheadline.weight(.semibold))
                    ForEach(report.statusCounts.sorted(by: { $0.key < $1.key }), id: \.key) {
                        status, count in
                        Text("\(statusName(status)): \(count)")
                    }
                }
            }

            if !report.importedSamples.isEmpty {
                DisclosureGroup("New books") {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(report.importedSamples, id: \.self) { row in
                            Text(row.author.isEmpty ? row.title : "\(row.title) — \(row.author)")
                        }
                        if report.imported > report.importedSamples.count {
                            Text("and \(report.imported - report.importedSamples.count) more")
                                .foregroundStyle(Color.readableSecondary)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }

            if !report.warnings.isEmpty {
                DisclosureGroup("Not imported yet (\(report.warnings.count))") {
                    bulletList(report.warnings)
                }
            }

            if !report.errorDetails.isEmpty {
                DisclosureGroup("Rows that can't be imported (\(report.errors))") {
                    bulletList(report.errorDetails)
                }
            }
        }
        .padding()
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.background.secondary)
        .clipShape(RoundedRectangle(cornerRadius: 12))
    }

    private func countRow(_ label: String, _ value: Int, systemImage: String) -> some View {
        HStack {
            Label(label, systemImage: systemImage)
            Spacer()
            Text("\(value)").fontWeight(.semibold).monospacedDigit()
        }
        .accessibilityElement(children: .combine)
    }

    private func bulletList(_ items: [String]) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(items, id: \.self) { Text("• \($0)") }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func statusName(_ raw: String) -> String {
        ReadingStatus(rawValue: raw)?.displayName ?? raw
    }
}
