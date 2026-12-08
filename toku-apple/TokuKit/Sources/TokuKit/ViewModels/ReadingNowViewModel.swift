import Foundation
import os

/// The Reading screen's state: the books being read, the newest Want to Read books, and this
/// year's finishes. Loaded off the main actor in one small query (`toku_now_reading`).
@MainActor
public final class ReadingNowViewModel: ObservableObject {
    @Published public private(set) var now = NowReading()
    @Published public private(set) var hasLoaded = false
    @Published public private(set) var errorMessage: String?

    private let ffi: TokuFFI
    private let queue = DispatchQueue(label: "dev.toku.readingnow", qos: .userInitiated)
    private var generation = 0

    public init(ffi: TokuFFI) {
        self.ffi = ffi
    }

    /// Abandon a book being read, with an optional note saying why (it can resume later).
    /// The caller refreshes the app's lists afterwards.
    public func abandon(id: String, note: String?) async throws {
        let ffi = self.ffi
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            queue.async {
                continuation.resume(with: Result { try ffi.abandonReading(id: id, note: note) })
            }
        }
    }

    /// Reload (after an edit, import, sync, or on appear); a newer request wins.
    public func load() {
        generation += 1
        let gen = generation
        let year = StatsViewModel.currentYear
        let ffi = self.ffi
        let signposter = Performance.signposter
        let interval = signposter.beginInterval("Reading Now", id: signposter.makeSignpostID())
        queue.async { [weak self] in
            let result = Result { try ffi.nowReading(year: year) }
            Task { @MainActor in
                signposter.endInterval("Reading Now", interval)
                guard let self, gen == self.generation else { return }
                self.hasLoaded = true
                switch result {
                case .success(let now):
                    self.now = now
                    self.errorMessage = nil
                case .failure(let error):
                    self.errorMessage = error.localizedDescription
                }
            }
        }
    }
}
