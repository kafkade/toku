import SwiftUI
import TokuKit
import TokuKitUI

/// The Reading screen (iPhone's first tab, the Mac's Now Reading): the books being read, each
/// card filled with a tan wash as far as the reading has come, a one-tap Log button, and the
/// newest Want to Read books below.
struct ReadingNowView: View {
    @ObservedObject var viewModel: ReadingNowViewModel
    let ffi: TokuFFI?
    /// Show a book: push it on iPhone, select it on the Mac.
    var openBook: (String) -> Void
    /// Show every book with a status in the library (Want to Read, or Reading past the 50 here).
    var showInLibrary: (ReadingStatus) -> Void

    @EnvironmentObject private var appState: AppState
    @State private var logging: NowReadingItem?
    @State private var abandoning: NowReadingItem?

    var body: some View {
        ScrollView {
            #if os(iOS)
            header
            #endif
            VStack(alignment: .leading, spacing: 12) {
                #if os(macOS)
                Text(subtitle)
                    .font(.headline.weight(.regular))
                    .monospacedDigit()
                    .foregroundStyle(Theme.inkSecondary)
                    .accessibilityIdentifier("reading.subtitle")
                #endif
                if let error = viewModel.errorMessage {
                    // A refresh that failed keeps the cards shown before; a first load shows why.
                    Label(
                        viewModel.now.reading.isEmpty
                            ? "Couldn't load the books you're reading: \(error)"
                            : "Couldn't refresh; this may be out of date. \(error)",
                        systemImage: "exclamationmark.triangle")
                    .font(.callout)
                    .foregroundStyle(Theme.inkSecondary)
                    Button("Try Again") { viewModel.load() }
                        .accessibilityIdentifier("reading.retry")
                }
                if viewModel.hasLoaded && viewModel.errorMessage == nil
                    && viewModel.now.reading.isEmpty
                {
                    ContentUnavailableView {
                        Label("Nothing in Progress", systemImage: "book")
                    } description: {
                        Text("Books you start reading show up here, ready to log.")
                    }
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier("reading.empty")
                }
                ForEach(viewModel.now.reading) { item in
                    ReadingCard(
                        item: item,
                        open: { openBook(item.id) },
                        log: { logging = item },
                        abandon: { abandoning = item })
                }
                if viewModel.now.readingTotal > viewModel.now.reading.count {
                    Button("See All \(viewModel.now.readingTotal.formatted()) Books You're Reading") {
                        showInLibrary(.reading)
                    }
                    .buttonStyle(.borderless)
                    .foregroundStyle(Theme.accent)
                    .accessibilityIdentifier("reading.all")
                }
                if !viewModel.now.wantToRead.isEmpty {
                    wantToRead
                }
            }
            .padding()
            .frame(maxWidth: 760, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .background(Theme.paper)
        .navigationTitle("Reading")
        #if os(iOS)
        // The header band below is the title; the bar comes back on pushed books.
        .toolbarVisibility(.hidden, for: .navigationBar)
        #endif
        .refreshable { viewModel.load() }
        .onAppear { viewModel.load() }
        .sheet(item: $logging) { item in
            if let ffi {
                ProgressSheet(bookID: item.id, ffi: ffi)
                    .presentationDetents([.medium, .large])
            }
        }
        .sheet(item: $abandoning) { item in
            AbandonSheet(title: item.book.title) { note in
                try await viewModel.abandon(id: item.id, note: note)
                appState.refreshAfterReadingChange(bookID: item.id)
            }
        }
    }

    #if os(iOS)
    /// The havana header band: the screen's title in gilt and this year's count in paper.
    private var header: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("Reading")
                .font(.largeTitle.bold())
                .foregroundStyle(Theme.gilt)
                .accessibilityAddTraits(.isHeader)
            Text(subtitle)
                .font(.headline.weight(.regular))
                .monospacedDigit()
                .accessibilityIdentifier("reading.subtitle")
        }
        .foregroundStyle(Theme.onShell)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal)
        .padding(.top, 12)
        .padding(.bottom, 20)
        .background(alignment: .bottom) {
            // Reaches up under the status bar and stretches on overscroll.
            Theme.shell.frame(height: 2000).offset(y: 0)
        }
    }
    #endif

    private var subtitle: String {
        let reading = viewModel.now.readingTotal
        let finished = viewModel.now.finishedInYear
        let books = reading == 1 ? "1 book" : "\(reading) books"
        return "\(books) · \(finished) finished in \(String(StatsViewModel.currentYear))"
    }

    private var wantToRead: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline) {
                Text("Want to Read")
                    .font(.title3.weight(.semibold))
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                Button("See All \(viewModel.now.wantToReadTotal.formatted())") {
                    showInLibrary(.wantToRead)
                }
                    .buttonStyle(.borderless)
                    .foregroundStyle(Theme.accent)
                    .accessibilityIdentifier("reading.wantToRead.all")
            }
            .padding(.top, 20)
            .padding(.bottom, 4)
            ForEach(viewModel.now.wantToRead) { book in
                Button { openBook(book.id) } label: {
                    BookRow(book: book, showsStatus: false)
                        .padding(.vertical, 8)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                Divider().overlay(Theme.rule)
            }
        }
    }
}

