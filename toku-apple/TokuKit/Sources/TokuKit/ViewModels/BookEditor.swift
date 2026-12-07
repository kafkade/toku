import Foundation

/// Editing a book (R-09): metadata, the author list, general tags, and shelves, saved as one
/// atomic write. Built from the book's details as the user saw them; only the fields the user
/// changes are sent, each with the value it had, so a change that arrived meanwhile from another
/// device is never silently overwritten: the save fails as a conflict, untouched fields take the
/// new values, and each field both sides changed waits for the user's choice.
@MainActor
public final class BookEditor: ObservableObject {
    /// The fields of a book's metadata the editor can change.
    public enum Field: String, CaseIterable, Sendable {
        case title, subtitle, authors, format, pageCount, duration, pubDate, language, description

        public var label: String {
            switch self {
            case .title: return "Title"
            case .subtitle: return "Subtitle"
            case .authors: return "Authors"
            case .format: return "Format"
            case .pageCount: return "Pages"
            case .duration: return "Length"
            case .pubDate: return "Published"
            case .language: return "Language"
            case .description: return "Description"
            }
        }
    }

    /// The roles a contributor can have, in the order they're offered.
    public static let roles = ["author", "editor", "translator", "illustrator", "narrator"]

    /// One contributor row.
    public struct ContributorRow: Identifiable, Equatable, Sendable {
        public let id: UUID
        public var name: String
        public var role: String

        public init(name: String = "", role: String = "author") {
            self.id = UUID()
            self.name = name
            self.role = role
        }
    }

    /// What the form shows. Text and numbers are kept as typed.
    public struct Draft: Equatable, Sendable {
        public var title: String
        public var subtitle: String
        public var contributors: [ContributorRow]
        public var format: BookFormat
        public var pages: String
        public var hours: String
        public var minutes: String
        public var pubDate: String
        public var language: String
        public var description: String
        /// General tags, by name.
        public var tags: [String]
        /// Regular shelves the book is on, by name.
        public var shelves: [String]
    }

    /// The stored values the user saw (or chose to keep after a conflict).
    struct Baseline: Equatable, Sendable {
        var title: String
        var subtitle: String?
        var contributors: [Contributor]
        var format: BookFormat
        var pageCount: Int?
        var durationMinutes: Int?
        var pubDate: String?
        var language: String?
        var description: String?
        var tags: [String]
        var shelves: [String]

        init(_ detail: BookDetail, regularShelves: [String]?) {
            let book = detail.book
            title = book.title
            subtitle = book.subtitle
            contributors = detail.contributors
            format = book.format
            pageCount = book.pageCount
            durationMinutes = detail.durationMinutes
            pubDate = book.pubDate
            language = book.language
            description = detail.description
            tags = detail.tags.filter { $0.tagType == "general" }.map(\.name)
            shelves = detail.shelves.filter { regularShelves?.hasExactly($0) ?? true }
        }

        /// The draft a fresh editor shows for these values.
        var draft: Draft {
            Draft(
                title: title, subtitle: subtitle ?? "",
                contributors: contributors.map { ContributorRow(name: $0.name, role: $0.role) },
                format: format,
                pages: pageCount.map(String.init) ?? "",
                hours: durationMinutes.map { String($0 / 60) } ?? "",
                minutes: durationMinutes.map { String($0 % 60) } ?? "",
                pubDate: pubDate ?? "", language: language ?? "", description: description ?? "",
                tags: tags, shelves: shelves)
        }
    }

    public let bookID: String
    @Published public var draft: Draft
    /// General tag names in the library, for suggestions.
    @Published public private(set) var allTags: [String] = []
    /// Regular and smart shelves in the library.
    @Published public private(set) var regularShelves: [String] = []
    @Published public private(set) var smartShelves: [String] = []
    /// Shelf names the user typed (made on save if no shelf has them).
    @Published public private(set) var typedShelves: [String] = []
    /// Fields changed on another device that the user also changed: the other device's value,
    /// waiting for Keep Mine or Use Theirs. Saving waits until there are none.
    @Published public private(set) var conflicts: [Field: String] = [:]
    /// A save or delete is running.
    @Published public private(set) var isBusy = false
    /// The last save problem, user-facing.
    @Published public var message: String?
    /// The book was deleted (here or on another device); the editor should close.
    @Published public private(set) var isGone = false

