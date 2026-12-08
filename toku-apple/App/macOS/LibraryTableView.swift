import SwiftUI
import TokuKit
import TokuKitUI

extension Book {
    // Sort keys for the table's column headers; the actual sort runs in Rust.
    var statusSortKey: String { status.rawValue }
    var ratingSortKey: Int { rating ?? -1 }
    var pagesSortKey: Int { pageCount ?? -1 }
    var addedSortKey: String { createdAt ?? "" }
}

/// The Mac library table: sortable columns (sorted by the query, across all pages), filters
/// in the toolbar, and more rows loaded as you scroll (R-07).
struct LibraryTableView: View {
    @ObservedObject var viewModel: LibraryViewModel
    @Binding var selectedBookID: String?
    @State private var bookToDelete: PendingBookDeletion?
    @EnvironmentObject private var appState: AppState
    var onImport: () -> Void
    var onAdd: () -> Void
    @State private var sortOrder: [KeyPathComparator<Book>]

    init(
        viewModel: LibraryViewModel, selectedBookID: Binding<String?>,
        onImport: @escaping () -> Void, onAdd: @escaping () -> Void
    ) {
        self.viewModel = viewModel
        _selectedBookID = selectedBookID
        self.onImport = onImport
        self.onAdd = onAdd
        _sortOrder = State(initialValue: [Self.comparator(viewModel.sort, viewModel.descending)])
    }

    var body: some View {
        Table(
            viewModel.books, selection: $selectedBookID, sortOrder: $sortOrder
        ) {
            // Not sortable: the number is the order added, which Date Added sorts by.
            TableColumn("№") { book in
                Text(book.catalogNumber.map { String(format: "%04d", $0) } ?? "")
                    .monospacedDigit()
                    .foregroundStyle(Theme.inkSecondary)
                    .accessibilityLabel(book.catalogLabel ?? "")
            }
            .width(min: 40, ideal: 44, max: 64)

            TableColumn("Title", value: \.title) { book in
                TitleCell(book: book)
                    .onAppear { viewModel.loadMoreIfNeeded(current: book) }
            }
            .width(min: 120, ideal: 180)

            TableColumn("Author", value: \.authorDisplay)
                .width(min: 90, ideal: 130)

            TableColumn("Status", value: \.statusSortKey) { book in
                StatusLabel(status: book.status)
            }
            .width(min: 90, ideal: 104)

            TableColumn("Rating", value: \.ratingSortKey) { book in
                if let stars = book.starRating {
                    StarRatingView(rating: stars)
                } else {
                    // Empty: no rating.
                    EmptyView()
                }
            }
            .width(min: 70, ideal: 80)

            TableColumn("Pages", value: \.pagesSortKey) { book in
                if let pages = book.pageCount {
                    Text("\(pages)").monospacedDigit()
                } else {
                    // Empty, like an unrated book's rating: a lone dash is too faint to read.
                    EmptyView()
                }
            }
            .width(min: 40, ideal: 44)

            TableColumn("Added", value: \.addedSortKey) { book in
                Text(book.createdAt.map { String($0.prefix(10)) } ?? "—")
                    .monospacedDigit()
                    .foregroundStyle(Color.readableSecondary)
            }
            .width(min: 76, ideal: 80)
        }
        .accessibilityLabel("Library")
        .scrollContentBackground(.hidden)
        .background(Theme.paper)
        .alternatingRowBackgrounds(.disabled)
        .onChange(of: sortOrder) { _, order in
            guard let first = order.first else { return }
            viewModel.setSort(Self.sort(for: first.keyPath), descending: first.order == .reverse)
        }
        // Keep the column header in step when the sort changes elsewhere (grid menu).
        .onChange(of: viewModel.sort) { _, _ in syncHeader() }
        .onChange(of: viewModel.descending) { _, _ in syncHeader() }
        .libraryActionAlert(viewModel)
        .contextMenu(forSelectionType: String.self) { ids in
            if let id = ids.first, let book = viewModel.books.first(where: { $0.id == id }) {
                Button("Delete Book\u{2026}", role: .destructive) {
                    bookToDelete = PendingBookDeletion(id: book.id, title: book.title)
                }
            }
        }
        .confirmBookDeletion($bookToDelete, viewModel: viewModel) { deleted in
            if selectedBookID == deleted { selectedBookID = nil }
        }
        .overlay { LibraryEmptyState(viewModel: viewModel, firstRunActions: AnyView(firstRunActions)) }
        .safeAreaInset(edge: .top) {
            VStack(spacing: 0) {
                if !viewModel.hasActiveQuery, let readingVM = appState.readingVM {
                    NowReadingStrip(viewModel: readingVM, selectedBookID: $selectedBookID)
                }
                filtersBar
            }
        }
        .safeAreaInset(edge: .bottom) {
            // Rows load as you scroll; the bar shows only while a page loads (or a page failed,
            // to offer Load More).
            if viewModel.canLoadMore && (viewModel.isLoadingMore || viewModel.errorMessage != nil) {
                LoadMoreFooter(viewModel: viewModel).background(.bar)
            }
        }
        .navigationTitle("Library")
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button(action: onAdd) {
                    Label("Add Book", systemImage: "plus")
                }
                .help("Add a book (⌘N)")
                .accessibilityIdentifier("library.add")
                LibraryFilterMenu(viewModel: viewModel)
            }
        }
        .onAppear {
            if !viewModel.hasLoaded { viewModel.loadBooks() }
        }
    }

    private var filtersBar: some View {
        ActiveFiltersBar(viewModel: viewModel)
            .padding(.horizontal)
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Theme.paper)
    }

    private var firstRunActions: some View {
        HStack {
            Button("Import from Goodreads…", action: onImport)
                .buttonStyle(.borderedProminent)
                .accessibilityIdentifier("library.firstRun.import")
            Button("Add a Book…", action: onAdd)
                .accessibilityIdentifier("library.firstRun.add")
        }
    }

    private func syncHeader() {
        let wanted = Self.comparator(viewModel.sort, viewModel.descending)
        if sortOrder.first != wanted { sortOrder = [wanted] }
    }

    private static func comparator(_ sort: BookSort, _ descending: Bool) -> KeyPathComparator<Book> {
        let order: SortOrder = descending ? .reverse : .forward
        switch sort {
        case .title: return KeyPathComparator(\Book.title, order: order)
        case .author: return KeyPathComparator(\Book.authorDisplay, order: order)
        case .status: return KeyPathComparator(\Book.statusSortKey, order: order)
        case .rating: return KeyPathComparator(\Book.ratingSortKey, order: order)
        case .pages: return KeyPathComparator(\Book.pagesSortKey, order: order)
        case .dateAdded: return KeyPathComparator(\Book.addedSortKey, order: order)
        }
    }

    private static func sort(for keyPath: PartialKeyPath<Book>) -> BookSort {
        switch keyPath {
        case \Book.authorDisplay: return .author
        case \Book.statusSortKey: return .status
        case \Book.ratingSortKey: return .rating
        case \Book.pagesSortKey: return .pages
        case \Book.addedSortKey: return .dateAdded
        default: return .title
        }
    }
}

