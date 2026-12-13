// A server canvas streamed as plan chunks and assembled on the device
// (`EXACT_CANVAS_STREAM`, exact-plan-stream's connection wire). The request
// says what this binary is: its app version, its baked compatibility facts
// and the requirements manifest of the plan it was built with, so the server
// chooses and checks a shell against the client's own word. One long-lived
// response carries revision after revision; each assembled plan is applied
// to every session with state carried (`ExactApp.applyTogether`). Plans are
// coalesced: while one apply is under way or held, the chunks that arrive are
// assembled once, as the newest plan, when it ends. A revision's whole plan,
// once applied, is kept on disk; the next launch boots it before the server
// answers (`cachedLaunchPlan`).
//
// Development only. Partial plans run before anything could verify the
// whole plan's signature, the plans are unsigned and the transport may be
// plain HTTP, so a release build takes no canvas stream.
import CryptoKit
import Foundation

#if EXACT_INSPECT
public final class CanvasStream: NSObject, URLSessionDataDelegate {
    /// What the host shows over the canvas: nil, or a short line about the
    /// stream. Told the current line when set.
    public var onStatus: ((String?) -> Void)? { didSet { onStatus?(shown) } }
    private var shown: String?
    nonisolated(unsafe) public private(set) static var current: CanvasStream?

    private let app: ExactApp
    private let url: URL
    /// The least time between two applies (`EXACT_CANVAS_MIN_APPLY_MS`).
    private let minimumInterval: TimeInterval
    private let queue: OperationQueue
    private lazy var session = URLSession(configuration: Self.configuration, delegate: self, delegateQueue: queue)
    private var task: URLSessionDataTask?
    /// The assembler, used under `lock` from the delegate queue and main.
    private var assembler = PlanStreamAssembler()
    private let lock = NSLock()
    // Main-thread state.
    private var applying = false
    private var drainScheduled = false
    private var lastApply: TimeInterval = 0
    private var appliedAny = false
    /// Whether a whole canvas is on screen (saved, or a revision's last plan): a later revision then
    /// applies only once it is whole too, so a refresh never puts a skeleton over real content.
    private var wholeShown = false
    private var retry: TimeInterval = 0.5
    /// When the connection opened, and the bytes it has carried.
    private var opened: TimeInterval = 0
    private var received = 0
    private var log: FileHandle?

    /// Start streaming the canvas from `url` into `app`.
    @discardableResult
    public static func start(_ url: String, app: ExactApp, environment: [String: String]) -> CanvasStream? {
        guard let u = URL(string: url), u.scheme == "http" || u.scheme == "https" else {
            fputs("canvas stream: not an HTTP URL: \(url)\n", stderr)
            return nil
        }
        let minimum = Double(environment["EXACT_CANVAS_MIN_APPLY_MS"] ?? "") ?? 0
        let stream = CanvasStream(app: app, url: u, minimumInterval: minimum / 1000)
        current = stream
        stream.version = environment["EXACT_CANVAS_CLIENT_VERSION"]
        stream.connect()
        return stream
    }

    /// The plan to boot before the server answers: the last whole canvas
    /// plan this binary applied, if this binary can accept it. One written
    /// by another build, or whose header names another plan format or kernel
    /// schema, is discarded, and the baked plan boots.
    public static func cachedLaunchPlan() -> Data? {
        guard let plan = try? Data(contentsOf: Cache.plan), let saved = try? Data(contentsOf: Cache.key) else { return nil }
        guard saved == Cache.binaryKey(), Cache.headerMatches(plan), PlanStreamAssembler.manifest(of: plan) != nil else {
            fputs("canvas stream: the saved canvas is not this build's; booting the baked plan\n", stderr)
            Cache.discard()
            return nil
        }
        bootedFromCache = true
        return plan
    }
    nonisolated(unsafe) private static var bootedFromCache = false

    private var version: String?

    private init(app: ExactApp, url: URL, minimumInterval: TimeInterval) {
        self.app = app
        self.url = url
        self.minimumInterval = minimumInterval
        queue = OperationQueue()
        queue.maxConcurrentOperationCount = 1
        queue.name = "exact.canvas-stream"
        super.init()
        log = Self.openLog()
        wholeShown = Self.bootedFromCache
    }

    private static var configuration: URLSessionConfiguration {
        let c = URLSessionConfiguration.ephemeral
        // The server's hello repeats as a keepalive; a silent minute is a lost connection.
        c.timeoutIntervalForRequest = 60
        c.timeoutIntervalForResource = 7 * 24 * 3600
        c.requestCachePolicy = .reloadIgnoringLocalCacheData
        return c
    }

