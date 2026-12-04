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
                            .foregroundStyle(.yellow)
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

    @State private var type: ProgressType = .page
    @State private var value = 0
    @State private var error: String?
    @State private var isSaving = false

    static let types: [ProgressType] = [.page, .percent, .duration]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Picker("Progress in", selection: $type) {
                Text("Pages").tag(ProgressType.page)
                Text("Percent").tag(ProgressType.percent)
                Text("Minutes").tag(ProgressType.duration)
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("progress.type")

            HStack {
                Text(label)
                TextField(label, value: $value, format: .number)
                    .textFieldStyle(.roundedBorder)
                    .monospacedDigit()
                    .frame(maxWidth: 100)
                    #if os(iOS)
                    .keyboardType(.numberPad)
                    #endif
                    .accessibilityIdentifier("progress.value")
                Stepper("", value: $value, in: 0...max(0, upperBound)).labelsHidden()
                if let total = total {
                    Text("of \(total)")
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                }
            }
            if let last = detail.latest(type) {
                Text("Last logged: \(lastText(last))")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            if let error {
                Text(error)
                    .font(.footnote)
                    .foregroundStyle(.red)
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
        .onAppear { chooseDefaultType() }
        .onChange(of: type) { _, _ in prefill() }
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
        value = detail.latest(type)?.value ?? 0
        error = nil
    }

    private func save() async {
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
        let start = detail.openSession.flatMap { ReadingDates.parse($0.startedAt) }
            .map(ReadingDates.startOfDay) ?? .distantPast
        return min(start, ReadingDates.startOfDay(Date()))
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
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
                }
                Section("Rating") {
                    HalfStarRatingPicker(rating: $rating)
                }
                Section("Note") {
                    TextEditor(text: $note)
                        .frame(minHeight: 80)
                        .accessibilityIdentifier("finish.note")
                }
                if let error {
                    Section {
                        Text(error)
                            .foregroundStyle(.red)
                            .accessibilityIdentifier("finish.error")
                    }
                }
            }
            .navigationTitle("Finish \(detail.book.title)")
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

/// The quick progress sheet (iPhone library and detail): loads the book, then the form.
struct ProgressSheet: View {
    @StateObject private var viewModel: BookDetailViewModel
    let bookID: String
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var appState: AppState

    init(bookID: String, ffi: TokuFFI) {
        self.bookID = bookID
        _viewModel = StateObject(wrappedValue: BookDetailViewModel(ffi: ffi))
    }

    var body: some View {
        NavigationStack {
            Group {
                if let detail = viewModel.current {
                    ScrollView {
                        ProgressLogForm(detail: detail) { [bookID] type, value in
                            try await viewModel.logProgress(bookID: bookID, type: type, value: value)
                            dismiss()
                        }
                        .padding()
                    }
                } else if let error = viewModel.errorMessage {
                    Text(error).foregroundStyle(.secondary)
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
            }
        }
        .onAppear {
            viewModel.onChanged = { appState.refreshAfterReadingChange() }
            viewModel.loadBook(id: bookID)
        }
    }
}
