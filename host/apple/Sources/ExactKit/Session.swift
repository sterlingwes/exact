// The owners (LLP 1031 D1): `ExactApp` — one per process, the Exact app the archive links: its
// asset root, its sessions, its one dev connection — `ExactSession` — any number: one runtime
// handle, one plan, one clock, its presenter, text engine, canvases, and web views — and, per
// platform, `ExactView`, the ordinary view that presents a session. The standalone apps and a
// brownfield host both build on exactly these; the dev menu, the environment variables, and the
// agent carrier stay in the adapters.
#if canImport(UIKit)
import UIKit
#else
import AppKit
#endif
import CExact
import Foundation
import QuartzCore
/// What a session tells its host: a capability an action called (LLP 1005 §3), after the batch was applied; and its state.
public protocol ExactSessionDelegate: AnyObject {
    func exactSession(_ session: ExactSession, command name: String, args: [Any])
    func exactSession(_ session: ExactSession, didChange state: ExactSession.State)
}
public extension ExactSessionDelegate {
    func exactSession(_ session: ExactSession, command name: String, args: [Any]) {}
    func exactSession(_ session: ExactSession, didChange state: ExactSession.State) {}
}
/// Optional app behavior supplied by a higher composition. Every callback
/// identifies the generation that caused it; the core owns no store policy.
public protocol ExactAppLifecycle: AnyObject {
    /// An initial selected launch starts before preparation; live activation
    /// starts after every session accepts. Repeated marks must be idempotent.
    func generationStarted(_ app: ExactApp, token: UInt64)
    func firstPixel(_ app: ExactApp, token: UInt64)
    func initialGenerationRefused(_ app: ExactApp, token: UInt64, reason: String)
    /// A candidate `apply` held ended unapplied (LLP 1029.000.002 D9), told
    /// once; one it held and then applied is told by `generationStarted`.
    func replacementEnded(_ app: ExactApp, token: UInt64, outcome: ExactReplacementOutcome, reason: String)
    func handleCommand(_ name: String, app: ExactApp) -> Bool
}
/// A plan and its complete asset namespace prepared by an app composition.
/// The opaque token is meaningful only to that composition; zero is an
/// ordinary core/dev plan, with no delivery selection to count or bless.
public struct ExactGeneration {
    public let plan: Data
    public let assets: AssetResolver
    public let token: UInt64
    public let module: ExactModule?
    public init(plan: Data, assets: AssetResolver, token: UInt64 = 0, module: ExactModule? = nil) {
        self.plan = plan; self.assets = assets; self.token = token
        self.module = module
    }
}
/// The one Exact app this process links (LLP 1031 D1, D11).
public final class ExactApp {
    public static let shared = ExactApp()
    package internal(set) var defaultMediaArtwork = Bundle.main.infoDictionary?["ExactDefaultMediaArtwork"] as? String
    /// Where an image source, a declared font, or a deck page resolves:
    /// `EXACT_ASSETS`, else the bundle (iOS) or the working directory
    /// (macOS) — the way a page resolves against its URL.
    public var assetRoot: URL {
        didSet {
            if resolver != nil && !resolver.isComplete { resolver = AssetResolver(root: assetRoot) }
        }
    }
    /// The complete generation last accepted by every live session. A new
    /// connection can recognize it without restarting carried app state.
    package var devGeneration: String?
    /// The native program the dev connection's generations are for, once one is taken.
    package var devProgram: String?
    /// The plan last applied across the app, also used by newly created sessions.
    private(set) var lastPlan: Data?
    private(set) var lastModule: ExactModule?
    private let resolverLock = NSLock()
    private var _resolver: AssetResolver!
    private(set) package var resolver: AssetResolver! {
        get { resolverLock.withLock { _resolver } }
        set { resolverLock.withLock { _resolver = newValue } }
    }
    private(set) var transaction = false
    /// The candidate an interaction holds back (LLP 1029.000.002 D9).
    package lazy var replacements = ReplacementQueue(self)
    private var notifications: [() -> Void] = []
    func deliver(_ body: @escaping () -> Void) {
        if transaction { notifications.append(body) } else { body() }
    }
    /// Retained for the app lifetime; embedded-only apps supply none.
    public var lifecycle: ExactAppLifecycle?
    private(set) var selectedToken: UInt64 = 0
    private var sessionRefs: [WeakSession] = []
    package let notificationProcessID = UUID().uuidString
    let sharedStore = SharedStoreRefresh()
    /// Every live session, in creation order.
    public var sessions: [ExactSession] { sessionRefs.compactMap(\.session) }
    /// The one dev connection (D11): the app URL `dev.mjs` prints, resolved
    /// and subscribed once; every `{seq}` applies to every session.
    package private(set) var connection: (any PlanConnection)?
    private init() {
        WidgetContainer.configure()
        #if canImport(UIKit)
        let fallback = Bundle.main.bundlePath
        #else
        let fallback = Bundle.main.bundleURL.pathExtension == "app"
            ? (Bundle.main.resourcePath ?? Bundle.main.bundlePath) : FileManager.default.currentDirectoryPath
        #endif
        assetRoot = URL(fileURLWithPath: ExactEnv.environment["EXACT_ASSETS"] ?? fallback, isDirectory: true)
        resolver = AssetResolver(root: assetRoot)
    }
    /// The immutable Rust executor policy carried by this binary's bake.
    public var rustPolicy: (mode: String, target: String) {
        let bytes = Runtime.bakedCompat()
        let json = (try? JSONSerialization.jsonObject(with: bytes) as? [String: Any]) ?? [:]
        let inputs = json["inputs"] as? [String: Any] ?? [:]
        return (inputs["rustMode"] as? String ?? "off", json["target"] as? String ?? "")
    }
    /// Install a composition's launch generation before creating sessions.
    public func installInitial(_ generation: ExactGeneration) {
        precondition(sessions.isEmpty, "install the initial generation before creating sessions")
        resolver = generation.assets
        lastPlan = generation.plan
        lastModule = generation.module
        selectedToken = generation.token
    }
    func fallBackFromInitial(reason: String) -> Bool {
        guard selectedToken != 0, !sessions.contains(where: \.booted) else { return false }
        lifecycle?.initialGenerationRefused(self, token: selectedToken, reason: reason)
        resolver = AssetResolver(root: assetRoot)
        lastPlan = nil
        lastModule = nil
        selectedToken = 0
        return true
    }
    func firstPixel(_ token: UInt64) {
        lifecycle?.firstPixel(self, token: token)
        WidgetLink.publication?.publishAfterFirstPixel(resolver)
    }
    /// Refresh generic delivery facts after a composition-owned event.
    public func refreshDelivery() {
        for session in sessions { session.apply(session.runtime.deliverySync()) }
    }
    func handleCommand(_ name: String) -> Bool { lifecycle?.handleCommand(name, app: self) ?? false }

    /// A session of this app: one runtime, unbooted until `boot` or its view's first layout.
    /// Creates platform views: on iOS call from the application/scene/controller
    /// lifecycle, not top-level code before UIApplicationMain (LLP 1012's timing reduction).
    public func makeSession(delegate: ExactSessionDelegate? = nil, label: String = "") -> ExactSession {
        // An unnamed session takes the first `session-N` no live session has: the same at each launch that makes
        // its sessions in the same order, which a package keys what it keeps by (`ExactPackageContext.label`).
        let live = Set(sessionRefs.compactMap { $0.session?.label })
        let named = label.isEmpty ? (1...).lazy.map { "session-\($0)" }.first { !live.contains($0) }! : label
        let s = ExactSession(app: self, label: named)
        s.delegate = delegate; ModuleSeamLink.listenPush?(); ModuleSeamLink.listenHostEvents?() // before its packages can register or drain
        observeSharedStoreOnce()
        sessionRefs.append(WeakSession(s))
        sessionRefs.removeAll { $0.session == nil }
        return s
    }
    func forget(_ session: ExactSession) {
        replacements.destroyed(session)
        sessionRefs.removeAll { $0.session == nil || $0.session === session }
        ModuleSeamLink.sessionEnded?(session.label)
    }

    /// Connect to the app URL (LLP 1023 D1–D3): the envelope resolved, the
    /// plan fetched and verified, applied to every session, and the
    /// server's events subscribed so an edit re-fetches. Replaces a prior
    /// connection.
    public func connect(_ url: String) {
        disconnect()
        guard let open = PlanConnectionLink.open else { fputs("exact url: refused: this build links no plan connection: \(url)\n", stderr); return }
        connection = open(self, url)
    }

    /// Close the connection, with the generation it brought that waits.
    /// It is detached first: the lifecycle hears the drop and may connect again.
    public func disconnect() {
        guard let closing = connection else { return }
        connection = nil
        closing.close()
        replacements.withdraw(closing, "its connection closed")
    }

    /// The connection's page URL, when connected (what a deck's `//` source resolves against).
    public var connectedPage: URL? { connection?.page }
    /// The connection's status line for a dev menu, or nil.
    public var connectionStatus: String? { connection.map { "\($0.page)\($0.devStatus.map { " (\($0.said))" } ?? ($0.terminal != nil ? " (rebuild the host)" : $0.refused != nil ? " (edit not applied)" : replacements.reason(after: 1).map { " (held: \($0))" } ?? " (live)"))" } }
    /// Re-resolve the connection (the menu's Reload); the native program stays pinned.
    public func reloadConnection() { connection?.reload() }

    /// A plan is one app generation: every session accepts before any swaps.
    /// It waits for marked text unless AppKit can keep its editor. It also
    /// waits for a press, a gesture, module preparation or requests in flight (LLP
    /// 1029.000.002 D9): the app keeps it, applies it at the first turn
    /// without one, and `lifecycle` hears how it ended.
    @discardableResult
    public func apply(_ bytes: Data, label: String = "plan") -> ExactApplyResult {
        applyTogether(bytes, label: label, resolver: resolver, token: 0, commit: { true })
    }

    /// Every session accepts before the durable commit. Its callback runs on
    /// main while the runtime owner holds replies; it cannot reenter a runtime.
    @discardableResult
    public func applyGeneration(_ candidate: ExactGeneration, label: String = "generation", commit: @escaping () -> Bool) -> ExactApplyResult {
        applyTogether(candidate.plan, label: label, resolver: candidate.assets, token: candidate.token, module: candidate.module, commit: commit)
    }