    private var baseline: Baseline
    /// The other device's values for fields in `conflicts`.
    private var theirs: Baseline?
    private let ffi: TokuFFI
    private let queue = DispatchQueue(label: "dev.toku.bookeditor", qos: .userInitiated)

    public init(detail: BookDetail, ffi: TokuFFI) {
        self.bookID = detail.book.id
        self.ffi = ffi
        let baseline = Baseline(detail, regularShelves: nil)
        self.baseline = baseline
        self.draft = baseline.draft
    }

    // MARK: - Loading choices

    /// Load the library's tags and shelves (for suggestions and the shelf list).
    public func loadChoices() async {
        let ffi = self.ffi
        guard let (tags, shelves) = try? await background({
            (try ffi.listTags(), try ffi.listShelves())
        }) else { return }
        allTags = tags.filter { $0.tagType == "general" }.map(\.name)
            .sorted { $0.localizedStandardCompare($1) == .orderedAscending }
        regularShelves = shelves.filter { !$0.isSmart }.map(\.name)
        smartShelves = shelves.filter(\.isSmart).map(\.name)
        // Smart shelves aren't chosen: books join them by their rules.
        let shownRegular = baseline.shelves.filter { regularShelves.hasExactly($0) }
        if shownRegular != baseline.shelves {
            let wasUntouched = draft.shelves == baseline.shelves
            baseline.shelves = shownRegular
            if wasUntouched { draft.shelves = shownRegular }
        }
    }

    // MARK: - State

    /// The fields the user changed (compared with what they saw, as typed).
    public var changedFields: [Field] {
        let start = baseline.draft
        var fields: [Field] = []
        if draft.title != start.title { fields.append(.title) }
        if draft.subtitle != start.subtitle { fields.append(.subtitle) }
        // Both sides as they'd be saved (a role stored as "Author" is unchanged); `expected`
        // still carries the raw stored list.
        if contributorList(draft.contributors) != contributorList(start.contributors) {
            fields.append(.authors)
        }
        if draft.format != start.format { fields.append(.format) }
        if draft.pages != start.pages { fields.append(.pageCount) }
        if (draft.hours, draft.minutes) != (start.hours, start.minutes) {
            fields.append(.duration)
        }
        if draft.pubDate != start.pubDate { fields.append(.pubDate) }
        if draft.language != start.language { fields.append(.language) }
        if draft.description != start.description { fields.append(.description) }
        return fields
    }

    public var hasChanges: Bool {
        !changedFields.isEmpty || !sameNames(draft.tags, baseline.tags)
            || !sameMembers(draft.shelves, baseline.shelves)
    }

    /// Why the draft can't be saved yet, user-facing; nil when it can.
    public var problem: String? {
        if draft.title.trimmed.isEmpty { return "A book needs a title." }
        let changed = changedFields
        if changed.contains(.pageCount), case .failure(let error) = pageCountValue {
            return error.message
        }
        if changed.contains(.duration), case .failure(let error) = durationValue {
            return error.message
        }
        if !conflicts.isEmpty { return "Choose which version to keep for the highlighted fields." }
        return nil
    }

    public var canSave: Bool { hasChanges && problem == nil && !isBusy }

    // MARK: - Contributors

    public func addContributor() {
        draft.contributors.append(ContributorRow())
    }

    public func removeContributor(_ id: UUID) {
        draft.contributors.removeAll { $0.id == id }
    }

    /// Whether `id` can move up (or down) within its role group: authors come first.
    public func canMove(_ id: UUID, up: Bool) -> Bool {
        guard let index = draft.contributors.firstIndex(where: { $0.id == id }) else {
            return false
        }
        let target = up ? index - 1 : index + 1
        guard draft.contributors.indices.contains(target) else { return false }
        return isAuthor(draft.contributors[index]) == isAuthor(draft.contributors[target])
    }

    public func move(_ id: UUID, up: Bool) {
        guard canMove(id, up: up),
            let index = draft.contributors.firstIndex(where: { $0.id == id })
        else { return }
        draft.contributors.swapAt(index, up ? index - 1 : index + 1)
    }

    /// Reorder by drag (indices as `onMove` gives them); a move across the authors/others
    /// boundary is ignored, since authors are always listed first.
    public func moveContributors(from source: IndexSet, to destination: Int) {
        let rows = draft.contributors
        let picked = source.sorted().filter { rows.indices.contains($0) }.map { rows[$0] }
        var rest = rows.enumerated().filter { !source.contains($0.offset) }.map(\.element)
        let insertAt = destination - source.filter { $0 < destination }.count
        rest.insert(contentsOf: picked, at: max(0, min(insertAt, rest.count)))
        if rest == groupedByRole(rest) { draft.contributors = rest }
    }

