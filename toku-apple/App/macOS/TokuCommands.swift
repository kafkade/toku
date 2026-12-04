import SwiftUI

/// The focused window's "Add Book" action; nil (menu item disabled) when that window can't add a
/// book: no open library, the earlier-library choice, or an add sheet already showing.
struct AddBookActionKey: FocusedValueKey {
    typealias Value = () -> Void
}

extension FocusedValues {
    var addBook: (() -> Void)? {
        get { self[AddBookActionKey.self] }
        set { self[AddBookActionKey.self] = newValue }
    }
}

/// Standard macOS menu bar commands and keyboard shortcuts.
struct TokuCommands: Commands {
    @FocusedValue(\.addBook) private var addBook

    var body: some Commands {
        // Replace the default New Window command
        CommandGroup(replacing: .newItem) {
            Button("Add Book…") { addBook?() }
                .keyboardShortcut("n", modifiers: .command)
                .disabled(addBook == nil)
        }

        CommandMenu("Library") {
            Button("Import Goodreads CSV…") {
                NotificationCenter.default.post(name: .tokuImport, object: nil)
            }
            .keyboardShortcut("i", modifiers: .command)

            Button("Bring Library from Earlier toku App…") {
                NotificationCenter.default.post(name: .tokuBringEarlierLibrary, object: nil)
            }

            Divider()

            Button("Refresh Library") {
                NotificationCenter.default.post(name: .tokuRefresh, object: nil)
            }
            .keyboardShortcut("r", modifiers: .command)
        }
    }
}

// MARK: - Notification names for menu actions

extension Notification.Name {
    static let tokuImport = Notification.Name("tokuImport")
    static let tokuRefresh = Notification.Name("tokuRefresh")
    static let tokuBringEarlierLibrary = Notification.Name("tokuBringEarlierLibrary")
}
