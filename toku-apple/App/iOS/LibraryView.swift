import SwiftUI
import TokuKit
import TokuKitUI

/// The iPhone/iPad library: search, status chips, tag and shelf filters, sort, and a grid or
/// list that loads more books as you scroll (R-07).
struct LibraryView: View {
    @EnvironmentObject private var appState: AppState
    @ObservedObject var viewModel: LibraryViewModel
    let ffi: TokuFFI?
    /// iPad: selecting a book shows it in the detail column instead of pushing it.
    var selection: Binding<String?>?
    /// iPhone: push a book (after adding it, or opening the copy already in the library).
    var openBook: ((String) -> Void)?

    @AppStorage("library.layout") private var layout = Layout.grid
    @State private var progressBook: Book?
    @State private var bookToDelete: PendingBookDeletion?
    @State private var addRequest: AddBookRequest?
    /// The book to open once the add sheet has closed.
    @State private var bookToOpen: String?

    enum Layout: String {
        case grid, list
    }

    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    /// One column at accessibility sizes, where a card fills the width (see `BookCard`).
    private var columns: [GridItem] {
        dynamicTypeSize.isAccessibilitySize
            ? [GridItem(.flexible())]
            : [GridItem(.adaptive(minimum: 140, maximum: 180), spacing: 16)]
    }

    var body: some View {
        content
            .overlay { LibraryEmptyState(viewModel: viewModel, firstRunActions: AnyView(firstRunActions)) }
            .navigationTitle("Library")
            .navigationDestination(for: String.self) { bookID in
                if let ffi {
                    BookDetailView(bookID: bookID, ffi: ffi)
                }
            }
            .searchable(text: $viewModel.searchText, prompt: "Title or author")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button {
                        addRequest = AddBookRequest()
                    } label: {
                        Label("Add Book", systemImage: "plus")
                    }
                    .disabled(appState.ffi == nil)
                    .accessibilityIdentifier("library.add")
                }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    Button {
                        layout = layout == .grid ? .list : .grid
                    } label: {
                        Label(
                            layout == .grid ? "Show as List" : "Show as Grid",
                            systemImage: layout == .grid ? "list.bullet" : "square.grid.2x2")
                    }
                    .accessibilityIdentifier("library.layout")
                    LibrarySortMenu(viewModel: viewModel)
                    LibraryFilterMenu(viewModel: viewModel)
                }
            }
            .refreshable { viewModel.loadBooks() }
            .libraryActionAlert(viewModel)
            .confirmBookDeletion($bookToDelete, viewModel: viewModel) { deleted in
                if selection?.wrappedValue == deleted { selection?.wrappedValue = nil }
            }
            .sheet(item: $addRequest, onDismiss: openAddedBook) { request in
                if let addVM = appState.makeAddBookViewModel(mode: request.mode) {
                    AddBookView(viewModel: addVM, presentationID: request.id) { outcome in
                        bookToOpen = outcome.bookID
                        addRequest = nil
                    }
                    .environmentObject(appState)
                }
            }
            .sheet(item: $progressBook) { book in
                if let ffi {
                    ProgressSheet(bookID: book.id, ffi: ffi)
                        .presentationDetents([.medium, .large])
                }
            }
            .onAppear {
                if !viewModel.hasLoaded { viewModel.loadBooks() }
            }
    }

    @ViewBuilder
    private var content: some View {
        switch layout {
        case .grid:
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    header.padding(.horizontal)
                    LazyVGrid(columns: columns, spacing: 20) {
                        ForEach(viewModel.books) { book in
                            link(book) { BookCard(book: book, isSelected: selection?.wrappedValue == book.id) }
                                .buttonStyle(.plain)
                                .onAppear { viewModel.loadMoreIfNeeded(current: book) }
                        }
                    }
                    .padding(.horizontal)
                    LoadMoreFooter(viewModel: viewModel)
                }
            }
            .accessibilityIdentifier("library.grid")
        case .list:
            List {
                Section {
                    header
                }
                .listRowSeparator(.hidden)
                ForEach(viewModel.books) { book in
                    link(book) { BookRow(book: book) }
                        .onAppear { viewModel.loadMoreIfNeeded(current: book) }
                }
                LoadMoreFooter(viewModel: viewModel)
            }
            .listStyle(.plain)
            .accessibilityIdentifier("library.list")
        }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 8) {
            statusChips
            ActiveFiltersBar(viewModel: viewModel)
        }
    }

    @ViewBuilder
    private func link<Label: View>(_ book: Book, @ViewBuilder label: () -> Label) -> some View {
        Group {
            if let selection {
                Button { selection.wrappedValue = book.id } label: { label() }
            } else {
                NavigationLink(value: book.id) { label() }
            }
        }
        .contextMenu {
            if book.status == .reading {
                Button("Update Progress…", systemImage: "bookmark") { progressBook = book }
            }
            // Status changes (and finishing with a rating and note) happen on the book's
            // screen, which offers only what the reading state machine allows.
            Divider()
            Button("Delete Book\u{2026}", systemImage: "trash", role: .destructive) {
                bookToDelete = PendingBookDeletion(id: book.id, title: book.title)
            }
        }
    }

    /// Wrapped, not scrolled: every chip stays fully visible (no faded edge) at any text size.
    private var statusChips: some View {
        FlowLayout(spacing: 8) {
            Group {
                FilterChip(title: "All", isActive: viewModel.statusFilter == nil) {
                    viewModel.statusFilter = nil
                }
                .accessibilityIdentifier("status.all")
                ForEach(ReadingStatus.allCases) { status in
                    FilterChip(title: status.displayName, isActive: viewModel.statusFilter == status) {
                        viewModel.statusFilter = viewModel.statusFilter == status ? nil : status
                    }
                    .accessibilityIdentifier("status.\(status.rawValue)")
                }
            }
        }
    }

    @ViewBuilder
    private var firstRunActions: some View {
        VStack(spacing: 12) {
            if let importVM = appState.importVM {
                NavigationLink {
                    GoodreadsImportView(viewModel: importVM)
                } label: {
                    Label("Import from Goodreads", systemImage: "square.and.arrow.down")
                }
                .buttonStyle(.borderedProminent)
                .accessibilityIdentifier("library.firstRun.import")
            }
            Button {
                addRequest = AddBookRequest()
            } label: {
                Label("Add a Book", systemImage: "plus")
            }
            .buttonStyle(.bordered)
            .accessibilityIdentifier("library.firstRun.add")
        }
    }

    /// After the add sheet closed: show the added (or already owned) book.
    private func openAddedBook() {
        guard let id = bookToOpen else { return }
        bookToOpen = nil
        if let selection {
            selection.wrappedValue = id
        } else {
            openBook?(id)
        }
    }
}

/// A tappable status filter chip.
struct FilterChip: View {
    let title: String
    let isActive: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(.subheadline)
                .fontWeight(isActive ? .semibold : .regular)
                .padding(.horizontal, 14)
                .padding(.vertical, 7)
                .background(isActive ? Theme.shell : Theme.card)
                .foregroundStyle(isActive ? Theme.onShell : .primary)
                .clipShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isActive ? .isSelected : [])
    }
}
