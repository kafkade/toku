import SwiftUI
import TokuKit
import TokuKitUI

/// Full book details: pushed on iPhone, the detail pane on iPad and Mac. Shows the cover
/// placeholder, metadata, identifiers, tags, shelves, and reading history; edits and deletes
/// the book (R-09).
struct BookDetailView: View {
    let bookID: String
    let ffi: TokuFFI
    /// The book was deleted: the split presenters clear their selection (if it's still this
    /// book). Nil on iPhone, where the screen pops itself.
    var onDeleted: ((String) -> Void)?
    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss
    @State private var editing: EditSession?
    /// A book deleted from its edit sheet, handled once the sheet has closed.
    @State private var deletedInSheet: String?
    /// The book the user chose to delete from the ⋯ menu, fixed when the dialog opens.
    @State private var deleting: PendingBookDeletion?
    @StateObject private var viewModel: BookDetailViewModel
    @State private var showProgressSheet = false
    @State private var showFinishSheet = false
    @State private var actionError: String?
    /// The progress entry to delete, with the book it belongs to.
    @State private var progressToDelete: (bookID: String, entry: ProgressEntry)?

    init(bookID: String, ffi: TokuFFI, onDeleted: ((String) -> Void)? = nil) {
        self.bookID = bookID
        self.ffi = ffi
        self.onDeleted = onDeleted
        _viewModel = StateObject(wrappedValue: BookDetailViewModel(ffi: ffi))
    }

    /// One presentation of the edit sheet.
    private struct EditSession: Identifiable {
        let id = UUID()
        let editor: BookEditor
    }

