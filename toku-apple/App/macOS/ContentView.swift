import SwiftUI
import TokuKit
import TokuKitUI

/// Root view with NavigationSplitView: sidebar + content + detail.
struct ContentView: View {
    @EnvironmentObject var appState: AppState
    @State private var selection: SidebarItem? = .library
    @State private var selectedBookID: String?
    @State private var columnVisibility: NavigationSplitViewVisibility = .all
    @State private var addRequest: AddBookRequest?
    /// The book to open once the add sheet has closed.
    @State private var bookToOpen: String?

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
                Text("Unable to start Toku")
                    .font(.headline)
                Text(errorMessage)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                Button("Try Again") { appState.launch() }
                    .accessibilityIdentifier("launch.retry")
            }
            .padding()
        } else {
            NavigationSplitView(columnVisibility: $columnVisibility) {
                SidebarView(selection: $selection)
                    .navigationSplitViewColumnWidth(min: 160, ideal: 190, max: 260)
            } content: {
                Group {
                    switch selection {
                    case .library:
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
                            .foregroundStyle(.secondary)
                    }
                }
                // A fresh window would otherwise give the table only ~200 points.
                .navigationSplitViewColumnWidth(min: 380, ideal: 600)
            } detail: {
                Group {
                    if let bookID = selectedBookID, let ffi = appState.ffi {
                        BookDetailView(bookID: bookID, ffi: ffi) { deleted in
                            if selectedBookID == deleted { selectedBookID = nil }
                        }
                    } else {
                        Text("Select a book to see details")
                            .foregroundStyle(.secondary)
                    }
                }
                .navigationSplitViewColumnWidth(min: 280, ideal: 340, max: 520)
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
            // A restore reopened the library: the selected book may no longer exist.
            .onChange(of: appState.libraryVM.map(ObjectIdentifier.init)) { _, _ in
                selectedBookID = nil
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
        if selection != .library && selection != .libraryGrid { selection = .library }
        selectedBookID = id
    }
}
