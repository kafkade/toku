import SwiftUI

/// A small stat card showing an icon, value, and label.
public struct StatCard: View {
    public let title: String
    public let value: String
    public let icon: String
    /// What VoiceOver reads for the value when the text alone reads badly ("4.1 stars" for "4.1★").
    public let spokenValue: String?

    public init(title: String, value: String, icon: String, spokenValue: String? = nil) {
        self.title = title
        self.value = value
        self.icon = icon
        self.spokenValue = spokenValue
    }

    public var body: some View {
        VStack(spacing: 8) {
            Image(systemName: icon)
                .font(.title2)
                .foregroundStyle(.tint)
                .accessibilityHidden(true)
            // A number is one word: it never breaks across lines (the card is full width at
            // accessibility sizes, so it fits without shrinking).
            Text(value)
                .font(.title3)
                .fontWeight(.bold)
                .monospacedDigit()
                .fixedSize(horizontal: false, vertical: true)
                .lineLimit(1)
                .accessibilityLabel(spokenValue ?? value)
            Text(title)
                .font(.subheadline)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding()
        .background(Color(light: 0xF2F0E5, dark: 0x1C1B1A))
        .clipShape(RoundedRectangle(cornerRadius: 12))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }
}
