import SwiftUI
import TokuKit
import UniformTypeIdentifiers

/// Goodreads import screen shared by the iPhone and Mac apps: choose a CSV, review a
/// preview of exactly what will change, then import.
public struct GoodreadsImportView: View {
    @ObservedObject private var viewModel: ImportViewModel
    @State private var showPicker = false
    @State private var isDropTargeted = false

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
                .font(.system(size: 44))
                .foregroundStyle(isDropTargeted ? Color.accentColor : Color.secondary)
                .accessibilityHidden(true)
            Text("Import from Goodreads")
                .font(.title2.weight(.semibold))
            Text(
                "In Goodreads, go to My Books → Import and export → Export Library, then choose the CSV file here. You'll see a preview before anything is added."
            )
            .multilineTextAlignment(.center)
            .foregroundStyle(.secondary)
            chooseButton(title: "Choose CSV File…", prominent: true)
            #if os(macOS)
            Text("or drop the file here")
                .font(.footnote)
                .foregroundStyle(.secondary)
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
                    Text("Import \(report.imported) \(report.imported == 1 ? "Book" : "Books")")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
            } else {
                Label(nothingToImportMessage(report), systemImage: "info.circle")
                    .multilineTextAlignment(.center)
            }
            chooseButton(title: "Choose Another File", prominent: false)
        }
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
                .font(.system(size: 44))
                .foregroundStyle(.green)
                .accessibilityHidden(true)
            Text(report.imported == 1 ? "Imported 1 book" : "Imported \(report.imported) books")
                .font(.title2.weight(.semibold))
            if report.skipped > 0 {
                Text("\(report.skipped) already in your library were left unchanged.")
                    .foregroundStyle(.secondary)
            }
            if report.errors > 0 {
                Text("\(report.errors) \(report.errors == 1 ? "row" : "rows") couldn't be imported.")
                    .foregroundStyle(.secondary)
            }
            Button("Done") { viewModel.reset() }
                .buttonStyle(.borderedProminent)
        }
        .multilineTextAlignment(.center)
        .padding(.vertical, 24)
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
        let button = Button(title) { showPicker = true }
            #if os(macOS)
            .keyboardShortcut("o", modifiers: .command)
            #endif
        if prominent {
            button.buttonStyle(.borderedProminent).controlSize(.large)
        } else {
            button.buttonStyle(.bordered)
        }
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
                .foregroundStyle(.secondary)

            VStack(alignment: .leading, spacing: 8) {
                countRow("New books", report.imported, systemImage: "plus.circle")
                countRow("Already in your library (left unchanged)", report.skipped,
                         systemImage: "checkmark.circle")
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
                                .foregroundStyle(.secondary)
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