    /// Change a row's role; it moves to its group at once (authors first).
    public func setRole(_ role: String, for id: UUID) {
        guard let index = draft.contributors.firstIndex(where: { $0.id == id }) else { return }
        draft.contributors[index].role = role
        draft.contributors = groupedByRole(draft.contributors)
    }

    private func isAuthor(_ row: ContributorRow) -> Bool { row.role.lowercased() == "author" }

    private func groupedByRole(_ rows: [ContributorRow]) -> [ContributorRow] {
        rows.filter(isAuthor) + rows.filter { !isAuthor($0) }
    }

    // MARK: - Tags

    /// Existing tags matching `text` that the book doesn't have (names starting with it first).
    public func suggestions(for text: String) -> [String] {
        let query = text.trimmed
        guard !query.isEmpty else { return [] }
        let matches = allTags.filter {
            $0.localizedCaseInsensitiveContains(query) && !hasTag($0)
        }
        let prefixed = matches.filter { $0.lowercased().hasPrefix(query.lowercased()) }
        return Array((prefixed + matches.filter { !prefixed.contains($0) }).prefix(6))
    }

    /// Add a tag by name (an existing tag's spelling if the name matches one); false for a
    /// blank name or one the book already has.
    @discardableResult
    public func addTag(_ name: String) -> Bool {
        let name = name.trimmed
        guard !name.isEmpty, !hasTag(name) else { return false }
        draft.tags.append(allTags.first { $0.asciiEquals(name) } ?? name)
        return true
    }

    public func removeTag(_ name: String) {
        draft.tags.removeAll { $0.sameBytes(name) }
    }

    public func hasTag(_ name: String) -> Bool {
        draft.tags.contains { $0.asciiEquals(name.trimmed) }
    }

    // MARK: - Shelves

    public func isOnShelf(_ name: String) -> Bool { draft.shelves.hasExactly(name) }

    public func toggleShelf(_ name: String) {
        if let index = draft.shelves.firstIndex(where: { $0.sameBytes(name) }) {
            draft.shelves.remove(at: index)
            typedShelves.removeAll { $0.sameBytes(name) }
        } else {
            draft.shelves.append(name)
        }
    }

    /// Put the book on a shelf the user typed: an existing shelf with that name (letter case
    /// aside), or a new one made on save. Returns a user-facing problem, or nil.
    public func addShelf(named typed: String) -> String? {
        let name = typed.trimmed
        guard !name.isEmpty else { return nil }
        // As the core resolves a typed name: the exact name, else the one shelf differing only
        // in letter case, else a new shelf (made on save).
        let all = regularShelves.map { ($0, false) } + smartShelves.map { ($0, true) }
        let match: (String, Bool)?
        if let exact = all.first(where: { $0.0.sameBytes(name) }) {
            match = exact
        } else {
            let folded = all.filter { $0.0.asciiEquals(name) }
                + typedShelves.filter { $0.asciiEquals(name) }.map { ($0, false) }
            if folded.count > 1 {
                return "Several shelves are named \"\(name)\" in different letter case; choose one from the list."
            }
            match = folded.first
        }
        if let (shelf, isSmart) = match {
            if isSmart { return "\"\(shelf)\" is a smart shelf: books join it by its rules." }
            if !draft.shelves.hasExactly(shelf) { draft.shelves.append(shelf) }
            return nil
        }
        typedShelves.append(name)
        draft.shelves.append(name)
        return nil
    }

    /// Shelves listed in the form: the library's regular shelves plus new names, sorted.
    public var shelfChoices: [String] {
        var all = regularShelves
        for name in typedShelves where !all.hasExactly(name) { all.append(name) }
        return all.sorted { $0.localizedStandardCompare($1) == .orderedAscending }
    }

    // MARK: - Conflicts

    /// The other device's value for a field the user also changed.
    public func theirValue(_ field: Field) -> String? { conflicts[field] }

    /// Keep the user's value for a conflicting field (it will replace the other device's).
    public func keepMine(_ field: Field) {
        guard let theirs else { return }
        adopt(field, from: theirs, intoDraft: false)
        conflicts[field] = nil
    }