    private func connect() {
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/vnd.exact.plan-stream", forHTTPHeaderField: "Accept")
        request.httpBody = handshake()
        lock.withLock { assembler = PlanStreamAssembler() }
        opened = ProcessInfo.processInfo.systemUptime
        received = 0
        record(["event": "connect", "url": url.absoluteString])
        if Self.bootedFromCache && !appliedAny { status("Saved canvas · refreshing…") }
        task = session.dataTask(with: request)
        task?.resume()
    }

    /// What this binary is, in the request body: its app version, its baked
    /// compatibility facts, and the requirements manifest of its baked plan
    /// (the sources its app.ts answers, with their signatures).
    private func handshake() -> Data {
        let info = Bundle.main.infoDictionary ?? [:]
        let compat = (try? JSONSerialization.jsonObject(with: Runtime.bakedCompat())) ?? [:]
        let body: [String: Any] = [
            "app": [
                "id": Bundle.main.bundleIdentifier ?? "",
                "version": version ?? info["CFBundleShortVersionString"] as? String ?? "",
                "build": info["CFBundleVersion"] as? String ?? "",
            ],
            "compat": compat,
            "plan": PlanStreamAssembler.manifest(of: Runtime.bakedPlan()) ?? [:],
        ]
        return (try? JSONSerialization.data(withJSONObject: body, options: .sortedKeys)) ?? Data()
    }

    // MARK: The response, on the delegate queue

    public func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                           completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        let code = (response as? HTTPURLResponse)?.statusCode ?? 0
        record(["event": "response", "status": code])
        completionHandler(code == 200 ? .allow : .cancel)
    }

    public func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        received += data.count
        let (events, fresh) = lock.withLock { assembler.push(data) }
        for event in events { heard(event) }
        if fresh { DispatchQueue.main.async { self.scheduleDrain() } }
    }

    public func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        record(["event": "closed", "error": error?.localizedDescription ?? "none"])
        let wait = retry
        retry = min(retry * 2, 5)
        DispatchQueue.main.async {
            if !self.appliedAny { self.status(Self.bootedFromCache ? "Offline · showing the saved canvas" : "Canvas offline · retrying…") }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + wait) { [weak self] in self?.connect() }
    }

    private func heard(_ event: PlanStreamAssembler.Event) {
        switch event {
        case .hello(let text):
            retry = 0.5
            record(["event": "hello", "hello": text])
        case .revision(let id, let label):
            record(["event": "revision", "revision": id, "label": label])
        case .refused(let reason):
            record(["event": "refused", "reason": reason])
            fputs("canvas stream: the server refused this client: \(reason)\n", stderr)
            DispatchQueue.main.async { self.status("Canvas unavailable: \(reason)") }
        case .failed(let revision, let reason):
            record(["event": "failed", "revision": revision ?? 0, "reason": reason])
            fputs("canvas stream: revision \(revision ?? 0) refused by the assembler: \(reason)\n", stderr)
        case .complete(let revision, let plan):
            record(["event": "complete", "revision": revision ?? 0, "bytes": plan.count])
        case .lost(let reason):
            record(["event": "lost", "reason": reason])
            task?.cancel()
        }
    }

    // MARK: Applying, on main

    /// Apply the newest plan once nothing is applying or held and the least interval has passed.
    private func scheduleDrain() {
        guard !applying, !drainScheduled else { return }
        let wait = lastApply + minimumInterval - ProcessInfo.processInfo.systemUptime
        drainScheduled = true
        if wait > 0 {
            DispatchQueue.main.asyncAfter(deadline: .now() + wait) { self.drain() }
        } else {
            DispatchQueue.main.async { self.drain() }
        }
    }

    private func drain() {
        drainScheduled = false
        guard !applying, let taken = lock.withLock({ assembler.take() }) else { return }
        let latest: PlanStreamAssembler.Latest
        switch taken {
        case .success(let l): latest = l
        case .failure(let f):
            record(["event": "assemble-failed", "reason": f.message])
            return
        }
        if wholeShown && !latest.done {
            record(["event": "skip", "revision": latest.revision ?? 0, "chunks": latest.chunks, "reason": "a whole canvas is shown"])
            return
        }
        applying = true
        let started = ProcessInfo.processInfo.systemUptime
        let label = "canvas r\(latest.revision ?? 0) \(latest.done ? "whole" : "\(latest.chunks) chunks, \(latest.pending) pending")"
        var ended = false
        let finished: (ReplacementCompletion) -> Void = { [weak self] result in
            guard let self, !ended else { return }
            ended = true
            applied(latest, result: result, started: started)
        }
        let result = app.applyTogether(latest.plan, label: label, resolver: app.resolver, token: 0, development: true, producer: self, commit: { true }, finished: finished)
        if !ended {
            switch result {
            case .applied: finished(.applied)
            case .held(let reason): record(["event": "held", "revision": latest.revision ?? 0, "reason": reason])
            case .refused(let reason): finished(.ended(.refused, reason))
            }
        }
    }

    private func applied(_ latest: PlanStreamAssembler.Latest, result: ReplacementCompletion, started: TimeInterval) {
        let now = ProcessInfo.processInfo.systemUptime
        applying = false
        lastApply = now
        var row: [String: Any] = [
            "event": "apply", "revision": latest.revision ?? 0, "chunks": latest.chunks, "pending": latest.pending,
            "done": latest.done, "planBytes": latest.plan.count, "receivedBytes": received,
            "applyMs": ((now - started) * 1000).rounded(toPlaces: 1),
        ]
        switch result {
        case .applied:
            row["result"] = "applied"
            appliedAny = true
            status(nil)
            if latest.done {
                wholeShown = true
                Cache.save(latest.plan)
            }
        case .ended(let outcome, let reason):
            row["result"] = "\(outcome)"
            row["reason"] = reason
            fputs("canvas stream: \(latest.label) not applied: \(reason)\n", stderr)
        }
        record(row)
        if lock.withLock({ assembler.hasFresh }) { scheduleDrain() }
    }

    private func status(_ text: String?) {
        guard text != shown else { return }
        shown = text
        onStatus?(text)
    }

    // MARK: Measurements

    /// One JSON line per event, in the app's caches (`canvas-stream.jsonl`) and on stderr.
    private func record(_ row: [String: Any]) {
        var row = row
        row["ms"] = ((ProcessInfo.processInfo.systemUptime - opened) * 1000).rounded(toPlaces: 1)
        row["uptime"] = ProcessInfo.processInfo.systemUptime.rounded(toPlaces: 3)
        guard var line = try? JSONSerialization.data(withJSONObject: row, options: .sortedKeys) else { return }
        line.append(0x0A)
        fputs("canvas stream: " + String(decoding: line, as: UTF8.self), stderr)
        lock.withLock { log?.write(line) }
    }

    private static func openLog() -> FileHandle? {
        guard let dir = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first else { return nil }
        let url = dir.appendingPathComponent("canvas-stream.jsonl")
        if !FileManager.default.fileExists(atPath: url.path) { FileManager.default.createFile(atPath: url.path, contents: nil) }
        let handle = try? FileHandle(forWritingTo: url)
        _ = try? handle?.seekToEnd()
        return handle
    }
}

