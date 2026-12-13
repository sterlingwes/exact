// ExactIOS: the standalone iOS app as an adapter over ExactKit (LLP 1031
// D1) — a scene, a window, one session, one view, the default services, the
// dev menu. Host glue; the app is the static library (runner + kernel +
// data crate + baked plan), the same archive the macOS adapter links, built
// for the iOS target.
//
// EXACT_SMOKE=1 prints the boot time and the startup phases after the first
// frames and exits. EXACT_AGENT=1 with EXACT_AGENT_SOCKET=<path> is the agent
// API (LLP 1012, `Agent.swift`, `AgentIOS.swift`): the driver owns the clock
// and drives the app over a Unix socket; EXACT_AGENT=live (`--live`) is the
// same carrier on an ordinary launch, the wall clock and normal scheduling,
// input and reads but no clock. `xcrun simctl launch` passes the
// environment through as SIMCTL_CHILD_*; `bun host/apple/build.mjs --ios`
// builds, bundles, installs, and launches.
import ExactKit
import ExactComposition
import ExactLaunchParts
import UIKit
#if !os(tvOS)
import UserNotifications
#endif

// The session's clock starts with `main` (`ExactEnv.t0`).
let mainAt = Date().timeIntervalSince1970
_ = ExactEnv.t0
AgentLink.install()

// The process's own start (exec), from the kernel: what happened before
// `main` — dyld, the Swift runtime, the static library's initializers.
func processStart() -> Double? {
    var info = kinfo_proc()
    var size = MemoryLayout<kinfo_proc>.stride
    var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
    guard sysctl(&mib, 4, &info, &size, nil, 0) == 0 else { return nil }
    let t = info.kp_proc.p_starttime
    return Double(t.tv_sec) + Double(t.tv_usec) / 1e6
}
ExactLaunch.shared.main()
ExactEnv.stamp("preloads")
let execToMainMs = processStart().map { (mainAt - $0) * 1000 }

let environment = ExactEnv.environment
let smoke = ExactEnv.smoke
let agentMode = ExactEnv.agentMode
setvbuf(stdout, nil, _IOLBF, 0)