    /// Prepare and commit in every session now (`applyTogether` holds it first).
    func commitTogether(_ bytes: Data, label: String, resolver candidateResolver: AssetResolver, token: UInt64, identity: String?, module: ExactModule?, letGo: Bool, heldFields: (Set<ObjectIdentifier>) -> Void, commit: () -> Bool) -> ExactApplyResult {
        guard !transaction else { return .refused("a replacement is already committing") }
        let module = module ?? lastModule
        let participants = sessions.filter { $0.state != .destroyed }
        // Validate a staged plan without starting a hidden runner's requests.
        if participants.isEmpty {
            let validator = ExactSession(app: self, label: "")
            defer { validator.destroy() }
            guard validator.prepare(bytes, resolver: candidateResolver, token: token, module: module, size: CGSize(width: 1, height: 1), letGo: letGo) != nil else { return .refused(validator.preparationError ?? "the plan was not prepared") }
            validator.runtime.discardPlan()
        }
        guard let prepared = prepareGeneration(participants, prepare: { session in
            session.prepare(bytes, resolver: candidateResolver, token: token, module: module, letGo: letGo)
        }) else {
            let pending = participants.contains { $0.modulePending || $0.requestsPending }
            let requests = participants.contains { $0.requestsPending }
            for session in participants { session.runtime.discardPlan() }
            return pending ? .held(requests ? "requests" : "module") : .refused(participants.lazy.compactMap(\.preparationError).first ?? "the plan was not prepared")
        }
        let displaced = Set(prepared.flatMap { $0.1.displacedCompositions })
        if !displaced.isEmpty {
            for session in participants { session.runtime.discardPlan() }
            heldFields(displaced)
            return .held("composition")
        }
        let surfaces = SurfacesLink.installed
        let shaderSources = surfaces?.shadersLoaded == true ? candidateResolver.shaderSources() : nil
        let shadersAccepted = shaderSources.map { surfaces?.acceptsShaders($0) == true } ?? true
        guard candidateResolver.refusal == nil, shadersAccepted else {
            for (session, _) in prepared { session.runtime.discardPlan() }
            return .refused(candidateResolver.refusal ?? "shader preparation failed")
        }
        for (session, candidate) in prepared { session.configureCommit(candidate) }
        transaction = true
        let result = Runtime.commitTogether(prepared.map { $0.0.runtime }, commit: commit)
        guard let committed = result.batches else {
            transaction = false
            for (session, _) in prepared { session.cancelCommit() }
            return result.pending ? .held(result.requests ? "requests" : "module") : .refused("durable commit refused")
        }
        let batches = zip(prepared, committed).map { pair, batch in (pair.0, pair.0.commit(pair.1, batch: batch), pair.1.assetChanges) }
        resolver = candidateResolver
        #if EXACT_WIDGET_GALLERY
        NotificationCenter.default.post(name: Notification.Name("ExactWidgetGeneration"), object: self)
        #endif
        devGeneration = identity
        lastPlan = bytes
        lastModule = module
        selectedToken = token
        if let shaderSources { surfaces?.replaceShaders(shaderSources) }
        for (session, _, _) in batches { session.awaitingTree = true; session.runtime.held = true } // each report waits for its own tree: one tree may retint the window; each runtime held till its own reset ends (ResetGate)
        MainActor.assumeIsolated { HeldState.swap() } // the hold let go unsaid before the old tree goes, real input none till after (HeldState.swift)
        for (session, batch, assets) in batches { session.presentCommitted(batch, label: label, assetChanges: assets) }
        for session in participants { session.apply(session.runtime.deliverySync()) }
        MainActor.assumeIsolated { HeldState.swapping = false }
        rehold()
        transaction = false
        let callbacks = notifications
        notifications = []
        for callback in callbacks { callback() }
        return .applied
    }

    /// A local asset as pinned bytes, verified before any native consumer uses it.
    func assetBytes(_ name: String) -> Data? { resolver.bytes(name) }
    func bundledAsset(_ name: String) -> URL? { resolver.bundledURL(name) }

    /// Path-only native consumers receive a private materialization of those
    /// same pinned bytes; removed names never reach the embedded directory.
    public func resolveAsset(_ name: String) -> URL? { resolver.url(name) }

    /// Explicit session replacement invalidates the connection's claim that
    /// every session still runs its last accepted complete generation.
    func invalidateDevGeneration() { devGeneration = nil }

}

package struct WeakSession {
    package weak var session: ExactSession?
    package init(_ s: ExactSession) { session = s }
}

/// One runner, one plan, one clock (LLP 1031 D1).
public final class ExactSession {
    var budgetWarning: String?
    /// The person's act whose dispatches are being made (`PersonActs.swift`).
    var currentAct: PersonAct?
    public enum State: Equatable {
        case created
        case ready
        case failed(String)
        case destroyed
    }

