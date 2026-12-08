import SwiftUI
import TokuKit
import TokuKitUI

/// Which add screen to show, and how it starts.
struct AddBookRequest: Identifiable {
    let id = UUID()
    var mode: AddBookViewModel.Mode?
}

/// Add a book (R-04, R-05): scan (iPhone) or type an ISBN, search Open Library by title or
/// author, or enter it by hand (works offline). A preview shows the edition before it is added
/// with the chosen status. Presented as a sheet; `onFinish` gets the book to open.
struct AddBookView: View {
    @EnvironmentObject private var appState: AppState
    @StateObject private var viewModel: AddBookViewModel
    /// Identifies this presentation to `AppState` (which holds off the earlier-library command).
    let presentationID: UUID
    let onFinish: (AddBookViewModel.Outcome) -> Void
    @Environment(\.dismiss) private var dismiss

    init(
        viewModel: AddBookViewModel, presentationID: UUID,
        onFinish: @escaping (AddBookViewModel.Outcome) -> Void
    ) {
        _viewModel = StateObject(wrappedValue: viewModel)
        self.presentationID = presentationID
        self.onFinish = onFinish
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                Picker("Add by", selection: $viewModel.mode) {
                    ForEach(AddBookViewModel.Mode.available) { mode in
                        Text(mode.title).tag(mode)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .disabled(viewModel.phase == .saving)
                .padding()
                .accessibilityIdentifier("add.mode")

                Group {
                    switch viewModel.mode {
                    case .scan: scanPane
                    case .isbn: isbnPane
                    case .search: searchPane
                    case .manual: ManualEntryForm(viewModel: viewModel)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            }
            .navigationTitle("Add Book")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                        .disabled(viewModel.phase == .saving)
                        .accessibilityIdentifier("add.cancel")
                }
            }
        }
        #if os(macOS)
        .frame(minWidth: 520, idealWidth: 560, minHeight: 560, idealHeight: 640)
        #endif
        .interactiveDismissDisabled(viewModel.phase == .saving)
        .onChange(of: viewModel.outcome) { _, outcome in
            if let outcome { onFinish(outcome) }
        }
        .onAppear { appState.beginAddFlow(presentationID) }
        .onDisappear {
            viewModel.cancel()
            appState.endAddFlow(presentationID)
        }
    }

    // MARK: - Modes

    @ViewBuilder
    private var scanPane: some View {
        #if os(iOS)
        if viewModel.phase == .idle {
            BarcodeScannerView(
                onCode: { viewModel.lookUpScanned($0) },
                onTypeISBN: { viewModel.mode = .isbn })
        } else {
            ScrollView {
                phaseView(retry: { viewModel.reset() }, retryTitle: "Scan Again")
                    .padding()
            }
        }
        #else
        EmptyView()
        #endif
    }

    private var isbnPane: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    TextField("ISBN-10 or ISBN-13", text: $viewModel.isbnText)
                        .textFieldStyle(.roundedBorder)
                        .autocorrectionDisabled()
                        #if os(iOS)
                        .keyboardType(.asciiCapable)
                        .textInputAutocapitalization(.characters)
                        #endif
                        .onSubmit { viewModel.lookUpISBN() }
                        .disabled(viewModel.phase == .saving)
                        .accessibilityIdentifier("add.isbn")
                    Button("Look Up") { viewModel.lookUpISBN() }
                        .buttonStyle(.borderedProminent)
                        .disabled(
                            viewModel.isbnText.trimmingCharacters(in: .whitespaces).isEmpty
                                || viewModel.isBusy)
                        .accessibilityIdentifier("add.lookup")
                }
                phaseView(retry: { viewModel.lookUpISBN() }, retryTitle: "Try Again")
            }
            .padding()
        }
    }

    private var searchPane: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    TextField("Title or author", text: $viewModel.query)
                        .textFieldStyle(.roundedBorder)
                        .autocorrectionDisabled()
                        .onSubmit { viewModel.search() }
                        .disabled(viewModel.phase == .saving)
                        .accessibilityIdentifier("add.query")
                    Button("Search") { viewModel.search() }
                        .buttonStyle(.borderedProminent)
                        .disabled(
                            viewModel.query.trimmingCharacters(in: .whitespaces).isEmpty
                                || viewModel.isBusy)
                        .accessibilityIdentifier("add.search")
                }
                phaseView(retry: { viewModel.search() }, retryTitle: "Try Again")
            }
            .padding()
        }
    }

    // MARK: - Phases

    @ViewBuilder
    private func phaseView(retry: @escaping () -> Void, retryTitle: String) -> some View {
        switch viewModel.phase {
        case .idle, .done:
            EmptyView()
        case .working(let text):
            HStack(spacing: 12) {
                ProgressView()
                Text(text).foregroundStyle(Color.readableSecondary)
                Spacer()
                Button("Cancel") { viewModel.cancel() }
                    .accessibilityIdentifier("add.stop")
            }
        case .results(let hits):
            VStack(alignment: .leading, spacing: 0) {
                ForEach(hits) { hit in
                    SearchHitRow(hit: hit) { viewModel.choose(hit) }
                    Divider()
                }
            }
        case .preview(let preview, let existing):
            PreviewPane(viewModel: viewModel, preview: preview, existingBookID: existing)
        case .saving:
            HStack(spacing: 12) {
                ProgressView()
                Text("Adding…").foregroundStyle(Color.readableSecondary)
            }
        case .failed(let failure):
            VStack(alignment: .leading, spacing: 12) {
                Label(failure.message, systemImage: Self.icon(for: failure.kind))
                    .foregroundStyle(Color.readableSecondary)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier(
                        failure.kind == .offline ? "add.offline" : "add.failure")
                HStack {
                    if failure.kind != .invalid && failure.kind != .closed {
                        Button(retryTitle, action: retry)
                            .accessibilityIdentifier("add.retry")
                    }
                    if failure.offersManualEntry {
                        Button("Enter Manually") { viewModel.enterManually(failure.prefill) }
                            .buttonStyle(.borderedProminent)
                            .accessibilityIdentifier("add.enterManually")
                    }
                }
            }
        }
    }

    private static func icon(for kind: AddBookViewModel.Failure.Kind) -> String {
        switch kind {
        case .offline: return "wifi.slash"
        case .notFound: return "magnifyingglass"
        case .timeout: return "clock"
        default: return "exclamationmark.triangle"
        }
    }
}

