import Combine
import SwiftUI
import TokuKit
import TokuKitUI

/// Root view: a NavigationSplitView with the sidebar and the screen, plus the book pane beside
/// the screens that list books.
struct ContentView: View {
    @EnvironmentObject var appState: AppState
    @State private var selection: SidebarItem? = .library
    @State private var selectedBookID: String?
    @State private var columnVisibility: NavigationSplitViewVisibility = .all
    @State private var addRequest: AddBookRequest?
    /// The book to open once the add sheet has closed.
    @State private var bookToOpen: String?

    /// Status filter changes after subscribing (the current value is not replayed).
    private var statusFilterChanges: AnyPublisher<ReadingStatus?, Never> {
        guard let vm = appState.libraryVM else { return Empty().eraseToAnyPublisher() }
        return vm.$statusFilter.dropFirst().removeDuplicates().eraseToAnyPublisher()
    }

    var body: some View {
        root
            .onReceive(NotificationCenter.default.publisher(for: .tokuBringEarlierLibrary)) { _ in
                appState.returnToLegacyMigrationChoice()
            }
            .alert(
                "Can't bring the earlier library",
                isPresented: Binding(
                    get: { appState.legacyMigrationNotice != nil },
                    set: { if !$0 { appState.legacyMigrationNotice = nil } }
                )
            ) {
                Button("OK", role: .cancel) {}
            } message: {
                Text(appState.legacyMigrationNotice ?? "")
            }
    }

    @ViewBuilder
    private var root: some View {
        if case .chooseLegacyMigration(let reason) = appState.launchState {
            LegacyMigrationView(reason: reason)
        } else if let errorMessage = appState.errorMessage {
            VStack(spacing: 16) {
                Image(systemName: "exclamationmark.triangle")
                    .font(.largeTitle)
                    .foregroundStyle(.red)
                Text("Unable to start toku")
                    .font(.headline)
                Text(errorMessage)
                    .foregroundStyle(Color.readableSecondary)
                    .multilineTextAlignment(.center)
                Button("Try Again") { appState.launch() }
                    .accessibilityIdentifier("launch.retry")
            }
            .padding()
        } else {
            NavigationSplitView(columnVisibility: $columnVisibility) {
                SidebarView(selection: $selection)
                    .navigationSplitViewColumnWidth(min: 160, ideal: 190, max: 260)
            } detail: {
                // Only the screens that list books have a book to show (#337). A fixed-width pane
                // in plain layout: with SwiftUI's `.inspector` the window ignored the pane's width
                // (on macOS 26 a 1024-point screen cut off the sidebar and the pane), and a split
                // view gave the pane half the width the library table needs.
                if selection?.listsBooks == true {
                    HStack(spacing: 0) {
                        screenColumn
                        Divider()
                        bookPane
                            .frame(width: Self.bookPaneWidth)
                    }
                } else {
                    screenColumn
                }
            }
            .searchable(
                text: Binding(
                    get: { appState.libraryVM?.searchText ?? "" },
                    // The view model debounces and queries.
                    set: { appState.libraryVM?.searchText = $0 }
                ),
                placement: .toolbar,
                prompt: "Title or author"
            )
            .task {
                appState.performLaunchSync()
            }
            // The sidebar's status entries and the table's status filter are one state: an entry
            // sets the filter, and a filter set elsewhere (the filter menu) moves the selection.
            // All Books clears a status that has its own entry; Reading (no entry) stays.
            .onChange(of: selection) { _, item in
                guard let item, item.isLibrary, let vm = appState.libraryVM else { return }
                if let status = item.status {
                    if vm.statusFilter != status { vm.statusFilter = status }
                } else if let current = vm.statusFilter, SidebarItem.entry(for: current) != nil {
                    vm.statusFilter = nil
                }
            }
            .onReceive(statusFilterChanges) { status in
                guard selection?.isLibrary == true else { return }
                let entry = status.flatMap(SidebarItem.entry(for:)) ?? .library
                if selection != entry { selection = entry }
            }
            // A restore reopened the library: the selected book may no longer exist, and the
            // new library starts unfiltered, so the selected status entry is applied again.
            .onChange(of: appState.libraryVM.map(ObjectIdentifier.init)) { _, _ in
                selectedBookID = nil
                if let status = selection?.status { appState.libraryVM?.statusFilter = status }
            }
            .focusedSceneValue(\.addBook, canAdd ? presentAdd : nil)
            .sheet(item: $addRequest, onDismiss: openAddedBook) { request in
                if let addVM = appState.makeAddBookViewModel(mode: request.mode) {
                    AddBookView(viewModel: addVM, presentationID: request.id) { outcome in
                        bookToOpen = outcome.bookID
                        addRequest = nil
                    }
                    .environmentObject(appState)
                }
            }
        }
    }