/// A book being read: cover, title, author, and progress on a card whose ground fills with a
/// tan wash as far as the reading has come; Log is one tap away.
struct ReadingCard: View {
    let item: NowReadingItem
    let open: () -> Void
    let log: () -> Void
    let abandon: () -> Void

    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    var body: some View {
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
            : AnyLayout(HStackLayout(spacing: 12))
        layout {
            Button(action: open) {
                HStack(spacing: 12) {
                    CoverView(
                        bookID: item.book.id, title: item.book.title,
                        author: item.book.authors.first, cornerRadius: 4, height: 72)
                    .frame(width: 48, height: 72)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(item.book.title)
                            .font(.headline)
                            .lineLimit(dynamicTypeSize.isAccessibilitySize ? nil : 2)
                        Text(item.book.authorDisplay)
                            .font(.subheadline)
                            .foregroundStyle(Theme.inkSecondary)
                            .lineLimit(dynamicTypeSize.isAccessibilitySize ? nil : 1)
                        Text(progressText)
                            .font(.subheadline)
                            .monospacedDigit()
                    }
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityLabel("\(item.book.title), \(item.book.authorDisplay), \(progressText)")
            .accessibilityHint("Opens the book")
            .accessibilityIdentifier("reading.book.\(item.book.title)")

            Button(action: log) {
                Label("Log", systemImage: "plus")
                    .fontWeight(.semibold)
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.action)
            .accessibilityLabel("Log progress for \(item.book.title)")
            .accessibilityIdentifier("reading.log.\(item.book.title)")
        }
        .padding(12)
        .background { ProgressWash(fraction: item.progress?.fraction) }
        .clipShape(RoundedRectangle(cornerRadius: 12))
        .contextMenu {
            Button("Open", systemImage: "book", action: open)
            Button("Log Progress…", systemImage: "plus", action: log)
            Divider()
            Button("Abandon…", systemImage: "xmark.circle", role: .destructive, action: abandon)
        }
        .accessibilityElement(children: .contain)
        .accessibilityAction(named: "Abandon", abandon)
        .accessibilityIdentifier("reading.card.\(item.book.title)")
    }

    /// "p. 148 of 245 · 60%", "37%", "Not started".
    private var progressText: String {
        guard let progress = item.progress else { return "Not started" }
        guard let fraction = progress.fraction, progress.type != .percent else {
            return progress.text
        }
        return "\(progress.text) · \(Int((fraction * 100).rounded()))%"
    }
}

/// The card's ground: the card colour, washed with pale tan up to `fraction`, with an accent rule
/// along the bottom of the washed part. At accessibility text sizes and with Increase Contrast,
/// only the rule is drawn, so text always sits on one plain ground. Decorative: the progress
/// is also in the card's text.
struct ProgressWash: View {
    let fraction: Double?
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        GeometryReader { geo in
            ZStack(alignment: .bottomLeading) {
                Theme.card
                if let fraction, fraction > 0 {
                    let width = geo.size.width * fraction
                    if !dynamicTypeSize.isAccessibilitySize && contrast != .increased {
                        Theme.wash.frame(width: width)
                    }
                    Theme.washEdge.frame(width: width, height: 3)
                }
            }
        }
        .accessibilityHidden(true)
    }
}
