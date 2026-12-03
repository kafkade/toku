import SwiftUI
import TokuKit
import TokuKitUI

/// Cover grid as an alternative to the table, with the same search, filters, and sort.
struct LibraryGridView: View {
    @ObservedObject var viewModel: LibraryViewModel
    @Binding var selectedBookID: String?
    var onImport: () -> Void

    private let columns = [
        GridItem(.adaptive(minimum: 140, maximum: 180), spacing: 16),
    ]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                ActiveFiltersBar(viewModel: viewModel)
                LazyVGrid(columns: columns, spacing: 20) {
                    ForEach(viewModel.books) { book in
                        BookCard(book: book, isSelected: selectedBookID == book.id)
                            .onTapGesture { selectedBookID = book.id }
                            .onAppear { viewModel.loadMoreIfNeeded(current: book) }
                            .contextMenu {
                                Menu("Status") {
                                    ForEach(ReadingStatus.allCases) { status in
                                        Button(status.displayName) {
                                            viewModel.updateStatus(id: book.id, status: status)
                                        }
                                    }
                                }
                                Divider()
                                Button("Delete", role: .destructive) {
                                    viewModel.deleteBook(id: book.id)
                                }
                            }
                    }
                }
                LoadMoreFooter(viewModel: viewModel)
            }
            .padding()
        }
        .overlay {
            LibraryEmptyState(
                viewModel: viewModel,
                firstRunActions: AnyView(
                    Button("Import from Goodreads…", action: onImport)
                        .buttonStyle(.borderedProminent)
                        .accessibilityIdentifier("library.firstRun.import")))
        }
        .libraryActionAlert(viewModel)
        .navigationTitle("Library")
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                LibrarySortMenu(viewModel: viewModel)
                LibraryFilterMenu(viewModel: viewModel)
            }
        }
        .onAppear {
            if !viewModel.hasLoaded { viewModel.loadBooks() }
        }
    }
}
