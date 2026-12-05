import SwiftUI
import TokuKit
import TokuKitUI

/// Sidebar navigation items.
enum SidebarItem: String, Identifiable, CaseIterable {
    case library = "Library"
    case libraryGrid = "Grid View"
    case stats = "Statistics"
    case importBooks = "Import"
    case backup = "Backup & Export"

    var id: String { rawValue }

    var systemImage: String {
        switch self {
        case .library: return "books.vertical"
        case .libraryGrid: return "square.grid.2x2"
        case .stats: return "chart.bar"
        case .importBooks: return "square.and.arrow.down"
        case .backup: return "externaldrive"
        }
    }
}

/// Sidebar view with section-grouped navigation.
struct SidebarView: View {
    @Binding var selection: SidebarItem?
    @EnvironmentObject var appState: AppState

    var body: some View {
        List(selection: $selection) {
            Section("Library") {
                Label("All Books", systemImage: SidebarItem.library.systemImage)
                    .accessibilityIdentifier("sidebar.library")
                    .tag(SidebarItem.library)
                Label("Grid View", systemImage: SidebarItem.libraryGrid.systemImage)
                    .accessibilityIdentifier("sidebar.grid")
                    .tag(SidebarItem.libraryGrid)
            }

            Section("Insights") {
                Label("Statistics", systemImage: SidebarItem.stats.systemImage)
                    .accessibilityIdentifier("sidebar.stats")
                    .tag(SidebarItem.stats)
            }

            Section("Manage") {
                Label("Import", systemImage: SidebarItem.importBooks.systemImage)
                    .accessibilityIdentifier("sidebar.import")
                    .tag(SidebarItem.importBooks)
                Label("Backup & Export", systemImage: SidebarItem.backup.systemImage)
                    .accessibilityIdentifier("sidebar.backup")
                    .tag(SidebarItem.backup)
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
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
            }
        }
    }
}