let exact = ExactComposition.app
ExactEnv.stamp("composition")
final class Adapter: ExactSessionDelegate {
    private let scheme = ExactWindowScheme()
    var window: UIWindow? {
        get { scheme.window }
        set { scheme.window = newValue }
    }
    var announced = false
    /// The capabilities: `setScheme` is the window's interface style —
    /// `light`, `dark`, or `system`, as the web's `color-scheme`, where
    /// following the user's preference is `.unspecified` rather than a third
    /// style; anything else is named and refused.
    func exactSession(_ session: ExactSession, command name: String, args: [Any]) {
        switch name {
        case "setScheme":
            scheme.set(args.first as? String)
        // The app's page in Settings (LLP 1133.002 D11); under the agent, journaled only.
        // `change` at the second argument's id hears whether it opened (OpenURL.swift `openURLAnswer`).
        case "openURL" where args.first as? String == UIApplication.openSettingsURLString:
            let answer = session.openURLAnswer(args)
            session.log("openURL app-settings: opens the app's page in Settings\(agentMode ? " (not under the agent)" : "")")
            if agentMode { answer(true) } else if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url, options: [:], completionHandler: answer) }
        case "openURL":
            let answer = session.openURLAnswer(args)
            // A scheme the app declares (OpenURL.swift), else the web's, mail's and the phone's.
            if let value = args.first as? String, let url = URL(string: value),
               session.openDeclaredScheme(url, open: { url, done in UIApplication.shared.open(url, options: [:], completionHandler: done) }, answer: answer) { return }
            guard (1...2).contains(args.count), let value = args.first as? String,
                  let url = URL(string: value),
                  ["http", "https", "mailto", "tel"].contains(url.scheme?.lowercased() ?? "") else {
                fputs("exact: openURL requires an external web, email or telephone URL\n", stderr)
                return answer(false)
            }
            // Under the agent the drive keeps its app: opening another would suspend this one (LLP 1143 D1).
            if agentMode { session.log("openURL \(value): opens outside the app (not under the agent)"); return answer(true) }
            UIApplication.shared.open(url, options: [:], completionHandler: answer)
        // A scene is the system's to close; an app cannot (studio diary R17).
        case "close": session.log("close: unsupported: iOS closes a scene, an app does not")
        // Bare `focus()`: a phone app is in front or not running (LLP 1133.005 D10).
        case "focus": session.log("focus window: unsupported: an iOS app is in front or not running")
        // A scene's full screen and opacity are the system's (LLP 1069.010).
        case "setBounds", "setAspectRatio", "setWindowAlwaysOnTop", "setWindowIgnoreMouseEvents": session.log("\(name) refused: supported on macOS only")
        case "requestFullscreen", "exitFullscreen", "setWindowOpacity": session.log("\(name): unsupported: iOS has no window an app fades or takes into or out of full screen")
        // An app cannot put its own scene away and keep running (LLP 1133.025 D4).
        case "hideWindow": session.log("hideWindow: unsupported: iOS has no window an app hides")
        default: FileHandle.standardError.write(Data("exact: unknown command \(name)\n".utf8))
        }
    }
    /// The first batch is in (the view booted the session at its first
    /// layout): the numbers, the agent, the smoke.
    func exactSession(_ session: ExactSession, didChange state: ExactSession.State) {
        guard !announced, state != .created, state != .destroyed else { return }
        announced = true
        DispatchQueue.main.async {
            if ExactEnv.agentCarried { agentReady() }
            if smoke { printSmoke() }
        }
    }
}
let adapter = Adapter()
// A session creates UIKit scroll views. Construct it only after UIKit starts:
// pre-UIApplicationMain creation reproduces the physical delayed-touch crash
// even with a plain plan and no dev menu (@ref LLP 1012, timing reduction).
nonisolated(unsafe) var session: ExactSession!
/// The view, made when the scene connects: UIKit's window comes with its
/// scene, not before.
nonisolated(unsafe) var exactView: ExactView!
nonisolated(unsafe) var devPlanPath: String?
nonisolated(unsafe) var planWatch: DispatchSourceTimer?

/// The dev loop (LLP 1007 §6, here): EXACT_DEV_PLAN names the plan the
/// resident compiler writes; when it changes, restart from it, state carried.
/// A URL is the wire form (LLP 1023 Stage 1): the app's one connection.
func watchPlan() {
    // A server canvas streamed as plan chunks, assembled here (CanvasStream.swift).
    if let stream = environment["EXACT_CANVAS_STREAM"] {
        CanvasStream.start(stream, app: exact, environment: environment)
    }
    guard let planPath = environment["EXACT_DEV_PLAN"] else { return }
    if planPath.hasPrefix("http://") || planPath.hasPrefix("https://") {
        exact.connect(planPath)
        return
    }
    devPlanPath = planPath
    planWatch = ExactDevelopmentPlan(planPath).watch(exact)
}

/// Announce `ready` after the driver connects and the first frame is applied.
/// The simulator carrier also waits for foreground eligibility, bounded by
/// `Agent.awaitFront`.
nonisolated(unsafe) var readySent = false
/// Why an `EXACT_PLAN` with its module was not installed: the view's first
/// layout then boots the embedded plan, which leaves the session no error,
/// but the driver asked for this one.
nonisolated(unsafe) var planRefusal: String?
#if os(iOS)
/// Whether the launch may boot speculatively once its scene connects with nothing of its own (`SceneDelegate`).
nonisolated(unsafe) var prebootEligible = false
#endif
func agentReady() {
    guard ExactEnv.agentCarried, !readySent, session.booted || session.bootError != nil else { return }
    readySent = true
    AgentLink.startSocket(ready: ["ready": true, "boot": session.bootMs, "views": session.viewCount, "error": planRefusal ?? session.bootError ?? session.nativeArtifactFailure ?? NSNull(), "pid": Int(getpid())], sessions: [("main", session)])
}

