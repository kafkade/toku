import Foundation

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

    public init(ffi: TokuFFI) {
        self.ffi = ffi
    }

    /// Load statistics for the current scope; a newer request wins.
    public func loadStats() {
        generation += 1
        let gen = generation
        let requested = scope
        let year: Int? = if case .year(let y) = requested { y } else { nil }
        isLoading = true
        let ffi = self.ffi
        queue.async { [weak self] in
            let result = Result { try ffi.getStats(year: year) }
            Task { @MainActor in
                guard let self, gen == self.generation else { return }
                self.isLoading = false
                switch result {
                case .success(let stats):
                    self.loaded = stats
                    self.loadedScope = requested
                    self.errorMessage = nil
                case .failure(let error):
                    self.loaded = nil
                    self.loadedScope = nil
                    self.errorMessage = error.localizedDescription
                }
            }
        }
    }
}
