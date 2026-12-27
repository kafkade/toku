import CTokuFFI
import Foundation
import KafkadeProof
import XCTest

@testable import TokuKit

/// The binding proof for kafkade-core spec 002: KafkadeKit's prototype types cross toku's C
/// interface and back unchanged. Never merged. All data is made up.
final class KafkadeProofAdapterTests: XCTestCase {
    private let markerText = "KAFKADE-PROOF-SECRET-MARKER"
    private var marker: Data { Data(markerText.utf8) }
    private let identifiers = ["note-1", "Café-ñ", "日本語-記録", "🙂"]

    // MARK: Case 1: every type round trip

    func testRecordsComeBackUnchanged() throws {
        let tokens: [ChangeToken?] = [
            nil, try XCTUnwrap(ChangeToken(Data())), try XCTUnwrap(ChangeToken(Data(repeating: 1, count: 1024))),
        ]
        let payloads = [Data(), Data(repeating: 7, count: 1 << 20)]
        for text in identifiers {
            let id = try XCTUnwrap(KafkadeID(text))
            for payload in payloads {
                for token in tokens {
                    let record = try XCTUnwrap(SealedRecord(id: id, payload: payload, token: token))
                    XCTAssertEqual(try KafkadeProofAdapter.echo(record), record)
                }
            }
        }
    }

    func testSaveReturnsTheNextToken() throws {
        let id = try XCTUnwrap(KafkadeID("note-1"))
        let record = try XCTUnwrap(SealedRecord(id: id, payload: Data([1]), token: nil))
        let first = try KafkadeProofAdapter.save(record, failingWith: nil).get()
        let next = try XCTUnwrap(SealedRecord(id: id, payload: Data([1]), token: first))
        let second = try KafkadeProofAdapter.save(next, failingWith: nil).get()
        XCTAssertNotEqual(first, second)
    }

    // MARK: Case 2: failures in both directions, and raised in Rust

    func testFailuresComeBackUnchanged() throws {
        let id = try XCTUnwrap(KafkadeID("日本語-記録"))
        let failures: [KafkadeFailure] = [
            .notFound(id),
            .conflict(current: try XCTUnwrap(ChangeToken(Data([1, 2, 3])))),
            .refused(.tooLarge), .refused(.wrongKind), .refused(.notAllowed),
            .unavailable,
        ]
        let record = try XCTUnwrap(SealedRecord(id: id, payload: Data(), token: nil))
        for failure in failures {
            XCTAssertEqual(KafkadeProofAdapter.echo(failure), failure)
            XCTAssertEqual(KafkadeProofAdapter.save(record, failingWith: failure), .failure(failure))
        }
    }

    // MARK: Case 3: limits refused before crossing

    func testLimitsAreRefusedBeforeCrossing() throws {
        XCTAssertNil(KafkadeID(String(repeating: "a", count: 256)))
        XCTAssertNil(ChangeToken(Data(count: 1025)))
        let id = try XCTUnwrap(KafkadeID("note-1"))
        XCTAssertNil(SealedRecord(id: id, payload: Data(count: (1 << 20) + 1), token: nil))
    }

    // MARK: Case 4: the marker never appears

    func testTheMarkerNeverAppears() throws {
        let id = try XCTUnwrap(KafkadeID("note-1"))
        let token = try XCTUnwrap(ChangeToken(marker))
        let record = try XCTUnwrap(SealedRecord(id: id, payload: marker, token: token))
        let failure = KafkadeProofAdapter.echo(.conflict(current: token))
        XCTAssertEqual(failure, .conflict(current: token))
        let rustMessage = toku_last_error().map { String(cString: $0) } ?? ""
        XCTAssertFalse(rustMessage.isEmpty)
        let texts = [
            String(describing: try KafkadeProofAdapter.echo(record)),
            String(reflecting: try KafkadeProofAdapter.echo(record)),
            String(describing: failure), String(reflecting: failure),
            failure.localizedDescription, rustMessage,
        ]
        for text in texts {
            XCTAssertFalse(text.contains(markerText), text)
            XCTAssertFalse(text.contains(marker.base64EncodedString()), text)
        }
    }

    // MARK: Case 5: a Rust panic surfaces as an error

    func testAPanicArrivesAsAnError() {
        XCTAssertThrowsError(try KafkadeProofAdapter.panicForTest()) { error in
            XCTAssertEqual(error as? KafkadeFailure, .unavailable)
        }
    }

    // MARK: Measurement (FR-008)

    func testTimeAOneMebibyteCrossing() throws {
        let id = try XCTUnwrap(KafkadeID("note-1"))
        let record = try XCTUnwrap(SealedRecord(id: id, payload: Data(repeating: 7, count: 1 << 20), token: nil))
        let clock = ContinuousClock()
        let roundTrip = try clock.measure { _ = try KafkadeProofAdapter.echo(record) }
        let oneWay = clock.measure { XCTAssertEqual(KafkadeProofAdapter.size(record.payload), 1 << 20) }
        print("kafkade-proof 1 MiB: round trip \(roundTrip), one way \(oneWay)")
    }
}
