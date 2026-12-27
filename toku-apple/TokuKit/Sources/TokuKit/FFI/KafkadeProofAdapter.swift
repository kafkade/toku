import CTokuFFI
import Foundation
import KafkadeProof

/// The binding proof for kafkade-core spec 002, never merged: the only code that knows both
/// KafkadeKit's prototype types and toku's C interface. Rust copies what it reads and writes
/// into buffers Swift owns; nothing crosses that Swift must free.
public enum KafkadeProofAdapter {
    /// Sends a record to Rust and back. Throws `KafkadeFailure`.
    public static func echo(_ record: SealedRecord) throws -> SealedRecord {
        var id = Data(count: KafkadeID.maxBytes)
        var payload = Data(count: record.payload.count)
        var token = Data(count: ChangeToken.maxBytes)
        var output = TokuProofRecordOut()
        let status = withInput(record) { input in
            id.withUnsafeMutableBytes { idBuffer in
                payload.withUnsafeMutableBytes { payloadBuffer in
                    token.withUnsafeMutableBytes { tokenBuffer in
                        output = TokuProofRecordOut(
                            id: idBuffer.bindMemory(to: UInt8.self).baseAddress,
                            id_capacity: UInt(idBuffer.count), id_len: 0,
                            payload: payloadBuffer.bindMemory(to: UInt8.self).baseAddress,
                            payload_capacity: UInt(payloadBuffer.count), payload_len: 0,
                            token: tokenBuffer.bindMemory(to: UInt8.self).baseAddress,
                            token_capacity: UInt(tokenBuffer.count), token_len: 0,
                            has_token: false
                        )
                        return toku_proof_echo_record(input, &output)
                    }
                }
            }
        }
        try check(status)
        id.count = Int(output.id_len)
        payload.count = Int(output.payload_len)
        token.count = Int(output.token_len)
        guard let identifier = KafkadeID(String(decoding: id, as: UTF8.self)) else {
            throw KafkadeFailure.refused(.wrongKind)
        }
        var changeToken: ChangeToken?
        if output.has_token {
            guard let value = ChangeToken(token) else { throw KafkadeFailure.refused(.tooLarge) }
            changeToken = value
        }
        guard let sealed = SealedRecord(id: identifier, payload: payload, token: changeToken) else {
            throw KafkadeFailure.refused(.tooLarge)
        }
        return sealed
    }

    /// Sends a failure to Rust, which returns it.
    public static func echo(_ failure: KafkadeFailure) -> KafkadeFailure {
        let (kind, detail) = rust(failure)
        let status = detail.withUnsafeBytes { buffer in
            toku_proof_echo_failure(kind, buffer.bindMemory(to: UInt8.self).baseAddress, UInt(buffer.count))
        }
        do {
            try check(status)
            return .unavailable
        } catch let failure as KafkadeFailure {
            return failure
        } catch {
            return .unavailable
        }
    }

    /// Saves a record, or fails with `failure` when one is given.
    public static func save(_ record: SealedRecord, failingWith failure: KafkadeFailure?) -> SaveResult {
        let (kind, detail) = failure.map(rust) ?? (TOKU_PROOF_KIND_NONE, Data())
        var token = Data(count: ChangeToken.maxBytes)
        var length: UInt = 0
        let status = withInput(record) { input in
            detail.withUnsafeBytes { detailBuffer in
                token.withUnsafeMutableBytes { tokenBuffer in
                    toku_proof_save(
                        input, kind, detailBuffer.bindMemory(to: UInt8.self).baseAddress, UInt(detailBuffer.count),
                        tokenBuffer.bindMemory(to: UInt8.self).baseAddress, UInt(tokenBuffer.count), &length
                    )
                }
            }
        }
        do {
            try check(status)
        } catch let failure as KafkadeFailure {
            return .failure(failure)
        } catch {
            return .failure(.unavailable)
        }
        token.count = Int(length)
        guard let changeToken = ChangeToken(token) else { return .failure(.refused(.tooLarge)) }
        return .success(changeToken)
    }