    var body: some View {
        Group {
            if let detail = viewModel.current {
                ScrollView {
                    VStack(alignment: .leading, spacing: 24) {
                        headerSection(detail)
                        actionButtons(detail)
                        #if os(macOS)
                        // Mac: log progress inline in the detail pane.
                        if detail.book.status == .reading {
                            section("Log Progress") {
                                ProgressLogForm(detail: detail, onLog: { [id = detail.book.id] type, value in
                                    try await viewModel.logProgress(bookID: id, type: type, value: value)
                                }, compact: true)
                                .id(detail.book.id)
                            }
                        }
                        #endif
                        if let description = detail.description, !description.isEmpty {
                            section("Description") {
                                Text(description)
                                    .textSelection(.enabled)
                            }
                        }
                        section("Details") { metadata(detail) }
                        if !identifiers(detail).isEmpty {
                            section("Identifiers") {
                                ForEach(identifiers(detail), id: \.0) { label, value in
                                    MetadataRow(label: label, value: value)
                                        .textSelection(.enabled)
                                }
                            }
                            .accessibilityIdentifier("detail.identifiers")
                        }
                        if !detail.tags.isEmpty {
                            section("Tags") { chips(detail.tags.map(\.displayName)) }
                                .accessibilityIdentifier("detail.tags")
                        }
                        if !detail.shelves.isEmpty {
                            section("Shelves") { chips(detail.shelves) }
                                .accessibilityIdentifier("detail.shelves")
                        }
                        section("Reading History") { history(detail) }
                            .accessibilityElement(children: .contain)
                            .accessibilityIdentifier("detail.history")
                    }
                    .padding()
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .confirmingBookDeletion(
                    Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
                    title: deleting?.title ?? detail.book.title
                ) { [target = deleting] in
                    guard let target else { return }
                    Task {
                        do {
                            try await viewModel.deleteBook(id: target.id)
                            leave(deleted: target.id)
                        } catch {
                            actionError = error.localizedDescription
                        }
                    }
                }
            } else if viewModel.isLoading {
                ProgressView()
            } else if let error = viewModel.errorMessage {
                ContentUnavailableView(
                    "Couldn't Load the Book",
                    systemImage: "exclamationmark.triangle",
                    description: Text(error)
                )
            } else {
                ContentUnavailableView(
                    "No Book Selected",
                    systemImage: "book",
                    description: Text("Select a book from the library.")
                )
            }
        }
        .navigationTitle(viewModel.book?.title ?? "Book")
        .toolbar {
            if let detail = viewModel.current {
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        editing = EditSession(editor: BookEditor(detail: detail, ffi: ffi))
                    } label: {
                        Label("Edit", systemImage: "pencil")
                    }
                    .help("Edit this book's details, tags, and shelves")
                    .accessibilityIdentifier("detail.edit")
                }
                ToolbarItem(placement: .primaryAction) {
                    Menu {
                        Button("Delete Book\u{2026}", systemImage: "trash", role: .destructive) {
                            deleting = PendingBookDeletion(id: detail.book.id, title: detail.book.title)
                        }
                        .accessibilityIdentifier("detail.delete")
                    } label: {
                        Label("More", systemImage: "ellipsis.circle")
                    }
                    .accessibilityIdentifier("detail.more")
                }
            }
        }
        .sheet(item: $editing, onDismiss: finishDeletionFromSheet) { session in
            BookEditView(
                editor: session.editor,
                onSaved: { [id = session.editor.bookID] in viewModel.bookWasEdited(id: id) },
                onDeleted: { [id = session.editor.bookID] in deletedInSheet = id })
        }

        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #else
        .frame(minWidth: 280, idealWidth: 340)
        #endif
        .onChange(of: bookID) { _, newID in
            viewModel.loadBook(id: newID)
        }
        .onAppear {
            viewModel.onChanged = { appState.refreshAfterReadingChange() }
            viewModel.loadBook(id: bookID)
        }
        .alert(
            "Couldn't Update the Book",
            isPresented: Binding(get: { actionError != nil }, set: { if !$0 { actionError = nil } })
        ) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(actionError ?? "")
        }
        .sheet(isPresented: $showProgressSheet) {
            if let detail = viewModel.current {
                NavigationStack {
                    ScrollView {
                        ProgressLogForm(detail: detail) { [id = detail.book.id] type, value in
                            try await viewModel.logProgress(bookID: id, type: type, value: value)
                            showProgressSheet = false
                        }
                        .padding()
                    }
                    .navigationTitle("Update Progress")
                    #if os(iOS)
                    .navigationBarTitleDisplayMode(.inline)
                    #endif
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) {
                            Button("Cancel") { showProgressSheet = false }
                        }
                    }
                }
                .presentationDetents([.medium, .large])
            }
        }
        .sheet(isPresented: $showFinishSheet) {
            if let detail = viewModel.current {
                FinishReadingSheet(detail: detail) { [id = detail.book.id] day, rating, note in
                    try await viewModel.finish(bookID: id, day: day, rating: rating, notes: note)
                }
            }
        }
        .confirmationDialog(
            "Delete this progress entry?",
            isPresented: Binding(
                get: { progressToDelete != nil }, set: { if !$0 { progressToDelete = nil } }),
            titleVisibility: .visible,
            presenting: progressToDelete
        ) { entry in
            Button("Delete", role: .destructive) {
                Task {
                    do {
                        try await viewModel.deleteProgress(bookID: entry.bookID, entryID: entry.entry.id)
                    } catch {
                        actionError = error.localizedDescription
                    }
                }
            }
        }
    }

    // MARK: - Deleting

    private func finishDeletionFromSheet() {
        guard let id = deletedInSheet else { return }
        deletedInSheet = nil
        viewModel.bookWasDeleted(id: id)
        leave(deleted: id)
    }

    /// Close the deleted book's screen: the split presenter clears its selection; on iPhone the
    /// screen pops.
    private func leave(deleted id: String) {
        if let onDeleted {
            onDeleted(id)
        } else if id == bookID {
            dismiss()
        }
    }

    // MARK: - Header

    @ViewBuilder
    private func headerSection(_ detail: BookDetail) -> some View {
        let book = detail.book
        HStack(alignment: .top, spacing: 16) {
            CoverView(
                bookID: book.id, title: book.title, author: book.authors.first, cornerRadius: 10,
                height: 150, testID: "detail.cover"
            )
            .frame(width: 100, height: 150)
                .shadow(radius: 3)

            VStack(alignment: .leading, spacing: 8) {
                Text(book.title)
                    .font(.title2)
                    .fontWeight(.bold)
                    .accessibilityIdentifier("detail.title")
                if let subtitle = book.subtitle {
                    Text(subtitle)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                Text(contributorLine(detail))
                    .font(.headline)
                    .foregroundStyle(.secondary)
                HStack(spacing: 12) {
                    Label(book.status.displayName, systemImage: book.status.systemImage)
                        .font(.callout)
                        .foregroundStyle(book.status.tint)
                    if let stars = book.starRating {
                        StarRatingView(rating: stars)
                    }
                }
            }
        }
    }

    private func contributorLine(_ detail: BookDetail) -> String {
        guard !detail.contributors.isEmpty else { return detail.book.authorDisplay }
        return detail.contributors.map { c in
            c.role == "author" ? c.name : "\(c.name) (\(c.role))"
        }
        .joined(separator: ", ")
    }

    // MARK: - Actions

    /// The reading actions the state machine allows from the book's status (from Rust).
    @ViewBuilder
    private func actionButtons(_ detail: BookDetail) -> some View {
        let book = detail.book
        let transitions = detail.availableTransitions
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 12) {
                if transitions.contains(.reading) {
                    action(startTitle(book.status), "book.fill", id: "action.start", prominent: true) {
                        run { try await viewModel.changeStatus(bookID: book.id, to: .reading) }
                    }
                }
                if transitions.contains(.read) {
                    action("Finish…", "checkmark.circle.fill", id: "action.finish", prominent: true) {
                        showFinishSheet = true
                    }
                }
                #if os(iOS)
                if book.status == .reading {
                    action("Update Progress", "bookmark.fill", id: "action.progress") {
                        showProgressSheet = true
                    }
                }
                #endif
            }
            if transitions.contains(.onHold) || transitions.contains(.abandoned) {
                HStack(spacing: 12) {
                    if transitions.contains(.onHold) {
                        action("Put on Hold", "pause.circle", id: "action.hold") {
                            run { try await viewModel.changeStatus(bookID: book.id, to: .onHold) }
                        }
                    }
                    if transitions.contains(.abandoned) {
                        action("Abandon", "xmark.circle", id: "action.abandon") {
                            run { try await viewModel.changeStatus(bookID: book.id, to: .abandoned) }
                        }
                    }
                }
            }
        }
        .disabled(viewModel.isSaving)
    }

    private func startTitle(_ status: ReadingStatus) -> String {
        switch status {
        case .read: return "Read Again"
        case .onHold, .abandoned: return "Resume Reading"
        default: return "Start Reading"
        }
    }

    @ViewBuilder
    private func action(
        _ title: String, _ icon: String, id: String, prominent: Bool = false,
        perform: @escaping () -> Void
    ) -> some View {
        let button = Button(action: perform) {
            Label(title, systemImage: icon).frame(maxWidth: .infinity)
        }
        .controlSize(.large)
        .accessibilityIdentifier(id)
        if prominent {
            button.buttonStyle(.borderedProminent)
        } else {
            button.buttonStyle(.bordered)
        }
    }

    /// Run a reading action; show its error in an alert.
    private func run(_ body: @escaping () async throws -> Void) {
        Task {
            do {
                try await body()
            } catch {
                actionError = error.localizedDescription
            }
        }
    }

    // MARK: - Sections

    private func section<Content: View>(
        _ title: String, @ViewBuilder content: () -> Content
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(.headline)
            content()
        }
    }

    @ViewBuilder
    private func metadata(_ detail: BookDetail) -> some View {
        let book = detail.book
        MetadataRow(label: "Format", value: book.format.displayName)
        if let pages = book.pageCount {
            MetadataRow(label: "Pages", value: "\(pages)")
        }
        if let minutes = detail.durationMinutes {
            MetadataRow(label: "Length", value: "\(minutes / 60) h \(minutes % 60) min")
        }
        if let pubDate = book.pubDate {
            MetadataRow(label: "Published", value: pubDate)
        }
        if let language = book.language {
            MetadataRow(label: "Language", value: language.uppercased())
        }
        if let added = book.createdAt.flatMap(Self.parseDate) {
            MetadataRow(label: "Added", value: added.formatted(date: .abbreviated, time: .omitted))
        }
    }

    private func identifiers(_ detail: BookDetail) -> [(String, String)] {
        var rows = detail.isbns.map { ($0.count == 10 ? "ISBN-10" : "ISBN", $0) }
        if let goodreads = detail.goodreadsId { rows.append(("Goodreads", goodreads)) }
        if let calibre = detail.calibreId { rows.append(("Calibre", String(calibre))) }
        return rows
    }

    private func chips(_ names: [String]) -> some View {
        FlowLayout(spacing: 6) {
            ForEach(names, id: \.self) { name in
                Text(name)
                    .font(.caption)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(.quaternary)
                    .clipShape(Capsule())
            }
        }
    }

    @ViewBuilder
    private func history(_ detail: BookDetail) -> some View {
        if detail.sessions.isEmpty && detail.recentProgress.isEmpty {
            Text("No readings yet.")
                .foregroundStyle(.secondary)
        }
        ForEach(detail.sessions) { session in
            VStack(alignment: .leading, spacing: 2) {
                HStack {
                    Text(sessionTitle(session, open: session.id == detail.openSessionId))
                        .font(.subheadline.weight(.medium))
                    if let rating = session.rating {
                        StarRatingView(rating: Double(rating) / 2)
                    }
                }
                if let notes = session.notes, !notes.isEmpty {
                    Text(notes)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("history.session")
        }
        if !detail.recentProgress.isEmpty {
            Text("Recent Progress")
                .font(.subheadline.weight(.semibold))
                .padding(.top, 4)
            ForEach(detail.recentProgress) { entry in
                HStack {
                    Text(progressText(entry))
                    Spacer()
                    Text(ReadingDates.dayText(entry.loggedAt) ?? "")
                        .foregroundStyle(.secondary)
                    Button {
                        progressToDelete = (detail.book.id, entry)
                    } label: {
                        Image(systemName: "trash")
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Delete \(progressText(entry))")
                    .accessibilityIdentifier("history.progress.delete")
                }
                .font(.callout)
                .contextMenu {
                    Button("Delete Entry", systemImage: "trash", role: .destructive) {
                        progressToDelete = (detail.book.id, entry)
                    }
                }
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("history.progress")
            }
        }
        Text("Reading dates are in UTC.")
            .font(.footnote)
            .foregroundStyle(.tertiary)
    }

    private func sessionTitle(_ session: ReadingSessionEntry, open: Bool) -> String {
        let start = ReadingDates.dayText(session.startedAt) ?? "?"
        if let finished = session.finishedAt.flatMap(ReadingDates.dayText) {
            return "Read \(start) – \(finished)"
        }
        return open ? "Reading since \(start)" : "Started \(start), not finished"
    }

    private func progressText(_ entry: ProgressEntry) -> String {
        switch entry.progressType {
        case .page: return "Page \(entry.value)"
        case .percent: return "\(entry.value)%"
        case .chapter: return "Chapter \(entry.value)"
        case .duration: return "\(entry.value) min"
        }
    }

    private static func day(_ date: Date) -> String {
        date.formatted(date: .abbreviated, time: .omitted)
    }

    private static func parseDate(_ string: String) -> Date? {
        (try? Date.ISO8601FormatStyle(includingFractionalSeconds: true).parse(string))
            ?? (try? Date.ISO8601FormatStyle().parse(string))
    }

    // MARK: - Helpers
}
