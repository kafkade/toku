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

    @State private var iPadSelection: SidebarItem? = .reading
    @State private var selectedBookID: String?

    private var iPadLayout: some View {
        NavigationSplitView {
            iPadSidebar
        } content: {
            switch iPadSelection {
            case .reading:
                if let vm = appState.readingVM {
                    ReadingNowView(
                        viewModel: vm, ffi: appState.ffi,
                        openBook: { selectedBookID = $0 },
                        showInLibrary: { status in
                            appState.libraryVM?.clearFilters()
                            appState.libraryVM?.statusFilter = status
                            iPadSelection = .library
                        })
                }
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
                    .foregroundStyle(Color.readableSecondary)
            }
        } detail: {
            if let bookID = selectedBookID, let ffi = appState.ffi {
                BookDetailView(bookID: bookID, ffi: ffi) { deleted in
                    if selectedBookID == deleted { selectedBookID = nil }
                }
            } else {
                Text("Select a book to see details")
                    .foregroundStyle(Color.readableSecondary)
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
            Section("Reading") {
                Label("Now Reading", systemImage: "book")
                    .tag(SidebarItem.reading)
            }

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
        .navigationTitle("toku")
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
            Text("Unable to start toku")
                .font(.headline)
            Text(message)
                .foregroundStyle(Color.readableSecondary)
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
    case reading = "Now Reading"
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
    /// Books opened from the Reading tab.
    @State private var readingPath: [String] = []
    @State private var tab: PhoneTab = .reading

    enum PhoneTab: Hashable { case reading, library, stats, more }

    var body: some View {
        TabView(selection: $tab) {
            Tab("Reading", systemImage: "book", value: PhoneTab.reading) {
                NavigationStack(path: $readingPath) {
                    if let vm = appState.readingVM {
                        ReadingNowView(
                            viewModel: vm, ffi: appState.ffi,
                            openBook: { readingPath.append($0) },
                            showInLibrary: { status in
                                appState.libraryVM?.clearFilters()
                                appState.libraryVM?.statusFilter = status
                                libraryPath = []  // The list itself, not a book left open there.
                                tab = .library
                            })
                        .navigationDestination(for: String.self) { bookID in
                            if let ffi = appState.ffi {
                                BookDetailView(bookID: bookID, ffi: ffi)
                            }
                        }
                    }
                }
            }

            Tab("Library", systemImage: "books.vertical", value: PhoneTab.library) {
                NavigationStack(path: $libraryPath) {
                    if let vm = appState.libraryVM {
                        LibraryView(
                            viewModel: vm, ffi: appState.ffi,
                            openBook: { libraryPath.append($0) })
                    }
                }
            }

            Tab("Stats", systemImage: "chart.bar", value: PhoneTab.stats) {
                NavigationStack {
                    if let vm = appState.statsVM {
                        StatsView(viewModel: vm)
                    }
                }
            }

            Tab("More", systemImage: "ellipsis", value: PhoneTab.more) {
                NavigationStack {
                    MoreView()
                }
            }
            .badge(conflictCount)
        }
        // A restore reopened the library: books pushed before may no longer exist.
        .onChange(of: appState.libraryVM.map(ObjectIdentifier.init)) { _, _ in
            libraryPath = []
            readingPath = []
        }
    }
}

/// The iPhone's More screen: import, backup and export, sync, and about.
struct MoreView: View {
    @EnvironmentObject var appState: AppState

    var body: some View {
        List {
            if let vm = appState.importVM {
                NavigationLink {
                    GoodreadsImportView(viewModel: vm)
                } label: {
                    row("Import Goodreads CSV", "square.and.arrow.down")
                        .accessibilityIdentifier("more.import")
                }
            }

            NavigationLink {
                BackupView(viewModel: appState.backupVM)
            } label: {
                row("Backup & Export", "externaldrive")
                    .accessibilityIdentifier("more.backup")
            }

            if let vm = appState.syncVM {
                Section {
                    NavigationLink {
                        SyncSettingsView(viewModel: vm)
                    } label: {
                        SyncMoreRow(viewModel: vm)
                    }
                } header: {
                    header("Settings")
                }
            }

            Section {
                PrivacyStatementView()
                    .padding(.vertical, 4)
                AboutRow(label: "Version", value: Self.version)
                AboutRow(label: "Book details and covers", value: "Open Library")
            } header: {
                header("About")
            }
        }
        .navigationTitle("More")
    }

    private func row(_ title: String, _ icon: String) -> some View {
        Label {
            Text(title).fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: icon)
        }
    }

    private func header(_ title: String) -> some View {
        Text(title).foregroundStyle(Color.readableSecondary)
    }

    /// The app's version, from its bundle.
    static var version: String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String
        return build.map { "\(short) (\($0))" } ?? short
    }
}

/// A label and value that sit side by side, or stack at accessibility text sizes.
private struct AboutRow: View {
    let label: String
    let value: String

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack {
                Text(label)
                Spacer()
                Text(value).foregroundStyle(Color.readableSecondary)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(label)
                Text(value).foregroundStyle(Color.readableSecondary)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// "Sync" row in the More list that shows a live conflict count.
private struct SyncMoreRow: View {
    @ObservedObject var viewModel: SyncViewModel

    var body: some View {
        HStack {
            Label {
                Text("Sync").fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "arrow.triangle.2.circlepath")
            }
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
