import Foundation
import os

/// The statistics screen's state (R-10): this year or all time, from the core stats engine.
@MainActor
public final class StatsViewModel: ObservableObject {
    public enum Scope: Hashable, Sendable {
        case year(Int)
        case allTime
    }

    @Published public var scope: Scope = .year(StatsViewModel.currentYear) {
        didSet { if scope != oldValue { loadStats() } }
    }
    /// Statistics for `scope`; nil while the current scope's numbers are loading, so a
    /// period's label never shows another period's numbers.
    public var stats: ReadingStats? { loadedScope == scope ? loaded : nil }
    @Published private var loaded: ReadingStats?
    @Published private var loadedScope: Scope?
    @Published public private(set) var isLoading = false
    @Published public var errorMessage: String?

    private let ffi: TokuFFI
    private let queue = DispatchQueue(label: "dev.toku.stats", qos: .userInitiated)
    private var generation = 0

    /// The current UTC year (the stats engine's year boundaries are UTC).
    public nonisolated static var currentYear: Int {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        return calendar.component(.year, from: Date())
    }

    /// Whether the statistics screen is showing; while it isn't, changes only mark the numbers
    /// stale, so computing statistics never queues ahead of the library after an edit (N-06).
    public private(set) var isShowing = false
    /// The library changed since the numbers were computed.
    public private(set) var isStale = true

    public init(ffi: TokuFFI) {
        self.ffi = ffi
    }

    /// The statistics screen appeared: compute the numbers if they're missing or stale.
    public func screenAppeared() {
        isShowing = true
        if isStale || stats == nil { loadStats() }
    }

    public func screenDisappeared() {
        isShowing = false
    }

    /// The library changed (an edit, import, sync, or deletion): recompute now if the screen is
    /// showing, otherwise when it next appears.
    public func libraryChanged() {
        isStale = true
        if isShowing { loadStats() }
    }

    /// A calculation is running; another request waits for it (one follow-up at most).
    private var inFlight = false
    private var followUp = false

    /// Load statistics for the current scope; a newer request wins. While one calculation runs,
    /// further requests coalesce into a single follow-up for the latest scope and library.
    public func loadStats() {
        generation += 1
        isStale = false
        if inFlight {
            followUp = true
            return
        }
        inFlight = true
        let gen = generation
        let requested = scope
        let year: Int? = if case .year(let y) = requested { y } else { nil }
        isLoading = true
        let ffi = self.ffi
        let signposter = Performance.signposter
        let interval = signposter.beginInterval("Stats", id: signposter.makeSignpostID())
        queue.async { [weak self] in
            let result = Result { try ffi.getStats(year: year) }
            Task { @MainActor in
                signposter.endInterval("Stats", interval)
                guard let self else { return }
                self.inFlight = false
                if self.followUp {
                    self.followUp = false
                    self.loadStats()
                    return
                }
                guard gen == self.generation else { return }
                self.isLoading = false
                switch result {
                case .success(let stats):
                    self.loaded = stats
                    self.loadedScope = requested
                    self.errorMessage = nil
                case .failure(let error):
                    self.isStale = true
                    self.loaded = nil
                    self.loadedScope = nil
                    self.errorMessage = error.localizedDescription
                }
            }
        }
    }
}
