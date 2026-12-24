import SwiftUI
import TokuKit
import UniformTypeIdentifiers

/// The recovery kit, shown once when sync is turned on for a new library (#273; D2 A, D3 A).
/// Continue is enabled only after the kit was saved or shared and the reader confirmed.
public struct RecoveryKitView: View {
    @ObservedObject private var viewModel: RecoveryKitViewModel
    @State private var exporting = false

    public init(viewModel: RecoveryKitViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text("Your recovery kit")
                    .font(.title2.bold())
                Text(
                    "Keep this code somewhere safe and offline. You'll need it to turn on sync on a new device if your iCloud Keychain doesn't have the key. toku has no copy, and it won't be shown again."
                )
                .fixedSize(horizontal: false, vertical: true)

                Text(viewModel.kit.code)
                    .font(.system(.title3, design: .monospaced))
                    .textSelection(.enabled)
                    .padding()
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
                    .accessibilityLabel("Recovery code")
                    .accessibilityValue(spokenCode)
                    .accessibilityIdentifier("kit.code")

                Text("Library \(viewModel.kit.libraryShortId) · created \(viewModel.kit.createdAt)")
                    .font(.footnote)
                    .foregroundStyle(.secondary)

                HStack {
                    Button("Save…") { exporting = true }
                        .accessibilityIdentifier("kit.save")
                    ShareLink(item: viewModel.kit.document) {
                        Text("Share…")
                    }
                    .simultaneousGesture(TapGesture().onEnded { viewModel.markKept(.shared) })
                    .accessibilityIdentifier("kit.share")
                }

                Toggle("I've kept my recovery kit somewhere safe", isOn: $viewModel.confirmed)
                    .accessibilityIdentifier("kit.confirmed")

                Button("Continue") {
                    Task { await viewModel.continueToSync() }
                }
                .buttonStyle(.borderedProminent)
                .disabled(!viewModel.canContinue)
                .accessibilityIdentifier("kit.continue")
            }
            .padding()
        }
        .fileExporter(
            isPresented: $exporting,
            document: RecoveryKitDocument(text: viewModel.kit.document),
            contentType: .plainText,
            defaultFilename: "toku recovery kit \(viewModel.kit.libraryShortId).txt"
        ) { result in
            if case .success = result { viewModel.markKept(.saved) }
        }
        .interactiveDismissDisabled()
    }

    /// The code read group by group, letter by letter.
    private var spokenCode: String {
        viewModel.kit.code.split(separator: "-")
            .map { $0.map(String.init).joined(separator: " ") }
            .joined(separator: ", ")
    }
}

/// The kit as a text file for the exporter.
struct RecoveryKitDocument: FileDocument {
    static var readableContentTypes: [UTType] { [.plainText] }
    let text: String

    init(text: String) { self.text = text }

    init(configuration: ReadConfiguration) throws {
        text = String(decoding: configuration.file.regularFileContents ?? Data(), as: UTF8.self)
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: Data(text.utf8))
    }
}
