// A plan streamed over a long-lived connection, assembled on the device
// (`exact_plan_stream_*`, host/apple/src/plan_stream.rs): bytes go in as they
// arrive; the newest assembled plan comes out when the host takes one. Every
// answer is copied out of its call, so no buffer changes owner across the ABI.
import CExact
import Foundation

/// One connection's assembler. Not thread-safe: its owner serializes calls.
package final class PlanStreamAssembler {
    package enum Event {
        case hello(String)
        case revision(id: UInt64, label: String)
        case refused(String)
        case failed(revision: UInt64?, reason: String)
        /// A revision's whole plan.
        case complete(revision: UInt64?, plan: Data)
        /// The connection's framing is lost: reconnect.
        case lost(String)
    }

    /// The newest assembled plan.
    package struct Latest {
        package let revision: UInt64?
        package let label: String
        package let plan: Data
        package let chunks: Int
        package let pending: Int
        package let done: Bool
    }

    private let handle: UnsafeMutableRawPointer
    /// Whether a plan waits for `take`.
    package private(set) var hasFresh = false

    package init() { handle = exact_plan_stream_open() }
    deinit { exact_plan_stream_close(handle) }

    /// Push received bytes: the events they complete, and whether a plan waits for `take`.
    package func push(_ bytes: Data) -> (events: [Event], fresh: Bool) {
        var answers: [Answer] = []
        let result = bytes.withUnsafeBytes { raw in
            withUnsafeMutablePointer(to: &answers) { slot in
                exact_plan_stream_push(handle, raw.bindMemory(to: UInt8.self).baseAddress, raw.count, slot, PlanStreamAssembler.keep)
            }
        }
        hasFresh = result == 1
        return (answers.compactMap(\.event), hasFresh)
    }

    /// The newest plan, assembled now, if chunks arrived since the last take.
    package func take() -> Result<Latest, Failure>? {
        var answers: [Answer] = []
        let result = withUnsafeMutablePointer(to: &answers) { slot in
            exact_plan_stream_take(handle, slot, PlanStreamAssembler.keep)
        }
        hasFresh = false
        guard result != 0, let answer = answers.first else { return nil }
        guard result == 1, let meta = answer.json else { return .failure(Failure(message: answer.text)) }
        return .success(Latest(revision: (meta["revision"] as? NSNumber)?.uint64Value, label: meta["label"] as? String ?? "",
                               plan: answer.bytes, chunks: (meta["chunks"] as? NSNumber)?.intValue ?? 0,
                               pending: (meta["pending"] as? NSNumber)?.intValue ?? 0, done: meta["done"] as? Bool ?? false))
    }

    /// A plan's requirements manifest (`exact-plan-stream manifest`'s JSON), or nil for bytes that are no plan.
    package static func manifest(of plan: Data) -> [String: Any]? {
        var answers: [Answer] = []
        let ok = plan.withUnsafeBytes { raw in
            withUnsafeMutablePointer(to: &answers) { slot in
                exact_plan_manifest(raw.bindMemory(to: UInt8.self).baseAddress, raw.count, slot, keep)
            }
        }
        return ok == 1 ? answers.first?.json : nil
    }

    package struct Failure: Error { package let message: String }

    private struct Answer {
        let kind: UInt32
        let text: String
        let bytes: Data
        var json: [String: Any]? { (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any] }
        var event: Event? {
            switch kind {
            case 1: return .hello(text)
            case 2: return .revision(id: (json?["id"] as? NSNumber)?.uint64Value ?? 0, label: json?["label"] as? String ?? "")
            case 3: return .refused(text)
            case 4: return .failed(revision: (json?["revision"] as? NSNumber)?.uint64Value, reason: json?["reason"] as? String ?? text)
            case 5: return .complete(revision: (json?["revision"] as? NSNumber)?.uint64Value, plan: bytes)
            case 7: return .lost(text)
            default: return nil
            }
        }
    }

    private static let keep: ExactPlanStreamFn = { ctx, kind, text, textLength, bytes, bytesLength in
        guard let ctx else { return }
        let text = text.map { String(decoding: UnsafeBufferPointer(start: $0, count: textLength), as: UTF8.self) } ?? ""
        let bytes = bytesLength > 0 ? bytes.map { Data(bytes: $0, count: bytesLength) } ?? Data() : Data()
        ctx.assumingMemoryBound(to: [Answer].self).pointee.append(Answer(kind: kind, text: text, bytes: bytes))
    }
}
