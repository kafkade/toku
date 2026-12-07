import SwiftUI
import TokuKit
import TokuKitUI

// Pieces shared by the iPhone and Mac library screens.

extension ReadingStatus {
    var tint: Color {
        switch self {
        case .wantToRead: return .blue
        case .reading: return .green
        case .read: return .secondary
        case .onHold: return .orange
        case .abandoned: return .red
        }
    }
}

/// A generated cover (title on a color derived from the title) until real covers land (#267).
struct CoverPlaceholder: View {
    let title: String
    var author: String?
    var cornerRadius: CGFloat = 8

    var body: some View {
        RoundedRectangle(cornerRadius: cornerRadius)
            .fill(Self.color(for: title))
            .overlay {
                VStack(spacing: 4) {
                    Text(title)
                        .font(.caption)
                        .fontWeight(.semibold)
                        .multilineTextAlignment(.center)
                        .lineLimit(3)
                    if let author {
                        Text(author)
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
                .foregroundStyle(.black.opacity(0.8))
                .padding(8)
            }
            .accessibilityHidden(true)
    }

    /// A stable pastel color (Swift's `hashValue` changes between launches).
    static func color(for title: String) -> Color {
        let sum = title.unicodeScalars.reduce(0) { ($0 &* 31 &+ Int($1.value)) & 0xFFFF }
        return Color(hue: Double(sum % 360) / 360.0, saturation: 0.3, brightness: 0.9)
    }
}

/// Status, tag, and shelf filters plus sort, in one toolbar menu.
struct LibraryFilterMenu: View {
    @ObservedObject var viewModel: LibraryViewModel

    var body: some View {
        Menu {
            Picker("Status", selection: $viewModel.statusFilter) {
                Text("Any Status").tag(ReadingStatus?.none)
                ForEach(ReadingStatus.allCases) { status in
                    Label(status.displayName, systemImage: status.systemImage)
                        .tag(ReadingStatus?.some(status))
                }
            }
            if !viewModel.tags.isEmpty {
                Picker("Tag", selection: $viewModel.tagFilter) {
                    Text("Any Tag").tag(Tag?.none)
                    ForEach(viewModel.tags) { tag in
                        Text("\(tag.displayName) (\(tag.count))").tag(Tag?.some(tag))
                    }
                }
                .pickerStyle(.menu)
            }
            if !viewModel.shelves.isEmpty {
                Picker("Shelf", selection: $viewModel.shelfFilter) {
                    Text("Any Shelf").tag(Shelf?.none)
                    ForEach(viewModel.shelves) { shelf in
                        Label(
                            "\(shelf.name) (\(shelf.bookCount))",
                            systemImage: shelf.isSmart ? "gearshape" : "books.vertical"
                        )
                        .tag(Shelf?.some(shelf))
                    }
                }
                .pickerStyle(.menu)
            }
            if viewModel.statusFilter != nil || viewModel.tagFilter != nil
                || viewModel.shelfFilter != nil
            {
                Divider()
                Button("Clear Filters") {
                    viewModel.statusFilter = nil
                    viewModel.tagFilter = nil
                    viewModel.shelfFilter = nil
                }
            }
        } label: {
            Label(
                "Filter",
                systemImage: viewModel.statusFilter != nil || viewModel.tagFilter != nil
                    || viewModel.shelfFilter != nil
                    ? "line.3.horizontal.decrease.circle.fill"
                    : "line.3.horizontal.decrease.circle")
        }
        .accessibilityIdentifier("library.filter")
    }
}

/// Sort key and direction.
struct LibrarySortMenu: View {
    @ObservedObject var viewModel: LibraryViewModel

    var body: some View {
        Menu {
            Picker("Sort By", selection: Binding(
                get: { viewModel.sort },
                set: { viewModel.setSort($0, descending: viewModel.descending) }
            )) {
                ForEach(BookSort.allCases) { Text($0.displayName).tag($0) }
            }
            Picker("Order", selection: Binding(
                get: { viewModel.descending },
                set: { viewModel.setSort(viewModel.sort, descending: $0) }
            )) {
                Text("Ascending").tag(false)
                Text("Descending").tag(true)
            }
        } label: {
            Label("Sort", systemImage: "arrow.up.arrow.down")
        }
        .accessibilityIdentifier("library.sort")
    }
}

/// Active filters as removable chips, and the match count.
struct ActiveFiltersBar: View {
    @ObservedObject var viewModel: LibraryViewModel

    var body: some View {
        if viewModel.hasActiveQuery || viewModel.total > 0 {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    Text(countText)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .accessibilityIdentifier("library.count")
                    if let status = viewModel.statusFilter {
                        chip(status.displayName) { viewModel.statusFilter = nil }
                    }
                    if let tag = viewModel.tagFilter {
                        chip("Tag: \(tag.displayName)") { viewModel.tagFilter = nil }
                    }
                    if let shelf = viewModel.shelfFilter {
                        chip("Shelf: \(shelf.name)") { viewModel.shelfFilter = nil }
                    }
                }
            }
        }
    }

