import Foundation

/// The recovery kit screen (#273; D2 A shown once, D3 A sync starts only after the reader kept
/// the kit and confirmed). The kit is rendered once by the core; this model only tracks whether
/// it was saved or shared and the reader's confirmation.
@MainActor
public final class RecoveryKitViewModel: ObservableObject {
    public enum KeptBy: Sendable { case saved, shared }

    public let kit: RecoveryKit
    /// The kit was saved to a file or shared (the share sheet includes Print on iPhone).
    @Published public private(set) var kept = false
    /// "I've kept my recovery kit somewhere safe."
    @Published public var confirmed = false
    @Published public private(set) var finished = false

    private let onConfirm: () async -> Void

    public init(kit: RecoveryKit, onConfirm: @escaping () async -> Void) {
        self.kit = kit
        self.onConfirm = onConfirm
    }

    /// Load the kit for the key the core holds (the library just created).
    public static func load(
        ffi: TokuFFI, onConfirm: @escaping () async -> Void
    ) throws -> RecoveryKitViewModel {
        guard let key = try ffi.enrollmentKey() else { throw TokuError.notFound }
        return RecoveryKitViewModel(kit: try ffi.renderRecoveryKit(key: key), onConfirm: onConfirm)
    }

    public func markKept(_ by: KeptBy) {
        kept = true
    }

    public var canContinue: Bool { kept && confirmed && !finished }

    /// Tell the core the kit was kept (`kit_confirmed`), once.
    public func continueToSync() async {
        guard canContinue else { return }
        finished = true
        await onConfirm()
    }
}
