import SwiftUI
import TokuKit
import TokuKitUI

/// toku's colours: havana leather owns the shell, with gilt for its titles; warm Flexoki
/// neutrals everything else, and covers are the only multicolour element. Every text colour
/// here holds 4.5:1 or better on the grounds it sits on (paper, card, progress wash) in light
/// and dark (N-07); status always pairs its colour with a symbol and a word.
enum Theme {
    /// Havana (#40200D, Flexoki orange-900): the iPhone header band and active chips.
    static let shell = Color(light: 0x40200D, dark: 0x2E1A0F)
    /// Text and symbols on the shell (paper, 14:1 on havana).
    static let onShell = Color(light: 0xFFFCF0, dark: 0xFFFCF0)
    /// Antique gilt: titles and section heads on the shell only (6.3:1 on havana), never on paper
    /// (2.3:1) and never carrying meaning.
    static let gilt = Color(rgb: 0xC8A465)
    /// The Mac sidebar: a deeper havana than the shell, so the selected row (drawn by AppKit in
    /// the accent, #71320D) stands out from it; paper text holds 9:1 or better on both. Fixed:
    /// the sidebar always renders in the light scheme (see SidebarView).
    static let sidebar = Color(rgb: 0x2E1A0F)
    /// The accent for controls and marks on paper: saddle brown, a lighter orange in the dark.
    static let accent = Color(light: 0x71320D, dark: 0xDA702C)
    /// Prominent buttons such as Log, matching the AccentColor asset that fills the system's
    /// prominent buttons and selected rows: paper text holds 9.4:1 in light and 4.7:1 in dark
    /// (the dark accent is too light for paper text).
    static let action = Color(light: 0x71320D, dark: 0xBC5215)

    /// The page.
    static let paper = Color(light: 0xFFFCF0, dark: 0x100F0F)
    /// Cards and grouped rows on the page.
    static let card = Color(light: 0xF2F0E5, dark: 0x1C1B1A)
    /// Error text: readable red (the system red falls short of 4.5:1 on white).
    static let error = Color.readableError
    /// Hairlines.
    static let rule = Color(light: 0xE6E4D9, dark: 0x282726)
    /// How far a reading has come: a pale tan wash over the card, with a saddle-brown edge.
    static let wash = Color(light: 0xEEE2D0, dark: 0x2F2218)
    static let washEdge = Color(light: 0x71320D, dark: 0xDA702C)

    /// Secondary text that stays readable on cards and the wash.
    static let inkSecondary = Color.readableSecondary
    /// Placeholder covers: a neutral block, never a random hue.
    static let placeholder = Color(light: 0xE6E4D9, dark: 0x282726)
    static let placeholderInk = Color(light: 0x403E3C, dark: 0xCECDC3)
}

extension ReadingStatus {
    /// Ink for the status's symbol and word (never shown as colour alone).
    var tint: Color {
        switch self {
        // Want to Read is most of a library: it stays quiet (the symbol and word tell it apart).
        case .wantToRead: return Color.readableSecondary
        case .reading: return Color(light: 0x71320D, dark: 0xDA702C)
        case .read: return Color(light: 0x575653, dark: 0x9F9D96)
        // Blue, so On Hold doesn't share the accent's orange family.
        case .onHold: return Color(light: 0x205EA6, dark: 0x66A0C8)
        case .abandoned: return Color(light: 0xAF3029, dark: 0xE8705F)
        }
    }
}

/// A reading status as its symbol and its word, always both (never colour alone).
struct StatusLabel: View {
    let status: ReadingStatus

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Image(systemName: status.systemImage)
                .accessibilityHidden(true)
            Text(status.displayName)
        }
        .inkOnSelection(status.tint)
        .fixedSize()
        .accessibilityElement(children: .combine)
    }
}

extension Color {
    /// A fixed colour from 0xRRGGBB (no light/dark variants).
    init(rgb: UInt32) {
        self.init(
            .sRGB, red: Double((rgb >> 16) & 0xFF) / 255, green: Double((rgb >> 8) & 0xFF) / 255,
            blue: Double(rgb & 0xFF) / 255)
    }
}