/// The title cell: a small cover, the title, and the subtitle.
private struct TitleCell: View {
    let book: Book
    @State private var hasCover = false

    var body: some View {
        HStack(spacing: 8) {
            CoverView(
                bookID: book.id, title: book.title, cornerRadius: 2, height: 24,
                onImage: { hasCover = $0 }
            )
            .frame(width: 16, height: 24)
            VStack(alignment: .leading, spacing: 2) {
                Text(book.title)
                    .fontWeight(.medium)
                if let subtitle = book.subtitle {
                    Text(subtitle)
                        .font(.caption)
                        .foregroundStyle(Color.readableSecondary)
                }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("book.\(book.title)")
        .coverStateValue(hasCover)
    }
}

/// The books being read, above the Mac library: compact cards washed teal to their progress,
/// each with Log one click away. Selecting a card shows the book in the detail pane.
private struct NowReadingStrip: View {
    @ObservedObject var viewModel: ReadingNowViewModel
    @Binding var selectedBookID: String?
    @EnvironmentObject private var appState: AppState
    @State private var logging: NowReadingItem?

    var body: some View {
        if !viewModel.now.reading.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Label("Now Reading", systemImage: "book")
                    .font(.headline)
                    .accessibilityAddTraits(.isHeader)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 10) {
                        ForEach(viewModel.now.reading) { item in
                            card(item)
                        }
                    }
                }
            }
            .padding(.horizontal)
            .padding(.vertical, 10)
            .background(Theme.paper)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("library.nowReading")
            .sheet(item: $logging) { item in
                if let ffi = appState.ffi {
                    ProgressSheet(bookID: item.id, ffi: ffi)
                        .environmentObject(appState)
                }
            }
        }
    }

    private func card(_ item: NowReadingItem) -> some View {
        let selected = selectedBookID == item.id
        return HStack(spacing: 10) {
            Button { selectedBookID = item.id } label: {
                HStack(spacing: 10) {
                    CoverView(
                        bookID: item.book.id, title: item.book.title, cornerRadius: 3, height: 54)
                    .frame(width: 36, height: 54)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item.book.title).font(.callout.weight(.semibold)).lineLimit(1)
                        Text(item.book.authorDisplay)
                            .font(.caption).foregroundStyle(Theme.inkSecondary).lineLimit(1)
                        Text(item.progress?.text ?? "Not started")
                            .font(.caption).monospacedDigit()
                    }
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(
                "\(item.book.title), \(item.book.authorDisplay), \(item.progress?.text ?? "not started")")
            .accessibilityAddTraits(selected ? .isSelected : [])
            .accessibilityIdentifier("nowReading.\(item.book.title)")
            Button("Log") { logging = item }
                .buttonStyle(.borderedProminent)
                .tint(Theme.shell)
                .controlSize(.small)
                .accessibilityLabel("Log progress for \(item.book.title)")
                .accessibilityIdentifier("nowReading.log.\(item.book.title)")
        }
        .padding(8)
        .frame(width: 270)
        .background { ProgressWash(fraction: item.progress?.fraction) }
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(
            RoundedRectangle(cornerRadius: 8)
                .strokeBorder(selected ? Theme.accent : Theme.rule, lineWidth: selected ? 2 : 1))
    }
}