    /// The screen, at least 380 points wide (a fresh window would otherwise give the table only
    /// about 200).
    private var screenColumn: some View {
        screen
            .accessibilityElement(children: .contain)
            .accessibilityLabel(selection?.rawValue ?? "Content")
            .frame(minWidth: 380, maxWidth: .infinity, maxHeight: .infinity)
    }

    /// The sidebar entry's screen.
    @ViewBuilder
    private var screen: some View {
        switch selection {
        case .reading:
            if let vm = appState.readingVM {
                ReadingNowView(
                    viewModel: vm, ffi: appState.ffi,
                    openBook: { selectedBookID = $0 },
                    showInLibrary: { status in
                        appState.libraryVM?.clearFilters()
                        appState.libraryVM?.statusFilter = status
                        selection = SidebarItem.entry(for: status) ?? .library
                    })
            }
        case .library, .wantToRead, .read, .onHold, .abandoned:
            if let vm = appState.libraryVM {
                LibraryTableView(
                    viewModel: vm, selectedBookID: $selectedBookID,
                    onImport: { selection = .importBooks }, onAdd: presentAdd)
            }
        case .libraryGrid:
            if let vm = appState.libraryVM {
                LibraryGridView(
                    viewModel: vm, selectedBookID: $selectedBookID,
                    onImport: { selection = .importBooks }, onAdd: presentAdd)
            }
        case .stats:
            if let vm = appState.statsVM {
                StatsView(viewModel: vm)
            }
        case .importBooks:
            if let vm = appState.importVM {
                GoodreadsImportView(viewModel: vm)
            }
        case .backup:
            BackupView(viewModel: appState.backupVM)
        case .none:
            Text("Select an item from the sidebar")
                .foregroundStyle(Color.readableSecondary)
        }
    }

    static let bookPaneWidth: CGFloat = 340

    /// The selected book, beside the screens that list books.
    private var bookPane: some View {
        Group {
            if let bookID = selectedBookID, let ffi = appState.ffi {
                BookDetailView(bookID: bookID, ffi: ffi) { deleted in
                    if selectedBookID == deleted { selectedBookID = nil }
                }
            } else {
                WholePointCenter {
                    Text("Select a book to see details")
                        .foregroundStyle(Color.readableSecondary)
                }
                .background(Theme.paper)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Book")
        .accessibilityIdentifier("bookPane")
    }

    private var canAdd: Bool {
        appState.ffi != nil && !appState.isMigrating && addRequest == nil
    }

    private func presentAdd() {
        guard canAdd else { return }
        addRequest = AddBookRequest()
    }

    /// After the add sheet closed: show the added (or already owned) book in the library.
    private func openAddedBook() {
        guard let id = bookToOpen else { return }
        bookToOpen = nil
        if !(selection?.isLibrary ?? false) && selection != .libraryGrid { selection = .library }
        selectedBookID = id
    }
}

/// Centres its content on whole points. Plain centring can land on a half point, which a 1×
/// (non-Retina) display draws as a half pixel: the text's strokes blur across two pixels.
private struct WholePointCenter: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions()
    }

    func placeSubviews(
        in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
    ) {
        for subview in subviews {
            let size = subview.sizeThatFits(ProposedViewSize(width: bounds.width, height: nil))
            let origin = CGPoint(
                x: (bounds.minX + (bounds.width - size.width) / 2).rounded(.down),
                y: (bounds.minY + (bounds.height - size.height) / 2).rounded(.down)
            )
            subview.place(at: origin, proposal: ProposedViewSize(size))
        }
    }
}
