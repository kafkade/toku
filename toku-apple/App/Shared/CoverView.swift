import SwiftUI
import TokuKit

/// A book's cover (R-06): the cached image, fetched on view, or the generated placeholder until
/// (or unless) there is one. Never shows an error.
struct CoverView: View {
    let bookID: String
    let title: String
    var author: String?
    var cornerRadius: CGFloat = 8
    /// The height it is shown at, in points (sets the decoded image size).
    var height: CGFloat = 150
    /// Debug builds expose the cover state to UI tests under this identifier.
    var testID: String?
    /// Called with whether an image (not the placeholder) is shown.
    var onImage: ((Bool) -> Void)?

    @EnvironmentObject private var appState: AppState
    @Environment(\.displayScale) private var displayScale
    @State private var image: CGImage?
    @State private var subscription: CoverSubscription?

    var body: some View {
        CoverImage(image: image, title: title, author: author, cornerRadius: cornerRadius)
            .coverTestHook(testID, hasImage: image != nil)
            .onAppear(perform: subscribe)
            .onDisappear {
                subscription?.cancel()
                subscription = nil
            }
            .onChange(of: bookID) { _, _ in
                image = nil
                subscribe()
            }
    }

    private func subscribe() {
        subscription?.cancel()
        guard let store = appState.coverStore else { return }
        subscription = store.subscribe(
            bookID: bookID, maxPixel: Int((height * displayScale).rounded(.up))
        ) { delivered in
            image = delivered
            onImage?(delivered != nil)
        }
    }
}

/// The cover of an edition being previewed before adding (fetched once and reused by the add).
struct PreviewCoverView: View {
    let keys: [String]
    let title: String
    var author: String?
    var height: CGFloat = 150

    @EnvironmentObject private var appState: AppState
    @Environment(\.displayScale) private var displayScale
    @State private var image: CGImage?
    @State private var subscription: CoverSubscription?

    var body: some View {
        CoverImage(image: image, title: title, author: author, cornerRadius: 10)
            .coverTestHook("add.preview.cover", hasImage: image != nil)
            .onAppear(perform: subscribe)
            .onDisappear {
                subscription?.cancel()
                subscription = nil
            }
            .onChange(of: keys) { _, _ in subscribe() }
    }

    private func subscribe() {
        subscription?.cancel()
        image = nil
        subscription = appState.coverStore?.subscribePreview(
            keys: keys, maxPixel: Int((height * displayScale).rounded(.up))
        ) { image = $0 }
    }
}

private struct CoverImage: View {
    let image: CGImage?
    let title: String
    let author: String?
    let cornerRadius: CGFloat

    var body: some View {
        if let image {
            Image(decorative: image, scale: 1)
                .resizable()
                .scaledToFill()
                .clipShape(RoundedRectangle(cornerRadius: cornerRadius))
                .accessibilityHidden(true)
        } else {
            CoverPlaceholder(title: title, author: author, cornerRadius: cornerRadius)
        }
    }
}

extension View {
    /// Debug builds: expose whether a cover image is shown, for UI tests. Release: nothing
    /// (covers stay hidden from VoiceOver, like the placeholder).
    @ViewBuilder
    func coverTestHook(_ identifier: String?, hasImage: Bool) -> some View {
        #if DEBUG
        if let identifier {
            // An overlay, so the cover's own (hidden) content doesn't hide it.
            self.overlay {
                Color.clear
                    .accessibilityElement()
                    .accessibilityAddTraits(.isImage)
                    .accessibilityIdentifier(identifier)
                    .accessibilityLabel(hasImage ? "image" : "placeholder")
                    .accessibilityValue(hasImage ? "image" : "placeholder")
            }
        } else {
            self
        }
        #else
        self
        #endif
    }
}