    /// Take the other device's value for a conflicting field.
    public func useTheirs(_ field: Field) {
        guard let theirs else { return }
        adopt(field, from: theirs, intoDraft: true)
        conflicts[field] = nil
    }

    // MARK: - Saving

    /// The request for the current draft: the changed fields with the values the user saw, and
    /// tag and shelf additions and removals.
    public var request: BookEditRequest {
        var edit = BookEdit()
        var expected = BookEdit()
        let base = baseline
        for field in changedFields {
            switch field {
            case .title:
                edit.title = draft.title.trimmed
                expected.title = base.title
            case .subtitle:
                edit.subtitle = change(draft.subtitle.trimmed.nilIfEmpty)
                expected.subtitle = change(base.subtitle)
            case .authors:
                edit.authors = contributorList(draft.contributors).map {
                    Contributor(name: $0.name, role: $0.role)
                }
                expected.authors = base.contributors
            case .format:
                edit.format = draft.format.rawValue
                expected.format = base.format.rawValue
            case .pageCount:
                edit.pageCount = change(try? pageCountValue.get())
                expected.pageCount = change(base.pageCount)
            case .duration:
                edit.durationMinutes = change(try? durationValue.get())
                expected.durationMinutes = change(base.durationMinutes)
            case .pubDate:
                edit.pubDate = change(draft.pubDate.trimmed.nilIfEmpty)
                expected.pubDate = change(base.pubDate)
            case .language:
                edit.language = change(draft.language.trimmed.nilIfEmpty)
                expected.language = change(base.language)
            case .description:
                edit.description = change(draft.description.trimmed.nilIfEmpty)
                expected.description = change(base.description)
            }
        }
        let added = draft.shelves.filter { !base.shelves.hasExactly($0) }
        return BookEditRequest(
            edit: edit, expected: expected,
            addTags: draft.tags.filter { tag in !base.tags.contains { $0.asciiEquals(tag) } },
            removeTags: base.tags.filter { tag in !draft.tags.contains { $0.asciiEquals(tag) } },
            joinShelves: added.filter { !typedShelves.hasExactly($0) },
            newShelves: added.filter { typedShelves.hasExactly($0) },
            removeShelves: base.shelves.filter { !draft.shelves.hasExactly($0) })
    }

    /// Save the draft. Returns true when saved (or there was nothing to save). On a conflict the
    /// draft is kept and rebased on the latest details (see `conflicts`); on another problem the
    /// draft is kept and `message` says why; a deleted book sets `isGone`.
    @discardableResult
    public func save() async -> Bool {
        guard !isBusy, problem == nil else { return false }
        let request = self.request
        guard !request.isEmpty else { return true }
        isBusy = true
        defer { isBusy = false }
        message = nil
        let ffi = self.ffi
        let id = bookID
        do {
            _ = try await background { try ffi.editBook(id: id, request) }
            return true
        } catch TokuError.conflict(let text) {
            await rebase(reason: text)
        } catch TokuError.notFound {
            isGone = true
            message = "This book was deleted, so your changes couldn't be saved."
        } catch {
            message = error.localizedDescription
        }
        return false
    }

    /// Delete the book. A book already gone counts as deleted.
    public func delete() async throws {
        guard !isBusy else { return }
        isBusy = true
        defer { isBusy = false }
        let ffi = self.ffi
        let id = bookID
        do {
            try await background { try ffi.deleteBook(id: id) }
        } catch TokuError.notFound {}
        isGone = true
    }

