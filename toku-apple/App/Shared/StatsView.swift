import Charts
import SwiftUI
import TokuKit
import TokuKitUI

/// Reading statistics for this year and all time (R-10), on iPhone and Mac. Every number comes
/// from the core stats engine, the same as `toku stats` for the same library.
struct StatsView: View {
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @ObservedObject var viewModel: StatsViewModel

    private var year: Int? {
        if case .year(let y) = viewModel.scope { return y }
        return nil
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Picker("Period", selection: $viewModel.scope) {
                    Text("This Year").tag(StatsViewModel.Scope.year(StatsViewModel.currentYear))
                    Text("All Time").tag(StatsViewModel.Scope.allTime)
                }
                .pickerStyle(.segmented)
                .accessibilityIdentifier("stats.scope")

                if let stats = viewModel.stats {
                    if let year {
                        yearSection(stats, year: year)
                    } else {
                        allTimeSection(stats)
                    }
                    librarySection(stats)
                } else if let error = viewModel.errorMessage {
                    ContentUnavailableView(
                        "Couldn't Compute Statistics", systemImage: "chart.bar.xaxis",
                        description: Text(error))
                } else {
                    ProgressView("Computing statistics…")
                        .frame(maxWidth: .infinity)
                        .padding(.top, 40)
                }
            }
            .padding()
            .frame(maxWidth: 900)
            .frame(maxWidth: .infinity)
        }
        .navigationTitle("Statistics")
        .onAppear { viewModel.screenAppeared() }
        .onDisappear { viewModel.screenDisappeared() }
    }

    // MARK: - This year

    @ViewBuilder
    private func yearSection(_ stats: ReadingStats, year: Int) -> some View {
        cards {
            card("Finished in \(String(year))", stats.periodFinishes, icon: "checkmark.circle.fill",
                 id: "stats.periodFinishes")
            card("Pages Finished", stats.periodFinishedPages, icon: "doc.text", id: "stats.periodPages")
        }
        VStack(alignment: .leading, spacing: 8) {
            Text("Books per Month")
                .font(.headline)
            let months = stats.months(of: year)
            Chart(months, id: \.month) { m in
                BarMark(
                    x: .value("Month", monthName(m.month)),
                    y: .value("Books", m.count)
                )
                .foregroundStyle(.tint)
                .annotation(position: .top) {
                    if m.count > 0 {
                        Text("\(m.count)").font(.caption2).foregroundStyle(Color.readableSecondary)
                    }
                }
            }
            .chartYAxis { AxisMarks(values: .automatic(desiredCount: 4)) }
            .frame(height: 180)
            .accessibilityElement(children: .ignore)
            .accessibilityAddTraits(.isImage)
            // The per-month counts are in the label (macOS doesn't expose a custom value).
            .accessibilityLabel(
                "Books finished per month in \(String(year)): "
                    + months.map { "\(monthName($0.month)) \($0.count)" }.joined(separator: ", "))
            .accessibilityIdentifier("stats.monthly")
        }
        Text(
            "Counts finishes with a date (UTC); a reread counts each time. Books marked read without a finish date, such as imported history, count in All Time."
        )
        .font(.footnote)
        .foregroundStyle(Color.readableSecondary)
    }

    // MARK: - All time

    @ViewBuilder
    private func allTimeSection(_ stats: ReadingStats) -> some View {
        cards {
            card("Marked Read", stats.booksRead, icon: "checkmark.circle.fill", id: "stats.booksRead")
            card("Pages (Marked Read)", stats.totalPagesRead, icon: "doc.text", id: "stats.pagesRead")
            card("Finishes with Dates", stats.periodFinishes, icon: "calendar", id: "stats.periodFinishes")
        }
        Text(
            "Marked Read counts books whose status is Read, including imported history without dates. Finishes with Dates counts each dated finish (a reread counts each time)."
        )
        .font(.footnote)
        .foregroundStyle(Color.readableSecondary)
    }

    // MARK: - Library

    @ViewBuilder
    private func librarySection(_ stats: ReadingStats) -> some View {
        Text("Library")
            .font(.headline)
        cards {
            card("Books", stats.totalBooks, icon: "books.vertical", id: "stats.totalBooks")
            card("Reading", stats.booksReading, icon: "book.fill", id: "stats.reading")
            card("Want to Read", stats.booksWantToRead, icon: "bookmark", id: "stats.wantToRead")
            if let avg = stats.averageRatingStars {
                StatCard(
                    title: "Average Rating", value: String(format: "%.1f★", avg), icon: "star.fill",
                    spokenValue: StarRatingView.spokenRating((avg * 10).rounded() / 10))
                .accessibilityElement(children: .contain)
                .accessibilityLabel("Average Rating")
            }
        }
    }

    // MARK: - Helpers

    /// Two or more cards a row; one a row at accessibility text sizes, where a half-width card
    /// would break its number across lines ("1,79" / "2") and its title mid-word.
    private func cards<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        let column = dynamicTypeSize.isAccessibilitySize
            ? GridItem(.flexible(), spacing: 12)
            : GridItem(.adaptive(minimum: 150), spacing: 12)
        return LazyVGrid(columns: [column], spacing: 12) {
            content()
        }
    }

    private func card(_ title: String, _ value: Int, icon: String, id: String) -> some View {
        StatCard(title: title, value: value.formatted(), icon: icon)
            .accessibilityElement(children: .contain)
            .accessibilityLabel(title)
            .accessibilityIdentifier(id)
    }

    private func monthName(_ month: Int) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.locale = .autoupdatingCurrent
        return calendar.shortMonthSymbols[month - 1]
    }
}