/// One search result: a work's best edition for the user's language.
private struct SearchHitRow: View {
    let hit: MetadataSearchHit
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 12) {
                CoverPlaceholder(title: hit.title, cornerRadius: 4)
                    .frame(width: 40, height: 60)
                VStack(alignment: .leading, spacing: 3) {
                    Text(hit.title).font(.headline)
                    if !hit.authors.isEmpty {
                        Text(hit.authors.joined(separator: ", "))
                            .font(.subheadline)
                            .foregroundStyle(Color.readableSecondary)
                    }
                    Text(details).font(.caption).foregroundStyle(Color.readableSecondary)
                }
                Spacer()
                if hit.existingBookID != nil {
                    Text("In Library")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.green)
                } else if hit.editionKey == nil {
                    Text("Add Manually")
                        .font(.caption)
                        .foregroundStyle(Color.readableSecondary)
                }
            }
            .padding(.vertical, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("add.result.\(hit.title)")
    }

    private var details: String {
        var parts: [String] = []
        if let year = hit.firstPublishYear { parts.append(String(year)) }
        if let language = hit.language { parts.append(LanguageName.display(language)) }
        if hit.editionCount > 1 { parts.append("\(hit.editionCount) editions") }
        return parts.joined(separator: " · ")
    }
}

/// The edition before adding: its details, the status and format to add it with, and Add.
private struct PreviewPane: View {
    @ObservedObject var viewModel: AddBookViewModel
    let preview: MetadataPreview
    let existingBookID: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top, spacing: 16) {
                PreviewCoverView(
                    keys: CoverStore.keys(for: preview.newBook), title: preview.title,
                    author: preview.authors.first
                )
                .frame(width: 100, height: 150)
                VStack(alignment: .leading, spacing: 4) {
                    Text(preview.title)
                        .font(.title2.weight(.semibold))
                        .accessibilityIdentifier("add.preview.title")
                    if let subtitle = preview.subtitle {
                        Text(subtitle).foregroundStyle(Color.readableSecondary)
                    }
                    Text(preview.authors.isEmpty ? "Unknown author" : preview.authors.joined(separator: ", "))
                        .font(.headline)
                }
            }
            VStack(alignment: .leading, spacing: 6) {
                if let pages = preview.pageCount { MetadataRow(label: "Pages", value: String(pages)) }
                if let language = preview.language {
                    MetadataRow(label: "Language", value: LanguageName.display(language))
                }
                if !preview.publishers.isEmpty {
                    MetadataRow(label: "Publisher", value: preview.publishers.joined(separator: ", "))
                }
                if let date = preview.publishDate { MetadataRow(label: "Published", value: date) }
                if !preview.isbns.isEmpty {
                    MetadataRow(label: "ISBN", value: preview.isbns.joined(separator: ", "))
                }
            }
            .textSelection(.enabled)
            if let description = preview.description {
                Text(description).font(.callout).lineLimit(6)
            }

            if let existingBookID {
                Label("Already in your library", systemImage: "checkmark.circle")
                    .foregroundStyle(.green)
                Button("Open Book") { viewModel.openExisting(existingBookID) }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("add.openExisting")
            } else {
                Picker("Status", selection: $viewModel.status) {
                    ForEach(AddBookViewModel.initialStatuses) { status in
                        Text(status.displayName).tag(status)
                    }
                }
                .pickerStyle(.segmented)
                .accessibilityIdentifier("add.status")
                Picker("Format", selection: $viewModel.format) {
                    ForEach(BookFormat.allCases, id: \.self) { format in
                        Text(format.displayName).tag(format)
                    }
                }
                .accessibilityIdentifier("add.format")
                HStack {
                    Button {
                        viewModel.add(preview)
                    } label: {
                        Text("Add to Library").frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .disabled(viewModel.isBusy)
                    .accessibilityIdentifier("add.confirm")
                    Button("Edit Details…") { viewModel.edit(preview) }
                        .controlSize(.large)
                        .disabled(viewModel.isBusy)
                        .accessibilityIdentifier("add.edit")
                }
                if let error = viewModel.saveError {
                    Text(error).font(.callout).foregroundStyle(Theme.error)
                        .accessibilityIdentifier("add.error")
                }
            }
        }
    }
}