    /// After a conflict: reload the book; untouched fields take the new values, fields both
    /// sides changed wait for a choice, and tag and shelf changes are replayed on the new sets.
    private func rebase(reason: String) async {
        let ffi = self.ffi
        let id = bookID
        let detail: BookDetail
        do {
            detail = try await background { try ffi.getBookDetail(id: id) }
        } catch TokuError.notFound {
            isGone = true
            message = "This book was deleted, so your changes couldn't be saved."
            return
        } catch {
            message = "\(reason) The latest details couldn't be loaded "
                + "(\(error.localizedDescription)). Your changes are kept; save again to retry."
            return
        }
        await loadChoices()
        let latest = Baseline(detail, regularShelves: regularShelves)
        // Values compare as the core does: byte for byte (not Swift's canonical equivalence).
        let old = baseline
        let changed = Set(changedFields)
        var newConflicts: [Field: String] = [:]
        for field in Field.allCases {
            if !changed.contains(field) {
                adopt(field, from: latest, intoDraft: true)
            } else if !same(field, latest, old) {
                newConflicts[field] = display(field, in: latest)
            }
        }
        // Tags and shelves: the user's additions and removals, on the latest sets.
        let addedTags = draft.tags.filter { tag in !old.tags.contains { $0.asciiEquals(tag) } }
        let removedTags = old.tags.filter { tag in !draft.tags.contains { $0.asciiEquals(tag) } }
        let addedShelves = draft.shelves.filter { !old.shelves.hasExactly($0) }
        let removedShelves = old.shelves.filter { !draft.shelves.hasExactly($0) }
        var tags = latest.tags.filter { tag in !removedTags.contains { $0.asciiEquals(tag) } }
        for tag in addedTags where !tags.contains(where: { $0.asciiEquals(tag) }) {
            tags.append(tag)
        }
        let available = regularShelves + typedShelves
        let missing = addedShelves.filter { !available.hasExactly($0) }
        var shelves = latest.shelves.filter { !removedShelves.hasExactly($0) }
        for shelf in addedShelves where available.hasExactly(shelf) && !shelves.hasExactly(shelf) {
            shelves.append(shelf)
        }
        baseline.tags = latest.tags
        baseline.shelves = latest.shelves
        draft.tags = tags
        draft.shelves = shelves
        theirs = latest
        conflicts = newConflicts
        var notes = [reason]
        if !missing.isEmpty {
            let names = missing.map { "\"\($0)\"" }.joined(separator: ", ")
            notes.append("\(names) no longer exists; choose a shelf again.")
        }
        notes.append(
            newConflicts.isEmpty
                ? "Your changes are kept. Check them and save again."
                : "Your changes are kept; choose which version to keep where both changed.")
        message = notes.joined(separator: " ")
    }

    /// Take `source`'s value for `field` as what the user saw; with `intoDraft`, also show it.
    private func adopt(_ field: Field, from source: Baseline, intoDraft: Bool) {
        let fresh = source.draft
        switch field {
        case .title:
            baseline.title = source.title
            if intoDraft { draft.title = fresh.title }
        case .subtitle:
            baseline.subtitle = source.subtitle
            if intoDraft { draft.subtitle = fresh.subtitle }
        case .authors:
            baseline.contributors = source.contributors
            if intoDraft { draft.contributors = fresh.contributors }
        case .format:
            baseline.format = source.format
            if intoDraft { draft.format = fresh.format }
        case .pageCount:
            baseline.pageCount = source.pageCount
            if intoDraft { draft.pages = fresh.pages }
        case .duration:
            baseline.durationMinutes = source.durationMinutes
            if intoDraft {
                draft.hours = fresh.hours
                draft.minutes = fresh.minutes
            }
        case .pubDate:
            baseline.pubDate = source.pubDate
            if intoDraft { draft.pubDate = fresh.pubDate }
        case .language:
            baseline.language = source.language
            if intoDraft { draft.language = fresh.language }
        case .description:
            baseline.description = source.description
            if intoDraft { draft.description = fresh.description }
        }
    }

    /// Whether `field` holds the same stored value in both, as the core compares it: present or
    /// not, then byte for byte (contributors row by row).
    private func same(_ field: Field, _ a: Baseline, _ b: Baseline) -> Bool {
        func text(_ x: String?, _ y: String?) -> Bool {
            switch (x, y) {
            case (nil, nil): return true
            case let (x?, y?): return x.sameBytes(y)
            default: return false
            }
        }
        switch field {
        case .title: return a.title.sameBytes(b.title)
        case .subtitle: return text(a.subtitle, b.subtitle)
        case .authors:
            return a.contributors.count == b.contributors.count
                && zip(a.contributors, b.contributors).allSatisfy {
                    $0.name.sameBytes($1.name) && $0.role.sameBytes($1.role)
                }
        case .format: return a.format == b.format
        case .pageCount: return a.pageCount == b.pageCount
        case .duration: return a.durationMinutes == b.durationMinutes
        case .pubDate: return text(a.pubDate, b.pubDate)
        case .language: return text(a.language, b.language)
        case .description: return text(a.description, b.description)
        }
    }

