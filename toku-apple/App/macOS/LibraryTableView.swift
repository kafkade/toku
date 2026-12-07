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
        Table(viewModel.books, selection: $selectedBookID, sortOrder: $sortOrder) {
            TableColumn("Title", value: \.title) { book in
                TitleCell(book: book)
                    .onAppear { viewModel.loadMoreIfNeeded(current: book) }
            }
            .width(min: 150, ideal: 250)

            TableColumn("Author", value: \.authorDisplay)
                .width(min: 100, ideal: 180)

            TableColumn("Status", value: \.statusSortKey) { book in
                Label(book.status.displayName, systemImage: book.status.systemImage)
                    .foregroundStyle(book.status.tint)
            }
            .width(min: 80, ideal: 120)

            TableColumn("Rating", value: \.ratingSortKey) { book in
                if let stars = book.starRating {
                    StarRatingView(rating: stars)
                } else {
                    Text("—").foregroundStyle(.tertiary)
                }
            }
            .width(min: 80, ideal: 100)

            TableColumn("Pages", value: \.pagesSortKey) { book in
                if let pages = book.pageCount {
                    Text("\(pages)").monospacedDigit()
                } else {
                    Text("—").foregroundStyle(.tertiary)
                }
            }
            .width(min: 50, ideal: 60)

            TableColumn("Added", value: \.addedSortKey) { book in
                Text(book.createdAt.map { String($0.prefix(10)) } ?? "—")
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
            .width(min: 80, ideal: 90)
        }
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
        .safeAreaInset(edge: .top) { filtersBar }
        .safeAreaInset(edge: .bottom) {
            if viewModel.canLoadMore { LoadMoreFooter(viewModel: viewModel).background(.bar) }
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
            .background(.bar)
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
                bookID: book.id, title: book.title, cornerRadius: 3, height: 36,
                onImage: { hasCover = $0 }
            )
            .frame(width: 24, height: 36)
            VStack(alignment: .leading, spacing: 2) {
                Text(book.title)
                    .fontWeight(.medium)
                if let subtitle = book.subtitle {
                    Text(subtitle)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("book.\(book.title)")
        .coverStateValue(hasCover)
    }
}