    /// Sends bytes one way and returns how many arrived.
    public static func size(_ payload: Data) -> Int {
        var size: UInt64 = 0
        let status = payload.withUnsafeBytes { buffer in
            toku_proof_size(buffer.bindMemory(to: UInt8.self).baseAddress, UInt(buffer.count), &size)
        }
        return status == TOKU_STATUS_OK ? Int(size) : -1
    }

    /// Calls a Rust function that panics on purpose. Throws `KafkadeFailure`.
    public static func panicForTest() throws {
        try check(toku_proof_panic())
    }

    // MARK: Conversions

    private static func withInput(
        _ record: SealedRecord, _ body: (UnsafePointer<TokuProofRecordIn>) -> TokuStatus
    ) -> TokuStatus {
        let id = Data(record.id.text.utf8)
        let token = record.token?.bytes ?? Data()
        return id.withUnsafeBytes { idBuffer in
            record.payload.withUnsafeBytes { payloadBuffer in
                token.withUnsafeBytes { tokenBuffer in
                    var input = TokuProofRecordIn(
                        id: idBuffer.bindMemory(to: UInt8.self).baseAddress, id_len: UInt(idBuffer.count),
                        payload: payloadBuffer.bindMemory(to: UInt8.self).baseAddress,
                        payload_len: UInt(payloadBuffer.count),
                        token: tokenBuffer.bindMemory(to: UInt8.self).baseAddress, token_len: UInt(tokenBuffer.count),
                        has_token: record.token != nil
                    )
                    return withUnsafePointer(to: &input, body)
                }
            }
        }
    }

    private static func rust(_ failure: KafkadeFailure) -> (TokuProofKind, Data) {
        switch failure {
        case .notFound(let id): (TOKU_PROOF_KIND_NOT_FOUND, Data(id.text.utf8))
        case .conflict(let current): (TOKU_PROOF_KIND_CONFLICT, current.bytes)
        case .refused(.tooLarge): (TOKU_PROOF_KIND_REFUSED_TOO_LARGE, Data())
        case .refused(.wrongKind): (TOKU_PROOF_KIND_REFUSED_WRONG_KIND, Data())
        case .refused(.notAllowed): (TOKU_PROOF_KIND_REFUSED_NOT_ALLOWED, Data())
        case .unavailable: (TOKU_PROOF_KIND_UNAVAILABLE, Data())
        }
    }

    /// Turns a status into KafkadeKit's failure. Anything but a typed failure, such as a Rust
    /// panic, becomes `unavailable`.
    private static func check(_ status: TokuStatus) throws {
        if status == TOKU_STATUS_OK { return }
        guard status == TOKU_STATUS_ERROR_PROOF_FAILURE else { throw KafkadeFailure.unavailable }
        throw lastFailure()
    }

    private static func lastFailure() -> KafkadeFailure {
        var kind = TOKU_PROOF_KIND_NONE
        var detail = Data(count: ChangeToken.maxBytes)
        var length: UInt = 0
        let status = detail.withUnsafeMutableBytes { buffer in
            toku_proof_last_failure(&kind, buffer.bindMemory(to: UInt8.self).baseAddress, UInt(buffer.count), &length)
        }
        guard status == TOKU_STATUS_OK else { return .unavailable }
        detail.count = Int(length)
        switch kind {
        case TOKU_PROOF_KIND_NOT_FOUND:
            return KafkadeID(String(decoding: detail, as: UTF8.self)).map { .notFound($0) } ?? .refused(.wrongKind)
        case TOKU_PROOF_KIND_CONFLICT:
            return ChangeToken(detail).map { .conflict(current: $0) } ?? .refused(.tooLarge)
        case TOKU_PROOF_KIND_REFUSED_TOO_LARGE: return .refused(.tooLarge)
        case TOKU_PROOF_KIND_REFUSED_WRONG_KIND: return .refused(.wrongKind)
        case TOKU_PROOF_KIND_REFUSED_NOT_ALLOWED: return .refused(.notAllowed)
        default: return .unavailable
        }
    }
}