    /// How the other device's value reads in the form.
    private func display(_ field: Field, in b: Baseline) -> String {
        switch field {
        case .title: return b.title
        case .subtitle: return b.subtitle ?? "none"
        case .authors:
            return b.contributors.isEmpty
                ? "none"
                : b.contributors.map { $0.role == "author" ? $0.name : "\($0.name) (\($0.role))" }
                    .joined(separator: ", ")
        case .format: return b.format.displayName
        case .pageCount: return b.pageCount.map { "\($0) pages" } ?? "none"
        case .duration:
            return b.durationMinutes.map { "\($0 / 60) h \($0 % 60) min" } ?? "none"
        case .pubDate: return b.pubDate ?? "none"
        case .language: return b.language ?? "none"
        case .description: return b.description ?? "none"
        }
    }

    // MARK: - Values

    private struct InvalidNumber: Error {
        let message: String
    }

    private var pageCountValue: Result<Int?, InvalidNumber> {
        let text = draft.pages.trimmed
        if text.isEmpty { return .success(nil) }
        guard let pages = Int32(text), pages > 0 else {
            return .failure(InvalidNumber(message: "Pages must be a whole number above 0."))
        }
        return .success(Int(pages))
    }

    /// Hours and minutes as one length in minutes; empty fields clear it.
    private var durationValue: Result<Int?, InvalidNumber> {
        let hours = draft.hours.trimmed
        let minutes = draft.minutes.trimmed
        if hours.isEmpty && minutes.isEmpty { return .success(nil) }
        let invalid = InvalidNumber(message: "The length must be whole hours and minutes, above 0.")
        guard let h = hours.isEmpty ? 0 : Int32(hours), let m = minutes.isEmpty ? 0 : Int32(minutes),
            h >= 0, m >= 0
        else { return .failure(invalid) }
        let total = Int64(h) * 60 + Int64(m)
        guard total > 0, total <= Int64(Int32.max) else { return .failure(invalid) }
        return .success(Int(total))
    }

    private struct Pair: Equatable {
        let name: String
        let role: String

        /// Byte for byte, as the core tells contributors apart.
        static func == (a: Pair, b: Pair) -> Bool {
            a.name.sameBytes(b.name) && a.role.sameBytes(b.role)
        }
        init(name: String, role: String) {
            self.name = name
            self.role = role
        }
        init(_ c: Contributor) { self.init(name: c.name, role: c.role) }
    }

    /// The draft's contributors as they'd be saved: trimmed, blanks dropped, each once.
    private func contributorList(_ rows: [ContributorRow]) -> [Pair] {
        var out: [Pair] = []
        for row in rows {
            let pair = Pair(name: row.name.trimmed, role: row.role.lowercased())
            if !pair.name.isEmpty, !out.contains(pair) { out.append(pair) }
        }
        return out
    }

    private func change<T>(_ value: T?) -> BookEdit.Change<T>? {
        value.map { .set($0) } ?? .clear
    }

    /// The same shelf names, byte for byte, in any order.
    private func sameMembers(_ a: [String], _ b: [String]) -> Bool {
        a.count == b.count && a.allSatisfy { b.hasExactly($0) }
    }

    private func sameNames(_ a: [String], _ b: [String]) -> Bool {
        a.count == b.count && a.allSatisfy { x in b.contains { $0.asciiEquals(x) } }
    }

    /// Run a TokuFFI call off the main actor.
    private func background<T: Sendable>(
        _ body: @escaping @Sendable () throws -> T
    ) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            queue.async { continuation.resume(with: Result { try body() }) }
        }
    }
}

extension String {
    /// Equal byte for byte, as stored names compare in the library (Swift's `==` also treats
    /// composed and decomposed accents as equal).
    func sameBytes(_ other: String) -> Bool { utf8.elementsEqual(other.utf8) }

    /// The name's bytes, for identity in lists.
    public var byteKey: [UInt8] { Array(utf8) }

    fileprivate var trimmed: String { trimmingCharacters(in: .whitespacesAndNewlines) }
    fileprivate var nilIfEmpty: String? { isEmpty ? nil : self }
    /// Equal ignoring ASCII letter case, as tag and shelf names match.
    fileprivate func asciiEquals(_ other: String) -> Bool {
        utf8.count == other.utf8.count
            && zip(utf8, other.utf8).allSatisfy { a, b in
                (a >= 65 && a <= 90 ? a + 32 : a) == (b >= 65 && b <= 90 ? b + 32 : b)
            }
    }
}

extension Array where Element == String {
    /// Whether the array holds `name` byte for byte.
    func hasExactly(_ name: String) -> Bool { contains { $0.sameBytes(name) } }
}
