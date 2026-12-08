import SwiftUI

extension Color {
    /// A colour with a light and a dark appearance, from 0xRRGGBB values.
    public init(light: UInt32, dark: UInt32) {
        #if os(macOS)
        self.init(nsColor: NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            return NSColor(rgb: isDark ? dark : light)
        })
        #else
        self.init(uiColor: UIColor { traits in
            UIColor(rgb: traits.userInterfaceStyle == .dark ? dark : light)
        })
        #endif
    }

    /// Secondary text that holds 4.5:1 on toku's paper, cards, and progress wash, in light and
    /// dark (the system's secondary grey falls just short on warm paper).
    public static let readableSecondary = Color(light: 0x575653, dark: 0x9F9D96)

    /// Error text that holds 4.5:1 in light and dark (the system red falls short on white).
    public static let readableError = Color(light: 0xAF3029, dark: 0xE8705F)
}

#if os(macOS)
extension NSColor {
    fileprivate convenience init(rgb: UInt32) {
        self.init(
            srgbRed: CGFloat((rgb >> 16) & 0xFF) / 255, green: CGFloat((rgb >> 8) & 0xFF) / 255,
            blue: CGFloat(rgb & 0xFF) / 255, alpha: 1)
    }
}
#else
extension UIColor {
    fileprivate convenience init(rgb: UInt32) {
        self.init(
            red: CGFloat((rgb >> 16) & 0xFF) / 255, green: CGFloat((rgb >> 8) & 0xFF) / 255,
            blue: CGFloat(rgb & 0xFF) / 255, alpha: 1)
    }
}
#endif
