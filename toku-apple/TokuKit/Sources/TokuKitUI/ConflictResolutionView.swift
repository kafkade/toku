import SwiftUI
import TokuKit

/// Shared sync conflict resolution screen used by both the macOS and iOS apps.
///
/// Lists unresolved sync conflicts (note/review edits that collided across
/// devices) and lets the user keep either the local or the remote value, one at
/// a time or all at once. All work is delegated to `SyncViewModel`, which runs
/// FFI calls off the main thread.
public struct ConflictResolutionView: View {
    @ObservedObject private var viewModel: SyncViewModel

    public init(viewModel: SyncViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        Group {
            if viewModel.conflicts.isEmpty {
                emptyState
            } else {
                conflictList
            }
        }
        .navigationTitle("Sync Conflicts")
        .disabled(viewModel.isBusy)
        .overlay {
            if viewModel.isBusy {
                ProgressView()
            }
        }
        .onAppear { viewModel.loadConflicts() }
    }

    // MARK: - Empty state

    private var emptyState: some View {
        ContentUnavailableView(
            "No Conflicts",
            systemImage: "checkmark.circle",
            description: Text("Your library is in sync across all devices.")
        )
    }

    // MARK: - Conflict list

    private var conflictList: some View {
        Form {
            Section {
                Text(
                    "^[\(viewModel.conflicts.count) conflict](inflect: true) need your review. Choose which version to keep."
                )
                .font(.subheadline)
                .foregroundStyle(Color.readableSecondary)

                HStack {
                    Button("Keep All Local") {
                        viewModel.resolveAll(keep: .local)
                    }
                    Spacer()
                    Button("Keep All Remote") {
                        viewModel.resolveAll(keep: .remote)
                    }
                }
            }

            ForEach(viewModel.conflicts) { conflict in
                conflictSection(conflict)
            }

            if let error = viewModel.errorMessage {
                Section {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(Color.readableError)
                }
            }
        }
        .formStyle(.grouped)
    }

    @ViewBuilder
    private func conflictSection(_ conflict: SyncConflict) -> some View {
        // A book field holds the newest write on every device ("Current"); the other value was
        // written at the same time elsewhere. Notes and reviews compare this device with another.
        let isBook = conflict.entityType == "book"
        Section {
            valueRow(
                title: isBook ? "Current" : "This device",
                value: conflict.localValue,
                systemImage: isBook ? "checkmark.seal" : "iphone"
            )
            Button {
                viewModel.resolve(conflict, keep: .local)
            } label: {
                Label(isBook ? "Keep Current" : "Keep This Device", systemImage: "checkmark.circle")
            }

            valueRow(
                title: isBook ? "Other device's value" : "Other device",
                value: conflict.remoteValue,
                systemImage: "externaldrive.connected.to.line.below"
            )
            Button {
                viewModel.resolve(conflict, keep: .remote)
            } label: {
                Label(
                    isBook ? "Use Other Device's Value" : "Keep Other Device",
                    systemImage: "checkmark.circle"
                )
            }
        } header: {
            Text(conflictTitle(conflict))
        }
    }

    private func valueRow(title: String, value: String?, systemImage: String) -> some View {
        HStack(alignment: .top) {
            Image(systemName: systemImage)
                .foregroundStyle(Color.readableSecondary)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.caption)
                    .foregroundStyle(Color.readableSecondary)
                Text(value?.isEmpty == false ? value! : "—")
                    .font(.body)
                    .textSelection(.enabled)
            }
        }
    }

    private func conflictTitle(_ conflict: SyncConflict) -> String {
        let entity = conflict.entityType.capitalized
        if let field = conflict.fieldName, !field.isEmpty {
            return "\(entity) · \(field)"
        }
        return entity
    }
}