    private var countText: String {
        viewModel.total == 1 ? "1 book" : "\(viewModel.total) books"
    }

    private func chip(_ title: String, remove: @escaping () -> Void) -> some View {
        Button(action: remove) {
            HStack(spacing: 4) {
                Text(title)
                Image(systemName: "xmark.circle.fill")
            }
            .font(.footnote)
            .padding(.horizontal, 10)
            .padding(.vertical, 4)
            .background(.tint.opacity(0.15), in: Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Remove filter \(title)")
    }
}

/// End of the loaded rows: loads the next page when it appears, and offers a button in case
/// it doesn't (short screens) or the page failed.
struct LoadMoreFooter: View {
    @ObservedObject var viewModel: LibraryViewModel

    var body: some View {
        if viewModel.canLoadMore {
            HStack {
                Spacer()
                if viewModel.isLoadingMore {
                    ProgressView()
                } else {
                    Button("Load More (\(viewModel.books.count) of \(viewModel.total))") {
                        viewModel.loadMore()
                    }
                    .accessibilityIdentifier("library.loadMore")
                }
                Spacer()
            }
            .padding()
            .onAppear { viewModel.loadMore() }
        }
    }
}

/// What the library shows when there is nothing to list: first run, no matches, or an error.
struct LibraryEmptyState: View {
    @ObservedObject var viewModel: LibraryViewModel
    /// First-run actions (import, add), shown only for an empty library.
    var firstRunActions: AnyView?

    var body: some View {
        if viewModel.isLoading && !viewModel.hasLoaded {
            ProgressView("Loading…")
                .accessibilityIdentifier("library.loading")
        } else if let error = viewModel.errorMessage, viewModel.books.isEmpty {
            ContentUnavailableView {
                Label("Couldn't Load the Library", systemImage: "exclamationmark.triangle")
            } description: {
                Text(error)
            } actions: {
                Button("Try Again") { viewModel.loadBooks() }
            }
            // A container, so its buttons keep their own identifiers.
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("library.error")
        } else if viewModel.isLibraryEmpty {
            ContentUnavailableView {
                Label("Your Library Is Empty", systemImage: "books.vertical")
            } description: {
                Text("Import your Goodreads history or add a book to get started.")
            } actions: {
                firstRunActions
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("library.empty")
        } else if viewModel.hasNoResults {
            ContentUnavailableView {
                Label("No Matching Books", systemImage: "magnifyingglass")
            } description: {
                Text(
                    viewModel.searchText.isEmpty
                        ? "No books match these filters."
                        : "No books match \u{201C}\(viewModel.searchText)\u{201D} with these filters.")
            } actions: {
                Button("Clear Search and Filters") { viewModel.clearFilters() }
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("library.noResults")
        }
    }
}

/// Shows a failed edit (status, rating, progress, delete) from the library view model.
struct LibraryActionAlert: ViewModifier {
    @ObservedObject var viewModel: LibraryViewModel

    func body(content: Content) -> some View {
        content.alert(
            "Couldn't Update the Library",
            isPresented: Binding(
                get: { viewModel.actionError != nil },
                set: { if !$0 { viewModel.actionError = nil } })
        ) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(viewModel.actionError ?? "")
        }
    }
}

extension View {
    func libraryActionAlert(_ viewModel: LibraryViewModel) -> some View {
        modifier(LibraryActionAlert(viewModel: viewModel))
    }
}

/// A compact book row for lists.
struct BookRow: View {
    let book: Book
    @State private var hasCover = false

    var body: some View {
        HStack(spacing: 12) {
            CoverView(
                bookID: book.id, title: book.title, cornerRadius: 4, height: 60,
                onImage: { hasCover = $0 }
            )
            .frame(width: 40, height: 60)
            VStack(alignment: .leading, spacing: 3) {
                Text(book.title)
                    .font(.body.weight(.medium))
                    .lineLimit(2)
                Text(book.authorDisplay)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                HStack(spacing: 8) {
                    Label(book.status.displayName, systemImage: book.status.systemImage)
                        .foregroundStyle(book.status.tint)
                    if let stars = book.starRating {
                        StarRatingView(rating: stars)
                    }
                }
                .font(.caption)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("book.\(book.title)")
        .coverStateValue(hasCover)
    }
}

/// A book card for grids.
struct BookCard: View {
    let book: Book
    var isSelected = false
    @State private var hasCover = false

    var body: some View {
        VStack(spacing: 6) {
            CoverView(
                bookID: book.id, title: book.title, author: book.authorDisplay, cornerRadius: 10,
                height: 200, onImage: { hasCover = $0 }
            )
            .frame(width: 160, height: 200)
                .overlay(
                    RoundedRectangle(cornerRadius: 10)
                        .stroke(isSelected ? Color.accentColor : .clear, lineWidth: 3)
                )
                .shadow(radius: isSelected ? 4 : 1)
            Label(book.status.displayName, systemImage: book.status.systemImage)
                .font(.caption2)
                .foregroundStyle(book.status.tint)
            if let stars = book.starRating {
                StarRatingView(rating: stars)
            }
        }
        .frame(width: 160)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(book.title), \(book.authorDisplay), \(book.status.displayName)")
        .accessibilityIdentifier("book.\(book.title)")
        .coverStateValue(hasCover)
    }
}

extension View {
    /// Debug builds: a book cell's value says whether its cover image is shown (UI tests).
    @ViewBuilder
    func coverStateValue(_ hasCover: Bool) -> some View {
        #if DEBUG
        self.accessibilityValue(hasCover ? "cover" : "")
        #else
        self
        #endif
    }
}

/// A book waiting for the user to confirm its deletion from a library menu.
struct PendingBookDeletion: Identifiable, Equatable {
    let id: String
    let title: String
}

extension View {
    /// Ask before deleting a book chosen in a library menu. On confirmation the book is deleted,
    /// the library and statistics refresh, and `onDeleted` gets its ID (to clear a selection).
    func confirmBookDeletion(
        _ pending: Binding<PendingBookDeletion?>, viewModel: LibraryViewModel,
        onDeleted: @escaping (String) -> Void = { _ in }
    ) -> some View {
        modifier(ConfirmBookDeletion(pending: pending, viewModel: viewModel, onDeleted: onDeleted))
    }
}

private struct ConfirmBookDeletion: ViewModifier {
    @Binding var pending: PendingBookDeletion?
    @ObservedObject var viewModel: LibraryViewModel
    let onDeleted: (String) -> Void
    @EnvironmentObject private var appState: AppState

    func body(content: Content) -> some View {
        content.confirmingBookDeletion(
            Binding(get: { pending != nil }, set: { if !$0 { pending = nil } }),
            title: pending?.title ?? "this book"
        ) { [book = pending] in
            guard let book else { return }
            viewModel.deleteBook(id: book.id) {
                appState.statsVM?.loadStats()
                onDeleted(book.id)
            }
        }
    }
}

extension View {
    /// Ask before deleting a book: an alert on the Mac (as macOS confirms destructive actions),
    /// a confirmation dialog on iPhone.
    func confirmingBookDeletion(
        _ isPresented: Binding<Bool>, title: String, delete: @escaping () -> Void
    ) -> some View {
        #if os(macOS)
        alert("Delete \u{201C}\(title)\u{201D}?", isPresented: isPresented) {
            Button("Delete Book", role: .destructive, action: delete)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This removes it from your library.")
        }
        #else
        confirmationDialog(
            "Delete \u{201C}\(title)\u{201D}?", isPresented: isPresented, titleVisibility: .visible
        ) {
            Button("Delete Book", role: .destructive, action: delete)
        } message: {
            Text("This removes it from your library.")
        }
        #endif
    }
}