/// The one screen: the view fills the controller's view; the plan boots at
/// the view's first layout (`ExactView.fit`).
/// The build's launch colour (host/apple/assets.mjs `launchScreen`); unset,
/// the platform's background, as the system's own launch screen then is and
/// the view under it (`ExactView`): never a fixed white (LLP 1115 D2).
let launchColor = launchScreenColor ?? .platformBackground(in: nil)

final class Controller: UIViewController {
    // Native children own their scroll edges. UIKit's root heuristic can
    // bind the page viewport and place Duo's Back under the status capsule.
    override func contentScrollView(for edge: NSDirectionalRectEdge) -> UIScrollView? { nil }
    #if os(tvOS)
    // The session's view decides where focus returns (`ExactView`).
    override var preferredFocusEnvironments: [any UIFocusEnvironment] { [exactView] }
    #endif
    // tvOS has no pointer lock, nor a status bar.
    #if !os(tvOS)
    override var prefersPointerLocked: Bool { ExactPointerLock.preferred }
    /// The style and hiding the app declared (LLP 1105 D6); `onStatusBarStyle` says when.
    override var preferredStatusBarStyle: UIStatusBarStyle { exactView.statusBarStyle }
    override var prefersStatusBarHidden: Bool { exactView.systemBarsHidden }
    override var prefersHomeIndicatorAutoHidden: Bool { exactView.systemBarsHidden }
    override var preferredStatusBarUpdateAnimation: UIStatusBarAnimation { exactView.statusBarUpdateAnimation }
    /// The session's orientation lock (LLP 1133.029 D5).
    override var supportedInterfaceOrientations: UIInterfaceOrientationMask {
        exactView?.orientationMask ?? super.supportedInterfaceOrientations
    }
    @available(iOS 26, *)
    override var prefersInterfaceOrientationLocked: Bool { exactView?.orientationLocked ?? false }
    #endif
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = launchColor
        exactView.frame = view.bounds
        exactView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(exactView)
    }
}

extension Controller {
    /// The canvas stream's line (saved, offline, refused) in a small capsule above the bottom edge; nil removes it.
    func showCanvasStatus(_ text: String?) {
        let tag = 0x43_53_54
        let existing = view.viewWithTag(tag) as? UILabel
        guard let text else { existing?.removeFromSuperview(); return }
        let label = existing ?? UILabel()
        if existing == nil {
            label.tag = tag
            label.font = .preferredFont(forTextStyle: .footnote)
            label.textColor = .secondaryLabel
            label.backgroundColor = .secondarySystemBackground
            label.textAlignment = .center
            label.numberOfLines = 2
            label.layer.cornerRadius = 12
            label.layer.masksToBounds = true
            label.translatesAutoresizingMaskIntoConstraints = false
            label.accessibilityIdentifier = "canvas-stream-status"
            view.addSubview(label)
            NSLayoutConstraint.activate([
                label.centerXAnchor.constraint(equalTo: view.centerXAnchor),
                label.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor, constant: -8),
                label.widthAnchor.constraint(lessThanOrEqualTo: view.widthAnchor, constant: -32),
                label.heightAnchor.constraint(greaterThanOrEqualToConstant: 28),
            ])
        }
        label.text = "  \(text)  "
        view.bringSubviewToFront(label)
    }
}

