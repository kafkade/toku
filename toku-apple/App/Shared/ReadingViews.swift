import SwiftUI
import TokuKit
import TokuKitUI

// Reading tracking controls (R-08), shared by iPhone and Mac.

/// A 0–5 star rating in half steps, stored 0–10. Nil means no rating.
struct HalfStarRatingPicker: View {
    @Binding var rating: Int?

    var body: some View {
        HStack(spacing: 12) {
            HStack(spacing: 2) {
                ForEach(1...5, id: \.self) { star in
                    Button { tap(star) } label: {
                        Image(systemName: symbol(for: star))
                            .font(.title2)
                            .foregroundStyle(Color.accentColor)
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(star == 1 ? "1 star" : "\(star) stars")
                    .accessibilityHint("Tap again for a half star")
                    .accessibilityIdentifier("rating.star.\(star)")
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Rating")
            .accessibilityValue(
                rating.map { String(format: "%.1f stars", Double($0) / 2) } ?? "None")
            .accessibilityIdentifier("finish.rating")
            if rating != nil {
                Button("No Rating") { rating = nil }
                    .buttonStyle(.borderless)
            }
        }
    }

    private func symbol(for star: Int) -> String {
        let value = rating ?? 0
        if value >= star * 2 { return "star.fill" }
        if value == star * 2 - 1 { return "star.leadinghalf.filled" }
        return "star"
    }

    /// Tap a star: full star, then half star, then full again.
    private func tap(_ star: Int) {
        rating = rating == star * 2 ? star * 2 - 1 : star * 2
    }
}

/// Log progress on the current reading: pages, percent, or minutes.
struct ProgressLogForm: View {
    let detail: BookDetail
    let onLog: (ProgressType, Int) async throws -> Void
    var compact = false
    /// Bumped by a sheet's toolbar Log button (always visible above the keyboard).
    var submitTrigger = 0

    @State private var type: ProgressType = .page
    /// Empty in the iPhone sheet (the last value shows as a hint, so typing replaces it); the
    /// Mac's inline form starts at the last value.
    @State private var value: Int?
    @State private var error: String?
    @State private var isSaving = false
    @FocusState private var valueFocused: Bool
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    static let types: [ProgressType] = [.page, .percent, .duration]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Picker("Progress in", selection: $type) {
                Text("Pages").tag(ProgressType.page)
                Text("Percent").tag(ProgressType.percent)
                Text("Minutes").tag(ProgressType.duration)
            }
            .pickerStyle(.segmented)
            // The segments say what they are; a visible label only crowds a narrow pane.
            .labelsHidden()
            .accessibilityIdentifier("progress.type")

            let large = dynamicTypeSize.isAccessibilitySize
            let fieldLayout = large
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8))
                : AnyLayout(HStackLayout())
            fieldLayout {
                Text(label)
                TextField(
                    label, value: $value, format: .number,
                    prompt: Text(detail.latest(type).map { String($0.value) } ?? "0"))
                    .textFieldStyle(.roundedBorder)
                    .monospacedDigit()
                    .frame(minWidth: 80, maxWidth: large ? .infinity : 140)
                    #if os(iOS)
                    .keyboardType(.numberPad)
                    #endif
                    .focused($valueFocused)
                    .onSubmit { Task { await save() } }
                    .accessibilityIdentifier("progress.value")
                Stepper(
                    label,
                    value: Binding(
                        get: { value ?? detail.latest(type)?.value ?? 0 }, set: { value = $0 }),
                    in: 0...max(0, upperBound)
                )
                .labelsHidden()
                if let total = total {
                    Text("of \(total)")
                        .foregroundStyle(Color.readableSecondary)
                        .monospacedDigit()
                }
            }
            if let last = detail.latest(type) {
                Text("Last logged: \(lastText(last))")
                    .font(.footnote)
                    .foregroundStyle(Color.readableSecondary)
            }
            if let error {
                Text(error)
                    .font(.footnote)
                    .foregroundStyle(Theme.error)
                    .accessibilityIdentifier("progress.error")
            }
            Button {
                Task { await save() }
            } label: {
                Label("Log Progress", systemImage: "bookmark.fill")
                    .frame(maxWidth: compact ? nil : .infinity)
            }
            .buttonStyle(.borderedProminent)
            .disabled(isSaving)
            .accessibilityIdentifier("progress.log")
        }
        #if os(iOS)
        .toolbar {
            // The number pad has no Return key: Done puts it away so Log Progress shows.
            ToolbarItemGroup(placement: .keyboard) {
                Spacer()
                Button("Done") { valueFocused = false }
                    .accessibilityIdentifier("progress.keyboardDone")
            }
        }
        #endif
        .onAppear {
            chooseDefaultType()
            // Quick logging: the number is ready to type (iPhone sheet); the Mac form is inline.
            #if os(iOS)
            if !compact { valueFocused = true }
            #endif
        }
        .onChange(of: type) { _, _ in prefill() }
        .onChange(of: submitTrigger) { _, _ in Task { await save() } }
    }

    private var label: String {
        switch type {
        case .page: return "Page"
        case .percent: return "Percent"
        case .duration: return "Minutes"
        case .chapter: return "Chapter"
        }
    }

    private var total: Int? {
        switch type {
        case .page: return detail.book.pageCount.flatMap { $0 > 0 ? $0 : nil }
        case .percent: return 100
        case .duration: return detail.durationMinutes
        case .chapter: return nil
        }
    }

    private var upperBound: Int { total ?? 100_000 }

    private func lastText(_ entry: ProgressEntry) -> String {
        let day = ReadingDates.dayText(entry.loggedAt) ?? ""
        switch entry.progressType {
        case .page: return "page \(entry.value), \(day)"
        case .percent: return "\(entry.value)%, \(day)"
        case .duration: return "\(entry.value) min, \(day)"
        case .chapter: return "chapter \(entry.value), \(day)"
        }
    }

    private func chooseDefaultType() {
        if let last = detail.currentProgress.first, Self.types.contains(last.progressType) {
            type = last.progressType
        } else if detail.book.format == .audiobook {
            type = .duration
        } else if (detail.book.pageCount ?? 0) > 0 {
            type = .page
        } else {
            type = .percent
        }
        prefill()
    }

    private func prefill() {
        value = compact ? detail.latest(type)?.value ?? 0 : nil
        error = nil
    }

    private func save() async {
        guard !isSaving else { return }
        guard let value else {
            error = "Enter the \(label.lowercased()) you've reached."
            return
        }
        isSaving = true
        defer { isSaving = false }
        do {
            try await onLog(type, value)
            error = nil
        } catch {
            self.error = error.localizedDescription  // Keep the value so it can be corrected.
        }
    }
}