    public let app: ExactApp
    /// A host-owned name the agent carrier routes by (D9) and logs carry.
    public let label: String
    package let notificationOwnerID: String
    /// Under the agent the session's own pasteboard, which `copyText` and @exact/clipboard write, registered for
    /// removal when the session is made, so a process that exits removes it too (AgentPasteboard.swift).
    package let agentPasteboard: String?
    public weak var delegate: ExactSessionDelegate?
    /// The targets native code registered by name (LLP 1123 D9), each held weakly, and the last generation one
    /// took, which no later registration of any name falls below (`ExactNativeTarget`).
    let nativeTargets = NSMapTable<NSString, AnyObject>.strongToWeakObjects()
    var nativeTargetGeneration: UInt64 = 0
    public private(set) var state: State = .created {
        didSet { if state != oldValue { let changed = state; app.deliver { [weak self] in guard let self else { return }; delegate?.exactSession(self, didChange: changed) } } }
    }
    /// The agent's session generation, advanced by each accepted boot or replacement.
    /// A callback from an older generation is dropped.
    public var generation: Int { runtime.completionLease.generation }
    let storeRefresh = SessionStoreRefresh()
    public internal(set) var windowState = [String: String]()
    /// Whether the plan keeps `persist window` state, even while every value rests unstored (LLP 1018 D2).
    public internal(set) var keepsWindowState = false
    public var windowStateDidChange: (() -> Void)?
    var activatedGeneration: Int?
    /// The generation whose deferred data has activated (or failed to): the
    /// agent's `clock data` waits for it before a test's first step.
    package var dataGeneration: Int?
    package var dataActivated: Bool { dataGeneration == generation }
    var pendingActivation: (generation: Int, token: UInt64)? // retried on the session's wake
    /// The generation whose data source `prepareData` or `evaluateFromDraw` activated on the owner, and which generation is preparing it.
    package var preparedGeneration: Int?; var preparingGeneration: Int?; var activatedWithoutView = false
    var canvasesHeld = false // a canvas start held for what follows the draw's evaluation (`loadCanvases`)
    var nativesOpened: Int? // the generation whose native views may attach (LLP 1024 D3)
    private(set) var updateToken: UInt64 = 0; var receipt: DrawReceipt?
    package let core: SessionCore
    package var runtime: Runtime { core.runtime }
    /// This session's file roots, captured outside a native module callback.
    package var appFileRoots: [String: String] = [:]
    package let rasters = ImageLink.makeLoader?()
    package let frameHealth = FrameHealthLink.make?() ?? NoFrameHealth()
    #if os(macOS)
    lazy var regions: any ContentRegionHosting = ContentRegionLink.make?(self) ?? NoContentRegions()
    package weak var frameHealthContainer: NSView? // the developer menu's place for the card (`DevMenu.install`)
    #endif
    package internal(set) var text: TextEngine { get { core.text } set { core.text = newValue } }
    let fieldChrome = FieldChromeCache()
    let buttonMeasurements = ButtonMeasureCache(), segmentedMeasurements = SegmentedMeasureCache()
    package let presenter: Presenter
    var launchLocation: String? // a pre-boot `openURL`'s location, until the first frame (LaunchURL.swift)
    /// Where this launch opened (`openStartLocation`, `openIncoming`, the routes' `launch=`); nil when nothing gave a location.
    package internal(set) var openedAt: OpenedAt?
    var seenNavigationEntries: Set<UInt64>?
    /// When work last ended (`workEnded`), on the `CACurrentMediaTime` clock: a metric's ledger read is no earlier (`ExactLaunch.readLedger`).
    var workEndedAt = 0.0, activeApply: UInt64? = nil, nextApply: UInt64 = 0
    var pendingLaunchLocations: [String] = []
    package var openPanel: ((_ location: String, _ window: String) -> Void)?
    /// A link’s target window (LLP 1030.004 D1). Settings uses `resume` to reopen at its last location.
    public var openWindow: ((_ location: String, _ window: String, _ resume: Bool) -> Void)?
    var heldModuleEvents: [String] = [] // module events before first pixel (SessionActivation.swift)
    var webMount: [String: String] = ExactEnv.appMetadata["ExactWebMount"] as? [String: String] ?? [:]
    var protocolHandlers: [[String: String]] = ExactEnv.appMetadata["ExactProtocolHandlers"] as? [[String: String]] ?? []
    private var textPressure: DispatchSourceMemoryPressure?
    package let canvases: Canvases
    let webviews: any WebHosting
    package let natives: any NativeModuleHosting = NativeModuleLink.make?() ?? NoNativeModule()
    /// The file and document pickers (LLP 1069.002, LLP 1069.010).
    lazy var picker: any FilePicking = PickerLink.make?(self) ?? NoPicker(session: self)
    var documentScopes: [URL] = [] // the documents this session minted, under their security scope until it ends (SessionDocuments.swift)
    /// The voice table's output (LLP 1096 D8); settable for tests.
    lazy var sound: any AudioOutputting = MediaLink.makeSound?(self) ?? NoAudioOutput()
    lazy var midi: any AudioOutputting = MediaLink.makeMIDI?(self) ?? NoAudioOutput()
    var activityOutput: (any ActivityOutputting)?
    package let frames: Frames
    /// A session's presented frames (LLP 1079 D3); a session the agent did not launch under its clock has one only
    /// while it records.
    package var sampler: FrameSampler?
    /// The agent holds the sampler's ring, from a launch under its clock: a recording's sampler is let go when the
    /// recording ends unless this holds it (`releaseSampler`).
    package var samplerHeld = false
    /// Where the last recording's trace was saved (`stopTrace`), for the developer menu's Record Frames.
    package var lastRecordedTrace: URL?
    var clockTimer: Timer?
    /// The runner deadline `clockTimer` fires for.
    var clockDue: Double?
    /// An advance of a deadline already due is running (`advanceIfDue`)
    var advancingDue = false
    var postsTimerAdvances = ExactEnv.postsLiveWork
    lazy var taskTimers = NativeTaskTimers(now: { [weak self] in self?.now() ?? 0 }, ready: { [weak self] in self?.deliverNativeTimer() })
    lazy var timerAdmissions = TimerAdmissions(session: self)
    /// The agent's clock (milliseconds) when the driver owns time; nil runs
    /// on the wall clock. Taking it over ends the first-frame rule (LLP
    /// 1003.001 D7): what waits for a frame starts there.
    public var clock: Double? {
        didSet {
            if (oldValue == nil) != (clock == nil) { frameHealth.clockChanged(virtual: clock != nil) }
            taskTimers.cancel(); timerAdmissions.takeover(); runtime.liveClock(clock == nil)
            if oldValue == nil, let at = clock { apply(runtime.startOnFrame(false, at: at)) }
            if oldValue != nil, clock == nil, state == .ready { apply(runtime.advance(now: now())) }
        }
    }
    /// The runner's soonest timer, from the last batch (absent without timers).
    var timerDue: Double?
    /// A data module's timer continuation an advance released is still out (the batch's `landing`).
    var timerLanding = false
    /// Background tasks (`mustFinish`, freeze close) and whether close/quit drain is active.
    let finishHold = FinishHold.platform()
    var freezeCloseHold = FinishHold.platform("closing a frozen page's sockets")
    public internal(set) var drainingForQuit = false
    #if canImport(UIKit)
    var flushingBackground = false, lastBackground = false
    #endif
    /// The view presenting this session, while one is mounted (D1).
    weak package var view: ExactView? { didSet { if view !== oldValue { natives.sessionViewChanged() } } }
    /// A plan file's bytes (`EXACT_PLAN`) that the first boot takes in place of the baked plan.
    package var launchPlan: Data?
    #if os(iOS) || os(tvOS)
    var systemDark = false
    var launchViewport: (plan: Data?, cover: Bool)?, launchWholeView: (plan: Data?, whole: Bool)?, launchPreboot: LaunchPreboot?
    #endif
    #if EXACT_AGENT
    /// This session's agent, once a carrier asked for it (`Agent.swift`).
    var agentBox: Agent?
    #endif
    /// Milliseconds from `main` to this session's first node draw and layout.
    public internal(set) var firstDrawMs: Double?
    public internal(set) var firstLayoutMs: Double?
    /// The first batch and its numbers, once booted (the smoke prints them).
    public private(set) var booted = false
    /// An asynchronous boot (`startPreboot`) has started reading the store and has not yet finished `finishBoot`.
    package var bootInFlight = false
    var atomIconRemeasurePending = false
    /// The plan `boot(plan:)` booted (a plan file's, not the library's), which `rebuild` applies again.
    private(set) var bootedPlan: Data?
    public private(set) var bootError: String?
    public private(set) var bootMs = 0.0
    public private(set) var rustMs = 0.0
    public private(set) var applyMs = 0.0
    /// The first batch's apply, part by part, in ms (`ApplyProfile`).
    public private(set) var applyParts: [String: Double] = [:]
    /// Commands from the batch being applied, delivered after it (D2).
    var pendingCommands: [(String, [Any], UInt32?)] = []
    /// The ids the batch being applied asks `scrollIntoView` of (LLP 1070.000 §15: they win over the end-follow).
    var pendingElementScrolls: [String] { pendingCommands.compactMap { $0.0 == "scrollIntoView" ? $0.1.first as? String : nil } }
    private(set) var applying = false { didSet { releaseWaitingFirings() } }
    /// The chain of covers corrections the work running belongs to (`CoversChain`): work asked in one
    /// runs in it, at once or queued; a batch the owner publishes lands in none
    private(set) package var coversCause: AnyObject?
    // @ref LLP 1072 §3 — a collection slice built on the owner thread. While
    // one is in flight, work that would wait behind it on the owner (a
    // frame's tick, a timer, a reply, an intrinsic size, a report) waits on
    // main instead, and runs after the slice lands, in order.
    package private(set) var fillInFlight = false { didSet { releaseWaitingFirings() } }
    typealias IdleWork = (views: Int?, work: () -> Void, cancelled: (() -> Void)?, cause: AnyObject?)
    /// Work waiting for a slice or a batch to finish, in request order. A stale slice releases its work next turn.
    var afterFill: [IdleWork] = [], draining = false, idleScheduled = false, outside: [() -> Void] = [], callingOut = false
    /// A slice's batch is applying, ahead of the work that waited for it
    var fillLanding = false
    private(set) var viewsEpoch = 0
    /// Native work that still prevents this session from settling
    var hostOutstanding: [String] {
        var out: [String] = []
        if fillInFlight || coversInFlight > 0 || coversLanding > 0 || !afterFill.isEmpty || presenter.collections.waitingForOwner { out.append("fill") }
        // Count a published batch only if it shows something new: one that shows nothing is not loading, nor is a hold it moves or an error it logs (LLP 1132 D5)
        if hasPublished({ !showsNothing($0) }) { out.append("published") }
        if stage != nil { out.append("staged") }
        if canvasInFlight || canvasOwed || presenter.canvas2d.loadingCount > 0 { out.append("canvas") }
        #if os(iOS)
        if (SvgLink.drawing?() ?? 0) > 0 { out.append("svgPicture") }
        #endif
        return out
    }
    /// What the owner committed without main waiting.
    enum Published { case fill(UInt32), tick, advance, canvas, notice, reply, covers(AnyObject?) }
    let published = PublishedBatches()
    package var tickInFlight = false { didSet { releaseWaitingFirings() } }
    var advanceInFlight = false { didSet { releaseWaitingFirings() } }
    private(set) var canvasInFlight = false { didSet { releaseWaitingFirings() } }
    var noticesInFlight = 0 { didSet { releaseWaitingFirings() } }
    var coversInFlight = 0 { didSet { releaseWaitingFirings() } }
    var coversLanding = 0
    var repliesInFlight = 0 { didSet { releaseWaitingFirings() } }
    var replySubmissions: [Double] = []
    /// Owner work main did not wait for, whose batches land before any made later (T4).
    var ownerInFlight: Bool { fillInFlight || tickInFlight || advanceInFlight || canvasInFlight || noticesInFlight > 0 || coversInFlight > 0 || repliesInFlight > 0 }
    /// Whether this generation's plan reads `onLine`, learned by a synchronous `tellPage`.
    var readsOnLineKnown: (generation: Int, value: Bool)?
    /// `prefer presented` under the agent, told again to each runner (LLP 1069.000 D6).
    var presentedHeld: Bool?
    var canvasOwed = false
    private var canvasAsked = false
    var landing = false // also the reveal's order barrier (`finishStage`)
    /// A large batch being prepared (`StagedApply.swift`), and the batches that wait their turn in the runtime's order (`order`).
    var stage: StagePlan?, pending: [PendingBatch] = []
    /// The newest batch applied, and the number of the newest with a commit, whose state a batch applied after it leaves
    /// (`followRunner`); and whether a batch is applying its own ops, so one made meanwhile (a callback's) waits for them (`order`).
    var newestApplied: Batch?, newestCommit: UInt64 = 0, insideApply = false
    /// Landing slices ahead of a batch already made: their appearance
    /// reports wait for it, so no batch made later applies before it.
    private(set) var holdingReports = false
    /// Slices build off main on iOS unless the agent drives the app, or
    /// `EXACT_FILL_SYNC=1` asks for the synchronous path (LLP 1072 T12).
    /// macOS follows once physical scrolling there is measured (stage 5).
    /// Read when a session wires itself; tests set it to drive the
    /// asynchronous path on macOS.
    #if os(iOS) || os(tvOS)
    nonisolated(unsafe) static var asyncFills = ExactEnv.postsLiveWork
    #else
    nonisolated(unsafe) static var asyncFills = false
    #endif
    package var isApplyingPresentation: Bool { applying }
    /// Owner work has published a batch the native hierarchy has yet to apply.
    package var hasStagedBatches: Bool { landing || stage != nil || !pending.isEmpty || hasPublished() }
    // Weak live gesture ownership only; no historical tokens or row registry.
    private let inputHolds = NSHashTable<SwipeHold>(options: [.weakMemory, .objectPointerPersonality])
    weak package var heightInputHold: DragInput?
    weak package var transformInputHold: DragInput?
    func trackInputHold(_ hold: SwipeHold) { inputHolds.add(hold) }
    func retireInputHold(_ hold: SwipeHold) { inputHolds.remove(hold) }
    var pendingSurfaceRecords: [(Runtime) -> Batch] = []
    var pendingSurfaceWork: [([String: Any], Int)] = []
    private var pendingApplyCallbacks: [(epoch: Int, landed: (() -> Void)?, dropped: (() -> Void)?)] = []
    var pendingShareAcks: [([String: Any], SessionLease)] = []
    /// Authentication sessions this session opened (`Auth.swift`, LLP 1069.006).
    let authSessions = AuthSessions(); package let keyboardGeometry = KeyboardGeometryState()

    /// Live sessions by handle: what a wake looks up (a stranger's is dropped).
    nonisolated(unsafe) static var live: [ExactRuntime: WeakSession] = [:]
    private var preferenceObservers: [NSObjectProtocol] = [], pageObservers: [NSObjectProtocol] = [], placeObservers: [(NotificationCenter, NSObjectProtocol)] = []
    var leaveObserver: NSObjectProtocol?; package var shareInboxObserver: NSObjectProtocol?
    #if os(macOS)
    private var colorObserver: NSObjectProtocol?
    #endif

    init(app: ExactApp, label: String, launchPlace: LaunchPlace = LaunchPlace()) {
        let owner = UUID().uuidString
        notificationOwnerID = owner; agentPasteboard = AgentPasteboard.name(owner)
        self.launchPlace = launchPlace
        self.app = app
        self.label = label
        let runtime = Runtime()
        runtime.useNativeTimers(true)
        LocalNetworkFact.install() // before the first boot reads the fact (LLP 1133.036 D8)
        if ModuleSeamLink.activitiesPackaged?() == true { runtime.linkActivities() }
        // Motion starts at the first frame that shows it, until an agent owns the clock (LLP 1003.001 D7).
        if !ExactEnv.agentFreezes { _ = runtime.startOnFrame(true, at: 0) }
        core = SessionCore(runtime: runtime, text: TextEngine.pair(resolve: { [weak app] source in app?.resolveAsset(source) }, read: { [weak app] source in app?.assetBytes(source) },
                               bundled: { [weak app] source in app?.bundledAsset(source) }))
        presenter = Presenter()
        canvases = SurfacesLink.installed?.canvases() ?? NoCanvases()
        webviews = MediaLink.makeWeb?() ?? NoWebViews()
        frames = Frames()
        presenter.session = self; RowReuse.adopt(self)
        runtime.marksAct = { [unowned self] in marksAct }
        #if os(iOS)
        let flatNodes = ProcessInfo.processInfo.environment["EXACT_FLAT_NODES"] != "0"
        #else
        let flatNodes = false
        #endif
        runtime.setLaunchModes(flatNodes: flatNodes)
        canvases.session = self
        webviews.session = self
        natives.session = self
        frames.session = self
        sampler = FrameSampler.fromBoot(self)
        samplerHeld = sampler != nil
        frameHealth.attach(self)
        core.measure(with: text)
        installControlText()
        // LLP 1056 D8, D9: Canvas 2D measures with this engine, draws the
        // handles this session decodes and backs at the display's scale (D4).
        presenter.canvas2d.textEngine = { [weak self] in self?.text }
        presenter.canvas2d.assetBytes = { [weak app] in app?.assetBytes($0) }
        presenter.canvas2d.onReplayEnded = { [weak self] showed in self?.workEnded(changedScreen: showed) }
        #if canImport(UIKit)
        let scale = presenter.viewport.traitCollection.displayScale
        #else
        let scale = devicePixelScale
        #endif
        SurfacesLink.installed?.wire(self, scale: max(1, scale))
        ExactSession.live[runtime.rt] = WeakSession(self)
        runtime.setWake(ExactSession.wake, ctx: UnsafeMutableRawPointer(bitPattern: UInt(runtime.rt)))
        natives.installAppModule()
        let pressure = DispatchSource.makeMemoryPressureSource(eventMask: [.warning, .critical], queue: .main)
        pressure.setEventHandler { [weak self] in
            guard let self else { return }
            text.dropCold(); presenter.dropColdTextRasters()
            // The measurer's shaped text is the owner's to drop (LLP 1072 §8.4).
            if let m = text.measurer { Owner.shared.post { m.dropCold() } }
        }
        pressure.resume(); textPressure = pressure
        wire()
        preferenceObservers = DisplayPreferences.observe { [weak self] in self?.tellPreferencesSoon() }
        pageObservers = PageFacts.observe { [weak self] in self?.tellPageSoon() }
        placeObservers = observePlace()
        #if os(macOS)
        // @ref LLP 1095 D5 — the accent or another system colour changed:
        // what was resolved goes, the report is made again, and every view
        // applies its colours again.
        colorObserver = NotificationCenter.default.addObserver(forName: NSColor.systemColorsDidChangeNotification, object: nil, queue: .main) { [weak self] _ in
            guard let self, state != .destroyed else { return }
            controlTextChanged()
            SystemColor.invalidate()
            reportColors()
            presenter.systemColorsChanged()
        }
        #endif
    }