func printSmoke() {
    print("boot \(String(format: "%.1f", session.bootMs)) ms; \(session.viewCount) views; root \(Int(session.rootSize.width))x\(Int(session.rootSize.height)); error \(session.bootError ?? "none")")
    print("startup: exec→main \(execToMainMs.map { String(format: "%.1f", $0) } ?? "?") ms; main→didFinishLaunching \(String(format: "%.1f", ExactEnv.stamps.first(where: { $0.0 == "didFinishLaunching" })?.1 ?? 0)) ms; →window \(String(format: "%.1f", ExactEnv.stamps.first(where: { $0.0 == "window" })?.1 ?? 0)) ms")
    print("phases: process→boot \(String(format: "%.1f", ExactEnv.stamps.first(where: { $0.0 == "before boot" })?.1 ?? 0)) ms; runner+layout \(String(format: "%.1f", session.rustMs)) ms of which \(session.measureCount) text measurements (\(session.measureHits) cached) \(String(format: "%.1f", session.measureSeconds * 1000)) ms in CoreText; apply \(String(format: "%.1f", session.applyMs)) ms")
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) {
        print("painted \(session.firstDrawMs.map { String(format: "%.1f", $0) } ?? "?") ms")
        print("stamps: " + ExactEnv.stamps.map { "\($0.0) \(String(format: "%.1f", $0.1))" }.joined(separator: " · ") + " · first layout \(session.firstLayoutMs.map { String(format: "%.1f", $0) } ?? "?") · first draw \(session.firstDrawMs.map { String(format: "%.1f", $0) } ?? "?")")
        print("observe: \(ExactLaunch.shared.smokeLine())")
        print("gpu: \(session.gpuStatus)")
        print("web: \(session.webStatus)")
        print("smoke ok")
        exit(0)
    }
}

