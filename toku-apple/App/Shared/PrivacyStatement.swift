import SwiftUI
import TokuKitUI

/// The privacy promise shown in About (iPhone) and Settings (Mac). Keep it in step with the
/// README and `docs/release-alpha.md` (N-10); every sentence must stay true of the app.
enum PrivacyStatement {
    static let title = "Your data is yours."
    static let body =
        "Your library lives on your devices: no toku account, no toku servers, nothing for us "
        + "to see or sell. If you turn on sync, it travels end-to-end encrypted through your own "
        + "iCloud, so only your devices can read it. We will never sell or share your data. "
        + "Looking up a book sends only its ISBN or title to Open Library."
}

/// The privacy promise as a block of text.
struct PrivacyStatementView: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(PrivacyStatement.title).font(.headline)
            Text(PrivacyStatement.body)
                .font(.callout)
                .foregroundStyle(Color.readableSecondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("about.privacy")
    }
}
