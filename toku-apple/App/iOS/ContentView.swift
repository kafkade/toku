import SwiftUI
import TokuKit
import TokuKitUI

/// Root view that adapts between iPhone (TabView) and iPad (NavigationSplitView).
struct ContentView: View {
    @EnvironmentObject var appState: AppState
    @Environment(\.horizontalSizeClass) private var sizeClass

    var body: some View {
        Group {
            if let errorMessage = appState.errorMessage {
                errorView(errorMessage)
            } else if sizeClass == .regular {
                iPadLayout
            } else {
                iPhoneLayout
            }
        }
        .alert(
            "Library Restored",
            isPresented: Binding(
                get: { appState.restoreNotice != nil },
                set: { if !$0 { appState.restoreNotice = nil } })
        ) {
            Button("OK", role: .cancel) {}
                .accessibilityIdentifier("restore.notice.ok")
        } message: {
            Text(appState.restoreNotice ?? "")
        }
    }

    // MARK: - iPhone: Tab-based navigation

    @ViewBuilder
    private var iPhoneLayout: some View {
        if let syncVM = appState.syncVM {
            PhoneTabs(syncVM: syncVM)
                .task { appState.performLaunchSync() }
        } else {
            // Defensive: the DB normally opens (otherwise errorView is shown).
            PhoneTabs(syncVM: nil)
                .task { appState.performLaunchSync() }
        }
    }

    // MARK: - iPad: Sidebar navigation

    @State private var iPadSelection: SidebarItem? = .library
    @State private var selectedBookID: String?

