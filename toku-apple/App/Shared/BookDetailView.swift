import SwiftUI
import TokuKit
import TokuKitUI

/// Full book details: pushed on iPhone, the detail pane on iPad and Mac. Shows the cover
/// placeholder, metadata, identifiers, tags, shelves, and reading history.
struct BookDetailView: View {
    let bookID: String
    let ffi: TokuFFI
    @EnvironmentObject private var appState: AppState
    @StateObject private var viewModel: BookDetailViewModel
    @State private var showProgressSheet = false
    @State private var actionError: String?

    init(bookID: String, ffi: TokuFFI) {
        self.bookID = bookID
        self.ffi = ffi
        _viewModel = StateObject(wrappedValue: BookDetailViewModel(ffi: ffi))
    }

    var body: some View {
        Group {
            if let detail = viewModel.current {
                ScrollView {
                    VStack(alignment: .leading, spacing: 24) {
                        headerSection(detail)
                        actionButtons(detail.book)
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
                            .accessibilityIdentifier("detail.history")
                    }
                    .padding()
                    .frame(maxWidth: .infinity, alignment: .leading)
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
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #else
        .frame(minWidth: 280, idealWidth: 340)
        #endif
        .onChange(of: bookID) { _, newID in
            viewModel.loadBook(id: newID)
        }
        .onAppear {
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
            if let book = viewModel.book {
                ProgressUpdateSheet(
                    book: book,
                    viewModel: appState.libraryVM,
                    onSave: { viewModel.loadBook(id: bookID) }
                )
                .presentationDetents([.medium])
            }
        }
    }

    // MARK: - Header

    @ViewBuilder
    private func headerSection(_ detail: BookDetail) -> some View {
        let book = detail.book
        HStack(alignment: .top, spacing: 16) {
            CoverPlaceholder(title: book.title, cornerRadius: 10)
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

    @ViewBuilder
    private func actionButtons(_ book: Book) -> some View {
        HStack(spacing: 12) {
            if book.status == .reading {
                Button {
                    showProgressSheet = true
                } label: {
                    Label("Update Progress", systemImage: "bookmark.fill")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
            }

            Menu {
                ForEach(ReadingStatus.allCases) { status in
                    Button(status.displayName) {
                        updateStatus(book: book, status: status)
                    }
                }
            } label: {
                Label("Status", systemImage: "arrow.triangle.2.circlepath")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .controlSize(.large)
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
            Text("No reading sessions yet.")
                .foregroundStyle(.secondary)
        }
        ForEach(detail.sessions) { session in
            VStack(alignment: .leading, spacing: 2) {
                HStack {
                    Text(sessionTitle(session))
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
        }
        if !detail.recentProgress.isEmpty {
            Text("Recent Progress")
                .font(.subheadline.weight(.semibold))
                .padding(.top, 4)
            ForEach(detail.recentProgress) { entry in
                HStack {
                    Text(progressText(entry))
                    Spacer()
                    if let date = Self.parseDate(entry.loggedAt) {
                        Text(date.formatted(date: .abbreviated, time: .omitted))
                            .foregroundStyle(.secondary)
                    }
                }
                .font(.callout)
                .accessibilityElement(children: .combine)
            }
        }
    }

    private func sessionTitle(_ session: ReadingSessionEntry) -> String {
        let start = Self.parseDate(session.startedAt).map(Self.day) ?? "?"
        if let finished = session.finishedAt.flatMap(Self.parseDate) {
            return "Read \(start) – \(Self.day(finished))"
        }
        return "Started \(start)"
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

    private func updateStatus(book: Book, status: ReadingStatus) {
        let ffiRef = ffi
        let id = book.id
        // Off the main actor: the FFI call can wait behind a long import.
        Task.detached {
            let result = Result { try ffiRef.updateBookStatus(id: id, status: status) }
            await MainActor.run {
                if case .failure(let error) = result {
                    actionError = error.localizedDescription
                    return
                }
                // The user may have moved on to another book meanwhile.
                if viewModel.requestedID == id { viewModel.loadBook(id: id) }
                appState.libraryVM?.loadBooks()
                appState.statsVM?.loadStats()
            }
        }
    }
}