final class AppDelegate: UIResponder, UIApplicationDelegate {
    override init() {
        ExactEnv.stamp("delegate init")
        ExactLaunch.shared.delegateInit()
        ExactLaunch.shared.runLaunchParts(ExactLaunchParts.all)
        super.init()
    }
    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        ExactEnv.stamp("didFinishLaunching")
        // EXACT_PLAN naming a local bake with its module (LLP 1116.003) is the
        // launch generation: the view's first layout boots it fresh, as a
        // build that baked it would, nothing carried from the embedded plan.
        if let path = environment["EXACT_PLAN"], ExactDevelopmentPlan(path).hasModule {
            planRefusal = ExactDevelopmentPlan(path).installInitial(on: exact)
        }
        session = exact.makeSession(delegate: adapter, label: "main")
        // Supply a bare EXACT_PLAN before pre-scene wakes can boot the session.
        if let path = environment["EXACT_PLAN"], !ExactDevelopmentPlan(path).hasModule,
           let bytes = FileManager.default.contents(atPath: path) {
            session.launchPlan = bytes
            planRefusal = nil
        }
        // A streamed canvas boots the last one this binary applied, until the server answers.
        if environment["EXACT_CANVAS_STREAM"] != nil, environment["EXACT_PLAN"] == nil, environment["EXACT_DEV_PLAN"] == nil,
           let cached = CanvasStream.cachedLaunchPlan() {
            session.launchPlan = cached
        }
        // Before any scene connects: the delegate methods of the host events this build takes (LLP 1133.001.000 D2).
        ExactComposition.installHostEvents(on: exact, applicationDelegate: nil, sceneDelegate: SceneDelegate.self)
        #if !os(tvOS)
        // A notification's background action that launched the app with no scene boots it with none (LLP 1133.004 stage 2).
        ExactComposition.installNotificationClicks(on: exact, boot: { $0.bootForWake() }, activate: nil)
        // A wake that launched the app with no scene boots it with none (LLP 1133.017 D7).
        ExactComposition.installWakes(on: exact) { session.bootForWake() }
        // Host-owned CallKit & PushKit carrier (LLP 1133.033 D9, D12).
        ExactComposition.installCalls(on: exact) { session.bootForWake(allowingInactive: true) }
        // A tool call that launched the app with no scene boots it the same way (LLP 1133.023 D7).
        ExactComposition.installReach(on: exact) { session.bootForWake() }
        #endif
        // The one session owns its window and the process (LLP 1075.003.000.001 §2.1.1).
        session.hatchesOwnWindow = true
        session.hatchesOwnProcess = true
        // `SIGUSR1` saves its trace (LLP 1142 D5): a simulator app is a Mac process.
        TraceSignal.install { session }
        if ExactEnv.agentFreezes { session.clock = 0 }
        ExactLaunch.shared.didFinishLaunching()
        #if os(iOS)
        prebootEligible = !ExactEnv.agentMode && !ExactEnv.authoredChrome && ExactView.agentSize == nil
            && (launchOptions == nil || launchOptions!.isEmpty)
            && environment["EXACT_PLAN"] == nil && environment["EXACT_DEV_PLAN"] == nil && environment["EXACT_LAUNCH_URL"] == nil
            && environment["EXACT_CANVAS_STREAM"] == nil
        #endif
        return true
    }
    #if !os(tvOS)
    func application(_ application: UIApplication, handleEventsForBackgroundURLSession identifier: String, completionHandler: @escaping () -> Void) {
        ExactComposition.handleTransferEvents(on: exact, identifier, completion: completionHandler)
    }
    #endif
    func application(_ application: UIApplication, configurationForConnecting connectingSceneSession: UISceneSession, options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        let c = UISceneConfiguration(name: nil, sessionRole: connectingSceneSession.role)
        c.delegateClass = SceneDelegate.self
        return c
    }
    /// The dev menu's keyboard (`DevMenu.swift`): the app delegate is the
    /// responder every chain ends at, so these fire whatever has focus. Tab
    /// reaches it only when no node holds the focus (a node's own command
    /// comes first): it starts the session's sequential focus.
    override var keyCommands: [UIKeyCommand]? {
        let tab = [UIKeyCommand(input: "\t", modifierFlags: [], action: #selector(focusFirst)),
                   UIKeyCommand(input: "\t", modifierFlags: .shift, action: #selector(focusLast))]
        tab.forEach { $0.wantsPriorityOverSystemBehavior = true }
        guard DevMenu.enabled else { return tab }
        #if os(tvOS)
        // tvOS key commands carry no title.
        return tab + [
            UIKeyCommand(input: "d", modifierFlags: .command, action: #selector(devMenu)),
            UIKeyCommand(input: "r", modifierFlags: .command, action: #selector(devReload)),
            UIKeyCommand(input: "r", modifierFlags: [.command, .shift], action: #selector(devReload)),
        ]
        #else
        return tab + [
            UIKeyCommand(title: "Exact Menu", action: #selector(devMenu), input: "d", modifierFlags: .command),
            UIKeyCommand(title: "Reload", action: #selector(devReload), input: "r", modifierFlags: .command),
            UIKeyCommand(title: "Reload", action: #selector(devReload), input: "r", modifierFlags: [.command, .shift]),
        ]
        #endif
    }
    @objc func focusFirst() { session.moveFocus(backward: false) }
    @objc func focusLast() { session.moveFocus(backward: true) }
    @objc func devMenu() { DevMenu.toggle() }
    @objc func devReload() { DevMenu.reload() }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    private static let restorationActivity = "dev.exact.window-state"
    var window: UIWindow?

    func stateRestorationActivity(for scene: UIScene) -> NSUserActivity? {
        let archive = ExactIOS.session.windowState
        guard !archive.isEmpty else { return nil }
        let activity = NSUserActivity(activityType: Self.restorationActivity)
        activity.isEligibleForHandoff = false
        activity.addUserInfoEntries(from: ["windowState": archive])
        return activity
    }

    func sceneWillEnterForeground(_ scene: UIScene) { ExactLaunch.shared.opened() }
    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
        guard let ws = scene as? UIWindowScene else { return }
        #if os(iOS)
        let hasOverride = session.stateRestorationActivity != nil
            || connectionOptions.notificationResponse != nil
            || connectionOptions.shortcutItem != nil
            || !connectionOptions.urlContexts.isEmpty
            || !connectionOptions.userActivities.isEmpty
            || environment["EXACT_LAUNCH_URL"] != nil
            || environment["EXACT_PLAN"] != nil
            || devPlanPath != nil
            || ExactView.agentSize != nil
        #endif
        if let activity = session.stateRestorationActivity, activity.activityType == Self.restorationActivity,
           let archive = activity.userInfo?["windowState"] as? [String: String] {
            ExactIOS.session.restoreWindowState(archive)
        }
        ExactEnv.stamp("scene")
        ExactLaunch.shared.sceneConnected()
        // @ref LLP 1038 D8 — consume the launch URL before constructing the view.
        #if !os(tvOS)
        let notificationResponse = connectionOptions.notificationResponse
        if let notificationResponse { ExactComposition.openNotification(on: exact, notificationResponse) }
        // A taken host event that launched the app (an accepted iCloud share); the URLs below route as ever.
        ExactComposition.hostEvents(on: exact, connectionOptions: connectionOptions)
        #endif
        let contexts = connectionOptions.urlContexts.map(\.url).sorted { $0.absoluteString < $1.absoluteString }
        let activities = connectionOptions.userActivities.filter { $0.activityType == NSUserActivityTypeBrowsingWeb }
            .compactMap(\.webpageURL).sorted { $0.absoluteString < $1.absoluteString }
        let incoming = !contexts.isEmpty ? contexts : !activities.isEmpty ? activities
            : environment["EXACT_LAUNCH_URL"].flatMap { URL(string: $0) }.map { [$0] } ?? []
        // A quick action or a search result that launched the app is its launch location (LLP 1133.023 D3, D4).
        #if !os(tvOS)
        if let item = connectionOptions.shortcutItem, let location = ExactShortcuts.location(of: item) { exact.open(location: location) }
        for activity in connectionOptions.userActivities { if let location = ExactComposition.location(of: activity) { exact.open(location: location) } }
        #endif
        // A file is a document from Files ("Open in"), opened in place
        // (LLP 1069.010 slice 4); it lands once the session has booted.
        IncomingURLBatch.deliver(incoming, development: ExactDevelopmentLink.claims,
            document: { ExactIOS.session.openDocument($0) }, location: { ExactIOS.session.openURL($0) })
        ExactEnv.stamp("before boot")
        let w = ExactWindow(windowScene: ws)
        #if os(iOS)
        // A scene with no input of its own boots the baked start speculatively while UIKit builds its window; one
        // with a link, activity, notification, shortcut or restoration state boots with them, as the first boot
        if prebootEligible, !hasOverride {
            let cover = ExactIOS.session.launchCoversViewport
            if cover || ExactIOS.session.launchWantsWholeView {
                let s = cover ? w.safeAreaInsets : .zero
                ExactIOS.session.startPreboot(size: ws.coordinateSpace.bounds.size,
                                              insets: (s.top, s.right, s.bottom, s.left),
                                              displayScale: Double(max(1, ws.screen.scale)),
                                              systemDark: ws.traitCollection.userInterfaceStyle == .dark,
                                              marksInputs: true)
            }
        }
        #endif
        // The launch screen's colour until the first frame names the canvas,
        // so nothing lighter or darker shows between them.
        w.backgroundColor = launchColor
        adapter.window = w
        exactView = ExactView(session: ExactIOS.session)
        exactView.standaloneWindow = true
        // The root's background into the safe areas (`Presenter.paintCanvas`).
        exactView.onCanvasColor = { [weak w] color in w?.backgroundColor = color; w?.rootViewController?.view.backgroundColor = color }
        // The head's title is the scene's (LLP 1048.003 D1): the app switcher's name for it.
        exactView.onTitle = { [weak ws] title in ws?.title = title }
        #if os(iOS)
        // Lay UIKit's containers out at the agent's explicit size (`--size`) by its size classes, as on a device that
        // size: a split collapses at a phone's width. Compact below an 11-inch iPad's half-screen width and a phone's
        // landscape height; the page itself is drawn at that size (`ExactView.agentSize`). The window takes them, as
        // a split ignores the scene's size-class override (iPhone Duo simulator, iOS 27.1)
        if let size = ExactView.agentSize {
            w.traitOverrides.horizontalSizeClass = size.width < 640 ? .compact : .regular
            w.traitOverrides.verticalSizeClass = size.height < 500 ? .compact : .regular
        }
        #endif
        watchPlan()
        // EXACT_PLAN=<file> boots that plan instead of the one baked into the
        // library — any compiled contract, no rebuild (smokes, fixtures). The
        // view boots it at its first layout with the scene's geometry, as it
        // boots the baked one (one with its module was installed as the launch
        // generation instead).
        if !ExactIOS.session.booted, ExactIOS.session.launchPlan == nil, let path = environment["EXACT_PLAN"] ?? devPlanPath, !ExactDevelopmentPlan(path).hasModule, let bytes = FileManager.default.contents(atPath: path) {
            ExactIOS.session.launchPlan = bytes
            planRefusal = nil
        }
        let c = Controller()
        w.rootViewController = c
        CanvasStream.current?.onStatus = { [weak c] text in c?.showCanvasStatus(text) }
        #if !os(tvOS)
        exactView.onStatusBarStyle = { [weak c] _ in
            c?.setNeedsStatusBarAppearanceUpdate()
            c?.setNeedsUpdateOfHomeIndicatorAutoHidden()
        }
        #endif
        window = w
        DevMenu.install(on: w, session: ExactIOS.session, controller: c, planPath: devPlanPath ?? environment["EXACT_PLAN"], frameHealthContainer: c.view)
        #if os(iOS)
        ExactIOS.session.drainPreboot()
        #endif
        w.makeKeyAndVisible()
        ScreenshotMode.install()
        // A cold development connection needs the mounted session and window.
        for url in incoming where ExactDevelopmentLink.claims(url) {
            DispatchQueue.main.async { ExactDevelopmentLink.open(url) }
        }
        ExactEnv.stamp("window")
    }
    func scene(_ scene: UIScene, openURLContexts contexts: Set<UIOpenURLContext>) {
        open(contexts.map(\.url).sorted { $0.absoluteString < $1.absoluteString })
    }
    func scene(_ scene: UIScene, continue userActivity: NSUserActivity) {
        if userActivity.activityType == NSUserActivityTypeBrowsingWeb, let url = userActivity.webpageURL { open([url]) }
        #if !os(tvOS)
        if let location = ExactComposition.location(of: userActivity) { exact.open(location: location) }
        #endif
    }
    #if !os(tvOS)
    /// A quick action while the app runs (LLP 1133.023 D3).
    func windowScene(_ windowScene: UIWindowScene, performActionFor shortcutItem: UIApplicationShortcutItem, completionHandler: @escaping (Bool) -> Void) {
        guard let location = ExactShortcuts.location(of: shortcutItem) else { return completionHandler(false) }
        exact.open(location: location)
        completionHandler(true)
    }
    #endif
    private func open(_ urls: [URL]) {
        IncomingURLBatch.deliver(urls, development: ExactDevelopmentLink.open,
            document: { ExactIOS.session.openDocument($0) }, location: { ExactIOS.session.openURL($0) })
    }
    /// Seen again: the canvases follow (`Canvases.visible`).
    func sceneDidBecomeActive(_ scene: UIScene) {
        ExactIOS.session.becameActive()
    }
    #if os(iOS)
    /// The person rotated or resized the scene (LLP 1123 D6).
    @available(iOS 26, *)
    func windowScene(_ windowScene: UIWindowScene, didUpdateEffectiveGeometry previous: UIWindowScene.Geometry) {
        ExactApp.shared.sceneGeometryChanged(windowScene, from: previous.coordinateSpace.bounds.size, previous.interfaceOrientation)
    }
    /// Before iOS 26, the same as the coordinate space's update.
    func windowScene(_ windowScene: UIWindowScene, didUpdate previousCoordinateSpace: UICoordinateSpace,
                     interfaceOrientation previousInterfaceOrientation: UIInterfaceOrientation, traitCollection previousTraitCollection: UITraitCollection) {
        if #available(iOS 26, *) { return }
        ExactApp.shared.sceneGeometryChanged(windowScene, from: previousCoordinateSpace.bounds.size, previousInterfaceOrientation)
    }
    #endif
}

ExactEnv.stamp("UIApplicationMain")
UIApplicationMain(CommandLine.argc, CommandLine.unsafeArgv, nil, NSStringFromClass(AppDelegate.self))
