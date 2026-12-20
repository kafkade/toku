import SwiftUI
import TokuKit
import TokuKitUI

/// Sidebar navigation items.
enum SidebarItem: String, Identifiable, CaseIterable {
    case reading = "Now Reading"
    case library = "Library"
    case wantToRead = "Want to Read"
    case read = "Read"
    case onHold = "On Hold"
    case abandoned = "Abandoned"
    case libraryGrid = "Grid View"
    case stats = "Statistics"
    case importBooks = "Import"
    case backup = "Backup & Export"

    var id: String { rawValue }

    /// The status a library entry filters to (nil: not a status entry).
    var status: ReadingStatus? {
        switch self {
        case .wantToRead: return .wantToRead
        case .read: return .read
        case .onHold: return .onHold
        case .abandoned: return .abandoned
        default: return nil
        }
    }

    /// The sidebar entry for a status filter (nil: the status has none, like Reading).
    static func entry(for status: ReadingStatus) -> SidebarItem? {
        allCases.first { $0.status == status }
    }

    /// The table shows for these entries.
    var isLibrary: Bool { self == .library || status != nil }

    /// These entries' screens select books, so the book inspector shows beside them.
    var listsBooks: Bool { isLibrary || self == .libraryGrid || self == .reading }

    var systemImage: String {
        switch self {
        case .reading: return "book"
        case .library: return "books.vertical"
        case .wantToRead, .read, .onHold, .abandoned: return status?.systemImage ?? "book"
        case .libraryGrid: return "square.grid.2x2"
        case .stats: return "chart.bar"
        case .importBooks: return "square.and.arrow.down"
        case .backup: return "externaldrive"
        }
    }
}

/// Sidebar view with section-grouped navigation, on toku's havana shell.
struct SidebarView: View {
    @Binding var selection: SidebarItem?
    @EnvironmentObject var appState: AppState

    var body: some View {
        List(selection: $selection) {
            Section {
                ReadingSidebarRow(viewModel: appState.readingVM)
                    .accessibilityIdentifier("sidebar.reading")
                .tag(SidebarItem.reading)
            } header: {
                header("Reading")
            }
            .listItemTint(Self.iconTint)

            Section {
                StatusCountRow(
                    item: .library, viewModel: appState.readingVM,
                    count: { $0.statusCounts.values.reduce(0, +) }
                )
                .accessibilityIdentifier("sidebar.library")
                .tag(SidebarItem.library)
                Label("Grid View", systemImage: SidebarItem.libraryGrid.systemImage)
                    .accessibilityIdentifier("sidebar.grid")
                    .tag(SidebarItem.libraryGrid)
                ForEach([SidebarItem.wantToRead, .read, .onHold, .abandoned]) { item in
                    StatusCountRow(
                        item: item, viewModel: appState.readingVM,
                        count: { now in item.status.map(now.count) ?? 0 }
                    )
                    .accessibilityIdentifier("sidebar.\(item.status?.rawValue ?? item.rawValue)")
                    .tag(item)
                }
            } header: {
                header("Library")
            }
            .listItemTint(Self.iconTint)

            Section {
                Label("Statistics", systemImage: SidebarItem.stats.systemImage)
                    .accessibilityIdentifier("sidebar.stats")
                    .tag(SidebarItem.stats)
            } header: {
                header("Insights")
            }
            .listItemTint(Self.iconTint)

            Section {
                Label("Import", systemImage: SidebarItem.importBooks.systemImage)
                    .accessibilityIdentifier("sidebar.import")
                    .tag(SidebarItem.importBooks)
                Label("Backup & Export", systemImage: SidebarItem.backup.systemImage)
                    .accessibilityIdentifier("sidebar.backup")
                    .tag(SidebarItem.backup)
            } header: {
                header("Manage")
            }
            .listItemTint(Self.iconTint)
        }
        .listStyle(.sidebar)
        .scrollContentBackground(.hidden)
        .background(Theme.sidebar)
        .foregroundStyle(Theme.onShell)
        // AppKit draws the selected row in the accent colour of the scheme: in the light scheme
        // that is saddle brown (paper text 9.4:1); the dark scheme's lighter orange would fail.
        .environment(\.colorScheme, .light)
        .accessibilityLabel("Sidebar")
        .navigationTitle("toku")
        .safeAreaInset(edge: .bottom) {
            if let syncVM = appState.syncVM {
                HStack {
                    SyncStatusBadge(viewModel: syncVM, foreground: Theme.paper)
                    Spacer()
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
            }
        }
    }

    /// Sidebar icons otherwise take the accent, which almost vanishes on the sidebar (#338).
    private static let iconTint = ListItemTint.fixed(Theme.onShell)

    private func header(_ title: String) -> some View {
        Text(title)
            .foregroundStyle(Theme.gilt)
            .accessibilityAddTraits(.isHeader)
    }
}

/// "Now Reading" with the number of books being read (kept current as they change).
private struct ReadingSidebarRow: View {
    let viewModel: ReadingNowViewModel?

    var body: some View {
        if let viewModel {
            Counted(viewModel: viewModel)
        } else {
            Label("Now Reading", systemImage: SidebarItem.reading.systemImage)
        }
    }

    private struct Counted: View {
        @ObservedObject var viewModel: ReadingNowViewModel

        var body: some View {
            Label("Now Reading", systemImage: SidebarItem.reading.systemImage)
                .badge(viewModel.now.readingTotal)
        }
    }
}

/// A library entry with its number of books (kept current as the library changes).
private struct StatusCountRow: View {
    let item: SidebarItem
    let viewModel: ReadingNowViewModel?
    let count: (NowReading) -> Int

    var body: some View {
        if let viewModel {
            Counted(item: item, viewModel: viewModel, count: count)
        } else {
            Label(title, systemImage: item.systemImage)
        }
    }

    private var title: String { item == .library ? "All Books" : item.rawValue }

    private struct Counted: View {
        let item: SidebarItem
        @ObservedObject var viewModel: ReadingNowViewModel
        let count: (NowReading) -> Int

        var body: some View {
            Label(item == .library ? "All Books" : item.rawValue, systemImage: item.systemImage)
                .badge(count(viewModel.now))
        }
    }
}
