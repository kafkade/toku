import AppKit
import SwiftUI
import TokuKit
import TokuKitUI

/// First launch on the Mac: bring the earlier toku app's library into this app, or start with
/// an empty library (R-14). Cancelling the folder picker keeps this screen, so it can be retried.
struct LegacyMigrationView: View {
    @EnvironmentObject var appState: AppState
    let reason: String?

    @State private var failure: String?
    @ScaledMetric(relativeTo: .largeTitle) private var iconSize: CGFloat = 40

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Image(systemName: "books.vertical")
                .font(.system(size: iconSize))
                .foregroundStyle(.tint)
                .accessibilityHidden(true)
            Text("Bring your toku library to this app")
                .font(.title2.bold())
            Text("""
                If you used the earlier toku app on this Mac, its library can move here. \
                toku copies it, checks the copy, and leaves the original untouched. \
                Quit the earlier app first.
                """)
                .fixedSize(horizontal: false, vertical: true)

            if let reason {
                Label(reason, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let failure {
                VStack(alignment: .leading, spacing: 4) {
                    Label("The library wasn't moved", systemImage: "xmark.octagon")
                        .font(.headline)
                        .foregroundStyle(Color.readableError)
                    Text(failure)
                        .fixedSize(horizontal: false, vertical: true)
                    Text("The earlier library is unchanged. You can try again.")
                        .foregroundStyle(Color.readableSecondary)
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("migration.failure")
            }

            HStack {
                Button("Choose Earlier Library…") { chooseFolder() }
                    .keyboardShortcut(.defaultAction)
                    .accessibilityIdentifier("migration.choose")
                Button("Start with an Empty Library") { appState.startWithEmptyLibrary() }
                    .accessibilityIdentifier("migration.startEmpty")
                if appState.isMigrating {
                    ProgressView().controlSize(.small)
                        .accessibilityLabel("Moving library")
                }
            }
            .disabled(appState.isMigrating)

            Text("The earlier app kept its library in ~/Library/Application Support/dev.toku.app.")
                .font(.footnote)
                .foregroundStyle(Color.readableSecondary)
        }
        .padding(32)
        .frame(maxWidth: 560)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.showsHiddenFiles = true
        panel.message = "Choose the earlier toku app's library folder (dev.toku.app)."
        panel.prompt = "Use This Folder"
        if case .offer(let legacyFolder) = appState.legacyMigration {
            panel.directoryURL = legacyFolder
        }
        guard panel.runModal() == .OK, let folder = panel.url else { return }  // Cancel: retry later.
        failure = nil
        Task {
            do {
                _ = try await appState.migrateLegacyLibrary(from: folder)
            } catch {
                // Shown here while the choice screen is up; if the library was installed but
                // didn't open, the error screen (with Try Again) replaces this view.
                failure = error.localizedDescription
            }
        }
    }
}
