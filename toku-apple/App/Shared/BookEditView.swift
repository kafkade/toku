import SwiftUI
import TokuKit
import TokuKitUI

/// Editing a book (R-09): metadata, the author list, general tags, and shelves, saved together;
/// and deleting the book. A sheet on iPhone and Mac with Cancel and Save. What the user changes
/// is recorded as theirs, so a re-import or lookup never undoes it.
struct BookEditView: View {
    @StateObject private var editor: BookEditor
    /// After a successful save.
    let onSaved: () -> Void
    /// The book is gone (deleted here, or on another device while editing).
    let onDeleted: () -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var confirmDiscard = false
    @State private var confirmDelete = false
    @State private var tagText = ""
    @State private var shelfText = ""
    @State private var shelfProblem: String?
    @FocusState private var focus: Focus?

    private enum Focus: Hashable {
        case title, tag, shelf
    }

    init(editor: BookEditor, onSaved: @escaping () -> Void, onDeleted: @escaping () -> Void) {
        _editor = StateObject(wrappedValue: editor)
        self.onSaved = onSaved
        self.onDeleted = onDeleted
    }

    var body: some View {
        NavigationStack {
            Form {
                if let message = editor.message {
                    Section {
                        Label(message, systemImage: editor.isGone ? "trash" : "arrow.triangle.2.circlepath")
                            .foregroundStyle(editor.isGone ? Theme.error : Color.primary)
                            .accessibilityIdentifier("edit.message")
                    }
                }
                bookSection
                contributorsSection
                detailsSection
                descriptionSection
                tagsSection
                shelvesSection
                #if os(iOS)
                deleteSection
                #endif
            }
            .formStyle(.grouped)
            #if os(macOS)
            // The sheet's button bar floats over the form's end.
            .contentMargins(.bottom, 56, for: .scrollContent)
            #endif
            // Pinned above the form rather than inserted into it: a new section rebuilds the rows
            // and drops the field being typed in (clearing the title would end the edit).
            .safeAreaInset(edge: .top, spacing: 0) {
                if hasEdits, let problem = editor.problem {
                    Label(problem, systemImage: "exclamationmark.circle")
                        .font(.callout)
                        .foregroundStyle(Theme.error)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 20)
                        .padding(.vertical, 10)
                        .background(.bar)
                        .overlay(alignment: .bottom) { Divider() }
                        .accessibilityIdentifier("edit.problem")
                }
            }
            .disabled(editor.isBusy || editor.isGone)
            .navigationTitle("Edit Book")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(editor.isGone ? "Close" : "Cancel", action: cancel)
                        .disabled(editor.isBusy)
                        .accessibilityIdentifier("edit.cancel")
                }
                #if os(macOS)
                // Mac sheets put a destructive action at the leading end of the button bar.
                ToolbarItem(placement: .destructiveAction) {
                    deleteButton
                }
                #endif
                ToolbarItem(placement: .confirmationAction) {
                    if editor.isBusy {
                        ProgressView().controlSize(.small)
                    } else {
                        Button("Save", action: save)
                            .disabled(!canSave)
                            .accessibilityIdentifier("edit.save")
                    }
                }
            }
            .confirmationDialog(
                "Discard your changes?", isPresented: $confirmDiscard, titleVisibility: .visible
            ) {
                Button("Discard Changes", role: .destructive) { dismiss() }
                Button("Keep Editing", role: .cancel) {}
            }
            .task { await editor.loadChoices() }
        }
        .interactiveDismissDisabled(hasEdits || editor.isBusy)
        #if os(macOS)
        .frame(minWidth: 500, idealWidth: 560, minHeight: 560, idealHeight: 720)
        #endif
    }

    /// A tag or shelf name typed but not added yet counts as a change: Save adds it, and Cancel
    /// asks before dropping it.
    private var hasPendingText: Bool {
        !tagText.trimmingCharacters(in: .whitespaces).isEmpty
            || !shelfText.trimmingCharacters(in: .whitespaces).isEmpty
    }

    private var hasEdits: Bool { editor.hasChanges || hasPendingText }

    private var canSave: Bool {
        hasEdits && editor.problem == nil && !editor.isBusy && !editor.isGone
    }

    // MARK: - Sections

    private var bookSection: some View {
        Section("Book") {
            TextField("Title", text: $editor.draft.title, prompt: Text("Title (required)"))
                .focused($focus, equals: .title)
                .accessibilityIdentifier("edit.title")
            conflict(.title)
            TextField("Subtitle", text: $editor.draft.subtitle, prompt: Text(subtitlePrompt))
                .accessibilityIdentifier("edit.subtitle")
            conflict(.subtitle)
        }
    }

    private var contributorsSection: some View {
        Section {
            ForEach($editor.draft.contributors) { $row in
                ContributorRowView(
                    row: $row, editor: editor,
                    index: editor.draft.contributors.firstIndex { $0.id == row.id } ?? 0)
            }
            #if os(iOS)
            .onDelete { offsets in
                for id in offsets.map({ editor.draft.contributors[$0].id }) {
                    editor.removeContributor(id)
                }
            }
            #endif
            Button {
                editor.addContributor()
            } label: {
                Label("Add Author", systemImage: "plus.circle.fill")
            }
            .accessibilityIdentifier("edit.addAuthor")
            conflict(.authors)
        } header: {
            Text("Authors")
        } footer: {
            Text("Authors are listed first; editors, translators, illustrators, and narrators follow.")
        }
    }

    private var detailsSection: some View {
        Section("Details") {
            Picker("Format", selection: $editor.draft.format) {
                ForEach(BookFormat.allCases, id: \.self) { format in
                    Text(format.displayName).tag(format)
                }
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("edit.format")
            conflict(.format)
            if editor.draft.format == .audiobook {
                numberRow("Hours", text: $editor.draft.hours, id: "edit.hours")
                numberRow("Minutes", text: $editor.draft.minutes, id: "edit.minutes")
            } else {
                numberRow("Pages", text: $editor.draft.pages, id: "edit.pages")
            }
            // Shown whatever the format, so a choice is never hidden.
            conflict(.pageCount)
            conflict(.duration)
            textRow("Published", text: $editor.draft.pubDate, prompt: "Year or date", id: "edit.published")
            conflict(.pubDate)
            LabeledContent {
                VStack(alignment: .trailing, spacing: 2) {
                    TextField("Language", text: $editor.draft.language, prompt: Text("Code, e.g. en"))
                        .labelsHidden()
                        .multilineTextAlignment(.trailing)
                        .autocorrectionDisabled()
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        #endif
                        .accessibilityIdentifier("edit.language")
                    if let name = languageName {
                        Text(name).font(.caption).foregroundStyle(Color.readableSecondary)
                    }
                }
            } label: {
                Text("Language")
            }
            conflict(.language)
        }
    }

    /// iPhone shows the prompt alone; the Mac shows the field's label beside it.
    private var subtitlePrompt: String {
        #if os(macOS)
        "Optional"
        #else
        "Subtitle"
        #endif
    }

    private var languageName: String? {
        let code = editor.draft.language.trimmingCharacters(in: .whitespaces)
        guard !code.isEmpty else { return nil }
        let name = LanguageName.display(code)
        return name == code ? nil : name
    }

    private var descriptionSection: some View {
        Section("Description") {
            #if os(macOS)
            TextEditor(text: $editor.draft.description)
                .font(.body)
                .scrollContentBackground(.hidden)
                .frame(minHeight: 110)
                .accessibilityLabel("Description")
                .accessibilityIdentifier("edit.description")
            #else
            TextField(
                "Description", text: $editor.draft.description, prompt: Text("Description"),
                axis: .vertical
            )
            .lineLimit(4...12)
            .accessibilityIdentifier("edit.description")
            #endif
            conflict(.description)
        }
    }

    private var tagsSection: some View {
        Section {
            if !editor.draft.tags.isEmpty {
                FlowLayout(spacing: 8) {
                    ForEach(editor.draft.tags, id: \.byteKey) { tag in
                        TagChip(name: tag) { editor.removeTag(tag) }
                    }
                }
                .padding(.vertical, 4)
            }
            // No separate label: the field spans the row, so a click anywhere in it types.
            TextField("Tag", text: $tagText, prompt: Text("Add a tag"))
                .labelsHidden()
                .focused($focus, equals: .tag)
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(.never)
                .submitLabel(.done)
                #endif
                .onSubmit(addTypedTag)
                .accessibilityIdentifier("edit.tagField")
            ForEach(editor.suggestions(for: tagText), id: \.self) { name in
                Button {
                    editor.addTag(name)
                    tagText = ""
                    focus = .tag
                } label: {
                    Label(name, systemImage: "tag")
                }
                .accessibilityIdentifier("edit.suggestion.\(name)")
            }
            if canCreateTag {
                Button {
                    addTypedTag()
                } label: {
                    Label("Add \u{201C}\(tagText.trimmingCharacters(in: .whitespaces))\u{201D}",
                          systemImage: "plus")
                }
                .accessibilityIdentifier("edit.createTag")
            }
        } header: {
            Text("Tags")
        } footer: {
            Text("Mood, pace, and content-warning tags aren't changed here.")
        }
    }

    private var canCreateTag: Bool {
        let name = tagText.trimmingCharacters(in: .whitespaces)
        return !name.isEmpty && !editor.hasTag(name)
            && !editor.suggestions(for: name).contains { $0.lowercased() == name.lowercased() }
    }

    private func addTypedTag() {
        if editor.addTag(tagText) { tagText = "" }
        focus = .tag
    }

    private var shelvesSection: some View {
        Section {
            ForEach(editor.shelfChoices, id: \.byteKey) { name in
                let on = editor.isOnShelf(name)
                Button {
                    editor.toggleShelf(name)
                } label: {
                    HStack {
                        Label(name, systemImage: "books.vertical")
                            .foregroundStyle(Color.primary)
                        Spacer()
                        Group {
                            if on {
                                Image(systemName: "checkmark")
                                    .fontWeight(.semibold)
                                    .foregroundStyle(.tint)
                            }
                        }
                        .frame(width: 24)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(on ? .isSelected : [])
                .accessibilityIdentifier("edit.shelf.\(name)")
            }
            TextField("Shelf", text: $shelfText, prompt: Text("New shelf name"))
                .labelsHidden()
                .focused($focus, equals: .shelf)
                .autocorrectionDisabled()
                #if os(iOS)
                .submitLabel(.done)
                #endif
                .onSubmit {
                    shelfProblem = editor.addShelf(named: shelfText)
                    if shelfProblem == nil { shelfText = "" }
                    focus = .shelf
                }
                .accessibilityIdentifier("edit.newShelf")
            if let shelfProblem {
                Text(shelfProblem).font(.footnote).foregroundStyle(Theme.error)
            }
        } header: {
            Text("Shelves")
        } footer: {
            if !editor.smartShelves.isEmpty {
                Text(smartShelvesNote)
            }
        }
    }

    private var smartShelvesNote: String {
        let names = editor.smartShelves.map { "\u{201C}\($0)\u{201D}" }
            .formatted(.list(type: .and))
        return editor.smartShelves.count == 1
            ? "\(names) is a smart shelf: books join it by its rules."
            : "\(names) are smart shelves: books join them by their rules."
    }

    private var deleteSection: some View {
        Section { deleteButton }
    }

    private var deleteButton: some View {
        Button(role: .destructive) {
            confirmDelete = true
        } label: {
            #if os(macOS)
            Text("Delete Book\u{2026}")
            #else
            Text("Delete Book").frame(maxWidth: .infinity)
            #endif
        }
        .disabled(editor.isBusy || editor.isGone)
        .accessibilityIdentifier("edit.delete")
        .confirmingBookDeletion($confirmDelete, title: editor.draft.title, delete: delete)
    }

    // MARK: - Rows

    private func numberRow(_ title: String, text: Binding<String>, id: String) -> some View {
        LabeledContent(title) {
            TextField(title, text: text, prompt: Text("None"))
                .labelsHidden()
                .multilineTextAlignment(.trailing)
                #if os(iOS)
                .keyboardType(.numberPad)
                #endif
                .accessibilityIdentifier(id)
        }
    }

    private func textRow(_ title: String, text: Binding<String>, prompt: String, id: String) -> some View {
        LabeledContent(title) {
            TextField(title, text: text, prompt: Text(prompt))
                .labelsHidden()
                .multilineTextAlignment(.trailing)
                .accessibilityIdentifier(id)
        }
    }

    /// Where both devices changed a field: the other value and the choice.
    @ViewBuilder
    private func conflict(_ field: BookEditor.Field) -> some View {
        if let theirs = editor.theirValue(field) {
            VStack(alignment: .leading, spacing: 8) {
                Label {
                    Text("Changed on another device to \u{201C}\(theirs)\u{201D}")
                } icon: {
                    Image(systemName: "arrow.triangle.2.circlepath").foregroundStyle(.orange)
                }
                .font(.callout)
                HStack {
                    Button("Keep Mine") { editor.keepMine(field) }
                        .accessibilityIdentifier("edit.keepMine.\(field.rawValue)")
                    Button("Use Theirs") { editor.useTheirs(field) }
                        .accessibilityIdentifier("edit.useTheirs.\(field.rawValue)")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }
            .padding(.vertical, 2)
            .accessibilityElement(children: .contain)
        }
    }

    // MARK: - Actions

    private func cancel() {
        if editor.isGone {
            onDeleted()
            dismiss()
        } else if hasEdits {
            confirmDiscard = true
        } else {
            dismiss()
        }
    }

    private func save() {
        // A tag or shelf still in its field counts.
        if !tagText.trimmingCharacters(in: .whitespaces).isEmpty { addTypedTag() }
        if !shelfText.trimmingCharacters(in: .whitespaces).isEmpty {
            shelfProblem = editor.addShelf(named: shelfText)
            if shelfProblem != nil { return }
            shelfText = ""
        }
        Task {
            if await editor.save() {
                onSaved()
                dismiss()
            }
        }
    }

    private func delete() {
        Task {
            do {
                try await editor.delete()
                onDeleted()
                dismiss()
            } catch {
                editor.message = error.localizedDescription
            }
        }
    }
}

/// One contributor: name, role, and a menu to move it within its role group or remove it (also
/// offered as accessibility actions; on iPhone a swipe removes it too).
private struct ContributorRowView: View {
    @Binding var row: BookEditor.ContributorRow
    @ObservedObject var editor: BookEditor
    let index: Int

    var body: some View {
        HStack(spacing: 10) {
            TextField("Name", text: $row.name, prompt: Text("Name"))
                .autocorrectionDisabled()
                .accessibilityIdentifier("edit.author.\(index)")
            Picker("Role", selection: Binding(
                get: { row.role.lowercased() },
                set: { editor.setRole($0, for: row.id) }
            )) {
                ForEach(BookEditor.roles, id: \.self) { role in
                    Text(role.capitalized).tag(role)
                }
            }
            .labelsHidden()
            .pickerStyle(.menu)
            .fixedSize()
            .accessibilityLabel("Role for \(row.name.isEmpty ? "contributor \(index + 1)" : row.name)")
            .accessibilityIdentifier("edit.role.\(index)")
            Menu {
                Button("Move Up") { editor.move(row.id, up: true) }
                    .disabled(!editor.canMove(row.id, up: true))
                Button("Move Down") { editor.move(row.id, up: false) }
                    .disabled(!editor.canMove(row.id, up: false))
                Divider()
                Button("Remove", role: .destructive) { editor.removeContributor(row.id) }
            } label: {
                Image(systemName: "ellipsis.circle")
                    .imageScale(.large)
                    #if os(iOS)
                    .frame(minWidth: 44, minHeight: 44)
                    #endif
                    .contentShape(Rectangle())
            }
            .menuIndicator(.hidden)
            .buttonStyle(.borderless)
            .fixedSize()
            .accessibilityLabel("More for \(row.name.isEmpty ? "contributor \(index + 1)" : row.name)")
            .accessibilityIdentifier("edit.authorMenu.\(index)")
        }
        .accessibilityElement(children: .contain)
        .accessibilityAction(named: "Move Up") { editor.move(row.id, up: true) }
        .accessibilityAction(named: "Move Down") { editor.move(row.id, up: false) }
        .accessibilityAction(named: "Remove") { editor.removeContributor(row.id) }
    }
}

/// A tag in the editor: its name and a remove button.
private struct TagChip: View {
    let name: String
    let remove: () -> Void

    var body: some View {
        Button(action: remove) {
            HStack(spacing: 4) {
                Text(name)
                Image(systemName: "xmark")
                    .font(.caption2.weight(.bold))
                    .foregroundStyle(Color.readableSecondary)
            }
            .font(.callout)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(.quaternary, in: Capsule())
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(name)
        .accessibilityHint("Removes the tag")
        .accessibilityAction(named: "Remove Tag", remove)
        .accessibilityIdentifier("edit.tag.\(name)")
    }
}