/// Finish the current reading: finish day (UTC), half-star rating, and note.
struct FinishReadingSheet: View {
    let detail: BookDetail
    let onFinish: (Date?, Int?, String?) async throws -> Void
    @Environment(\.dismiss) private var dismiss

    @State private var day = Date()
    @State private var rating: Int?
    @State private var note = ""
    @State private var error: String?
    @State private var isSaving = false

    /// The UTC day the reading started (the earliest finish day), never after today.
    private var startDay: Date {
        let start = detail.openSession.flatMap { $0.startedAt.flatMap(ReadingDates.parse) }
            .map(ReadingDates.startOfDay) ?? .distantPast
        return min(start, ReadingDates.startOfDay(Date()))
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    // The title is here (between Cancel and Finish a bar title would truncate).
                    Text("Finish \u{201C}\(detail.book.title)\u{201D}")
                        .font(.headline)
                        .accessibilityAddTraits(.isHeader)
                    DatePicker(
                        "Finished",
                        selection: $day,
                        in: startDay...Date(),
                        displayedComponents: .date
                    )
                    .environment(\.timeZone, ReadingDates.calendar.timeZone)
                    .environment(\.calendar, ReadingDates.calendar)
                    .accessibilityIdentifier("finish.date")
                } footer: {
                    Text("Dates are in UTC, like your statistics.")
                        .foregroundStyle(Color.readableSecondary)
                }
                Section {
                    HalfStarRatingPicker(rating: $rating)
                } header: {
                    Text("Rating").font(.subheadline).foregroundStyle(Color.readableSecondary)
                }
                Section {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Note")
                            .font(.subheadline)
                            .foregroundStyle(Color.readableSecondary)
                            .accessibilityHidden(true)  // The editor carries the label.
                        TextEditor(text: $note)
                            .frame(minHeight: 80)
                            .accessibilityLabel("Note")
                            .accessibilityIdentifier("finish.note")
                    }
                }
                if let error {
                    Section {
                        Text(error)
                            .foregroundStyle(Theme.error)
                            .accessibilityIdentifier("finish.error")
                    }
                }
            }
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #else
            .formStyle(.grouped)
            .frame(minWidth: 420, minHeight: 420)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Finish") { Task { await save() } }
                        .disabled(isSaving)
                        .accessibilityIdentifier("finish.save")
                }
            }
        }
    }

    private func save() async {
        isSaving = true
        defer { isSaving = false }
        do {
            try await onFinish(day, rating, note)
            dismiss()
        } catch {
            self.error = error.localizedDescription  // The draft stays for another try.
        }
    }
}