    deinit { destroy() }

    /// The live session behind a runtime handle, or nil for a stranger's.
    static package func session(for rt: ExactRuntime) -> ExactSession? { live[rt]?.session }

    private static let wake: ExactWakeFn = { ctx in
        let rt = ExactRuntime(UInt(bitPattern: ctx))
        DispatchQueue.main.async {
            guard let s = ExactSession.live[rt]?.session else { return }
            s.whenIdle { [weak s] in s?.pumpReplies(); s?.app.replacements.changed() } // a reply may end a requests hold
        }
    }

    /// The app's clock: what events, timers, motion, and canvases see.
    public func now() -> Double { clock ?? ExactEnv.wall() }

    /// Send a build-only slice to the owner; its batch comes back published.
    private func sendFill(_ view: UInt32, _ bytes: Data) {
        guard CoreExports.collectionFeedback != nil else { return } // no list family, no list to fill
        fillInFlight = true
        let preraster = fillTextPreraster(for: view)
        runtime.collectionFeedbackAsync(bytes, now: now()) { [weak self] batch in preraster?.start(batch); self?.publish(.fill(view), batch) }
    }

    /// The owed canvas draws, after this main-queue turn's calls and not
    /// waited for (LLP 1072 §8.5): main is not awake for a draw. A tick in
    /// flight draws in its own turn, so none is asked for meanwhile; its
    /// batch says whether one is still owed.
    func askCanvasDraw() {
        guard !drainingForQuit, let surfaces = SurfacesLink.installed, canvasOwed, !canvasAsked, !canvasInFlight else { return }
        canvasAsked = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            canvasAsked = false
            guard state != .destroyed, !drainingForQuit, canvasOwed, !canvasInFlight, !tickInFlight else { return }
            canvasInFlight = true
            surfaces.draw(runtime) { [weak self] completion in self?.publish(.canvas, completion) }
        }
    }

    /// Apply what the owner published and what waited (`pending`), merged
    /// in the order the runtime made them, per node (T4, T13: `nextLanding`),
    /// up to `limit`; true when what is left waits for a staged batch, whose
    /// reveal applies it. A batch made while it applies one waits its turn.
    @discardableResult func landFill(before limit: UInt64 = .max) -> Bool {
        // Re-entry: the running loop lands every slice published meanwhile before its limit, and what comes after
        // lands in a turn of its own (`claimDrain`, below)
        guard !landing else { return false }
        cancelDeferredFillLanding(); landing = true
        // A slice, tick or reply the owner published is no part of the covers correction that lands it
        let cause = coversCause; coversCause = nil; defer { coversCause = cause }
        // A reply the slices released (`afterFill`) may have left a deadline
        // due: it advances once they have landed, unless a batch waits on them.
        // Sizes measured as they applied are reported as it ends, whether its last batch applied or was skipped (`reportMeasured`).
        defer { landing = false; runWaitingWork(); if !applying { reportMeasured() }; workEnded(); if !holdingReports { advanceIfDue() } }
        while true {
            let first = min(published.earliest ?? limit, limit)
            if let index = nextLanding(before: first) {
                land(pending.remove(at: index))
            } else if first < limit, let next = published.next() {
                takePublished(next)
            } else { break }
        }
        // What was made after the batch being applied lands after it, in a turn of its own.
        if published.claimDrain() { DispatchQueue.main.async { [weak self] in self?.landPublished() } }
        // A batch a landing slice made (an autofocus's) waits for the one being applied, made before it.
        else if pending.contains(where: { $0.batch.sequence >= limit }) { DispatchQueue.main.async { [weak self] in self?.landFill() } }
        return pending.contains { $0.batch.sequence < limit }
    }

    /// A publication joins the order (`pending`), or is skipped: stale, held
    /// over a reset, or changing nothing.
    private func takePublished(_ next: PublishedBatches.Item) {
        let completion = next.completion
        let began = CACurrentMediaTime()
        var submitted = 0.0
        switch next.kind {
        case .fill: fillInFlight = false; fillLanding = true
        case .tick: tickInFlight = false
        case .advance: advanceInFlight = false
        case .canvas: canvasInFlight = false
        case .notice: noticesInFlight -= 1
        case .covers: coversInFlight -= 1; coversLanding += 1
        case .reply: submitted = retireReply()
        }
        let stale = { [unowned self] in
            if case .reply = next.kind { retryActivation(generation: completion.lease.generation) }
            if case .fill(let view) = next.kind { landedFill(view, stale: true) }
            if case .covers = next.kind { landedCovers(stale: true) }
        }
        guard runtime.accepts(completion.lease) else { return stale() }
        if completion.batch.held { if case .fill(let view) = next.kind { landedFill(view, stale: true) } else if case .covers = next.kind { landedCovers(stale: true) }; return }
        frameHealth.expireCapture(at: began)
        var batch = completion.batch
        if batch.frameWorkTiming != nil { batch.frameWorkTiming?.landed = began }
        let finished = { [unowned self] in
            if case .tick = next.kind { frameHealth.landed(FrameHealthLink.tick, at: CACurrentMediaTime()) } else if case .advance = next.kind { frameHealth.landed(FrameHealthLink.advance, at: CACurrentMediaTime()) }
            frameHealth.present()
        }
        let landed = { [unowned self] in
            #if DEBUG
            onLandForTests?(next.kind, batch)
            #endif
            finished()
            if case .reply = next.kind {
                sampler?.replyPump(main: submitted + (CACurrentMediaTime() - began) * 1000)
                retryActivation(generation: completion.lease.generation)
            }
            if canvasOwed { askCanvasDraw() }
            if case .fill(let view) = next.kind { landedFill(view, elapsed: CACurrentMediaTime() - began) } else if case .covers = next.kind { landedCovers() }
        }
        takeEventResults(&batch)
        guard let presentation = presentation(for: batch, published: next.kind) else { logSkipped(batch); return landed() }
        var entry = PendingBatch(batch: batch, presentation: presentation, landed: landed, dropped: { finished(); stale() })
        if case .covers(let cause) = next.kind { entry.cause = cause }
        wait(entry)
    }

    private func landedFill(_ view: UInt32, stale: Bool = false, elapsed: TimeInterval = 0) {
        fillLanding = false
        let added = state != .destroyed ? presenter.collections.landed(view, at: ProcessInfo.processInfo.systemUptime) : 0
        #if os(iOS) || os(tvOS)
        if !stale, added > 0, elapsed > 0 { presenter.scrollPump.recordFillCost(view, seconds: elapsed, rows: added) }
        #endif
        guard stale else { return runWaitingWork() }
        scheduleWaitingWork()
    }

    /// Every session as a carrier's request reads it (`drainForRead`).
    static func drainAll() { for weak in live.values { weak.session?.drainForRead() } }

    /// Work that every session counts ended: the last SVG picture in flight (`hostOutstanding`).
    package static func workEndedEverywhere(changedScreen: Bool = false) { for weak in live.values { weak.session?.workEnded(changedScreen: changedScreen) } }

    private func wire() {
        runtime.topLayer = { [weak self] in self?.presenter.openTopLayer ?? ([], nil, nil) }
        runtime.setInlineGeometry({ [weak self] id in self?.presenter.inlineFrame(id) },
                                  range: { [weak self] id, start, end in self?.presenter.rangeFrame(id, start: start, end: end) },
                                  metrics: { [weak self] id in self?.presenter.scrollMetrics(id) })
        if ExactSession.asyncFills {
            // @ref LLP 1072 §8.5 — main does not wait for a canvas's draw.
            SurfacesLink.installed?.deferDraws(runtime)
            presenter.collections.onFill = { [weak self] view, bytes in self?.sendFill(view, bytes) }
            presenter.collections.filling = { [weak self] in self?.fillInFlight ?? false }
            presenter.collections.drain = { [weak self] in self?.drainFill() }
        }
        presenter.collections.onFeedback = { [weak self] bytes in
            guard let self, state != .destroyed, CoreExports.collectionFeedback != nil else { return }
            let batch = runtime.collectionFeedback(bytes, now: now())
            // A report inside the built window commits nothing: while a list
            // moves that is most frames. Skip the presenter's finalization
            // pass for it, unless the clock or the motion it reports is news.
            if changesNothing(batch) && clockUnchanged(batch) { logSkipped(batch); return workEnded() }
            apply(batch)
        }
        presenter.onClose = { [unowned self] id in admit(id) { apply(runtime.closeEvent(id, now: now())) } }
        presenter.onCancel = { [unowned self] id in applyInput(runtime.cancel(id, now: now()), at: id) }
        presenter.onPress = { [unowned self] id in applyInput(runtime.press(id, held: presenter.pressHeld, at: presenter.pressPoint, input: presenter.pressInput, splitRow: pressSplitRow, now: now()), at: id) }
        // A text field's `input` and `change` carry the selection the edit
        // left, its `select` the one the person or a script made (x2apps
        // codeedit #2, `FieldSelections`).
        presenter.onChange = { [unowned self] id, value in admit(id) {
            let value = documentValue(id, value)
            applyInput(runtime.change(id, value, selection: presenter.fieldSelections.reported(id, value), now: now()))
        } }
        presenter.fieldSelections.onReplacement = { [unowned self] id, value, selection in admit(id) { apply(runtime.fieldEvent(id, 54, (presenter.fieldSelections.input(id) ?? FieldInput(inputType: "insertReplacementText", cancelable: false)).payload(value, selection), now: now())) } }
        wireFieldAndKeyEvents()
        presenter.fieldSelections.onSelect = { [unowned self] id, value, selection in admit(id) { apply(runtime.fieldSelect(id, value, selection, now: now())) } }
        // @ref LLP 1069.001 D4 — a toggle is HTML's `input` then `change`,
        // each where the node hears it.
        presenter.onChecked = { [unowned self] id, on in admit(id) {
            let handlers = presenter.views[id]?.handlers ?? []
            if handlers.contains("input") { applyInput(runtime.checked(id, on, commit: false, now: now())) }
            if handlers.contains("change") { applyInput(runtime.checked(id, on, commit: true, now: now())) }
        } }
        presenter.onControlValue = { [unowned self] id, value, input, change in admit(id) {
            let handlers = presenter.views[id]?.handlers ?? []
            if input, handlers.contains("input") { applyInput(runtime.input(id, value, now: now())) }
            if change, handlers.contains("change") { applyInput(runtime.change(id, presenter.controls.committedValue(id) ?? value, now: now())) }
        } }
        presenter.selectOptions = { [unowned self] id in runtime.selectOptions(id) }
        presenter.controls.radioGroup = { [unowned self] id in runtime.radioGroup(id) }
        presenter.controls.roleKeys = { [unowned self] id, key, focused in runtime.roleKeys(id, key: key, focused: focused) }
        presenter.buttonFace = { [unowned self] id in runtime.buttonFace(id) }
        presenter.onIntrinsic = { [unowned self] sizes in if !sizes.isEmpty { whenIdle(bound: true) { [unowned self] in applyUnlessEmpty(runtime.intrinsics(sizes)) } } }
        // @ref LLP 1075.003 §3.5, Q3 (c) — what a bar covers reaches layout as an intrinsic
        // size does, on AppKit too (LLP 1115.002 D8.1); the hatches replay once the module connects.
        presenter.onCovers = { [unowned self] covers in tellCovers(covers) }
        presenter.onResizeBox = { [unowned self] id, width, height in
            whenIdle(bound: true) { [unowned self] in admit(id) { applyUnlessEmpty(runtime.resizeBox(id, width: width, height: height)) } }
        }
        #if os(iOS) || os(tvOS)
        natives.onHatchesConnected = { [weak self] in
            self?.presenter.navigation.replayHatches()
            self?.presenter.elements.replay()
        }
        #else
        natives.onHatchesConnected = { [weak self] in
            self?.presenter.elements.replay()
            self?.presenter.toolbar.hatchToolbar()
        }
        #endif
        presenter.onHover = { [unowned self] id, over in applyInput(runtime.hover(id, over: over, now: now()), at: id) }
        presenter.onFocus = { [unowned self] id in admit(id) { apply(runtime.focus(id, now: now())) } }
        presenter.onBlur = { [unowned self] id in admit(id) { apply(runtime.blur(id, now: now())) } }
        presenter.onFocusEvent = { [unowned self] id, kind, target, related, within in admit(id) {
            apply(runtime.focusEvent(id, entering: kind == "focusin", target: target, related: related, within: within, now: now()))
        } }
        presenter.onContextmenu = { [unowned self] id in applyInput(runtime.contextmenu(id, now: now()), at: id) }
        presenter.onSwiperight = { [unowned self] id in applyInput(runtime.swipe(id, .right, now: now()), at: id) }
        presenter.onRefresh = { [unowned self] id in applyInput(runtime.refresh(id, now: now()), at: id) }
        presenter.onPan = { [unowned self] id, dx, dy in applyInput(runtime.pan(id, dx: dx, dy: dy, now: now()), at: id) }
        presenter.onPanRelease = { [unowned self] id, vx, vy in applyInput(runtime.panRelease(id, vx: vx, vy: vy, now: now()), at: id) }
        presenter.onPanSample = { [unowned self] first, x, y, t in runtime.panSample(first: first, x: x, y: y, t: t) }
        presenter.panVelocity = { [unowned self] t in runtime.panVelocity(at: t) }
        presenter.onScroll = { [unowned self] id, metrics in admit(id) { applyUnlessEmpty(runtime.scroll(id, metrics: metrics, now: now()), scrolled: true) } }
        presenter.onScrollend = { [unowned self] id in admit(id) { applyUnlessEmpty(runtime.scrollend(id, now: now())) } }
        presenter.onScrollDrag = { [unowned self] id, end in admit(id) { applyUnlessEmpty(end.map { runtime.scrolldragend(id, velocity: $0.velocity, target: $0.target, now: now()) } ?? runtime.scrolldragstart(id, now: now())) } }
        presenter.onScrolled = { [unowned self] id, left, top in admit(id) {
            #if os(iOS) || os(tvOS)
            runtime.scrolled(id, left: left, top: top, observing: presenter.intersectionsMove(in: id))
            #else
            runtime.scrolled(id, left: left, top: top)
            #endif
            timelineScrolled(id, left: left, top: top)
        } }
        #if canImport(AppKit)
        presenter.onListIndex = { [unowned self] id, key in runtime.listIndex(id, key: key) }
        presenter.onListText = { [unowned self] id, first, last in runtime.listText(id, first: first, last: last) }
        #endif
        presenter.onDblclick = { [unowned self] id in applyInput(runtime.dblclick(id, now: now()), at: id) }
        presenter.onPointer = { [unowned self] id, kind, sample in applyInput(runtime.pointer(id, kind, sample, now: now()), at: id) }
        presenter.onSubmit = { [unowned self] id in applyInput(runtime.submit(id, now: now()), at: id) }
        presenter.onLoad = { [unowned self] id in admit(id) { apply(runtime.load(id, now: now())) } }
        presenter.onMessage = { [unowned self] id, value in admit(id) { apply(runtime.message(id, value, now: now())) } }
        presenter.onClipboard = { [unowned self] id, kind, text in admit(id) {
            if kind == 50 { apply(runtime.clipboard(id, kind, text, now: now())) }
            else { applyInput(runtime.clipboard(id, kind, text, now: now()), unlessEmpty: kind == 37) }
        } } // 37 is `wheel`. 50 is a popover's `toggle`, which an app's command fires too.
        presenter.onDrop = { [unowned self] id, line in deliverDrop(id, line) }
        presenter.onSelectionChange = { [unowned self] id, text, start, end, rects in admit(id) {
            apply(runtime.selectionChange(id, text, start: start, end: end, rects: rects, now: now()))
        } }
        // Commands are queued here and delivered once the batch is applied
        // (D2): a delegate then runs against a settled tree.
        presenter.onCommand = { [unowned self] name, args, source in pendingCommands.append((name, args, source)) }
    }

    @discardableResult
    func boot(size: CGSize?, fallbackSize: (() -> CGSize)?) -> Batch {
        if booted, let plan = app.lastPlan { return reloadSelectedPlan(plan, size: size) }
        if let held = restartAfterTransition(size: size) { return held }
        app.replacements.supersedeSessionBoot(for: self)
        var size = targetViewportSize(size)
        if !booted, let plan = launchPlan {
            launchPlan = nil
            return boot(plan: plan, size: size)
        }
        let t = CACurrentMediaTime()
        ApplyProfile.begin(); ExactLaunch.shared.bootEntered(self)
        openStartLocation()
        primePreferences()
        primeTime(); shareHost.claimCold(self)  // `prepare` primes again; the fallback boot reads this
        if let bytes = app.lastPlan {
            // A selected launch can crash in runner/font/asset preparation.
            // Record the attempt first; an integrity refusal clears it below.
            if app.selectedToken != 0 { app.lifecycle?.generationStarted(app, token: app.selectedToken) }
            while let candidate = prepare(bytes, resolver: app.resolver, token: app.selectedToken, module: app.lastModule, size: size) {
                if let batch = commit(candidate) {
                    presentCommitted(batch, label: "selected")
                    _ = ApplyProfile.end() // only the baked boot's first batch is profiled
                    return batch
                }
                guard modulePending, !requestsPending else { break }
                size = fallbackSize?() ?? size // a newer window or fold report: refit the same generation
            }
            let reason = app.resolver.refusal ?? "initial plan refused"
            if !app.fallBackFromInitial(reason: reason) {
                return finishBoot(Batch(ops: [], timers: false, motion: false, clock: nil, error: reason), started: t)
            }
            size = fallbackSize?() ?? size
        }
        let cp = text.checkpoint()
        if booted { text.clearAllEditorReveals() }
        runtime.setProfileResolver(app.resolver)
        let batch = runtime.boot(width: size.width, height: size.height)
        if batch.error == nil { committedViewportSize = size } else { text.restore(cp) }
        return finishBoot(batch, started: t)
    }

    /// Boot from plan bytes as the first boot (a fixture, `EXACT_PLAN`).
    @discardableResult
    public func boot(plan bytes: Data, size: CGSize) -> Batch {
        if let held = restartAfterTransition(plan: bytes, size: size) { return held }
        app.replacements.supersedeSessionBoot(for: self)
        let size = targetViewportSize(size)
        bootedPlan = bytes
        let t = CACurrentMediaTime()
        ApplyProfile.begin(); ExactLaunch.shared.bootEntered(self)
        openStartLocation()
        primePreferences()
        primeTime(); shareHost.claimCold(self)
        let cp = text.checkpoint()
        if booted { text.clearAllEditorReveals() }
        runtime.setProfileResolver(app.resolver)
        let batch = runtime.bootPlan(bytes, width: size.width, height: size.height)
        if batch.error == nil { committedViewportSize = size; updateToken = 0; app.invalidateDevGeneration() }
        if batch.error != nil { text.restore(cp) }
        return finishBoot(batch, started: t)
    }
    func finishBoot(_ batch: Batch, started: Double) -> Batch {
        rustMs = (CACurrentMediaTime() - started) * 1000
        ExactEnv.stamp("runner + layout")
        let tApply = CACurrentMediaTime()
        let restart = booted
        if batch.error == nil {
            sampler?.reset(); frameHealth.reset() // a new runner numbers its transactions afresh (LLP 1079 D3)
            // A fresh boot over a running app (the dev menu's reload from the baked plan) starts the views over; the library already replaced its host.
            routerOp = nil; routerBeneath = nil; routerRevision = 0
            notificationHost.replaceBackgroundActions(self)
            if restart { awaitingTree = true; resetHeld(); viewsEpoch += 1; forgetAppearances(); presenter.launchAutofocusReleased = false; shareHost.reconcileAfterBoot(self) } // a fresh boot's autofocus waits again
            booted = true; app.buildSessionBooted(self)
            if runtime.launchNamed { openedAt = .named }
            text.commitFonts()
            appFileRoots = AppFiles.learn(runtime) // before the first frame's `app:/` images load (LLP 1069.002 D7)
            if restart { resetActivationForReplacement() }
        }
        if !ApplyProfile.on { ApplyProfile.begin() }; ApplyProfile.add("runner", since: started)
        apply(batch); applyParts = ApplyProfile.end()
        if batch.error == nil { finishWindowState(batch) }
        treeIsIn()
        if batch.error == nil { tellTime(); refuseUnheardLaunch(); ExactLaunch.shared.treeApplied(self, path: "baked") }
        // A fresh runner must receive the view's current viewport and insets.
        if batch.error == nil { keyboardGeometryRebooted(); view?.rebooted() }
        // Pictures decoded while the boot applied paint in its first frame.
        if batch.error == nil { rasters?.bootPass() }
        applyMs = (CACurrentMediaTime() - tApply) * 1000
        bootMs = ExactEnv.wall()
        ExactEnv.stamp("first frame applied")
        let wasBootInFlight = bootInFlight
        bootInFlight = false
        bootError = batch.error
        state = batch.error.map(State.failed) ?? .ready
        if batch.error == nil { finishReplacementActivation(restart: restart, replacesTree: false) }
        if wasBootInFlight { app.sessionBootSettled() }
        return batch
    }

    private(set) var modulePending = false, requestsPending = false
    private(set) var preparationError: String? // why the last preparation refused the plan
    /// A replacement holds autofocus while it applies the new tree.
    var autofocusHeld = false
    private var foundFocus = false, keptFocus: FocusPlace?

    func prepare(_ bytes: Data, resolver: AssetResolver, token: UInt64 = 0, module: ExactModule? = nil, size: CGSize? = nil, letGo: Bool = false) -> Prepared? {
        modulePending = false; requestsPending = false; preparationError = nil
        guard state != .destroyed else { return nil }
        if booted { drainFill() } // The candidate compares against the last fully presented tree.
        let module = module ?? app.lastModule
        runtime.setProfileResolver(resolver)
        defer { runtime.setProfileResolver(app.resolver) }
        let candidate = TextEngine.pair(resolve: { resolver.url($0) }, read: { resolver.bytes($0) }, bundled: { resolver.bundledURL($0) })
        core.measure(with: candidate)
        installControlText(on: candidate)
        let viewport = targetViewportSize(size)
        primeTime()
        let batch: Batch
        if let module { batch = runtime.prepareModule(bytes, module: module, token: token, width: viewport.width, height: viewport.height, letGo: letGo) }
        else { batch = runtime.preparePlan(bytes, width: viewport.width, height: viewport.height, token: token) }
        core.measure(with: text)
        installControlText()
        requestsPending = batch.requests; if batch.pending { modulePending = true; return nil }
        let assets = prepareAssets(batch, resolver: resolver)
        if let error = batch.error ?? resolver.refusal {
            runtime.discardPlan()
            if !batch.requests { fputs("exact: prepare refused: \(error)\n", stderr); preparationError = error }
            return nil
        }
        foundFocus = booted && presenter.focusedNode != nil; keptFocus = foundFocus && !batch.replacesTree ? presenter.focusPlace(tree: runtime.ask(exact_tree, "{}")) : nil
        return Prepared(text: candidate, resolver: resolver, token: token, viewportSize: viewport, assetChanges: assets, displacedCompositions: displacedCompositions(batch))
    }

    func commit(_ candidate: Prepared) -> Batch? {
        configureCommit(candidate)
        let result = Runtime.commitTogether([runtime], commit: { true })
        guard let batch = result.batches?.first else {
            modulePending = result.pending; requestsPending = result.requests
            cancelCommit(); return nil
        }
        return commit(candidate, batch: batch)
    }

    func configureCommit(_ candidate: Prepared) {
        runtime.setProfileResolver(candidate.resolver)
        core.measure(with: candidate.text)
        installControlText(on: candidate.text)
    }

    func cancelCommit() {
        runtime.discardPlan()
        runtime.setProfileResolver(app.resolver)
        core.measure(with: text)
        installControlText()
        taskTimers.resume()
    }

    func commit(_ candidate: Prepared, batch: Batch) -> Batch {
        precondition(batch.error == nil, "an accepted session candidate must remain commit-ready")
        text = candidate.text
        text.commitFonts()
        committedViewportSize = candidate.viewportSize
        updateToken = candidate.token
        notificationHost.replaceBackgroundActions(self)
        return batch
    }

    func presentCommitted(_ batch: Batch, label: String, assetChanges: [UInt32: Set<String>] = [:]) {
        showBudgetWarning(nil)
        routerOp = nil; routerBeneath = nil; routerRevision = 0
        let restart = booted, found = foundFocus, kept = keptFocus
        foundFocus = false; keptFocus = nil
        awaitingTree = true // the tint a reset gives back is reported with the new tree
        #if os(iOS) || os(tvOS)
        let scrolled = restart && !batch.replacesTree ? presenter.scrollOffsetsById() : [:] // the reset below drops them (ScrollCarryIOS.swift)
        #endif
        if batch.replacesTree { cancelStage(); runtime.held = false; presenter.segments.forgetReports() } else { resetHeld() }
        if restart { shareHost.reconcileAfterBoot(self) }
        viewsEpoch += 1
        forgetAppearances()
        booted = true; app.buildSessionBooted(self)
        app.lifecycle?.generationStarted(app, token: updateToken)
        autofocusHeld = restart
        sampler?.reset(); frameHealth.reset() // a new runner numbers its transactions afresh (LLP 1079 D3)
        appFileRoots = AppFiles.learn(runtime)
        resetActivationForReplacement()
        apply(batch)
        #if os(iOS) || os(tvOS)
        presenter.carryScrollOffsets(scrolled)
        #endif
        finishWindowState(batch)
        reloadAssets(assetChanges)
        treeIsIn()
        tellTime()
        refuseUnheardLaunch()
        ExactLaunch.shared.treeApplied(self, path: label)
        keyboardGeometryRebooted(); view?.rebooted()
        autofocusHeld = false
        if restart { presenter.restarted(foundFocus: found); if !batch.replacesTree, let kept { presenter.restoreFocus(kept, tree: runtime.ask(exact_tree, "{}")) } }
        let wasBootInFlight = bootInFlight
        bootInFlight = false
        state = .ready
        syncRetainedEditors()
        finishReplacementActivation(restart: restart, replacesTree: batch.replacesTree)
        if wasBootInFlight { app.sessionBootSettled() }
        if restart { fputs("reloaded \(label)\n", stderr) } // a launch generation's first boot is no reload
    }

    /// A batch into the presenter; frames and the clock follow it; its
    /// commands go to the delegate after it.
    /// @ref LLP 1038 D7/D11 — observation only; Swift never interprets slots.
    private(set) var routerOp: [String: Any]?
    package private(set) var routerRevision: UInt64 = 0
    var routerBeneath: (visit: UInt64, location: String)? // the router's top and where Back goes from it (`locationBeneath`)

    /// Run `work` in the chain of covers corrections `cause` (`coversCause`)
    package func inCoversChain(_ cause: AnyObject?, _ work: () -> Void) { let outer = coversCause; coversCause = cause; defer { coversCause = outer }; work() }

    /// Land earlier owner batches first (T4), then skip presentation if nothing changed.
    /// Native controls and the agent's animation clock can require a full `apply`.
    func applyUnlessEmptyNow(_ batch: Batch, presentation: PendingBatch.Presentation, scrolled: Bool, resized: Bool, beside plan: StagePlan?, barrier: Bool = false, landed: (() -> Void)? = nil, dropped: (() -> Void)? = nil) {
        guard !batch.busy, !batch.held else { dropped?(); return }
        guard !applying else { applyNow(batch, beside: plan, barrier: barrier, landed: landed, dropped: dropped); return }
        if !landing, ownerInFlight, hasPublished() {
            // What the slices leave owed is asked after this batch, as in `apply`.
            holdingReports = true; landFill(before: batch.sequence == 0 ? .max : batch.sequence); holdingReports = false
            guard state != .destroyed else { dropped?(); return }
            guard stage === plan else { return order(PendingBatch(batch: batch, presentation: presentation, scrolled: scrolled, resized: resized, barrier: barrier, landed: landed, dropped: dropped)) }
        }
        guard !fillInFlight, !tickInFlight, !advanceInFlight, !canvasInFlight, noticesInFlight == 0, coversInFlight == 0, changesNothing(batch) else { applyNow(batch, beside: plan, barrier: barrier, landed: landed, dropped: dropped); return }
        if presentation == .appKitEvent, !canSkipAppKitPresentation(batch) { return applyNow(batch, beside: plan, barrier: barrier, landed: landed, dropped: dropped) }
        // Its transactions are reported once (LLP 1079 D3): account for them, at no presentation cost.
        sampler?.batch(batch.seq, ms: 0); logSkipped(batch)
        if presentation == .unlessEmpty { relayStore(batch) }
        defer { if presentation == .appKitEvent { app.replacements.changed() } }
        followRunner(batch)
        // Fixed roots can emit no operations while their viewport changes.
        if resized {
            presenter.fitDocument()
            #if os(iOS) || os(tvOS)
            presenter.reachPageEdges()
            #endif
        }
        // What the pass did that a scroll moves (`scrolledWithoutPass`).
        if scrolled { presenter.scrolledWithoutPass() }; landed?()
        runWaitingWork()
        drainReports()
        workEnded()
        if !batch.refused && batch.error == nil { keyboardGeometry.retryPendingCommit(in: self) }
        if presentation == .appKitEvent { relayStore(batch) }
        advanceIfDue()
    }

    /// Reports laid-out control sizes after earlier owner batches land (LLP 1034 T4); an in-flight slice leaves the report to its landing.
    func reportMeasured() {
        guard !holdingReports, !landing, !(applying || fillInFlight) || !(ownerInFlight || hasPublished()) else { return }
        presenter.controls.reportMeasured()
    }

    /// The reports a landing holds back (`holdingReports`) until the batches made before them apply: the measured sizes, then the appearance's.
    private func drainReports() {
        reportMeasured()
        if colorsOwed, !holdingReports, !awaitingTree { colorsOwed = false; apply(runtime.reportColors(tint: SystemColor.appTint.flatMap { SystemColor.tintPair($0) })) }
        while !holdingReports, !pendingViewDark.isEmpty {
            let (id, dark) = pendingViewDark.removeFirst()
            let batch = runtime.viewScheme(id, dark: dark)
            // Appearance already changed natively; retain its transaction accounting without rescheduling.
            if !ownerInFlight, changesNothing(batch), clockUnchanged(batch) {
                sampler?.batch(batch.seq, ms: 0); logSkipped(batch)
                followRunner(batch)
            } else { apply(batch) }
        }
    }

    #if DEBUG
    var publishedDrainCountForTests: Int { published.scheduledDrains }
    var onLandForTests: ((Published, Batch) -> Void)?
    /// Tests: the reply pumps this session has asked for (`pumpReplies`).
    var replyPumpsForTests = 0
    /// Tests: a skipped batch's alerts and journal lines as `logSkipped` writes them.
    var onSkippedLogForTests: (([String], [String]) -> Void)?
    var onApplyForTests: ((Batch) -> Void)?
    /// Tests: a tick's slice the owner published, not yet landed.
    func publishTickForTests(_ batch: Batch) { var tick = batch; tick.clockWork = .tick; tickInFlight = true; publish(.tick, RuntimeCompletion(lease: runtime.completionLease, batch: tick)) }
    func holdFillForTests() { fillInFlight = true }
    func commitForTests() { runtime.completions.replace(); viewsEpoch += 1 }
    func publishFillForTests(_ view: UInt32, _ batch: Batch, lease: RuntimeLease) { fillInFlight = true; publish(.fill(view), RuntimeCompletion(lease: lease, batch: batch)) }
    func oweColorsForTests() { colorsOwed = true }
    #endif

    /// Batches that reached `applyNow` (`IdleTickTests` read it, and painted popovers keep their measures for one: `PositionArea.MeasureCache`), and the operations they carried.
    private(set) var appliedBatches = 0, appliedOps = 0
    var missingCapabilities: Set<String> = []

    /// `apply`'s work; `plan` is the stage the batch passes, if one is open.
    func applyNow(_ batch: Batch, beside plan: StagePlan? = nil, barrier: Bool = false, landed: (() -> Void)? = nil, dropped: (() -> Void)? = nil) {
        guard state != .destroyed, !batch.busy, !batch.held else { dropped?(); return }
        // What is made while it applies its own ops (a callback's batch, a report's) waits for them, then applies
        // before its tail in the same turn: a row and the cell it goes in commit together, in the run loop's transaction.
        // An explicit `CATransaction` begun with none open would commit at once; none was in UI Gallery or Shelf (iOS 27.1).
        let entering = !insideApply, startEpoch = viewsEpoch; insideApply = true
        var drained = !entering
        func drain() {
            guard !drained else { return }
            drained = true; insideApply = false
            if !landing, !pending.isEmpty { landFill() }
            runWaitingWork()
        }
        defer { drain() }
        #if os(iOS) || os(tvOS)
        MediaLink.audioSession?.beginPresentation()
        defer { MediaLink.audioSession?.endPresentation() }
        #endif
        defer { app.replacements.changed() }
        appliedBatches += 1; appliedOps += batch.ops.count
        // Land earlier owner slices first; ask what they leave owed after this batch (LLP 1034 T4).
        // At a reveal they came after it.
        if !applying, !landing, !presenter.revealsStage, ownerInFlight, hasPublished() {
            holdingReports = true; landFill(before: batch.sequence == 0 ? .max : batch.sequence); holdingReports = false
            guard state != .destroyed else { dropped?(); return }
            // A slice it landed staged: this batch, made after that slice, passes or waits (LLP 1072 T13).
            guard stage === plan else { return apply(batch, barrier: barrier, onLanded: landed, onDropped: dropped) }
        }
        let outputs = SessionBatchOps(batch.ops)
        if let revision = outputs.routers.last?.payload["revision"] as? String, let count = UInt64(revision) {
            routerRevision = count
        }
        if stages(batch, landed: landed, dropped: dropped) { return }
        #if DEBUG
        onApplyForTests?(batch)
        #endif
        let outermost = !applying
        // After the batch's own accounting below, which a later defer runs first
        defer { if outermost { advanceIfDue(); rasters?.readmitPictures() } }
        let applyToken = outermost ? beginApply() : nil; defer { if let applyToken { activeApply = applyToken.saved } }; applying = true
        // What applying it cost, with its transactions, for the next sampled frame (LLP 1079 D3), told to the sampler there was when it began while the session keeps it: a recording the batch starts makes a new one, and one it stops lets a production bake's go.
        let timed = sampler, began = CACurrentMediaTime()
        defer { if let timed, timed === sampler { timed.batch(batch.seq, ms: outermost ? (CACurrentMediaTime() - began) * 1000 : 0) }; reportAlerts(batch); logJournal(batch.journal); relayStore(batch) }
        defer { if outermost { frameHealth.recordApply(batch, began: began, session: self) } }
        if batch.facts { app.buildFactsMoved() } // the app's own `setMode` or `setRootFontSize` (LLP 1122 D4)
        if let must = batch.mustFinish { finishHold.moved(must) }; if let held = batch.deliveryHold { app.replacements.setSessionHold(self, held) }
        HostLog.capabilities(self, batch)
        if let beneath = batch.beneath { routerBeneath = beneath }
        for op in outputs.routers where op.payload["top"] != nil { routerOp = op.payload; presenter.armFragment(op.payload["activation"]); NavigationMarks.shared.routerChanged(self, payload: op.payload, input: batch.input) } // a scroll to its fragment, which the runner's `scrollToFragment` makes (LLP 1153 D5)
        // @ref LLP 1048.003 D1 — the head's title, for the app that owns the chrome.
        for op in outputs.titles {
            presenter.headTitle(op.title)
            #if os(macOS)
            presenter.headEdited(op.edited ?? false)
            #endif
        }
        #if os(macOS)
        regions.prepare(batch)
        #endif
        for op in outputs.activities {
            if activityOutput == nil { activityOutput = ModuleSeamLink.makeActivities?(self) }
            activityOutput?.enqueue(op.payload)
        }
        for op in outputs.surfaces where !drainingForQuit { pendingSurfaceWork.append((op.payload, generation)) }
        if !ExactEnv.agentMode, !drainingForQuit { for op in outputs.audio { if op.op == .sound { sound.apply(op.payload) } else { midi.apply(op.payload) } } } // LLP 1096 D8, LLP 1125 D7: the voice table's and the MIDI queue's ops, never under the agent's clock
        // Opened once the batch is applied, off this session's window (LLP 1069.006 D3), unless its generation has ended.
        for op in outputs.authentication where !drainingForQuit {
            let (payload, auth, issued) = (op.payload, op.op == .auth, SessionLease(self))
            DispatchQueue.main.async { if let session = issued.session { if auth { session.authOp(payload) } else { session.presenceOp(payload, issued: issued) } } }
        }
        // Share acknowledgements dispatch after this batch's `onLanded` so a
        // reactive ack triggered in the landing batch observes `landed == true`.
        // Cancellations record immediately so any queued async ack skips retirement.
        for op in outputs.shareAcks {
            if op.payload["cancel"] as? Bool == true,
               let ticket = (op.payload["ticket"] as? NSNumber)?.uint64Value {
                shareHost.cancelShareAck(self, ticket: ticket)
            } else {
                pendingShareAcks.append((op.payload, SessionLease(self)))
            }
        }
        // Each presenter takes its boot's table, a second one with the same too.
        ThemeRoles.apply(outputs.roles, root: presenter.root); if outputs.roles != nil { presenter.applyThemeTint() }
        let orientationChanged = presenter.orientationChangesScreen(batch)
        crossFade(outputs.viewTransition, closing: outputs.closes) { [self] in ThemeRoles.within(presenter.root) { presenter.apply(batch) } }; FormaLink.moved?(self) // bindings' places (LLP 1121 D12)
        drainCanvasCaptures(batch)
        if !batch.canvasImagesDropped.isEmpty { presenter.canvas2d.drop(batch.canvasImagesDropped) }
        if !batch.canvasImages.isEmpty { presenter.canvas2d.load(batch.canvasImages) }
        ImageLink.animated?.poke()
        presenter.reorders.observe(outputs.reorders)
        // An unchanged store receipt carries no motion, frame or wait schedule.
        if !batch.unchanged { followRunner(batch) }
        // The GPU module: after the first painted frame, only when a canvas exists.
        if firstDrawMs != nil {
            afterBootOwner { [weak self] in
                guard let self, state != .destroyed, !drainingForQuit else { return }
                loadCanvases(); natives.loadIfNeeded(); drainSurfaceWork()
            }
        } else {
            DispatchQueue.main.async { [weak self] in self?.afterBootOwner { [weak self] in
                guard let self, state != .destroyed, !drainingForQuit else { return }
                loadCanvases(); drainSurfaceWork(); frames.run(frames.hasWork)
            } }
        }
        drain()
        if !outermost { if state == .destroyed || viewsEpoch != startEpoch { dropped?() } else if landed != nil || dropped != nil { pendingApplyCallbacks.append((startEpoch, landed, dropped)) } }
        if outermost {
            while !pendingSurfaceRecords.isEmpty { let record = pendingSurfaceRecords.removeFirst(); apply(record(runtime)) }
            drainReports()
            presenter.collections.flushIfNeeded()
            if inputHolds.count > 0 { for hold in inputHolds.allObjects { hold.cancelIfInputIneligible() } }
            heightInputHold?.cancelIfInputIneligible()
            transformInputHold?.cancelIfInputIneligible()
            presenter.transformGeometry.changed(); applying = false; rasters?.finishBatchReveal()
            let nested = pendingApplyCallbacks; pendingApplyCallbacks = []
            if state != .destroyed && viewsEpoch == startEpoch { landed?() } else { dropped?() }
            for cb in nested { if state != .destroyed && viewsEpoch == cb.epoch { cb.landed?() } else { cb.dropped?() } }
            let ackOps = pendingShareAcks; pendingShareAcks = []
            for (payload, issued) in ackOps {
                DispatchQueue.main.async {
                    guard let session = issued.session, let ticket = (payload["ticket"] as? NSNumber)?.uint64Value,
                          let id = payload["shareId"] as? String else { return }
                    session.shareHost.acknowledgeShare(session, ticket: ticket, id: id, issued: issued)
                }
            }
            ExactLaunch.shared.applied(self, batch, orientationChanged: orientationChanged)
            workEnded(apply: applyToken?.apply)
            if !batch.refused && batch.error == nil { keyboardGeometry.retryPendingCommit(in: self) }
            #if os(macOS)
            regions.flush()
            #endif
            let queued = drainingForQuit ? [] : pendingCommands
            pendingCommands = []
            for (name, args, source) in queued {
                if name == "copyText" {
                    guard args.count == 1, let text = args.first as? String else {
                        fputs("exact: copyText requires one string\n", stderr)
                        continue
                    }
                    AgentPasteboard.copy(text, to: agentPasteboard, log: log)
                    continue
                }
                if name == "reload" && args.isEmpty {
                    // The dev menu's Reload, from the app, in a release build too (a Mac one has no menu, LLP 1115.000 D7.8); `EXACT_DEV_MENU=0`, at build or launch, refuses it.
                    guard ExactEnv.devMenu != false else { fputs("exact: reload: no dev menu in this build\n", stderr); continue }
                    deliverCommand { DevMenu.reload() }
                    continue
                }
                if ["navigate", "traverseHistory", "reload", "stopLoading", "captureScreenshot", "openDevTools"].contains(name) { deliverCommand { [weak self] in self?.webviews.command(name, args) }; continue } // an iframe's, by id (LLP 1020.002 D3, D7, D11)
                if name == "relaunch" || name == "setPageZoom" { deliverCommand { [weak self] in if name == "relaunch" { self?.relaunch() } else { self?.setPageZoom(args) } }; continue } // `setPageZoom`: LLP 1021 §5.3.1 (ZoomMac.swift)
                if name.hasPrefix("observe") { ExactEvents.hostCommand(name, args); continue }
                if name == "startTrace_EXPERIMENTAL" || name == "stopTrace_EXPERIMENTAL" { deliverCommand { [weak self] in self?.trace(name, args) }; continue }
                if name == "haptic" {
                    // @ref LLP 1077 D14 — feedback from app logic.
                    deliverCommand { Haptics.play(args.first as? String ?? "") }
                    continue
                }
                if name == "share" { deliverCommand { [weak self] in if let self { shareHost.share(self, args, source: source) } }; continue }
                if name == "showFile" { deliverCommand { [weak self] in if let self { showFileHost.showFile(self, args, source: source) } }; continue }
                if name == "postMessage" {
                    let text = args.first as? String ?? "", surface = args.count > 1 ? args[1] as? String ?? "" : "", iframe = args.count > 2 && args[2] as? String == "iframe"
                    deliverCommand { [weak self] in self?.post(text, to: surface, iframe: iframe) }
                    continue
                }
                if (name == "focus" && !args.isEmpty) || name == "selectText" { // bare `focus()` is the window's: the delegate's (LLP 1133.025 §8)
                    deliverCommand { [weak self] in self?.presenter.focusElement(args, selectText: name == "selectText") }
                    continue
                }
                if name == "removeAllRanges" {
                    #if os(macOS)
                    deliverCommand { [weak self] in self?.presenter.selection.clear() }
                    #elseif os(iOS)
                    deliverCommand { [weak self] in self?.presenter.textSelection.clear() }
                    #else
                    log("removeAllRanges refused: reader selection commands are not supported on this platform")
                    #endif
                    continue
                }
                if name == "setSelectionRange" || name == "setRangeText" {
                    deliverCommand { [weak self] in if name == "setRangeText" { self?.presenter.fieldSelections.setRangeText(args) } else { self?.presenter.fieldSelections.setSelectionRange(args) } }
                    continue
                }
                if name == "panel" { deliverCommand { [weak self] in self?.presentRoutePanel(args) }; continue }
                if name == "blur" { deliverCommand { [weak self] in self?.presenter.blurElement(args) }; continue }
                if name == "cancelReorder", let id = args.first as? String { deliverCommand { [weak self] in self?.presenter.reorders.cancel(id) }; continue }
                if ["showPopover", "hidePopover", "togglePopover"].contains(name) { deliverCommand { [weak self] in self?.presenter.menus.action(name, args) }; continue }
                if name == "showModal" || (name == "close" && args.first is String) { let id = args.first as? String ?? ""; deliverCommand { [weak self] in self?.presenter.dialogCommand(name, id) }; continue } // a dialog's, by id (LLP 1115 D6); bare `close()` is the window's
                if name == "scrollBy", args.count == 2 { deliverCommand { [weak self] in self?.presenter.scrollDocumentBy(args) }; continue }
                if name == "scrollIntoView" {
                    deliverCommand { [weak self] in self?.presenter.scrollElementIntoView(args) }
                    continue
                }
                if name == "scrollToFragment" { deliverCommand { [weak self] in self?.presenter.scrollToFragment(args) }; continue }
                if ["fastSeek", "load", "requestFullscreen", "requestPictureInPicture", "exitPictureInPicture"].contains(name), name != "requestFullscreen" || !args.isEmpty { // bare `requestFullscreen()` is the window's: the delegate's (LLP 1069.010)
                    deliverCommand { [weak self] in self?.presenter.mediaCommand(name, args) }
                    continue
                }
                if name == "showPicker" {
                    deliverCommand { [weak self] in self?.picker.show(args) }
                    continue
                }
                if name == "saveFile" {
                    deliverCommand { [weak self] in self?.picker.save(args) }
                    continue
                }
                if ["showOpenFilePicker", "showDirectoryPicker", "showSaveFilePicker", "requestPermission"].contains(name) {
                    deliverCommand { [weak self] in if name == "requestPermission" { self?.requestPermission(args) } else { self?.picker.document(name, args) } }
                    continue
                }
                if name == "format" {
                    deliverCommand { [weak self] in self?.presenter.formatElement(args) }
                    continue
                }
                if ["playSound", "playSounds", "stopSounds", "setSounds", "sendMIDI", "requestMIDIAccess", "setRootFontSize", "startViewTransition"].contains(name) { continue } // the runner's own: its voice table's `sound` op plays them (LLP 1096 D8), its MIDI queue's `midi` op sends (LLP 1125 D7); the root font size is laid out already (LLP 1069.000 D3); the view transition played as its batch landed (`crossFade`)
                if app.handleCommand(name) { continue }
                deliverCommand { [weak self] in
                    guard let self else { return }
                    if let delegate { delegate.exactSession(self, command: name, args: args); return }
                    #if !os(macOS)
                    if name == "requestFullscreen" && args.isEmpty { log("requestFullscreen refused: this host has no window") }
                    #endif
                }
            }
            #if canImport(UIKit)
            if AppBackground.now, !drainingForQuit, !flushingBackground, !batch.ops.isEmpty { flushForBackgroundSnapshot(refreshScene: true) }
            #endif
        }
    }

    /// `drainSurfaceWork` from outside a batch (a deferred module's load).
    package func drainSurfaceWorkNow() { if !applying { drainSurfaceWork() } }
    private func drainSurfaceWork() {
        // A held canvas load (`loadCanvases`) drains when it is released.
        guard !drainingForQuit, !canvasesHeld, canvases.ready || canvases.failed != nil || canvases.isEmpty,
              !pendingSurfaceWork.isEmpty else { return }
        let work = pendingSurfaceWork.filter { $0.0["mode"] as? String != "canvas" }
        pendingSurfaceWork.removeAll { $0.0["mode"] as? String != "canvas" }
        DispatchQueue.main.async { [weak self] in
            guard let self, state != .destroyed, !drainingForQuit else { return }
            for (op, owner) in work { canvases.surfaceWork(op, generation: owner) }
        }
    }

    /// Drawn once per launch and kept across a dev reload's new runner; its `formatLocale` follows the Region and the hour cycle (`formatLocaleChanged`).
    var launchPlace: LaunchPlace
    /// The date and the zone's offset last told (`followOffset`, before each
    /// advance, so a DST change or a sleep reaches the timer after it, habits
    /// F6; `tellAgentOffset`).
    var toldEpoch: Double?, toldOffset: Double?, offsetHeld: (zone: String, until: Date)? // `followOffset`
    /// Before a first boot the runtime keeps them, so the first frame is laid
    /// out with the device's preferences rather than a mouse's and then again
    /// (`pointer: none` on tvOS sets a different layout).
    func primePreferences() {
        guard !booted, state != .destroyed else { return }
        primeControlText()
        _ = runtime.setPreferences(preferenceBits())
    }
    var displayModeOverride: UInt32?
    public func insets(top: CGFloat, right: CGFloat, bottom: CGFloat, left: CGFloat) { _ = reportInsets(top: top, right: right, bottom: bottom, left: left) }
    func primeView(_ geometry: Runtime.ViewChange, fold: ViewportFold, displayScale: Double) -> Bool {
        guard !booted, state != .destroyed else { return false }
        let view = runtime.view(geometry)
        let segments = runtime.segments(fold)
        _ = runtime.setRootFontSize(PageFacts.rootFontSize)
        _ = runtime.setDisplayScale(displayScale)
        if view.error == nil, let screen = geometry.screen { screenSize = screen }
        return view.error == nil && segments.error == nil
    }
    /// The screen and the viewport the runtime last accepted: the agent's synthetic segments divide the screen,
    /// and a Mac view tells a size again until the runtime accepts it.
    var screenSize: CGSize?, committedViewportSize: CGSize?
    /// The appearance last reported for the session, and each node view found painting motion in another (a sheet's override, say), by id.
    var schemeDark: Bool?
    var viewDark: [UInt32: Bool] = [:]
    var pendingViewDark: [(UInt32, Bool)] = []
    var colorsOwed = false, preferencesOwed = false, controlTextOwed = false // told on the main queue's next turn (`tellPreferences`, `controlTextChanged`)
    fileprivate(set) var awaitingTree = false // committed to a new runner whose tree is not in: a report would reach the old views
    private func treeIsIn() { awaitingTree = false; replayHeld(); reportNativeTargets(); if colorsOwed { colorsOwed = false; reportColors() } } // only the replacement batch, not a reset's cleanup
    /// A boot's or a restart's new kernel holds no registered target: tell it every live one (LLP 1123 D9).
    private func reportNativeTargets() {
        #if os(iOS)
        if booted { ExactNativeTarget.reportAll(in: self) }
        #endif
    }
    /// Nodes awaiting the session's or their own appearance report.
    var unreported = Set<UInt32>()
    /// A new runtime has heard no view's appearance: forget what was said,
    /// and say it again after its first scheme (LLP 1062 D4, LLP 1034 §8).
    private func forgetAppearances() {
        schemeDark = nil
        viewDark = [:]
        pendingViewDark = []
        unreported = []
    }
    /// Deliver an embedder's value through a declared change handler. The
    /// selector must name exactly one live node; file contents stay data.
    @discardableResult public func change(testId: String, value: String) -> Bool {
        changeRefusal = nil
        guard state != .destroyed, booted else { changeRefusal = "it has not started"; return false }
        let matches = presenter.views.values.filter { $0.props["testId"] == testId && $0.handlers.contains("change") }
        guard matches.count == 1, let node = matches.first else {
            changeRefusal = matches.isEmpty ? "it has no `\(testId)` field with a `change` handler" : "it has \(matches.count) `\(testId)` fields"
            return false
        }
        let batch = runtime.change(node.id, documentValue(node.id, value), now: now())
        apply(batch)
        if let error = batch.error { changeRefusal = "its `change` was refused: \(error)" }
        return batch.error == nil
    }
    /// Why the last `change(testId:value:)` delivered nothing: the app has
    /// no such field, or its action refused the value (studio diary R14).
    public private(set) var changeRefusal: String?
    /// Deliver toolbar facts only when the authored editor has a select handler.
    package func selection(node: UInt32, json: String) {
        guard booted, state != .destroyed,
              presenter.views[node]?.handlers.contains("select") == true,
              let batch = runtime.selection(node, json: json, now: now()) else { return }
        apply(batch)
    }
    /// Everything attributable to this session goes (D2): the display link
    /// and clock, the surface instances, the web views, the views, the
    /// runtime — and its handle is a stranger from here on.
    public func destroy() {
        guard state != .destroyed else { return }
        let settleStore = bootInFlight || storeRefresh.pending
        bootInFlight = false
        storeRefresh.pending = false
        runtime.completions.close()
        state = .destroyed; keyboardGeometryDestroyed()
        #if os(iOS) || os(tvOS)
        view?.sessionEnded()
        #endif
        natives.endViewBindings()
        agentPasteboard.map(AgentPasteboard.remove)
        let waiting = afterFill; afterFill.removeAll(); outside.removeAll()
        waiting.forEach { $0.cancelled?() }
        cancelAuthSessions(); taskTimers.cancel(); clockTimer?.invalidate(); timerAdmissions.takeover(); clockTimer = nil
        // A live hatch frame ticket would keep the link on through `run(false)`.
        natives.resetHatchClock(); frames.run(false); sampler?.stop(); releaseSampler(); frameHealth.destroy()
        finishHold.moved(false) // its work ends with the runtime
        DisplayPreferences.forget(preferenceObservers)
        PageFacts.forget(pageObservers); for (center, token) in placeObservers { center.removeObserver(token) }
        leaveObserver.map(NotificationCenter.default.removeObserver)
        shareHost.sessionDestroyed(self); showFileHost.sessionDestroyed(self)
        pendingShareAcks = []
        let pendingCallbacks = pendingApplyCallbacks; pendingApplyCallbacks = []
        for cb in pendingCallbacks { cb.dropped?() }
        #if os(macOS)
        colorObserver.map(NotificationCenter.default.removeObserver)
        #endif
        endModuleEvents()
        cancelStage(); cancelDeferredFillLanding(); runtime.held = true; presenter.reset(); runtime.held = false; _ = runtime.takeHeldCalls(); viewsEpoch += 1; presenter.showDevStatus(nil); app.refreshDevPills()
        ExactSession.live.removeValue(forKey: runtime.rt); forgetDocuments(); rasters?.shutdown(); sound.shutdown(); midi.shutdown(); webviews.endSession()
        textPressure?.cancel(); textPressure = nil; endAgent(); windowStateDidChange = nil; openPanel = nil; openWindow = nil; storeRefresh.activated = nil; runtime.destroy(); natives.destroyModule(); app.forget(self)
        if settleStore { app.sessionBootSettled() }
    }
}
