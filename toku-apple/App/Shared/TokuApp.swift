import SwiftUI
import TokuKit
import TokuKitUI

/// Entry point for the toku app on iPhone and Mac.
@main
struct TokuApp: App {
    @StateObject private var appState = AppState()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            ContentView()
                .environmentObject(appState)
                #if os(macOS)
                .frame(minWidth: 800, minHeight: 500)
                #endif
        }
        #if os(macOS)
        .commands {
            TokuCommands()
        }
        .defaultSize(width: 1100, height: 700)
        #endif
        .onChange(of: scenePhase) { _, newPhase in
            if newPhase == .background || newPhase == .inactive {
                appState.performBackgroundSync()
            }
        }

        #if os(macOS)
        Settings {
            SettingsView()
                .environmentObject(appState)
        }
        #endif
    }
}

/// App-level state: the open library and the view models that use it.
@MainActor
final class AppState: ObservableObject {
    let ffi: TokuFFI?
    /// Directory holding `library.db` (and sync configuration).
    let dataDirectory: URL
    @Published var libraryVM: LibraryViewModel?
    @Published var statsVM: StatsViewModel?
    @Published var importVM: ImportViewModel?
    @Published var syncVM: SyncViewModel?
    @Published var errorMessage: String?

    init(dataDirectory: URL = AppState.defaultDataDirectory()) {
        self.dataDirectory = dataDirectory
        do {
            try AppState.prepare(dataDirectory)
            let ffi = try TokuFFI(path: AppState.databasePath(in: dataDirectory))
            self.ffi = ffi
            let libraryVM = LibraryViewModel(ffi: ffi)
            self.libraryVM = libraryVM
            self.statsVM = StatsViewModel(ffi: ffi)
            // App state owns the post-import refresh so it happens even if the
            // import screen has been left.
            self.importVM = ImportViewModel(ffi: ffi, onLibraryChanged: { [weak libraryVM] in
                libraryVM?.loadBooks()
            })
            self.syncVM = SyncViewModel(ffi: ffi)
        } catch {
            self.ffi = nil
            self.errorMessage = "Failed to open the library: \(error.localizedDescription)"
        }
    }

    /// Run a best-effort sync at launch and refresh the library and stats if
    /// remote changes were applied. Safe to call when sync is not configured.
    func performLaunchSync() {
        syncVM?.syncOnLaunch { [weak self] pulledChanges in
            guard pulledChanges else { return }
            self?.libraryVM?.loadBooks()
            self?.statsVM?.loadStats()
        }
    }

    /// Push pending local changes when the app moves to the background. Safe to
    /// call when sync is not configured (it becomes a no-op).
    func performBackgroundSync() {
        syncVM?.syncOnBackground()
    }

    // MARK: - Library location

    /// Environment variable that points the app at another data directory: an
    /// absolute path, or a bare name resolved inside the app's own temporary
    /// directory. Debug builds only; UI tests use it to launch against an empty,
    /// throwaway library.
    nonisolated static let dataDirectoryEnvironmentKey = "TOKU_DATA_DIR"

    /// `Application Support/com.kafkade.toku/`, which is inside the app container on
    /// iOS and in the sandboxed Mac app.
    nonisolated static func defaultDataDirectory() -> URL {
        #if DEBUG
        if let override = ProcessInfo.processInfo.environment[dataDirectoryEnvironmentKey],
            !override.isEmpty
        {
            return override.hasPrefix("/")
                ? URL(fileURLWithPath: override, isDirectory: true)
                : FileManager.default.temporaryDirectory
                    .appendingPathComponent(override, isDirectory: true)
        }
        #endif
        let base =
            FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return base.appendingPathComponent("com.kafkade.toku", isDirectory: true)
    }

    nonisolated static func databasePath(in directory: URL) -> String {
        directory.appendingPathComponent("library.db").path
    }

    /// Create the data directory. On iOS, new files in it (the database and its WAL
    /// and SHM files) inherit `completeUntilFirstUserAuthentication` protection.
    nonisolated static func prepare(_ directory: URL) throws {
        try FileManager.default.createDirectory(
            at: directory, withIntermediateDirectories: true)
        #if os(iOS)
        try FileManager.default.setAttributes(
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
            ofItemAtPath: directory.path)
        #endif
    }
}

#if os(macOS)
/// The Mac Settings window (⌘,).
struct SettingsView: View {
    @EnvironmentObject var appState: AppState

    var body: some View {
        Group {
            if let syncVM = appState.syncVM {
                SyncSettingsView(viewModel: syncVM)
            } else {
                Form {
                    Text("Sync is unavailable because the library failed to open.")
                        .foregroundStyle(.secondary)
                        .padding()
                }
            }
        }
        .frame(width: 460, height: 420)
    }
}
#endif