/// Abandon a book, optionally saying why. The reading stays open, so it can resume.
struct AbandonSheet: View {
    let title: String
    let onAbandon: (String?) async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var note = ""
    @State private var error: String?
    @State private var isSaving = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    // The title is here (between Cancel and Abandon a bar title would truncate).
                    Text("Abandon \u{201C}\(title)\u{201D}")
                        .font(.headline)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("abandon.title")
                    // A visible question, not a placeholder (placeholder grey is too faint).
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Why are you stopping? (optional)")
                            .foregroundStyle(Color.readableSecondary)
                            .accessibilityHidden(true)  // The field carries it.
                        TextField("Why are you stopping?", text: $note, prompt: Text(""), axis: .vertical)
                            .labelsHidden()
                            .lineLimit(3...8)
                            .accessibilityLabel("Why are you stopping? (optional)")
                            .accessibilityIdentifier("abandon.note")
                    }
                } footer: {
                    Text("Your progress is kept. You can resume this book any time.")
                        .font(.callout)
                        .foregroundStyle(Color.readableSecondary)
                }
                if let error {
                    Section {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .accessibilityIdentifier("abandon.error")
                    }
                }
            }
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #else
            .formStyle(.grouped)
            .frame(minWidth: 420, minHeight: 260)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .destructiveAction) {
                    Button("Abandon", role: .destructive) { Task { await save() } }
                        .disabled(isSaving)
                        .accessibilityIdentifier("abandon.confirm")
                }
            }
        }
    }

    private func save() async {
        isSaving = true
        defer { isSaving = false }
        do {
            let trimmed = note.trimmingCharacters(in: .whitespacesAndNewlines)
            try await onAbandon(trimmed.isEmpty ? nil : trimmed)
            dismiss()
        } catch {
            self.error = error.localizedDescription
        }
    }
}

/// The quick progress sheet (iPhone library and detail): loads the book, then the form.
struct ProgressSheet: View {
    @StateObject private var viewModel: BookDetailViewModel
    let bookID: String
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var appState: AppState
    @State private var submit = 0

    init(bookID: String, ffi: TokuFFI) {
        self.bookID = bookID
        _viewModel = StateObject(wrappedValue: BookDetailViewModel(ffi: ffi))
    }

    var body: some View {
        NavigationStack {
            Group {
                if let detail = viewModel.current {
                    ScrollView {
                        ProgressLogForm(
                            detail: detail,
                            onLog: { [bookID] type, value in
                                try await viewModel.logProgress(
                                    bookID: bookID, type: type, value: value)
                                dismiss()
                            },
                            submitTrigger: submit)
                        .padding()
                    }
                } else if let error = viewModel.errorMessage {
                    Text(error).foregroundStyle(Color.readableSecondary)
                } else {
                    ProgressView()
                }
            }
            .navigationTitle(viewModel.book?.title ?? "Update Progress")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Log") { submit += 1 }
                        .disabled(viewModel.current == nil || viewModel.isSaving)
                        .accessibilityIdentifier("progress.sheetLog")
                }
            }
        }
        .onAppear {
            viewModel.onChanged = { [bookID] in appState.refreshAfterReadingChange(bookID: bookID) }
            viewModel.loadBook(id: bookID)
        }
    }
}
