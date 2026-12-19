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
    #if os(iOS)
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    #endif
    @State private var editing: EditSession?
    /// A book deleted from its edit sheet, handled once the sheet has closed.
    @State private var deletedInSheet: String?
    /// The book the user chose to delete from the ⋯ menu, fixed when the dialog opens.
    @State private var deleting: PendingBookDeletion?
    @StateObject private var viewModel: BookDetailViewModel
    @State private var showProgressSheet = false
    @State private var showFinishSheet = false
    @State private var showAbandonSheet = false
    /// The progress sheet's toolbar Log button.
    @State private var progressSubmit = 0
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
                    WholePointVStack(spacing: 24) {
                        headerSection(detail)
                        #if os(macOS)
                        // Mac: logging leads for a book being read, inline in the detail pane.
                        if detail.book.status == .reading {
                            section("Log Progress") {
                                ProgressLogForm(detail: detail, onLog: { [id = detail.book.id] type, value in
                                    try await viewModel.logProgress(bookID: id, type: type, value: value)
                                }, compact: true)
                                .id(detail.book.id)
                            }
                        }
                        #endif
                        actionButtons(detail)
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
                        if let review = detail.review {
                            section("Review") {
                                Text(review)
                                    .textSelection(.enabled)
                                    .accessibilityIdentifier("detail.reviewText")
                            }
                            .accessibilityElement(children: .contain)
                            .accessibilityIdentifier("detail.review")
                        }
                        if !detail.notes.isEmpty {
                            section("Notes") { notes(detail.notes) }
                                .accessibilityElement(children: .contain)
                                .accessibilityIdentifier("detail.notes")
                        }
                        section("Reading History") { history(detail) }
                            .accessibilityElement(children: .contain)
                            .accessibilityIdentifier("detail.history")
                    }
                    .padding()
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .background(Theme.paper)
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
        // On the Mac the book shows in the inspector under its own heading, and the window keeps
        // the screen's title.
        #if os(iOS)
        .navigationTitle(viewModel.book?.title ?? "Book")
        #endif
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
        // A change made elsewhere (a quick log, an abandon from Reading): show it here too.
        .onChange(of: appState.lastChange) { _, change in
            guard change.origin != ObjectIdentifier(viewModel),
                change.bookID == nil || change.bookID == bookID,
                viewModel.requestedID == bookID
            else { return }
            viewModel.loadBook(id: bookID)
        }
        .onAppear {
            viewModel.onChanged = { [weak viewModel] in
                appState.refreshAfterReadingChange(
                    bookID: viewModel?.requestedID, origin: viewModel)
            }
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
                        ProgressLogForm(
                            detail: detail,
                            onLog: { [id = detail.book.id] type, value in
                                try await viewModel.logProgress(bookID: id, type: type, value: value)
                                showProgressSheet = false
                            },
                            submitTrigger: progressSubmit)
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
                        ToolbarItem(placement: .confirmationAction) {
                            Button("Log") { progressSubmit += 1 }
                                .disabled(viewModel.isSaving)
                                .accessibilityIdentifier("progress.sheetLog")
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
        .sheet(isPresented: $showAbandonSheet) {
            if let detail = viewModel.current {
                AbandonSheet(title: detail.book.title) { [id = detail.book.id] note in
                    try await viewModel.abandon(bookID: id, note: note)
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

            WholePointVStack(spacing: 8) {
                Text(book.title)
                    .font(.title2)
                    .fontWeight(.bold)
                    .accessibilityIdentifier("detail.title")
                if let subtitle = book.subtitle {
                    Text(subtitle)
                        .font(.subheadline)
                        .foregroundStyle(Theme.inkSecondary)
                }
                Text(contributorLine(detail))
                    .font(.headline)
                    .foregroundStyle(Theme.inkSecondary)
                HStack(spacing: 12) {
                    StatusLabel(status: book.status)
                        .font(.callout)
                    if let stars = book.starRating {
                        StarRatingView(rating: stars)
                    }
                }
                if book.status == .reading, let entry = detail.currentProgress.first {
                    let summary = ReadingProgressSummary(
                        entry: entry, pageCount: book.pageCount,
                        durationMinutes: detail.durationMinutes)
                    WholePointVStack(spacing: 4) {
                        Text(Self.progressLine(summary))
                            .font(.subheadline)
                            .monospacedDigit()
                        if let fraction = summary.fraction {
                            ProgressBar(fraction: fraction)
                        }
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("detail.progress")
                }
                if let number = book.catalogLabel {
                    Text(number)
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(Theme.inkSecondary)
                        .accessibilityIdentifier("detail.catalog")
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
            actionRow {
                if transitions.contains(.reading) {
                    action(startTitle(book.status), "book.fill", id: "action.start", prominent: true) {
                        run { try await viewModel.changeStatus(bookID: book.id, to: .reading) }
                    }
                }
                #if os(iOS)
                // Logging leads while reading; finishing is the occasional step.
                if book.status == .reading {
                    action("Log Progress", "plus", id: "action.progress", prominent: true) {
                        showProgressSheet = true
                    }
                }
                #endif
                if transitions.contains(.read) {
                    action(
                        "Finish…", "checkmark.circle.fill", id: "action.finish",
                        prominent: book.status != .reading
                    ) {
                        showFinishSheet = true
                    }
                }
            }
            if transitions.contains(.onHold) || transitions.contains(.abandoned) {
                actionRow {
                    if transitions.contains(.onHold) {
                        action("Put on Hold", "pause.circle", id: "action.hold") {
                            run { try await viewModel.changeStatus(bookID: book.id, to: .onHold) }
                        }
                    }
                    if transitions.contains(.abandoned) {
                        action("Abandon…", "xmark.circle", id: "action.abandon") {
                            showAbandonSheet = true
                        }
                    }
                }
            }
        }
        .disabled(viewModel.isSaving)
    }

    /// Buttons side by side, or stacked where they don't fit: on the iPhone at accessibility text
    /// sizes, and on the Mac in a pane too narrow for them.
    private func actionRow<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        let buttons = content()
        #if os(iOS)
        // Chosen by text size, not `ViewThatFits`: the accessibility audit grows the text in
        // place, and buttons measured by `ViewThatFits` don't follow (it reported all four as
        // "Dynamic Type partially unsupported").
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 10))
            : AnyLayout(HStackLayout(spacing: 12))
        return layout { buttons }
        #else
        return ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) { buttons }
            VStack(alignment: .leading, spacing: 10) { buttons }
        }
        #endif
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
        WholePointVStack(spacing: 8) {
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
        if let publisher = detail.publisher {
            MetadataRow(label: "Publisher", value: publisher)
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

    /// The book's private notes, newest first, each keeping its line breaks.
    private func notes(_ notes: [BookNote]) -> some View {
        ForEach(Array(notes.enumerated()), id: \.element.id) { index, note in
            if index > 0 { Divider() }
            Text(note.content)
                .textSelection(.enabled)
                .accessibilityIdentifier("detail.note")
        }
    }

    @ViewBuilder
    private func history(_ detail: BookDetail) -> some View {
        // Goodreads' count of reads; only the reads it had dates for are listed below (D3).
        let readCount = detail.readCount.flatMap { $0 > 1 ? $0 : nil }
        if let readCount {
            Text("Read \(readCount) times (Goodreads)")
                .font(.subheadline)
                .monospacedDigit()
                .foregroundStyle(Theme.inkSecondary)
                .accessibilityIdentifier("detail.readCount")
        }
        if detail.sessions.isEmpty && detail.recentProgress.isEmpty && readCount == nil {
            Text("No readings yet.")
                .foregroundStyle(Theme.inkSecondary)
        }
        let longest = detail.sessions.compactMap(Self.days).max() ?? 1
        ForEach(detail.sessions) { session in
            WholePointVStack(spacing: 2) {
                HStack {
                    Text(sessionTitle(session, open: session.id == detail.openSessionId))
                        .font(.subheadline.weight(.medium))
                    if let rating = session.rating {
                        StarRatingView(rating: Double(rating) / 2)
                    }
                }
                if let days = Self.days(session) {
                    ReadingLengthBar(days: days, longest: longest)
                }
                if let notes = session.notes, !notes.isEmpty {
                    Text(notes)
                        .font(.callout)
                        .foregroundStyle(Theme.inkSecondary)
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
                        .foregroundStyle(Theme.inkSecondary)
                    Button {
                        progressToDelete = (detail.book.id, entry)
                    } label: {
                        Image(systemName: "trash")
                            #if os(iOS)
                            .frame(minWidth: 44, minHeight: 44)
                            #endif
                            .contentShape(Rectangle())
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
            .foregroundStyle(Theme.inkSecondary)
    }

    /// "p. 250 of 496 · 50%", "37%".
    static func progressLine(_ summary: ReadingProgressSummary) -> String {
        guard let fraction = summary.fraction, summary.type != .percent else { return summary.text }
        return "\(summary.text) · \(Int((fraction * 100).rounded()))%"
    }

    /// Whole UTC days a reading took (or has taken so far), at least 1; `nil` when the start
    /// isn't known.
    static func days(_ session: ReadingSessionEntry) -> Int? {
        guard let start = session.startedAt.flatMap(ReadingDates.parse) else { return nil }
        let end = session.finishedAt.flatMap(ReadingDates.parse) ?? Date()
        let days = ReadingDates.calendar.dateComponents(
            [.day], from: ReadingDates.startOfDay(start), to: ReadingDates.startOfDay(end)
        ).day ?? 0
        return max(1, days + 1)
    }

    private func sessionTitle(_ session: ReadingSessionEntry, open: Bool) -> String {
        let finished = session.finishedAt.flatMap(ReadingDates.dayText)
        guard let startedAt = session.startedAt else {
            // An imported read: only its finish date is known.
            return finished.map { "Read – \($0)" } ?? "Read"
        }
        let start = ReadingDates.dayText(startedAt) ?? "?"
        if let finished {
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

/// A reading drawn to its length: the bar is as long as the reading's days, relative to the
/// book's longest reading. The day count is also written beside it.
private struct ReadingLengthBar: View {
    let days: Int
    let longest: Int
    @ScaledMetric(relativeTo: .caption) private var maxWidth: CGFloat = 160

    var body: some View {
        HStack(spacing: 8) {
            Capsule()
                .fill(Theme.accent)
                .frame(width: max(6, maxWidth * CGFloat(days) / CGFloat(max(longest, 1))), height: 6)
                .accessibilityHidden(true)
            Text(days == 1 ? "1 day" : "\(days) days")
                .font(.caption)
                .monospacedDigit()
                .foregroundStyle(Theme.inkSecondary)
        }
    }
}

/// How far a reading has come, as a thin accent bar (the figure is written beside it). Up to
/// 160 points, narrower in a narrow pane.
private struct ProgressBar: View {
    let fraction: Double
    @ScaledMetric(relativeTo: .caption) private var width: CGFloat = 160

    var body: some View {
        Capsule().fill(Theme.rule)
            .overlay(alignment: .leading) {
                GeometryReader { bar in
                    Capsule().fill(Theme.accent)
                        .frame(width: max(4, bar.size.width * fraction))
                }
            }
            .frame(maxWidth: width)
            .frame(height: 5)
            .accessibilityHidden(true)
    }
}

/// A leading-aligned vertical stack that starts every child on a whole point. Text heights are
/// often fractional (a two-line title is 42.5 points), and in a plain stack everything after
/// lands between pixels, which a 1× display draws blurred.
private struct WholePointVStack: Layout {
    var spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        var height: CGFloat = 0
        var width: CGFloat = 0
        for (index, subview) in subviews.enumerated() {
            let size = subview.sizeThatFits(ProposedViewSize(width: proposal.width, height: nil))
            height += size.height.rounded(.up) + (index > 0 ? spacing : 0)
            width = max(width, size.width)
        }
        return CGSize(width: proposal.width ?? width, height: height)
    }

    func placeSubviews(
        in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
    ) {
        var y = bounds.minY.rounded()
        for subview in subviews {
            let size = subview.sizeThatFits(ProposedViewSize(width: bounds.width, height: nil))
            subview.place(
                at: CGPoint(x: bounds.minX.rounded(), y: y),
                proposal: ProposedViewSize(width: bounds.width, height: size.height))
            y += size.height.rounded(.up) + spacing
        }
    }
}