    private var iPadLayout: some View {
        NavigationSplitView {
            iPadSidebar
        } content: {
            switch iPadSelection {
            case .library:
                if let vm = appState.libraryVM {
                    LibraryView(viewModel: vm, ffi: appState.ffi, selection: $selectedBookID)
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
            case .sync:
                if let vm = appState.syncVM {
                    SyncSettingsView(viewModel: vm)
                }
            case .none:
                Text("Select an item from the sidebar")
                    .foregroundStyle(.secondary)
            }
        } detail: {
            if let bookID = selectedBookID, let ffi = appState.ffi {
                BookDetailView(bookID: bookID, ffi: ffi) { deleted in
                    if selectedBookID == deleted { selectedBookID = nil }
                }
            } else {
                Text("Select a book to see details")
                    .foregroundStyle(.secondary)
            }
        }
        .task {
            appState.performLaunchSync()
        }
        // A restore reopened the library: the book shown may no longer exist.
        .onChange(of: appState.libraryVM.map(ObjectIdentifier.init)) { _, _ in
            selectedBookID = nil
        }
    }

    private var iPadSidebar: some View {
        List(selection: $iPadSelection) {
            Section("Library") {
                Label("All Books", systemImage: "books.vertical")
                    .tag(SidebarItem.library)
            }

            Section("Insights") {
                Label("Statistics", systemImage: "chart.bar")
                    .tag(SidebarItem.stats)
            }

            Section("Manage") {
                Label("Import", systemImage: "square.and.arrow.down")
                    .tag(SidebarItem.importBooks)
                Label("Backup & Export", systemImage: "externaldrive")
                    .tag(SidebarItem.backup)
            }

            Section("Settings") {
                Label("Sync", systemImage: "arrow.triangle.2.circlepath")
                    .tag(SidebarItem.sync)
            }
        }
        .listStyle(.sidebar)
        .navigationTitle("Toku")
        .safeAreaInset(edge: .bottom) {
            if let syncVM = appState.syncVM {
                HStack {
                    SyncStatusBadge(viewModel: syncVM)
                    Spacer()
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
            }
        }
    }

    // MARK: - Error state

    @ViewBuilder
    private func errorView(_ message: String) -> some View {
        VStack(spacing: 16) {
            Image(systemName: "exclamationmark.triangle")
                .font(.largeTitle)
                .foregroundStyle(.red)
            Text("Unable to start Toku")
                .font(.headline)
            Text(message)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
            Button("Try Again") { appState.launch() }
                .accessibilityIdentifier("launch.retry")
            if appState.libraryFileMissing {
                Button("Start a New Empty Library", role: .destructive) {
                    appState.startNewLibrary()
                }
                .accessibilityIdentifier("launch.startNew")
            }
        }
        .padding()
    }
}

/// Sidebar navigation items for iPad.
enum SidebarItem: String, Identifiable, CaseIterable {
    case library = "Library"
    case stats = "Statistics"
    case importBooks = "Import"
    case backup = "Backup & Export"
    case sync = "Sync"

    var id: String { rawValue }
}

/// iPhone tab layout, dispatching to an observing wrapper when sync is available
/// so the More tab can show a live conflict badge.
private struct PhoneTabs: View {
    let syncVM: SyncViewModel?

    var body: some View {
        if let syncVM {
            ObservedPhoneTabs(syncVM: syncVM)
        } else {
            PhoneTabsContent(conflictCount: 0)
        }
    }
}

/// Observes the sync view model so the More tab badge updates live.
private struct ObservedPhoneTabs: View {
    @ObservedObject var syncVM: SyncViewModel

    var body: some View {
        PhoneTabsContent(conflictCount: syncVM.conflictCount)
            .onAppear { syncVM.refresh() }
    }
}

/// The actual iPhone `TabView`. `conflictCount` drives the badge on the More tab.
private struct PhoneTabsContent: View {
    @EnvironmentObject var appState: AppState
    let conflictCount: Int
    /// Books opened in the Library tab (by tapping one, or after adding one).
    @State private var libraryPath: [String] = []

    var body: some View {
        TabView {
            Tab("Library", systemImage: "books.vertical") {
                NavigationStack(path: $libraryPath) {
                    if let vm = appState.libraryVM {
                        LibraryView(
                            viewModel: vm, ffi: appState.ffi,
                            openBook: { libraryPath.append($0) })
                    }
                }
            }

            Tab("Stats", systemImage: "chart.bar") {
                NavigationStack {
                    if let vm = appState.statsVM {
                        StatsView(viewModel: vm)
                    }
                }
            }

            Tab("More", systemImage: "ellipsis") {
                NavigationStack {
                    MoreView()
                }
            }
            .badge(conflictCount)
        }
        // A restore reopened the library: books pushed before may no longer exist.
        .onChange(of: appState.libraryVM.map(ObjectIdentifier.init)) { _, _ in
            libraryPath = []
        }
    }
}

/// Placeholder "More" screen for iPhone (settings, import, about).
struct MoreView: View {
    @EnvironmentObject var appState: AppState

    var body: some View {
        List {
            if let vm = appState.importVM {
                NavigationLink {
                    GoodreadsImportView(viewModel: vm)
                } label: {
                    Label("Import Goodreads CSV", systemImage: "square.and.arrow.down")
                        .accessibilityIdentifier("more.import")
                }
            }

            NavigationLink {
                BackupView(viewModel: appState.backupVM)
            } label: {
                Label("Backup & Export", systemImage: "externaldrive")
                    .accessibilityIdentifier("more.backup")
            }

            if let vm = appState.syncVM {
                Section("Settings") {
                    NavigationLink {
                        SyncSettingsView(viewModel: vm)
                    } label: {
                        SyncMoreRow(viewModel: vm)
                    }
                }
            }

            Section("About") {
                PrivacyStatementView()
                    .padding(.vertical, 4)
                LabeledContent("Version", value: "0.2.1")
                LabeledContent("Book details and covers", value: "Open Library")
            }
        }
        .navigationTitle("More")
    }
}

/// "Sync" row in the More list that shows a live conflict count.
private struct SyncMoreRow: View {
    @ObservedObject var viewModel: SyncViewModel

    var body: some View {
        HStack {
            Label("Sync", systemImage: "arrow.triangle.2.circlepath")
            Spacer()
            if viewModel.hasConflicts {
                Text("\(viewModel.conflictCount)")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.white)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(Capsule().fill(.orange))
            }
        }
        .onAppear { viewModel.refresh() }
    }
}
