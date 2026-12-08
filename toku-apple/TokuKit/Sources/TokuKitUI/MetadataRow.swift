import SwiftUI

/// A labeled row for metadata display.
public struct MetadataRow: View {
    public let label: String
    public let value: String

    public init(label: String, value: String) {
        self.label = label
        self.value = value
    }

    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @ScaledMetric(relativeTo: .callout) private var labelWidth: CGFloat = 80

    public var body: some View {
        // At accessibility text sizes the label goes above the value instead of truncating.
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline))
        layout {
            Text(label)
                .foregroundStyle(Color.readableSecondary)
                .frame(
                    width: dynamicTypeSize.isAccessibilitySize ? nil : labelWidth,
                    alignment: .leading)
            Text(value)
        }
        .font(.callout)
    }
}