/// The last whole canvas plan applied, and the binary it was accepted by.
private enum Cache {
    static var directory: URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first ?? FileManager.default.temporaryDirectory
        return base.appendingPathComponent("ExactCanvas", isDirectory: true)
    }
    static var plan: URL { directory.appendingPathComponent("canvas.plan") }
    static var key: URL { directory.appendingPathComponent("canvas.key") }

    static func save(_ bytes: Data) {
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try bytes.write(to: plan, options: .atomic)
            try binaryKey().write(to: key, options: .atomic)
        } catch {
            fputs("canvas stream: could not keep the canvas: \(error.localizedDescription)\n", stderr)
        }
    }

    static func discard() {
        try? FileManager.default.removeItem(at: plan)
        try? FileManager.default.removeItem(at: key)
    }

    /// This binary's identity as a plan's acceptor: its baked compatibility
    /// facts and baked plan. A rebuild that changes either discards the cache.
    static func binaryKey() -> Data {
        var hash = SHA256()
        hash.update(data: Runtime.bakedCompat())
        hash.update(data: Runtime.bakedPlan())
        return Data(hash.finalize().map { String(format: "%02x", $0) }.joined().utf8)
    }

    /// The plan header's format version, format digest and kernel schema are this binary's.
    static func headerMatches(_ plan: Data) -> Bool {
        let baked = Runtime.bakedPlan()
        guard plan.count >= 24, baked.count >= 24 else { return false }
        return plan.prefix(24) == baked.prefix(24)
    }
}

private extension Double {
    func rounded(toPlaces places: Int) -> Double {
        let scale = pow(10, Double(places))
        return (self * scale).rounded() / scale
    }
}
#else
/// A release build takes no canvas stream: partial plans would run before
/// anything verified them, and the plans are unsigned.
public final class CanvasStream {
    public var onStatus: ((String?) -> Void)?
    @discardableResult
    public static func start(_ url: String, app: ExactApp, environment: [String: String]) -> CanvasStream? {
        fputs("canvas stream: a production build takes no canvas stream\n", stderr)
        return nil
    }
    public static func cachedLaunchPlan() -> Data? { nil }
}
#endif
