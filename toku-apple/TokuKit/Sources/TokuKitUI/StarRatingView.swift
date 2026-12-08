import SwiftUI
import TokuKit

/// Simple star rating display (read-only). Filled, half, and empty stars differ in shape, not
/// only colour, and VoiceOver reads the rating as one value ("4.5 stars").
public struct StarRatingView: View {
    public let rating: Double

    public init(rating: Double) {
        self.rating = rating
    }

    public var body: some View {
        HStack(spacing: 1) {
            ForEach(1...5, id: \.self) { star in
                let filled = Double(star) <= rating
                let half = Double(star) - 0.5 == rating
                Image(systemName: filled ? "star.fill" : (half ? "star.leadinghalf.filled" : "star"))
                    .foregroundStyle(Color.accentColor)
                    .font(.caption2)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityAddTraits(.isImage)
        .accessibilityLabel(Self.spokenRating(rating))
    }

    /// "4.5 stars", "1 star".
    public static func spokenRating(_ rating: Double) -> String {
        let number = rating.formatted(.number.precision(.fractionLength(0...1)))
        return rating == 1 ? "\(number) star" : "\(number) stars"
    }
}
