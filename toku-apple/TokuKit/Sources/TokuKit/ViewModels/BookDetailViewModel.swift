import Foundation

/// The book screen's state: the book with identifiers, tags, shelves, and history.
@MainActor
public final class BookDetailViewModel: ObservableObject {
    @Published public private(set) var detail: BookDetail?
    @Published public private(set) var isLoading = false
    @Published public var errorMessage: String?

    /// The book last asked for (the one on screen, or loading).
    @Published public private(set) var requestedID: String?

    /// The detail, only while it belongs to the requested book.
    public var current: BookDetail? { detail?.book.id == requestedID ? detail : nil }
    public var book: Book? { current?.book }
    public var tags: [Tag] { detail?.tags ?? [] }

    private let ffi: TokuFFI
    private let queue = DispatchQueue(label: "dev.toku.bookdetail", qos: .userInitiated)
    private var generation = 0

    public init(ffi: TokuFFI) {
        self.ffi = ffi
    }

    /// Load a book's detail by ID; a newer request (another book) wins.
    public func loadBook(id: String) {
        generation += 1
        let gen = generation
        requestedID = id
        isLoading = detail?.book.id != id
        errorMessage = nil
        let ffi = self.ffi
        queue.async { [weak self] in
            let result = Result { try ffi.getBookDetail(id: id) }
            Task { @MainActor in
                guard let self, gen == self.generation else { return }
                self.isLoading = false
                switch result {
                case .success(let detail):
                    self.detail = detail
                case .failure(let error):
                    self.detail = nil
                    self.errorMessage = error.localizedDescription
                }
            }
        }
    }
}