/// Manual entry (works offline): title required; subtitle, authors, format, pages or length,
/// ISBNs, and the starting status optional.
private struct ManualEntryForm: View {
    @ObservedObject var viewModel: AddBookViewModel

    var body: some View {
        Form {
            if viewModel.isEditingPreview {
                Section {
                    Text("Editing the Open Library details. What you change is kept as your own.")
                        .font(.callout)
                        .foregroundStyle(Color.readableSecondary)
                    Button("Start Over Empty") { viewModel.clearDraft() }
                }
            }
            Section("Book") {
                TextField("Title (required)", text: $viewModel.draft.title)
                    .accessibilityIdentifier("manual.title")
                TextField("Subtitle", text: $viewModel.draft.subtitle)
                    .accessibilityIdentifier("manual.subtitle")
            }
            Section("Authors") {
                listRows(\.authors, placeholder: "Author", id: "manual.author")
                Button("Add Author") { viewModel.draft.authors.append("") }
            }
            Section("Format") {
                Picker("Format", selection: $viewModel.draft.format) {
                    ForEach(BookFormat.allCases, id: \.self) { format in
                        Text(format.displayName).tag(format)
                    }
                }
                .accessibilityIdentifier("manual.format")
                if viewModel.draft.format == .audiobook {
                    numberField("Hours", text: $viewModel.draft.hours, id: "manual.hours")
                    numberField("Minutes", text: $viewModel.draft.minutes, id: "manual.minutes")
                } else {
                    numberField("Pages", text: $viewModel.draft.pages, id: "manual.pages")
                }
            }
            Section("ISBN") {
                listRows(\.isbns, placeholder: "ISBN-10 or ISBN-13", id: "manual.isbn")
                Button("Add ISBN") { viewModel.draft.isbns.append("") }
            }
            Section("Status") {
                Picker("Status", selection: $viewModel.draft.status) {
                    ForEach(AddBookViewModel.initialStatuses) { status in
                        Text(status.displayName).tag(status)
                    }
                }
                .accessibilityIdentifier("manual.status")
            }
            Section {
                Button {
                    viewModel.saveDraft()
                } label: {
                    if viewModel.phase == .saving {
                        ProgressView()
                    } else {
                        Text("Add to Library")
                    }
                }
                .disabled(!viewModel.draft.canSave || viewModel.isBusy)
                .accessibilityIdentifier("manual.save")
                if let error = viewModel.saveError {
                    Text(error).foregroundStyle(Theme.error)
                        .accessibilityIdentifier("add.error")
                }
            }
        }
        .formStyle(.grouped)
        .disabled(viewModel.phase == .saving)
    }

    /// One editable row per value, with a remove button when there is more than one.
    @ViewBuilder
    private func listRows(
        _ keyPath: WritableKeyPath<ManualEntry, [String]>, placeholder: String, id: String
    ) -> some View {
        let values = viewModel.draft[keyPath: keyPath]
        ForEach(values.indices, id: \.self) { index in
            HStack {
                TextField(placeholder, text: Binding(
                    get: {
                        let current = viewModel.draft[keyPath: keyPath]
                        return index < current.count ? current[index] : ""
                    },
                    set: { value in
                        if index < viewModel.draft[keyPath: keyPath].count {
                            viewModel.draft[keyPath: keyPath][index] = value
                        }
                    }))
                    .autocorrectionDisabled()
                    .accessibilityIdentifier("\(id).\(index)")
                if values.count > 1 {
                    Button {
                        if index < viewModel.draft[keyPath: keyPath].count {
                            viewModel.draft[keyPath: keyPath].remove(at: index)
                        }
                    } label: {
                        Image(systemName: "minus.circle.fill").foregroundStyle(Theme.error)
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Remove \(placeholder) \(index + 1)")
                }
            }
        }
    }

    private func numberField(_ title: String, text: Binding<String>, id: String) -> some View {
        TextField(title, text: text)
            #if os(iOS)
            .keyboardType(.numberPad)
            #endif
            .accessibilityIdentifier(id)
    }
}

/// Display names for Open Library's language codes (ISO 639-2, for example `eng`).
enum LanguageName {
    static func display(_ code: String) -> String {
        Locale.current.localizedString(forLanguageCode: code) ?? code
    }
}
